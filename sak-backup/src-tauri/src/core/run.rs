//! runs restic of this computer for a backup plan (BACKUP-3, BACKUP-5) into its repository on the
//! instance (restic.rs); the paths go to its standard input. Nothing of it is kept after
//! the run

use crate::core::api::{NotOwn, own_machine};
use crate::core::excludes::Excludes;
use crate::core::passwords::{Choice, Chosen, Given, PasswordStore, Source, run_with};
use crate::core::progress::{Pace, Parsed, Rate, Said, parse};
use crate::core::repository::Repository;
use crate::core::restic::{
    Hidden, Keep, Plan, Restic, SAK_TAG, Skipped, give_paths, uncancelled, unread, warning_of,
};
use crate::core::runs::{Run, Runs};
use sak_desktop_shared::api::ApiError;
use sak_desktop_shared::encoding::lines;
use sak_desktop_shared::session::SessionManager;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::process::{ChildStderr, ChildStdout, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// what a run tells the page while it goes on
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunEvent {
    /// restic initializes the repository, on its first run
    Initializing,
    /// restic backs up: how far it is
    Progress {
        /// the whole percent, rounded down: 100 only at the end
        percent: u8,
        files_done: u64,
        total_files: u64,
        bytes_done: u64,
        total_bytes: u64,
        /// the bytes restic read and checked a second, over the last seconds; none before a
        /// second went by. Not what it uploads: a file it already has counts in full
        bytes_per_second: Option<u64>,
        /// the time left as restic guesses it, none before it knows
        seconds_remaining: Option<u64>,
        /// a file restic reads now, none between files
        current_file: Option<String>,
    },
    /// a path restic could not read, e.g. one that is gone; the run goes on
    Skipped { message: String },
    /// how many paths restic could not read after the first `Skipped::SHOWN`, which the window
    /// gets as a number only (`SkippedLimit`)
    SkippedMore { count: u64 },
    /// restic removes the snapshots the plan no longer keeps (BACKUP-8)
    Expiring,
}

/// what of the events of a backup crosses ipc to the window: the first `Skipped::SHOWN` paths that
/// were skipped one by one, then how many more, at most once a second (BK-14)
#[derive(Clone)]
pub struct SkippedLimit(Arc<Mutex<Beyond>>);

struct Beyond {
    shown: usize,
    count: u64,
    told: u64,
    pace: Pace,
}

impl Default for SkippedLimit {
    fn default() -> Self {
        SkippedLimit(Arc::new(Mutex::new(Beyond {
            shown: 0,
            count: 0,
            told: 0,
            pace: Pace::once_a_second(),
        })))
    }
}

impl SkippedLimit {
    /// what goes on of `event`: none of a path past the limit, unless the count of them is due
    pub fn pass(&self, event: RunEvent) -> Option<RunEvent> {
        if !matches!(event, RunEvent::Skipped { .. }) {
            return Some(event);
        }
        let mut beyond = self.0.lock().unwrap();
        if beyond.shown < Skipped::SHOWN {
            beyond.shown += 1;
            return Some(event);
        }
        beyond.count += 1;
        match beyond.pace.due(Instant::now()) {
            true => Some(beyond.tell()),
            false => None,
        }
    }

    /// the count of the paths past the limit when it changed since it was told; at the end of a run
    pub fn rest(&self) -> Option<RunEvent> {
        let mut beyond = self.0.lock().unwrap();
        (beyond.count > beyond.told).then(|| beyond.tell())
    }
}

impl Beyond {
    fn tell(&mut self) -> RunEvent {
        self.told = self.count;
        RunEvent::SkippedMore { count: self.count }
    }
}

/// what a run that ended added, as restic sums it up
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub files_new: u64,
    pub files_changed: u64,
    pub files_unmodified: u64,
    pub data_added: u64,
    pub snapshot_id: String,
    /// the snapshot has no file, e.g. a disk that is not mounted: no older snapshot was removed (BK-13)
    pub empty: bool,
    /// the older snapshots of the plan removed after it (BACKUP-8)
    pub removed: usize,
    /// why they could not be removed; the backup itself is done. The window and the command line
    /// say it in their words, as for a run that failed
    #[serde(skip)]
    pub expire_failed: Option<RunError>,
}

/// why a run did not end with a snapshot
#[derive(Clone, Debug, PartialEq)]
pub enum RunError {
    /// the repository has no backup yet: the page asks for its password twice and runs again with init
    NeedsInit,
    /// the repository has no backup yet and SAK_BACKUP_REPO_PASSWORD is set: the page asks before it
    /// runs again with init and that password (BK-6)
    NeedsInitEnvironment,
    /// the instance says the repository has no config, but its password is kept, so it had one: it is
    /// not initialized again, e.g. while the data volume of the instance is not there (BK-6)
    RepositoryMissing,
    /// restic is not installed on this computer
    NoRestic,
    /// restic is older than sakbackup needs (`restic::MINIMUM`)
    OldRestic { version: String },
    /// the repository has no backup yet as the instance says, but the keychain can not be read: it
    /// may have its password, which would say that the repository had one. The page asks before it
    /// runs again with init (BK-6)
    NeedsInitUnreadable,
    /// a repository is not created with another password than the one of a creation that stopped:
    /// it may exist with that one. The user forgets it first
    OtherNewPassword,
    /// the password to remember could not be kept, checked by reading it back: restic did not start
    /// its work. `created`: the repository was created before; `uncertain`: what the keychain has
    /// of it now is not known
    PasswordNotStored { created: bool, uncertain: bool },
    /// the password is not the one of the repository
    WrongPassword,
    /// the one of SAK_BACKUP_REPO_PASSWORD is not the one of the repository
    WrongEnvironmentPassword,
    /// restic refused the kept one; it stays kept
    WrongKeptPassword,
    /// no password was given
    NoPassword,
    /// the backup is one of another computer (BACKUP-5)
    OtherComputer { host: String, same_name: bool },
    /// the machine ID of this computer can not be read (BACKUP-5)
    NoMachine { error: String },
    /// another run goes on
    Running,
    /// another sakbackup runs restic on the repository, e.g. the command line next to the window
    RunningElsewhere,
    /// restic could not lock the repository: the process `by` has it, another restic than the one
    /// of a sakbackup (`RunningElsewhere`), or one that ended without removing its lock. `age`: since
    /// when the lock was made or renewed, as restic says it
    Locked {
        by: String,
        age: Option<std::time::Duration>,
    },
    /// the repository has no snapshot of the backup plan to restore, or none at all
    NoSnapshot,
    /// the path of a snapshot can not be put back where it was on this computer, e.g. one of a share
    /// of the network of windows; it can be restored below a folder
    NotInPlace { path: String },
    /// the repository has no snapshot of the id
    UnknownSnapshot,
    /// a backup that was cancelled
    Cancelled,
    /// a restore that was stopped: some files may be restored already
    RestoreStopped,
    /// a restore that failed after a part of it was done (`error`), with the files it skipped
    /// until then, each with why
    RestoredPartly {
        error: Box<RunError>,
        skipped: Vec<String>,
    },
    /// a delete of a snapshot that was stopped: the snapshot may be gone already
    DeleteStopped,
    /// the instance refused or did not answer
    Api { error: ApiError },
    /// restic failed: the last thing it said
    Failed { message: String },
}

/// the texts of `RunError` that the window and the command line share and put together the same way
pub(crate) mod texts {
    use rust_i18n::t;

    /// the text of a plan of another computer, `said`; and that it has the host name of this one,
    /// when it has (BK-12)
    pub fn other_computer(said: &str, same_name: bool) -> String {
        match same_name {
            true => format!("{said} {}", t!("common.same_host_name")),
            false => said.to_string(),
        }
    }

    /// the text of a machine ID that can not be read
    pub fn no_machine(error: &str) -> String {
        t!("common.no_machine", error = error).to_string()
    }

    pub fn old_restic(version: &str) -> String {
        let minimum = crate::core::restic::MINIMUM;
        t!(
            "common.run.old_restic",
            version = version,
            minimum = minimum
        )
        .to_string()
    }

    /// a backup that is done without its expiry; `said` is the text of `error`
    pub fn not_expired(error: &super::RunError, said: &str) -> String {
        match error {
            super::RunError::Cancelled => t!("common.run.expire_cancelled"),
            _ => t!("common.run.expire_failed", error = said),
        }
        .to_string()
    }

    /// a password to remember that could not be kept
    pub fn not_stored(created: bool, uncertain: bool) -> String {
        let said = match created {
            true => t!("common.password.not_stored_created"),
            false => t!("common.password.not_stored"),
        };
        match uncertain {
            true => format!("{said} {}", t!("common.password.uncertain")),
            false => said.to_string(),
        }
    }

    /// `error` is the text of why it failed
    pub fn restored_partly(error: &str) -> String {
        t!("common.run.restored_partly", error = error).to_string()
    }
}

impl From<ApiError> for RunError {
    fn from(error: ApiError) -> Self {
        RunError::Api { error }
    }
}

impl From<NotOwn> for RunError {
    fn from(not_own: NotOwn) -> Self {
        match not_own {
            NotOwn::Other { host, same_name } => RunError::OtherComputer { host, same_name },
            NotOwn::NoMachine(error) => RunError::NoMachine { error },
        }
    }
}

/// what restic needs for a backup plan of this computer: its repository, the host and the paths, and whether the repository has no backup yet
pub(crate) struct Prepared {
    pub id: u64,
    pub repository: Repository,
    pub host: String,
    pub paths: Vec<String>,
    pub first: bool,
    /// what a run keeps of the snapshots of the plan (BACKUP-8)
    pub keep: Keep,
    /// what a run leaves out
    pub excludes: Excludes,
}

impl Prepared {
    /// the plan as restic takes it
    pub fn plan(&self) -> Plan<'_> {
        Plan {
            id: self.id,
            host: &self.host,
            paths: &self.paths,
            excludes: &self.excludes,
        }
    }
}

/// the backup plan `id` of this computer, ready for restic; only one of this computer (BACKUP-5)
pub(crate) async fn prepare(sessions: &SessionManager, id: u64) -> Result<Prepared, RunError> {
    let plan = crate::core::api::plan(sessions, id).await?;
    let machine = own_machine(&plan)?;
    // restic tells the snapshots of two computers of one host name apart (BK-12)
    let host = crate::core::machine::restic_host(&crate::core::api::host(), &machine);
    let repository = plan["repositoryId"]
        .as_u64()
        .ok_or_else(|| failed("the SAK instance answered a plan without a repository"))?;
    let access = crate::core::restic::access(sessions, repository).await?;
    let paths = plan["paths"]
        .as_array()
        .map(|paths| {
            paths
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let repository = Repository::of(&access).await?;
    let first = !access.initialized().await?;
    Ok(Prepared {
        id,
        repository,
        host,
        paths,
        first,
        keep: Keep::of(&plan),
        excludes: Excludes::of(&plan),
    })
}

/// backs up the backup plan `id` of this computer with restic, into its repository; `init` creates
/// the repository with the password first, when it has no backup yet. A new repository without
/// `init` is `NeedsInit`: its password is asked for twice
pub async fn back_up(
    sessions: &SessionManager,
    runs: &Runs,
    passwords: &PasswordStore,
    id: u64,
    given: Given,
    init: bool,
    on_event: impl Fn(RunEvent) + Send + Sync + Clone + 'static,
) -> Result<RunSummary, RunError> {
    // one run from here: a cancel while the instance is asked or the password is looked up stops it
    // before restic, one during the expiry stops forget or prune
    let run = runs.begin()?;
    let prepared = prepare(sessions, id).await?;
    let run = Arc::new(run);
    let repository = prepared.repository.clone();
    let account = repository.account.clone();
    let (check, choice) = repository
        .choose(sessions, passwords, &given, Some(&run), !prepared.first)
        .await?;
    let chosen = chosen(choice, prepared.first, init)?;
    may_init(prepared.first, chosen.source, init)?;
    if run.cancelled() {
        return Err(RunError::Cancelled);
    }
    let (mut first, mut remember) = (prepared.first, given.remember);
    if first {
        passwords.check_new(&account, &chosen.password).await?;
    }
    if first && remember && chosen.source == Source::Typed {
        on_event(RunEvent::Initializing);
        create_repository(passwords, repository, &chosen.password, &run).await?;
        if run.cancelled() {
            return Err(RunError::Cancelled);
        }
        (first, remember) = (false, false);
    }
    run_with(
        passwords,
        &account,
        chosen,
        remember,
        check,
        move |password| {
            let restic = prepared.repository.restic(password);
            let mut summary = backup(&run, &restic, &prepared.plan(), first, on_event.clone())?;
            // the backup is done; the snapshots the plan no longer keeps go after it (BACKUP-8), but
            // not after an empty one: it would push out the last ones with data (BK-13). A cancel
            // stops forget or prune, the snapshot stays
            if !summary.empty && !prepared.keep.options().is_empty() {
                on_event(RunEvent::Expiring);
                match expire(&run, &restic, &prepared.plan(), &prepared.keep) {
                    Ok(removed) => summary.removed = removed,
                    Err(error) => summary.expire_failed = Some(error),
                }
            }
            Ok(summary)
        },
    )
    .await
}

/// the password `choose` found, else the error that says which one is asked for
fn chosen(choice: Choice, first: bool, init: bool) -> Result<Chosen, RunError> {
    let Choice { chosen, readable } = choice;
    chosen.ok_or(if !first {
        RunError::NoPassword
    } else if readable || init {
        RunError::NeedsInit
    } else {
        RunError::NeedsInitUnreadable
    })
}

/// creates the repository: its password is kept before it exists, and again before its first
/// backup. A cancel does not stop the check in between: the password of the repository must be kept
async fn create_repository(
    passwords: &PasswordStore,
    repository: Repository,
    password: &Zeroizing<String>,
    run: &Run,
) -> Result<(), RunError> {
    let account = repository.account.clone();
    let uncancelled = repository.check(uncancelled);
    let create = move |password: &str| repository.restic(password).init();
    passwords
        .create(&account, password, || run.cancelled(), create, uncancelled)
        .await
}

/// whether a run may go on: a new repository (`first`) is initialized only when asked for (`init`),
/// never with a kept password, which proves the repository had a config (BK-6)
fn may_init(first: bool, source: Source, init: bool) -> Result<(), RunError> {
    if !first {
        return Ok(());
    }
    match source {
        Source::Kept => Err(RunError::RepositoryMissing),
        Source::Environment if !init => Err(RunError::NeedsInitEnvironment),
        Source::Typed if !init => Err(RunError::NeedsInit),
        _ => Ok(()),
    }
}

/// runs restic for one backup plan, initializing the repository first when `init`; one run at a
/// time, `cancel_backup` stops it. Blocks until restic ended
#[cfg(test)]
pub(crate) fn run_restic(
    runs: &Runs,
    restic: &Restic,
    plan: &Plan,
    init: bool,
    on_event: impl Fn(RunEvent) + Send + Sync + Clone + 'static,
) -> Result<RunSummary, RunError> {
    backup(&runs.begin()?, restic, plan, init, on_event)
}

/// restic of the backup in `run`, initializing the repository first when `init`. Cancelled only when
/// restic made no snapshot: a cancel that comes after it stops what would follow (`expire`)
fn backup(
    run: &Run,
    restic: &Restic,
    plan: &Plan,
    init: bool,
    on_event: impl Fn(RunEvent) + Send + Sync + Clone + 'static,
) -> Result<RunSummary, RunError> {
    if run.cancelled() {
        return Err(RunError::Cancelled);
    }
    let runs = &run.runs;
    // the repository is there after a first try that was locked (DA-83)
    let mut first = init;
    let result = restic.unlocked(|| {
        if run.cancelled() {
            return Err(RunError::Cancelled);
        }
        let result = run_restic_now(runs, restic, plan, first, on_event.clone());
        first = false;
        *runs.0.child.lock().unwrap() = None;
        result
    });
    if result.is_err() && run.cancelled() {
        restic.unlock();
        return Err(RunError::Cancelled);
    }
    result
}

/// removes the snapshots the plan no longer keeps (`Restic::expire`) in `run`; a cancel stops forget
/// or prune, whose lock goes then
fn expire(run: &Run, restic: &Restic, plan: &Plan, keep: &Keep) -> Result<usize, RunError> {
    let expired = restic.expire(plan, keep, &|command| run.output(command));
    if run.cancelled() {
        restic.unlock();
    }
    expired
}

fn run_restic_now(
    runs: &Runs,
    restic: &Restic,
    plan: &Plan,
    init: bool,
    on_event: impl Fn(RunEvent) + Send + Sync + Clone + 'static,
) -> Result<RunSummary, RunError> {
    if init {
        on_event(RunEvent::Initializing);
        restic.init()?;
        // the creation is not stopped, what comes after it does not start
        if runs.0.cancelled.load(Ordering::SeqCst) {
            return Err(RunError::Cancelled);
        }
    }
    let exclude_file = crate::core::restic::exclude_file(plan.excludes).map_err(failed)?;
    let mut command = backup_command(restic, plan, exclude_file.as_ref().map(|file| file.path()));
    let mut child = command.spawn().map_err(failed)?;
    let (stdout, stderr) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let paths = give_paths(child.stdin.take().unwrap(), plan.paths);
    let child = Arc::new(Mutex::new(child));
    *runs.0.child.lock().unwrap() = Some(child.clone());
    // a cancel that came while restic started
    if runs.0.cancelled.load(Ordering::SeqCst) {
        let _ = child.lock().unwrap().kill();
    }

    // nothing restic says goes on with the token of the repository
    let hidden = restic.hidden();
    let errors = read_errors(stderr, hidden.clone(), on_event.clone());
    let summary = read_output(stdout, &hidden, Pace::of_run(), &on_event);
    let status = loop {
        if let Some(status) = child.lock().unwrap().try_wait().map_err(failed)? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let (errors, skipped) = errors.join().unwrap_or_default();
    let given = paths
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("the paths were not given")));
    // 3: a snapshot, but something could not be read. It is said also when it is not known what
    if status.code() == Some(3) && !skipped {
        on_event(RunEvent::Skipped {
            message: warning_of(&errors),
        });
    }
    match (status.code(), summary) {
        // a snapshot of a part of the paths is no backup
        (Some(0 | 3), Some(summary)) => given.map(|()| summary).map_err(failed),
        _ => Err(crate::core::restic::error_of(&errors)),
    }
}

/// restic of the backup, which reads the paths from its standard input
fn backup_command(restic: &Restic, plan: &Plan, exclude_file: Option<&Path>) -> Command {
    let mut command = restic.command();
    command
        .args(["backup", "--json", "--host", plan.host])
        .args(["--tag", SAK_TAG, "--tag"])
        .arg(plan.tag())
        .args(["--files-from-verbatim", "-"])
        .args(plan.excludes.arguments(exclude_file))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// reads what restic says on its standard error, on a thread of its own: its ends (`Said`), and whether
/// something could not be read
fn read_errors(
    stderr: ChildStderr,
    hidden: Hidden,
    on_event: impl Fn(RunEvent) + Send + 'static,
) -> JoinHandle<(String, bool)> {
    std::thread::spawn(move || {
        let (mut said, mut skipped) = (Said::default(), false);
        for line in lines(stderr) {
            let line = hidden.hide(&line);
            if let Some(message) = unread(&line) {
                skipped = true;
                on_event(RunEvent::Skipped { message });
            }
            said.push(line);
        }
        (said.text(), skipped)
    })
}

/// passes on the progress at its `pace` until restic closes its standard output; its summary, when it gave one
fn read_output(
    stdout: ChildStdout,
    hidden: &Hidden,
    mut pace: Pace,
    on_event: &impl Fn(RunEvent),
) -> Option<RunSummary> {
    let mut summary = None;
    let mut rate = Rate::default();
    for line in lines(stdout) {
        match parse(&hidden.hide(&line)) {
            Some(Parsed::Progress(mut event)) => {
                let now = Instant::now();
                if let RunEvent::Progress {
                    bytes_done,
                    bytes_per_second,
                    ..
                } = &mut event
                {
                    *bytes_per_second = rate.of(now, *bytes_done);
                }
                if pace.due(now) {
                    on_event(event)
                }
            }
            Some(Parsed::Summary(done)) => summary = Some(done),
            None => {}
        }
    }
    summary
}

pub(crate) fn failed(error: impl std::fmt::Display) -> RunError {
    RunError::Failed {
        message: error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_gets_the_first_skipped_paths_then_how_many_more() {
        let limit = SkippedLimit::default();
        let skipped = || RunEvent::Skipped {
            message: "/a".to_string(),
        };
        let passed = (0..Skipped::SHOWN + 5000)
            .filter_map(|_| limit.pass(skipped()))
            .collect::<Vec<_>>();
        let each = passed
            .iter()
            .filter(|event| matches!(event, RunEvent::Skipped { .. }));
        assert_eq!(each.count(), Skipped::SHOWN);
        // the first count at once, then no more than one a second
        assert!(matches!(
            passed[Skipped::SHOWN],
            RunEvent::SkippedMore { count: 1 }
        ));
        assert!(passed.len() < Skipped::SHOWN + 5, "{}", passed.len());
        assert!(matches!(
            limit.rest(),
            Some(RunEvent::SkippedMore { count: 5000 })
        ));
        assert!(limit.rest().is_none());
        assert!(matches!(
            limit.pass(RunEvent::Expiring),
            Some(RunEvent::Expiring)
        ));
    }

    #[test]
    fn a_new_repository_is_initialized_only_when_asked_never_with_a_kept_password() {
        for source in [Source::Typed, Source::Environment, Source::Kept] {
            for init in [false, true] {
                assert_eq!(may_init(false, source, init), Ok(()));
            }
        }
        assert_eq!(
            may_init(true, Source::Typed, false),
            Err(RunError::NeedsInit)
        );
        assert_eq!(may_init(true, Source::Typed, true), Ok(()));
        assert_eq!(
            may_init(true, Source::Environment, false),
            Err(RunError::NeedsInitEnvironment)
        );
        assert_eq!(may_init(true, Source::Environment, true), Ok(()));
        for init in [false, true] {
            assert_eq!(
                may_init(true, Source::Kept, init),
                Err(RunError::RepositoryMissing)
            );
        }
    }
}

#[cfg(test)]
mod integration;

#[cfg(test)]
mod versions;
