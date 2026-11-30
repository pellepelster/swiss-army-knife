//! the texts of the errors on the command line

use crate::core::plans::PlanError;
use crate::core::run::RunError;
use rust_i18n::t;
use sak_desktop_shared::api::ApiError;

/// the text of a failed save or delete of a plan
pub(super) fn plan_message(error: &PlanError) -> String {
    match error {
        PlanError::ExcludesUnsupported => t!("common.excludes.unsupported").to_string(),
        PlanError::OtherComputer { host } => t!("cli.plan_other_computer", host = host).to_string(),
        PlanError::Api(error) => api_message(error),
    }
}

pub(super) fn api_message(error: &ApiError) -> String {
    sak_desktop_shared::cli::api_message(error, &t!("cli.not_signed_in"))
}

pub(super) fn message(error: &RunError) -> String {
    match error {
        RunError::Api { error } => api_message(error),
        RunError::OldRestic { version } => t!(
            "common.run.old_restic",
            version = version,
            minimum = crate::core::restic::MINIMUM
        )
        .to_string(),
        RunError::NoRestic => t!("cli.no_restic").to_string(),
        RunError::WrongPassword
        | RunError::WrongEnvironmentPassword
        | RunError::WrongKeptPassword => t!("common.password.wrong").to_string(),
        RunError::NoPassword => t!("cli.no_password").to_string(),
        RunError::OtherComputer { host } => t!("cli.other_computer", host = host).to_string(),
        RunError::Locked { by } => t!("common.run.locked", by = by).to_string(),
        RunError::NoSnapshot => t!("cli.no_snapshot").to_string(),
        RunError::NeedsInitUnreadable => t!("cli.needs_init_unreadable").to_string(),
        RunError::OtherNewPassword => t!("common.password.other_new").to_string(),
        RunError::PasswordNotStored { created, uncertain } => {
            let said = match created {
                true => t!("common.password.not_stored_created"),
                false => t!("common.password.not_stored"),
            };
            match uncertain {
                true => format!("{said} {}", t!("common.password.uncertain")),
                false => said.to_string(),
            }
        }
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
        RunError::NeedsInit => t!("cli.needs_init").to_string(),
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
    fn a_save_or_a_delete_of_a_plan_that_failed_says_why() {
        assert_eq!(
            plan_message(&PlanError::ExcludesUnsupported),
            "This SAK instance does not know excludes yet. Update it with sakadmin, then save the plan again."
        );
        assert_eq!(
            plan_message(&PlanError::OtherComputer {
                host: "server".to_string()
            }),
            "This plan belongs to the computer server; change or delete it there."
        );
        assert_eq!(
            plan_message(&PlanError::Api(ApiError::SignedOut)),
            api_message(&ApiError::SignedOut)
        );
    }
}
