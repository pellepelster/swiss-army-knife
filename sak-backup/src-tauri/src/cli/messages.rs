//! the texts of the errors on the command line

use crate::core::plans::PlanError;
use crate::core::run::{RunError, texts};
use rust_i18n::t;
use sak_desktop_shared::api::ApiError;

/// the text of a failed save or delete of a plan
pub(super) fn plan_message(error: &PlanError) -> String {
    match error {
        PlanError::OtherComputer { host, same_name } => {
            texts::other_computer(&t!("cli.plan_other_computer", host = host), *same_name)
        }
        PlanError::NoMachine { error } => texts::no_machine(error),
        PlanError::PathUnusable { path } => t!("common.path_unusable", path = path).to_string(),
        PlanError::Api(error) => api_message(error),
    }
}

pub(super) fn api_message(error: &ApiError) -> String {
    sak_desktop_shared::cli::api_message(error, &t!("cli.not_signed_in"))
}

pub(super) fn message(error: &RunError) -> String {
    match error {
        RunError::Api { error } => api_message(error),
        RunError::OldRestic { version } => texts::old_restic(version),
        RunError::NoRestic => t!("cli.no_restic").to_string(),
        RunError::WrongPassword
        | RunError::WrongEnvironmentPassword
        | RunError::WrongKeptPassword => t!("common.password.wrong").to_string(),
        RunError::NoPassword => t!("cli.no_password").to_string(),
        RunError::OtherComputer { host, same_name } => {
            texts::other_computer(&t!("cli.other_computer", host = host), *same_name)
        }
        RunError::NoMachine { error } => texts::no_machine(error),
        RunError::Locked { by, .. } => t!("common.run.locked", by = by).to_string(),
        RunError::NoSnapshot => t!("cli.no_snapshot").to_string(),
        RunError::NeedsInitUnreadable => t!("cli.needs_init_unreadable").to_string(),
        RunError::OtherNewPassword => t!("common.password.other_new").to_string(),
        RunError::PasswordNotStored { created, uncertain } => {
            texts::not_stored(*created, *uncertain)
        }
        // the skipped files first, one a line, as after a restore that ended
        RunError::RestoredPartly { error, skipped } => skipped
            .iter()
            .map(|file| t!("common.run.skipped", message = file).to_string())
            .chain([texts::restored_partly(&message(error))])
            .collect::<Vec<_>>()
            .join("\n"),
        RunError::NeedsInitEnvironment => t!("cli.needs_init_environment").to_string(),
        RunError::RepositoryMissing => t!("cli.repository_missing").to_string(),
        RunError::NotInPlace { path } => t!("common.run.not_in_place", path = path).to_string(),
        RunError::UnknownSnapshot => t!("cli.unknown_snapshot").to_string(),
        // seldom on the command line: its run is the only one of its process and is not cancelled,
        // and a new repository gets the password typed twice (`with_password`); a repository that
        // appears new only on the second look still ends here
        RunError::RestoreStopped => t!("common.run.restore_stopped").to_string(),
        RunError::DeleteStopped => t!("common.run.delete_stopped").to_string(),
        RunError::Cancelled => t!("cli.cancelled").to_string(),
        RunError::Running => t!("cli.running").to_string(),
        RunError::RunningElsewhere => t!("cli.running_elsewhere").to_string(),
        RunError::NeedsInit => t!("common.run.needs_init").to_string(),
        RunError::Failed { message } => sak_desktop_shared::cli::failed_message(message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_of_a_run_has_a_text_none_ends_the_command_line() {
        for error in [RunError::Cancelled, RunError::Running, RunError::NeedsInit] {
            assert!(!message(&error).is_empty());
        }
        assert_eq!(
            message(&RunError::NeedsInit),
            "The repository has no backup yet. Run the backup again to create it with a password."
        );
    }

    #[test]
    fn a_restore_that_failed_in_a_later_part_says_what_it_skipped_and_why_it_failed() {
        let error = RunError::RestoredPartly {
            error: Box::new(RunError::Failed {
                message: "no space left".to_string(),
            }),
            skipped: vec!["/a: denied".to_string(), "/b".to_string()],
        };
        assert_eq!(
            message(&error),
            "Skipped: /a: denied\nSkipped: /b\nThe restore failed, but some files may already have been restored. It failed: no space left"
        );
    }

    #[test]
    fn a_save_or_a_delete_of_a_plan_that_failed_says_why() {
        assert_eq!(
            plan_message(&PlanError::OtherComputer {
                host: "server".to_string(),
                same_name: false,
            }),
            "This plan belongs to the computer server; change or delete it there."
        );
        // another computer of the host name of this one (BK-12)
        assert_eq!(
            plan_message(&PlanError::OtherComputer {
                host: "server".to_string(),
                same_name: true,
            }),
            "This plan belongs to the computer server; change or delete it there. That computer has the same host name as this one."
        );
        assert_eq!(
            plan_message(&PlanError::Api(ApiError::SignedOut)),
            api_message(&ApiError::SignedOut)
        );
    }
}
