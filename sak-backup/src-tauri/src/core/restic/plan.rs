//! the backup plan a run of restic is for: the tags of its snapshots, and the expiry of the ones it
//! no longer keeps (BACKUP-8)

use super::commands::Restic;
use super::stderr::error_of;
use crate::core::run::RunError;
use std::process::{Command, Output};

/// the backup plan a run of restic is for: its snapshots have its tag, so a run and a restore
/// never take the snapshots of another plan, whatever paths or host name they share (BACKUP-8)
pub(crate) struct Plan<'a> {
    pub id: u64,
    pub host: &'a str,
    pub paths: &'a [String],
    /// what a run leaves out
    pub excludes: &'a crate::core::excludes::Excludes,
}

impl Plan<'_> {
    /// the tag of the snapshots of the plan
    pub fn tag(&self) -> String {
        format!("{PLAN_TAG}{}", self.id)
    }
}

/// the tag of every snapshot sakbackup makes, next to the one of its plan: it tells them from the
/// ones made by hand (`restic snapshots --tag sak`). Those made before this tag have the one of the
/// plan only
pub(crate) const SAK_TAG: &str = "sak";

/// what the tag of the snapshots of a backup plan starts with, its id follows
pub(crate) const PLAN_TAG: &str = "sak-plan-";

/// how many of the last, daily, weekly, monthly and yearly snapshots of a backup plan a run keeps;
/// none keeps them all (BACKUP-8)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keep {
    pub last: Option<u64>,
    pub daily: Option<u64>,
    pub weekly: Option<u64>,
    pub monthly: Option<u64>,
    pub yearly: Option<u64>,
}

impl Keep {
    /// the setting of a backup plan of the api
    pub fn of(plan: &serde_json::Value) -> Keep {
        let number = |name: &str| plan[name].as_u64();
        Keep {
            last: number("keepLast"),
            daily: number("keepDaily"),
            weekly: number("keepWeekly"),
            monthly: number("keepMonthly"),
            yearly: number("keepYearly"),
        }
    }

    /// the options of `restic forget`; none when every snapshot stays
    pub fn options(&self) -> Vec<String> {
        [
            ("--keep-last", self.last),
            ("--keep-daily", self.daily),
            ("--keep-weekly", self.weekly),
            ("--keep-monthly", self.monthly),
            ("--keep-yearly", self.yearly),
        ]
        .into_iter()
        .filter_map(|(option, count)| count.map(|count| format!("{option}={count}")))
        .collect()
    }
}

impl Restic<'_> {
    /// removes the snapshots of the plan `keep` no longer keeps, then the data no snapshot needs;
    /// how many snapshots it removed. Only snapshots with the tag of the plan are looked at, as one
    /// group whatever paths and other tags they have (`--group-by ""`: grouped by their tags, the
    /// ones from before `SAK_TAG` would be a group of their own, which keeps its newest for ever):
    /// those of other plans, of other computers and the ones without a tag stay
    /// `run` runs each command and gives its output, e.g. one that a cancel stops (`run::Run`)
    pub fn expire(
        &self,
        plan: &Plan,
        keep: &Keep,
        run: &dyn Fn(&mut Command) -> Result<Output, RunError>,
    ) -> Result<usize, RunError> {
        let options = keep.options();
        if options.is_empty() {
            return Ok(0);
        }
        let succeeded = |command: &mut Command| {
            self.unlocked(|| {
                let output = run(command)?;
                match output.status.success() {
                    true => Ok(output),
                    false => Err(error_of(&self.said(&output.stderr))),
                }
            })
        };
        let output = succeeded(
            self.command()
                .args(["forget", "--json", "--group-by", "", "--tag"])
                .arg(plan.tag())
                .args(&options),
        )?;
        let removed = removed(&self.said(&output.stdout));
        if removed > 0 {
            succeeded(self.command().arg("prune"))?;
        }
        Ok(removed)
    }
}

/// how many snapshots `restic forget --json` removed, of all its groups
fn removed(json: &str) -> usize {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|groups| {
            groups.as_array().map(|groups| {
                groups
                    .iter()
                    .filter_map(|group| group["remove"].as_array())
                    .map(Vec::len)
                    .sum()
            })
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keep_setting_is_read_from_the_plan_and_given_to_restic() {
        let plan = serde_json::json!({ "keepDaily": 7, "keepMonthly": 12, "keepLast": null });
        let keep = Keep::of(&plan);
        assert_eq!(keep.options(), ["--keep-daily=7", "--keep-monthly=12"]);
        assert!(Keep::of(&serde_json::json!({})).options().is_empty());
        assert_eq!(
            removed(
                r#"[{"host":"h","keep":[{}],"remove":[{},{}]},{"remove":null},{"remove":[{}]}]"#
            ),
            3
        );
        assert_eq!(removed("not json"), 0);
    }
}
