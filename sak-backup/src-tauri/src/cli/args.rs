//! the arguments of the command line

use crate::core::plans::Keeps;
use crate::core::{excludes, presets};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// `run`: the snapshot is there, but not all that the plan names could be read
pub(super) const EXIT_LEFT_OUT: i32 = 3;

/// the exit codes at the end of the help of each command; a test compares them with the codes
pub(super) const EXIT_CODES: &str = "Exit codes:
  0  The command did what it should.
  1  The command failed.
  2  The arguments or SAK_BACKUP_ADDRESS are wrong, or a password is needed and there is no
     terminal to type it.
  3  run: The backup was made, but some files were left out.
  7  update --check: a newer release of sakbackup exists.
  130  Ctrl-C or a signal stopped the command.";

/// The backups of a SAK instance with restic. Without a command, the window opens.
#[derive(Parser)]
#[command(name = "sakbackup", version = sak_desktop_shared::VERSION, after_help = EXIT_CODES)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

// parsed once at the start: its size is of no account
#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
pub enum Command {
    #[command(flatten)]
    Instance(InstanceCommand),
    /// Update sakbackup to the newest release from github.com
    ///
    /// Replaces sakbackup only when the release is newer, after checking its sha-256 and its signature.
    #[command(after_help = EXIT_CODES)]
    Update {
        /// Only check for a newer release, exit code 7 when there is one
        #[arg(long)]
        check: bool,
    },
}

/// the commands that need a session of the SAK instance; the update needs none, it asks github
#[derive(Subcommand)]
pub enum InstanceCommand {
    /// The repositories of restic the SAK instance keeps
    #[command(subcommand, after_help = EXIT_CODES)]
    Repo(RepoCommand),
    /// The plans: a repository and paths of this computer
    #[command(subcommand, after_help = EXIT_CODES)]
    Plan(PlanCommand),
    /// The snapshots of a repository, of every computer
    #[command(subcommand, after_help = EXIT_CODES)]
    Snapshot(SnapshotCommand),
    /// Back up a plan of this computer now; the first run creates its repository with a typed password, or with --init
    #[command(after_help = EXIT_CODES)]
    Run {
        /// The name of the plan
        plan: String,
        /// Create the repository with the password of SAK_BACKUP_REPO_PASSWORD when it has no backup yet
        #[arg(long)]
        init: bool,
    },
    /// Restore the newest snapshot of a plan of this computer, below a folder or where its paths were
    ///
    /// Needs --target or --in-place: a restore in place writes over the files that are there (BK-10).
    #[command(after_help = EXIT_CODES)]
    #[command(group(clap::ArgGroup::new("into").required(true).args(["target", "in_place"])))]
    Restore {
        /// The name of the plan
        plan: String,
        /// The directory the paths are restored below; / puts them back where they were, as --in-place
        #[arg(long)]
        target: Option<PathBuf>,
        /// Put the paths back where they were, over the files that are there
        #[arg(long)]
        in_place: bool,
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
    #[command(after_help = EXIT_CODES)]
    List {
        /// The name of the repository
        #[arg(long)]
        repo: String,
    },
    /// Delete a snapshot of a repository, and the data no other snapshot needs
    #[command(after_help = EXIT_CODES)]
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
    #[command(after_help = EXIT_CODES)]
    Create {
        /// What the repository is for, e.g. "Photos 2024"
        description: String,
    },
    /// List the repositories: name, size, address and description
    #[command(after_help = EXIT_CODES)]
    List,
    /// Forget the password of a repository this computer remembers
    ///
    /// Its backups can not be opened without the password: make sure you have it. Runs without a
    /// terminal, e.g. of a timer, then need SAK_BACKUP_REPO_PASSWORD.
    #[command(after_help = EXIT_CODES)]
    ForgetPassword {
        /// The name of the repository
        name: String,
    },
}

#[derive(Subcommand)]
pub enum PlanCommand {
    /// Create a plan of paths of this computer into a repository; without --keep-* it keeps
    /// 7 daily, 4 weekly and 12 monthly snapshots
    #[command(after_help = EXIT_CODES)]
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
    #[command(after_help = EXIT_CODES)]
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
    #[command(after_help = EXIT_CODES)]
    Excludes {
        /// The name of the plan
        name: String,
    },
    /// List the presets of excludes of this computer with their patterns
    #[command(after_help = EXIT_CODES)]
    Presets,
    /// Delete a plan of this computer; its repository and its snapshots stay
    #[command(after_help = EXIT_CODES)]
    Delete {
        /// The name of the plan
        name: String,
    },
    /// List the plans of every computer
    #[command(after_help = EXIT_CODES)]
    List,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use sak_desktop_shared::exit::{EXIT_FAILED, EXIT_OK, EXIT_STOPPED, EXIT_USAGE};
    use sak_desktop_shared::update::EXIT_UPDATE_AVAILABLE;

    /// the help of the command and of each one below it
    fn helps(command: &mut clap::Command, found: &mut Vec<(String, String)>) {
        found.push((
            command.get_name().to_string(),
            command.render_long_help().to_string(),
        ));
        // `help` is of clap
        let own = |below: &&mut clap::Command| below.get_name() != "help";
        for below in command.get_subcommands_mut().filter(own) {
            helps(below, found);
        }
    }

    #[test]
    fn the_help_of_every_command_lists_the_exit_codes() {
        let codes: Vec<i32> = EXIT_CODES
            .lines()
            // the other lines are the title and what goes on from the line before
            .filter_map(|line| line.strip_prefix("  ")?.split(' ').next()?.parse().ok())
            .collect();
        assert_eq!(
            codes,
            [
                EXIT_OK,
                EXIT_FAILED,
                EXIT_USAGE,
                EXIT_LEFT_OUT,
                EXIT_UPDATE_AVAILABLE,
                EXIT_STOPPED,
            ]
        );
        let mut found = Vec::new();
        helps(&mut Cli::command(), &mut found);
        assert!(found.len() > 15, "{}", found.len());
        for (name, help) in found {
            assert!(help.contains(EXIT_CODES), "{name}: {help}");
        }
        // clap ends a wrong argument with the code the help names
        let wrong = Cli::try_parse_from(["sakbackup", "run", "--moon"]);
        assert_eq!(wrong.err().unwrap().exit_code(), EXIT_USAGE);
    }

    #[test]
    fn the_help_of_the_update_names_what_it_checks() {
        let help = Cli::try_parse_from(["sakbackup", "update", "--help"]);
        let help = help.err().unwrap().to_string();
        assert!(
            help.contains("after checking its sha-256 and its signature"),
            "{help}"
        );
    }

    #[test]
    fn the_excludes_of_the_arguments_are_presets_a_file_and_patterns() {
        let Command::Instance(InstanceCommand::Plan(PlanCommand::Set { excludes, .. })) =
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
        let Command::Instance(InstanceCommand::Plan(PlanCommand::Set { excludes, .. })) =
            Cli::try_parse_from([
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
        let Command::Instance(InstanceCommand::Plan(PlanCommand::Delete { name })) =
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
