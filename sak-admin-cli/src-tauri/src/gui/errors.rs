//! the errors of core as the page gets them (`ErrorResponse`), each with its code and its text with
//! the hint of the window. No match has a catch-all: a kind that is new in core does not build
//! without a code. The code never comes from an exit code, which several errors share

use crate::core::error::{ErrorKind, SakadminError};
use crate::gui::hint_text;
use rust_i18n::t;
use sak_desktop_shared::response::{Code, ErrorResponse, codes as shared};

mod codes {
    sak_desktop_shared::error_codes! {
        /// the page offers to check again; it applies nothing by itself
        CHANGED_SINCE_CHECK = "app.changed_since_check" => Act,
        NOT_CHECKED = "app.not_checked" => Show,
        CANCELLED = "app.cancelled" => Show,
        RESTART_REFUSED = "app.restart_refused" => Show,
        USAGE = "app.usage" => Show,
        DOMAIN_TAKEN = "app.domain_taken" => Show,
        MIXED_DNS_MODES = "app.mixed_dns_modes" => Show,
        NOT_OWNED = "app.not_owned" => Show,
        RECREATE_REFUSED = "app.recreate_refused" => Show,
    }
}

fn code(kind: ErrorKind) -> Code {
    match kind {
        ErrorKind::Failed => shared::FAILED,
        ErrorKind::Usage => codes::USAGE,
        ErrorKind::DomainTaken => codes::DOMAIN_TAKEN,
        ErrorKind::MixedDnsModes => codes::MIXED_DNS_MODES,
        ErrorKind::NotOwned => codes::NOT_OWNED,
        ErrorKind::RecreateRefused => codes::RECREATE_REFUSED,
    }
}

impl From<SakadminError> for ErrorResponse {
    fn from(error: SakadminError) -> Self {
        ErrorResponse::new(code(error.kind), error.text(hint_text))
    }
}

/// the plan is not the one the page showed, nothing was applied
pub(super) fn changed_since_check() -> ErrorResponse {
    ErrorResponse::new(
        codes::CHANGED_SINCE_CHECK,
        t!("ui.deployment.changed_since_check"),
    )
}

/// the plan is not the newest one
pub(super) fn not_checked() -> ErrorResponse {
    ErrorResponse::new(codes::NOT_CHECKED, t!("ui.deployment.not_checked"))
}

/// cancel stopped the work
pub(super) fn cancelled() -> ErrorResponse {
    ErrorResponse::new(codes::CANCELLED, t!("common.deployments.cancelled"))
}

/// a restart while a deployment is changed
pub(super) fn restart_refused() -> ErrorResponse {
    ErrorResponse::new(
        codes::RESTART_REFUSED,
        t!("ui.update.restart_while_running"),
    )
}

/// errors as the page gets them, by a name, for the tests of the window in a browser
#[cfg(test)]
pub(crate) fn window_fixtures() -> serde_json::Value {
    let failed = SakadminError::from("the provider did not answer".to_string());
    serde_json::json!({
        "changedSinceCheck": changed_since_check(),
        "notChecked": not_checked(),
        "cancelled": cancelled(),
        "failed": ErrorResponse::from(failed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::i18n::Hint;
    use serde_json::json;

    // sakadmin has no sign-in, its page does not load shared/login.js
    sak_desktop_shared::error_code_tests!(
        codes: [shared::ALL, codes::ALL],
        ui: concat!(env!("CARGO_MANIFEST_DIR"), "/../ui"),
        unused: ["login.js"],
    );

    #[test]
    fn an_error_has_the_code_of_its_kind_and_the_hint_of_the_window() {
        for (kind, code) in [
            (ErrorKind::Failed, "app.failed"),
            (ErrorKind::Usage, "app.usage"),
            (ErrorKind::DomainTaken, "app.domain_taken"),
            (ErrorKind::MixedDnsModes, "app.mixed_dns_modes"),
            (ErrorKind::NotOwned, "app.not_owned"),
            (ErrorKind::RecreateRefused, "app.recreate_refused"),
        ] {
            let error = SakadminError::new("no", kind).with_hint(Hint::RootDomain);
            let message = format!("no {}", hint_text(&Hint::RootDomain));
            assert_eq!(
                serde_json::to_value(ErrorResponse::from(error)).unwrap(),
                json!({ "errors": [{ "code": code, "message": message }] })
            );
        }
    }

    #[test]
    fn the_errors_of_the_window_have_texts_in_english_and_german() {
        for (key, error) in [
            ("ui.deployment.changed_since_check", changed_since_check()),
            ("ui.deployment.not_checked", not_checked()),
            ("common.deployments.cancelled", cancelled()),
            ("ui.update.restart_while_running", restart_refused()),
        ] {
            let said = |locale: &str| t!(key, locale = locale).to_string();
            assert!(
                said("en").contains(' ') && said("de").contains(' '),
                "{key}"
            );
            assert_ne!(said("en"), said("de"));
            assert_eq!(error.text(), t!(key));
        }
    }
}
