//! the errors of core as the page gets them (`ErrorResponse`), each with its code and its text. No
//! match has a catch-all: an error that is new in core does not build without both

use crate::core::plans::PlanError;
use crate::core::run::{RunError, RunSummary, texts};
use rust_i18n::t;
use sak_desktop_shared::response::{Code, ErrorResponse};
use serde::Serialize;
use serde_json::json;

mod codes {
    sak_desktop_shared::error_codes! {
        // the dialog of the password asks again, or first asks whether to create the repository
        NEEDS_INIT = "app.needs_init" => Act,
        NEEDS_INIT_ENVIRONMENT = "app.needs_init_environment" => Act,
        NEEDS_INIT_UNREADABLE = "app.needs_init_unreadable" => Act,
        NO_PASSWORD = "app.no_password" => Act,
        WRONG_PASSWORD = "app.wrong_password" => Act,
        WRONG_ENVIRONMENT_PASSWORD = "app.wrong_environment_password" => Act,
        WRONG_KEPT_PASSWORD = "app.wrong_kept_password" => Act,
        OTHER_NEW_PASSWORD = "app.other_new_password" => Act,
        /// its data: `created`, whether the repository was created before
        PASSWORD_NOT_STORED = "app.password_not_stored" => Act,
        /// the page says it with the name of the repository, which only the page knows
        REPOSITORY_MISSING = "app.repository_missing" => Act,
        NO_RESTIC = "app.no_restic" => Show,
        OLD_RESTIC = "app.old_restic" => Show,
        OTHER_COMPUTER = "app.other_computer" => Show,
        NO_MACHINE = "app.no_machine" => Show,
        PATH_UNUSABLE = "app.path_unusable" => Show,
        RUNNING = "app.running" => Show,
        RUNNING_ELSEWHERE = "app.running_elsewhere" => Show,
        LOCKED = "app.locked" => Show,
        NO_SNAPSHOT = "app.no_snapshot" => Show,
        NOT_IN_PLACE = "app.not_in_place" => Show,
        UNKNOWN_SNAPSHOT = "app.unknown_snapshot" => Show,
        /// of an expiry: the backup is done, and the page says so
        CANCELLED = "app.cancelled" => Act,
        RESTORE_STOPPED = "app.restore_stopped" => Show,
        /// its data: `skipped`, the files it skipped until it failed
        RESTORED_PARTLY = "app.restored_partly" => Act,
        DELETE_STOPPED = "app.delete_stopped" => Show,
        RESTART_REFUSED = "app.restart_refused" => Show,
    }
}

/// a restart while a run goes on
pub(super) fn restart_refused() -> ErrorResponse {
    ErrorResponse::new(
        codes::RESTART_REFUSED,
        t!("ui.update.restart_while_running"),
    )
}

impl From<RunError> for ErrorResponse {
    fn from(error: RunError) -> Self {
        let new = |code: Code, key: &str| ErrorResponse::new(code, t!(key));
        match error {
            RunError::Api { error } => error.into(),
            RunError::Failed { message } => ErrorResponse::failed(message),
            RunError::NeedsInit => new(codes::NEEDS_INIT, "common.run.needs_init"),
            // the page asks with texts of its own, the options of the command line are none of it
            RunError::NeedsInitEnvironment => {
                new(codes::NEEDS_INIT_ENVIRONMENT, "common.run.needs_init")
            }
            RunError::NeedsInitUnreadable => {
                new(codes::NEEDS_INIT_UNREADABLE, "common.run.needs_init")
            }
            RunError::NoPassword => new(codes::NO_PASSWORD, "ui.plans.run_no_password"),
            RunError::WrongPassword => new(codes::WRONG_PASSWORD, "common.password.wrong"),
            RunError::WrongEnvironmentPassword => new(
                codes::WRONG_ENVIRONMENT_PASSWORD,
                "ui.plans.run_wrong_environment",
            ),
            RunError::WrongKeptPassword => {
                new(codes::WRONG_KEPT_PASSWORD, "ui.plans.run_wrong_kept")
            }
            RunError::OtherNewPassword => {
                new(codes::OTHER_NEW_PASSWORD, "common.password.other_new")
            }
            RunError::PasswordNotStored { created, uncertain } => ErrorResponse::with_data(
                codes::PASSWORD_NOT_STORED,
                texts::not_stored(created, uncertain),
                json!({ "created": created }),
            ),
            RunError::RepositoryMissing => {
                new(codes::REPOSITORY_MISSING, "ui.plans.repository_missing")
            }
            RunError::OldRestic { version } => {
                ErrorResponse::new(codes::OLD_RESTIC, texts::old_restic(&version))
            }
            RunError::NoRestic => new(codes::NO_RESTIC, "ui.plans.run_no_restic"),
            RunError::OtherComputer { host, same_name } => ErrorResponse::new(
                codes::OTHER_COMPUTER,
                texts::other_computer(&t!("ui.plans.run_other_computer", host = host), same_name),
            ),
            RunError::NoMachine { error } => {
                ErrorResponse::new(codes::NO_MACHINE, texts::no_machine(&error))
            }
            RunError::Running => new(codes::RUNNING, "ui.plans.run_busy"),
            RunError::RunningElsewhere => new(codes::RUNNING_ELSEWHERE, "ui.plans.run_elsewhere"),
            RunError::Locked { by, .. } => {
                ErrorResponse::new(codes::LOCKED, t!("common.run.locked", by = by))
            }
            RunError::NoSnapshot => new(codes::NO_SNAPSHOT, "ui.plans.no_snapshot"),
            RunError::NotInPlace { path } => ErrorResponse::new(
                codes::NOT_IN_PLACE,
                t!("common.run.not_in_place", path = path),
            ),
            RunError::UnknownSnapshot => new(codes::UNKNOWN_SNAPSHOT, "ui.snapshots.unknown"),
            RunError::Cancelled => new(codes::CANCELLED, "ui.plans.run_cancelled"),
            RunError::RestoreStopped => new(codes::RESTORE_STOPPED, "common.run.restore_stopped"),
            RunError::RestoredPartly { error, skipped } => ErrorResponse::with_data(
                codes::RESTORED_PARTLY,
                texts::restored_partly(&ErrorResponse::from(*error).text()),
                json!({ "skipped": skipped }),
            ),
            RunError::DeleteStopped => new(codes::DELETE_STOPPED, "common.run.delete_stopped"),
        }
    }
}

/// a save of a plan that failed
pub(super) fn plan_not_saved(error: PlanError) -> ErrorResponse {
    plan_error(error, "ui.plans.other_computer_hint")
}

/// a delete of a plan that failed
pub(super) fn plan_not_deleted(error: PlanError) -> ErrorResponse {
    plan_error(error, "ui.plans.delete_other_computer")
}

/// `other_computer` is the key of the text for a plan of another computer
fn plan_error(error: PlanError, other_computer: &str) -> ErrorResponse {
    match error {
        PlanError::OtherComputer { host, same_name } => ErrorResponse::new(
            codes::OTHER_COMPUTER,
            texts::other_computer(&t!(other_computer, host = host), same_name),
        ),
        PlanError::NoMachine { error } => {
            ErrorResponse::new(codes::NO_MACHINE, texts::no_machine(&error))
        }
        PlanError::PathUnusable { path } => ErrorResponse::new(
            codes::PATH_UNUSABLE,
            t!("common.path_unusable", path = path),
        ),
        PlanError::Api(error) => error.into(),
    }
}

/// a run that ended, with why its older snapshots could not be removed as every other error
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResponse {
    #[serde(flatten)]
    summary: RunSummary,
    expire_failed: Option<ErrorResponse>,
}

impl From<RunSummary> for RunResponse {
    fn from(mut summary: RunSummary) -> Self {
        let expire_failed = summary.expire_failed.take().map(ErrorResponse::from);
        RunResponse {
            summary,
            expire_failed,
        }
    }
}

/// errors as the page gets them, by a name, for the tests of the window in a browser
#[cfg(test)]
pub(super) fn window_fixtures() -> serde_json::Value {
    use sak_desktop_shared::api::{ApiError, ApiErrorMessage};
    let run = |error: RunError| ErrorResponse::from(error);
    let not_stored = |created, uncertain| run(RunError::PasswordNotStored { created, uncertain });
    let other = || PlanError::OtherComputer {
        host: "annas-server".to_string(),
        same_name: false,
    };
    let refused = |codes: &[(&str, &str)]| {
        ErrorResponse::from(ApiError::Refused {
            status: 400,
            errors: codes
                .iter()
                .map(|(code, message)| ApiErrorMessage {
                    code: code.to_string(),
                    message: message.to_string(),
                })
                .collect(),
        })
    };
    json!({
        "noPassword": run(RunError::NoPassword),
        "wrongPassword": run(RunError::WrongPassword),
        "wrongKeptPassword": run(RunError::WrongKeptPassword),
        "otherNewPassword": run(RunError::OtherNewPassword),
        "needsInit": run(RunError::NeedsInit),
        "needsInitUnreadable": run(RunError::NeedsInitUnreadable),
        "notStored": not_stored(false, false),
        "notStoredUncertain": not_stored(false, true),
        "notStoredCreated": not_stored(true, false),
        "repositoryMissing": run(RunError::RepositoryMissing),
        "locked": run(RunError::Locked { by: "PID 7 on laptop".to_string(), age: None }),
        "failed": run(RunError::Failed { message: "no space left".to_string() }),
        "restoredPartly": run(RunError::RestoredPartly {
            error: Box::new(RunError::Failed { message: "no space left".to_string() }),
            skipped: vec!["/home/anna/private.key: permission denied".to_string()],
        }),
        "signedOut": run(ApiError::SignedOut.into()),
        "notSaved": plan_not_saved(other()),
        "notDeleted": plan_not_deleted(other()),
        "refused": refused(&[
            ("restic.plan_exists", "The name is taken."),
            ("restic.invalid_host", "The host is wrong."),
        ]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sak_desktop_shared::api::ApiError;
    use sak_desktop_shared::response::{api_codes, codes as shared_codes};
    use serde_json::Value;

    sak_desktop_shared::error_code_tests!(
        codes: [shared_codes::ALL, api_codes::ALL, codes::ALL],
        ui: concat!(env!("CARGO_MANIFEST_DIR"), "/../ui"),
        unused: [],
    );

    fn every_run_error() -> Vec<RunError> {
        let text = || "the value".to_string();
        vec![
            RunError::NeedsInit,
            RunError::NeedsInitEnvironment,
            RunError::NeedsInitUnreadable,
            RunError::RepositoryMissing,
            RunError::NoRestic,
            RunError::OldRestic { version: text() },
            RunError::OtherNewPassword,
            RunError::PasswordNotStored {
                created: true,
                uncertain: true,
            },
            RunError::WrongPassword,
            RunError::WrongEnvironmentPassword,
            RunError::WrongKeptPassword,
            RunError::NoPassword,
            RunError::OtherComputer {
                host: text(),
                same_name: false,
            },
            RunError::NoMachine { error: text() },
            RunError::Running,
            RunError::RunningElsewhere,
            RunError::Locked {
                by: text(),
                age: None,
            },
            RunError::NoSnapshot,
            RunError::NotInPlace { path: text() },
            RunError::UnknownSnapshot,
            RunError::Cancelled,
            RunError::RestoreStopped,
            RunError::DeleteStopped,
            RunError::RestoredPartly {
                error: Box::new(RunError::Failed { message: text() }),
                skipped: vec!["/a".to_string()],
            },
            RunError::Api {
                error: ApiError::SignedOut,
            },
            RunError::Failed { message: text() },
        ]
    }

    fn first(error: &ErrorResponse) -> Value {
        serde_json::to_value(error).unwrap()["errors"][0].clone()
    }

    #[test]
    fn every_error_of_a_run_has_a_code_of_its_own_and_a_text_that_is_ready() {
        let mut seen = std::collections::BTreeSet::new();
        for error in every_run_error() {
            let with_value = format!("{error:?}").contains("the value");
            let response = ErrorResponse::from(error.clone());
            let code = first(&response)["code"].as_str().unwrap().to_string();
            assert!(seen.insert(code), "{error:?} has the code of another");
            let said = response.text();
            assert!(
                said.contains(' ') && !said.contains("%{") && !said.contains("--init"),
                "{error:?}: {said}"
            );
            assert_eq!(said.contains("the value"), with_value, "{said}");
        }
    }

    #[test]
    fn every_text_of_an_error_is_there_in_english_and_german() {
        for key in [
            "common.password.not_stored",
            "common.password.not_stored_created",
            "common.password.other_new",
            "common.password.uncertain",
            "common.password.wrong",
            "common.run.needs_init",
            "common.run.locked",
            "common.run.delete_stopped",
            "common.run.not_in_place",
            "common.run.not_read",
            "common.run.old_restic",
            "common.run.restore_stopped",
            "common.run.restored_partly",
            "ui.plans.delete_other_computer",
            "ui.plans.no_snapshot",
            "ui.plans.other_computer_hint",
            "ui.plans.repository_missing",
            "ui.plans.run_busy",
            "ui.plans.run_cancelled",
            "ui.plans.run_elsewhere",
            "ui.plans.run_no_password",
            "ui.plans.run_no_restic",
            "ui.plans.run_other_computer",
            "ui.plans.run_wrong_environment",
            "ui.plans.run_wrong_kept",
            "ui.snapshots.unknown",
            "ui.update.restart_while_running",
        ] {
            let said = |locale: &str| t!(key, locale = locale).to_string();
            assert!(said("en").contains(' '), "{key}");
            assert!(
                said("de").contains(' ') && said("de") != said("en"),
                "{key}"
            );
        }
    }

    #[test]
    fn a_password_that_is_not_kept_says_whether_the_repository_was_created() {
        for created in [true, false] {
            let response = ErrorResponse::from(RunError::PasswordNotStored {
                created,
                uncertain: true,
            });
            assert_eq!(first(&response)["data"], json!({ "created": created }));
            assert!(response.text().contains(&*t!("common.password.uncertain")));
        }
    }

    #[test]
    fn a_plan_of_another_computer_says_what_was_refused() {
        let other = || PlanError::OtherComputer {
            host: "annas-server".to_string(),
            same_name: false,
        };
        let saved = plan_not_saved(other());
        let deleted = plan_not_deleted(other());
        assert!(saved.has(codes::OTHER_COMPUTER) && deleted.has(codes::OTHER_COMPUTER));
        assert!(saved.text().contains("edit a plan of annas-server"));
        assert!(deleted.text().contains("delete a plan of annas-server"));
        // another computer of the host name of this one says so (BK-12)
        let same_name = plan_not_saved(PlanError::OtherComputer {
            host: "annas-server".to_string(),
            same_name: true,
        });
        assert!(
            same_name
                .text()
                .ends_with("That computer has the same host name as this one.")
        );
        assert!(plan_not_saved(PlanError::Api(ApiError::SignedOut)).has(api_codes::SIGNED_OUT));
    }

    #[test]
    fn a_run_whose_older_snapshots_stay_is_done_with_the_error_of_it() {
        let json = |summary: RunSummary| serde_json::to_value(RunResponse::from(summary)).unwrap();
        let summary = RunSummary {
            files_new: 2,
            ..RunSummary::default()
        };
        let done = json(summary.clone());
        assert_eq!(
            (&done["filesNew"], &done["expireFailed"]),
            (&json!(2), &Value::Null)
        );
        let locked = json(RunSummary {
            expire_failed: Some(RunError::Locked {
                by: "PID 7".to_string(),
                age: None,
            }),
            ..summary
        });
        assert_eq!(locked["filesNew"], 2);
        assert_eq!(locked["expireFailed"]["errors"][0]["code"], "app.locked");
    }

    /// the forms show an error of the api at its field by its code, the instance has each of them
    /// (`backend.restic` of texts.yml)
    #[test]
    fn the_forms_name_only_codes_the_instance_has() {
        let texts = include_str!("../../../../i18n/texts.yml");
        let backend = texts.split("\nbackend:\n").nth(1).unwrap();
        let restic = backend.split("\n  restic:\n").nth(1).unwrap();
        let known: Vec<&str> = restic
            .lines()
            .take_while(|line| line.starts_with("    "))
            .filter_map(|line| line.strip_prefix("    ")?.split(':').next())
            .filter(|key| !key.starts_with(' '))
            .collect();
        let mut found = 0;
        for source in [
            include_str!("../../../ui/plans.js"),
            include_str!("../../../ui/repositories.js"),
        ] {
            for code in source.split("'restic.").skip(1) {
                let code = code.split('\'').next().unwrap();
                assert!(known.contains(&code), "restic.{code} is no code of the api");
                found += 1;
            }
        }
        assert!(found >= 11, "{found} codes found");
    }
}
