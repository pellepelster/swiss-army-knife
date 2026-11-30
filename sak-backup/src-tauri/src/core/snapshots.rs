//! the snapshots of a repository, as restic of this computer lists them with the password the user
//! gives (BACKUP-3): the instance keeps them encrypted and can not list them itself

use crate::core::passwords::{Given, PasswordStore, choose, name_entry, run_with};
use crate::core::restic::{PLAN_TAG, Restic, error_of, uncancelled};
use crate::core::run::{RunError, failed};
use crate::core::runs::{Run, Runs};
use sak_desktop_shared::session::SessionManager;
use serde::{Deserialize, Serialize};
use std::process::{Command, Output};
use std::sync::Arc;

/// a snapshot as restic lists it, the newest first
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub id: String,
    #[serde(alias = "short_id")]
    pub short_id: String,
    /// when restic took it, with the offset of the computer
    pub time: String,
    pub hostname: String,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// what restic 0.17 and later tell of the backup; none of an older restic
    #[serde(default)]
    pub summary: Option<SnapshotSummary>,
    /// the backup plan it is of (`plan_of`), also one that is gone; none when that is not known.
    /// restic does not tell it
    #[serde(skip_deserializing)]
    pub plan_id: Option<u64>,
}

impl Snapshot {
    /// the backup plan its tag names; none for one made by hand or before the snapshots had tags
    pub(crate) fn tagged_plan(&self) -> Option<u64> {
        self.tags
            .iter()
            .find_map(|tag| tag.strip_prefix(PLAN_TAG)?.parse().ok())
    }

    /// whether it can be one of the plan of `host` and `paths` from before the snapshots had tags:
    /// the tag of no plan, the computer and exactly the paths, in any order
    pub(crate) fn may_be_of(&self, host: &str, paths: &[String]) -> bool {
        let sorted = |paths: &[String]| {
            let mut paths = paths.to_vec();
            paths.sort_unstable();
            paths
        };
        self.hostname == host
            && !self.tags.iter().any(|tag| tag.starts_with(PLAN_TAG))
            && sorted(&self.paths) == sorted(paths)
    }
}

/// the backup plan of a snapshot: the one of its tag, whatever its paths are now; without a tag the
/// only one of `plans` it can be of (`Snapshot::may_be_of`), as a restore takes it. None when more
/// than one can be, so it never gets the name of another
fn plan_of(snapshot: &Snapshot, plans: &[PlanPaths]) -> Option<u64> {
    if let Some(tagged) = snapshot.tagged_plan() {
        return Some(tagged);
    }
    let mut of = plans
        .iter()
        .filter(|plan| snapshot.may_be_of(&plan.host, &plan.paths));
    match (of.next(), of.next()) {
        (Some(only), None) => Some(only.id),
        _ => None,
    }
}

/// what tells a backup plan of the api from another for its snapshots
#[derive(Deserialize)]
struct PlanPaths {
    id: u64,
    host: String,
    paths: Vec<String>,
}

/// the summary of the backup of a snapshot, as far as the window shows it
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSummary {
    /// the bytes of the files backed up: what a restore of the snapshot writes
    #[serde(alias = "total_bytes_processed")]
    pub total_bytes_processed: u64,
}

/// the snapshots of a repository; none for one restic has not initialized yet, without asking
/// restic
#[derive(Clone, Debug, Serialize)]
pub struct Snapshots {
    pub initialized: bool,
    pub snapshots: Vec<Snapshot>,
}

/// the snapshots of the repository, the newest first, each with its backup plan
pub async fn snapshots(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
    given: Given,
) -> Result<Snapshots, RunError> {
    let plans = crate::core::api::plans(sessions)
        .await?
        .into_iter()
        // only the ones of the repository: a snapshot is never of a plan of another one
        .filter(|plan| plan["repositoryId"].as_u64() == Some(repository_id))
        .map(serde_json::from_value)
        .collect::<Result<Vec<PlanPaths>, _>>()
        .map_err(failed)?;
    let listed = with_restic(sessions, passwords, repository_id, given, None, |restic| {
        list(restic, &uncancelled)
    })
    .await?;
    let initialized = listed.is_some();
    let mut snapshots = listed.unwrap_or_default();
    for snapshot in &mut snapshots {
        snapshot.plan_id = plan_of(snapshot, &plans);
    }
    Ok(Snapshots {
        initialized,
        snapshots,
    })
}

/// deletes a snapshot of the repository, and the data no other snapshot needs (`restic forget
/// --prune`)
pub async fn delete(
    sessions: &SessionManager,
    runs: &Runs,
    passwords: &PasswordStore,
    repository_id: u64,
    snapshot_id: String,
    given: Given,
) -> Result<(), RunError> {
    snapshot(&snapshot_id)?;
    // one run at a time, of this process and of every other sakbackup on the repository (DA-33)
    let run = Arc::new(runs.begin()?);
    with_restic(
        sessions,
        passwords,
        repository_id,
        given,
        Some(run.clone()),
        move |restic| run.stoppable(restic, |output| forget(restic, &snapshot_id, output)),
    )
    .await
    .map_err(|error| match error {
        RunError::Cancelled => RunError::DeleteStopped,
        error => error,
    })?
    .ok_or(RunError::UnknownSnapshot)
}

/// runs restic on the repository with the password typed, else the one of SAK_BACKUP_REPO_PASSWORD,
/// else the kept one (`choose`), a typed one kept first when asked (`run_with`); none for a repository restic has
/// not initialized yet, without asking restic
/// `holding` is the run that changes the repository, which locks it and whose cancel stops the
/// check of the password too; none for a look at it
async fn with_restic<T: Send + 'static>(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
    given: Given,
    holding: Option<Arc<Run>>,
    run: impl FnOnce(&Restic) -> Result<T, RunError> + Send + 'static,
) -> Result<Option<T>, RunError> {
    let access = crate::core::restic::access(sessions, repository_id).await?;
    if !access.initialized().await? {
        return Ok(None);
    }
    let account = access.account();
    if let Some(holding) = &holding {
        holding.lock(&account)?;
    }
    let program = crate::core::restic::supported_program().await?;
    let repository = access.url();
    let check = crate::core::restic::check(program.clone(), repository.clone(), move |command| {
        match &holding {
            Some(run) => run.output(command),
            None => uncancelled(command),
        }
    });
    name_entry(sessions, passwords, repository_id, &account, given.remember).await;
    let choice = choose(passwords, &account, given.typed, Some(check.clone())).await?;
    let chosen = choice.chosen.ok_or(RunError::NoPassword)?;
    run_with(
        passwords,
        &account,
        chosen,
        given.remember,
        check,
        move |password| {
            run(&Restic {
                program: &program,
                repository: &repository,
                password,
            })
        },
    )
    .await
    .map(Some)
}

/// the id of a snapshot, long or short: hexadecimal only, so restic never takes it for an option
pub(crate) fn snapshot(id: &str) -> Result<&str, RunError> {
    if (8..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(id)
    } else {
        Err(RunError::UnknownSnapshot)
    }
}

/// `restic forget --prune <id>`: the snapshot goes, and the data no other snapshot needs. The id is
/// looked up first: restic retries an unknown one for a minute and then ignores it
pub(crate) fn forget(
    restic: &Restic,
    id: &str,
    run: &dyn Fn(&mut Command) -> Result<Output, RunError>,
) -> Result<(), RunError> {
    let id = snapshot(id)?;
    let mut matching = list(restic, run)?
        .into_iter()
        .filter(|snapshot| snapshot.id.starts_with(id));
    let (Some(found), None) = (matching.next(), matching.next()) else {
        return Err(RunError::UnknownSnapshot);
    };
    let output = run(restic.command().args(["forget", "--prune", &found.id]))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() && !stderr.contains("Ignoring") {
        return Ok(());
    }
    Err(error_of(&stderr))
}

/// `restic snapshots --json`, the newest first
pub(crate) fn list(
    restic: &Restic,
    run: &dyn Fn(&mut Command) -> Result<Output, RunError>,
) -> Result<Vec<Snapshot>, RunError> {
    let output = run(restic.command().args(["snapshots", "--json"]))?;
    if !output.status.success() {
        return Err(error_of(&String::from_utf8_lossy(&output.stderr)));
    }
    let mut snapshots = parse(&String::from_utf8_lossy(&output.stdout)).map_err(failed)?;
    // the times are rfc 3339, with their offsets: compared as instants
    snapshots.sort_by_key(|snapshot| std::cmp::Reverse(instant(&snapshot.time)));
    Ok(snapshots)
}

fn parse(json: &str) -> serde_json::Result<Vec<Snapshot>> {
    serde_json::from_str(json)
}

/// seconds and nanoseconds since the epoch of an rfc 3339 time, for the order only
fn instant(time: &str) -> Option<(i64, u32)> {
    let parsed = chrono::DateTime::parse_from_rfc3339(time).ok()?;
    Some((parsed.timestamp(), parsed.timestamp_subsec_nanos()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snapshots_of_restic_are_read() {
        let json = r#"[{"time":"2026-11-21T00:03:49.914206452+01:00","tree":"f5bb","paths":["/home/anna/Documents"],
            "hostname":"annas-laptop","username":"anna","id":"f7dfa4f1aa","short_id":"f7dfa4f1"}]"#;
        assert_eq!(
            parse(json).unwrap(),
            vec![Snapshot {
                id: "f7dfa4f1aa".to_string(),
                short_id: "f7dfa4f1".to_string(),
                time: "2026-11-21T00:03:49.914206452+01:00".to_string(),
                hostname: "annas-laptop".to_string(),
                paths: vec!["/home/anna/Documents".to_string()],
                tags: vec![],
                summary: None,
                plan_id: None,
            }]
        );
        assert_eq!(parse("[]").unwrap(), vec![]);
    }

    #[test]
    fn the_size_of_the_files_comes_with_the_summary_of_restic_0_17() {
        let json = r#"[{"time":"2026-11-21T00:03:49+01:00","paths":["/a"],"hostname":"h","id":"f7dfa4f1aa",
            "short_id":"f7dfa4f1","summary":{"backup_start":"2026-11-21T00:03:40+01:00","files_new":3,
            "total_files_processed":3,"total_bytes_processed":1288490189,"data_added_packed":4096}}]"#;
        let snapshot = &parse(json).unwrap()[0];
        assert_eq!(
            snapshot.summary,
            Some(SnapshotSummary {
                total_bytes_processed: 1_288_490_189
            })
        );
        // to the window in its own names
        assert_eq!(
            serde_json::to_value(snapshot).unwrap()["summary"],
            serde_json::json!({ "totalBytesProcessed": 1_288_490_189u64 })
        );
    }

    #[test]
    fn a_snapshot_id_is_hexadecimal_never_an_option() {
        assert_eq!(snapshot("f7dfa4f1"), Ok("f7dfa4f1"));
        for id in ["--prune", "f7df", "f7dfa4f1 x", "latest"] {
            assert_eq!(snapshot(id), Err(RunError::UnknownSnapshot), "{id}");
        }
    }

    #[test]
    fn the_order_follows_the_instants_whatever_their_offsets() {
        assert!(instant("2026-11-21T00:30:00+01:00") < instant("2026-11-20T23:45:00Z"));
    }

    #[test]
    fn a_snapshot_is_of_the_plan_of_its_tag_else_of_the_only_one_it_can_be_of() {
        let snapshot = |host: &str, paths: &[&str], tags: &[&str]| -> Snapshot {
            serde_json::from_value(serde_json::json!({
                "id": "f7dfa4f1aa", "short_id": "f7dfa4f1", "time": "", "hostname": host,
                "paths": paths, "tags": tags,
            }))
            .unwrap()
        };
        let plan = |id, host: &str, paths: &[&str]| PlanPaths {
            id,
            host: host.to_string(),
            paths: paths.iter().map(|path| path.to_string()).collect(),
        };
        // two plans with the same paths, one with others, one of another computer
        let plans = [
            plan(1, "laptop", &["/a"]),
            plan(2, "laptop", &["/a"]),
            plan(3, "laptop", &["/b", "/a"]),
            plan(4, "desktop", &["/a"]),
        ];
        for (snapshot, expected) in [
            // its tag tells the two apart, whatever other tags it has
            (snapshot("laptop", &["/a"], &["sak", "sak-plan-1"]), Some(1)),
            (
                snapshot("laptop", &["/a"], &["sak-plan-2", "mine"]),
                Some(2),
            ),
            // the paths or the computer of its plan changed since
            (snapshot("old", &["/gone"], &["sak-plan-3"]), Some(3)),
            // its plan is gone: never of another one with its paths
            (snapshot("desktop", &["/a"], &["sak-plan-9"]), Some(9)),
            // from before the tags: the only one it can be of, its paths in any order
            (snapshot("laptop", &["/a", "/b"], &[]), Some(3)),
            (snapshot("desktop", &["/a"], &["mine"]), Some(4)),
            // two can be
            (snapshot("laptop", &["/a"], &[]), None),
            (snapshot("laptop", &["/c"], &[]), None),
            // a tag that only looks like the one of a plan
            (snapshot("desktop", &["/a"], &["sak-plan-x"]), None),
        ] {
            assert_eq!(plan_of(&snapshot, &plans), expected, "{snapshot:?}");
        }
        // to the window in its own name
        let mut known = snapshot("laptop", &["/a"], &[]);
        known.plan_id = Some(7);
        assert_eq!(serde_json::to_value(&known).unwrap()["planId"], 7);
    }
}
