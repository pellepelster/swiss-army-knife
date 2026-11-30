//! the arguments of the command line

use crate::core::plans::Keeps;
use crate::core::{excludes, presets};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// The backups of a SAK instance with restic. Without a command, the window opens.
#[derive(Parser)]
#[command(name = "sakbackup", version = sak_desktop_shared::VERSION)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// The repositories of restic the SAK instance keeps
    #[command(subcommand)]
    Repo(RepoCommand),
    /// The plans: a repository and paths of this computer
    #[command(subcommand)]
    Plan(PlanCommand),
    /// The snapshots of a repository, of every computer
    #[command(subcommand)]
    Snapshot(SnapshotCommand),
    /// Back up a plan of this computer now; the first run creates its repository with a typed password, or with --init
    Run {
        /// The name of the plan
        plan: String,
        /// Create the repository with the password of SAK_BACKUP_REPO_PASSWORD when it has no backup yet
        #[arg(long)]
        init: bool,
    },
    /// Restore the newest snapshot of a plan of this computer, by default where its paths were
    Restore {
        /// The name of the plan
        plan: String,
        /// The directory the paths are restored below; without it or with / they are put back where they were
        #[arg(long)]
        target: Option<PathBuf>,
    },
    /// Update sakbackup to the newest release from github.com
    ///
    /// Replaces sakbackup only when the release is newer, after checking its sha-256 and its signature.
    Update {
        /// Only check for a newer release, exit code 7 when there is one
        #[arg(long)]
        check: bool,
    },
}

/// how many snapshots a run of the backup plan keeps, each from 1 to 1000 (BACKUP-8); restic removes
/// the others after a backup
#[derive(clap::Args, Clone, Debug, Default)]
pub struct KeepArgs {
    /// Keep the last n snapshots
    #[arg(long, value_name = "N")]
    keep_last: Option<u64>,
    /// Keep the last snapshot of each of the last n days
    #[arg(long, value_name = "N")]
    keep_daily: Option<u64>,
    /// Keep the last snapshot of each of the last n weeks
    #[arg(long, value_name = "N")]
    keep_weekly: Option<u64>,
    /// Keep the last snapshot of each of the last n months
    #[arg(long, value_name = "N")]
    keep_monthly: Option<u64>,
    /// Keep the last snapshot of each of the last n years
    #[arg(long, value_name = "N")]
    keep_yearly: Option<u64>,
    /// Keep every snapshot
    #[arg(long, conflicts_with_all = ["keep_last", "keep_daily", "keep_weekly", "keep_monthly", "keep_yearly"])]
    keep_all: bool,
}

impl KeepArgs {
    /// what is given; none when nothing is and not --keep-all
    pub(super) fn keeps(&self) -> Option<Keeps> {
        let keeps = Keeps {
            keep_last: self.keep_last,
            keep_daily: self.keep_daily,
            keep_weekly: self.keep_weekly,
            keep_monthly: self.keep_monthly,
            keep_yearly: self.keep_yearly,
        };
        (self.keep_all || keeps != Keeps::default()).then_some(keeps)
    }
}

/// what a run of the backup plan leaves out, its excludes; replaced as a whole when one of
/// --exclude, --exclude-file or --preset is given
#[derive(clap::Args, Clone, Debug, Default)]
pub struct ExcludeArgs {
    /// Leave out a pattern of restic, e.g. node_modules or $HOME/.cache
    #[arg(long = "exclude", value_name = "PATTERN")]
    patterns: Vec<String>,
    /// Leave out the patterns of a file, one a line, as restic --exclude-file reads them
    #[arg(long, value_name = "FILE")]
    exclude_file: Option<PathBuf>,
    /// Leave out the patterns of a preset of this computer, see `plan presets`
    #[arg(long = "preset", value_name = "PRESET", value_parser = clap::builder::PossibleValuesParser::new(crate::core::presets::IDS))]
    presets: Vec<String>,
    /// Leave out the folders marked as caches (CACHEDIR.TAG)
    #[arg(long, conflicts_with = "no_exclude_caches")]
    exclude_caches: bool,
    /// Back up the folders marked as caches too
    #[arg(long)]
    no_exclude_caches: bool,
}

impl ExcludeArgs {
    /// the excludes the arguments give, the presets first with their names as comments; none
    /// without --exclude, --exclude-file and --preset
    pub(super) fn excludes(&self) -> Result<Option<String>, String> {
        if self.patterns.is_empty() && self.exclude_file.is_none() && self.presets.is_empty() {
            return Ok(None);
        }
        let presets = self
            .presets
            .iter()
            .filter_map(|id| presets::preset(presets::System::this(), id))
            .fold(String::new(), |excludes, preset| {
                presets::add(&excludes, &preset)
            });
        let mut blocks = Vec::new();
        if !presets.is_empty() {
            blocks.push(presets);
        }
        if let Some(file) = &self.exclude_file {
            blocks.push(excludes::read_file(file)?.trim_end().to_string());
        }
        if !self.patterns.is_empty() {
            blocks.push(self.patterns.join("\n"));
        }
        Ok(Some(blocks.join("\n\n")))
    }

    /// whether the folders marked as caches are left out; none when neither switch is given
    pub(super) fn caches(&self) -> Option<bool> {
        if self.exclude_caches {
            Some(true)
        } else if self.no_exclude_caches {
            Some(false)
        } else {
            None
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.patterns.is_empty()
            && self.exclude_file.is_none()
            && self.presets.is_empty()
            && self.caches().is_none()
    }
}

#[derive(Subcommand)]
pub enum SnapshotCommand {
    /// List the snapshots of a repository, the newest first
    List {
        /// The name of the repository
        #[arg(long)]
        repo: String,
    },
    /// Delete a snapshot of a repository, and the data no other snapshot needs
    Delete {
        /// The id of the snapshot, as `snapshot list` shows it
        id: String,
        /// The name of the repository
        #[arg(long)]
        repo: String,
    },
}

#[derive(Subcommand)]
pub enum RepoCommand {
    /// Create a repository on the SAK instance; its name for the command line is derived from the
    /// description
    Create {
        /// What the repository is for, e.g. "Photos 2024"
        description: String,
    },
    /// List the repositories: name, size, address and description
    List,
    /// Forget the password of a repository this computer remembers
    ///
    /// Its backups can not be opened without the password: make sure you have it. Runs without a
    /// terminal, e.g. of a timer, then need SAK_BACKUP_REPO_PASSWORD.
    ForgetPassword {
        /// The name of the repository
        name: String,
    },
}

#[derive(Subcommand)]
pub enum PlanCommand {
    /// Create a plan of paths of this computer into a repository; without --keep-* it keeps
    /// 7 daily, 4 weekly and 12 monthly snapshots
    Create {
        /// Lower case letters, digits and -
        name: String,
        /// The name of the repository
        #[arg(long)]
        repo: String,
        /// The files and folders to back up
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        #[command(flatten)]
        keep: KeepArgs,
        #[command(flatten)]
        excludes: ExcludeArgs,
    },
    /// Change how many snapshots a plan keeps, or what it leaves out: given --keep-*, what is
    /// not given is no longer kept by it; given --exclude, --exclude-file or --preset, they replace
    /// its excludes
    Set {
        /// The name of the plan
        name: String,
        #[command(flatten)]
        keep: KeepArgs,
        #[command(flatten)]
        excludes: ExcludeArgs,
    },
    /// Print what a plan leaves out, its excludes as they are kept: `> file` and
    /// --exclude-file bring them back
    Excludes {
        /// The name of the plan
        name: String,
    },
    /// List the presets of excludes of this computer with their patterns
    Presets,
    /// Delete a plan of this computer; its repository and its snapshots stay
    Delete {
        /// The name of the plan
        name: String,
    },
    /// List the plans of every computer
    List,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_excludes_of_the_arguments_are_presets_a_file_and_patterns() {
        let Command::Plan(PlanCommand::Set { excludes, .. }) =
            Cli::try_parse_from(["sakbackup", "plan", "set", "home"])
                .unwrap()
                .command
        else {
            panic!("no set");
        };
        assert_eq!(excludes.excludes(), Ok(None));
        assert_eq!(excludes.caches(), None);
        assert!(excludes.is_empty());

        let file = std::env::temp_dir().join(format!("sak-excludes-args-{}", std::process::id()));
        std::fs::write(&file, "# mine\n$HOME/git/**/build\n\n").unwrap();
        let Command::Plan(PlanCommand::Set { excludes, .. }) = Cli::try_parse_from([
            "sakbackup",
            "plan",
            "set",
            "home",
            "--preset",
            "downloads",
            "--exclude-file",
            file.to_str().unwrap(),
            "--exclude",
            "node_modules",
            "--exclude",
            "*.log",
            "--exclude-caches",
        ])
        .unwrap()
        .command
        else {
            panic!("no set");
        };
        let downloads = crate::core::presets::add(
            "",
            &crate::core::presets::preset(crate::core::presets::System::this(), "downloads")
                .unwrap(),
        );
        assert_eq!(
            excludes.excludes(),
            Ok(Some(format!(
                "{downloads}\n\n# mine\n$HOME/git/**/build\n\nnode_modules\n*.log"
            )))
        );
        assert_eq!(excludes.caches(), Some(true));
        let _ = std::fs::remove_file(&file);
        // a preset of no system, and both switches of the caches, are refused
        assert!(
            Cli::try_parse_from(["sakbackup", "plan", "set", "home", "--preset", "nothing"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "sakbackup",
                "plan",
                "set",
                "home",
                "--exclude-caches",
                "--no-exclude-caches"
            ])
            .is_err()
        );
    }

    #[test]
    fn a_backup_plan_is_deleted_by_its_name() {
        let Command::Plan(PlanCommand::Delete { name }) =
            Cli::try_parse_from(["sakbackup", "plan", "delete", "documents"])
                .unwrap()
                .command
        else {
            panic!("no delete of a plan");
        };
        assert_eq!(name, "documents");
        assert!(Cli::try_parse_from(["sakbackup", "plan", "delete"]).is_err());
    }

    #[test]
    fn the_update_is_a_command_with_a_check() {
        let Command::Update { check } = Cli::try_parse_from(["sakbackup", "update"])
            .unwrap()
            .command
        else {
            panic!("no update");
        };
        assert!(!check);
        let Command::Update { check } = Cli::try_parse_from(["sakbackup", "update", "--check"])
            .unwrap()
            .command
        else {
            panic!("no update");
        };
        assert!(check);
        // the version is the one of SAK, what the update compares
        let version = Cli::try_parse_from(["sakbackup", "--version"])
            .err()
            .unwrap();
        assert_eq!(
            version.to_string().trim(),
            format!("sakbackup {}", sak_desktop_shared::VERSION)
        );
        assert_eq!(crate::core::APP.zip, "sak-backup");
    }
}
