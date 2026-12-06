//! the one answer of every command of a window that fails: `{"errors": [{"code", "message"}]}`, the
//! form of the api (API-1), here with `data` when the page needs more than the text. The errors of
//! core stay types of their own, each app makes them an `ErrorResponse` in its gui. The page
//! (ui/errors.js) shows the message of any code; a code it does something else for is `Handling::Act`.
//! `mismatches` tests that each of these is in a script of the page, and that the page has no other

#[cfg(feature = "sign-in")]
use crate::api::{ApiError, ApiErrorMessage};
use crate::command_tests::scripts;
#[cfg(feature = "sign-in")]
use rust_i18n::t;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;

/// the codes of the apps start with it, no code of the api does
pub const PREFIX: &str = "app.";

/// what the page does with a code
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handling {
    /// shows the message
    Show,
    /// something of its own, e.g. the sign-in or a dialog: a script of the page names the code
    Act,
}

/// a code of an app, one of a list of `error_codes!`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Code {
    pub name: &'static str,
    pub handling: Handling,
}

/// the codes of a window, each a constant, and `ALL` with every one of them
#[macro_export]
macro_rules! error_codes {
    ($($(#[$doc:meta])* $code:ident = $name:literal => $handling:ident),+ $(,)?) => {
        $(
            $(#[$doc])*
            pub const $code: $crate::response::Code = $crate::response::Code {
                name: $name,
                handling: $crate::response::Handling::$handling,
            };
        )+
        pub const ALL: &[$crate::response::Code] = &[$($code),+];
    };
}

/// the codes of the commands of this crate, in every window
pub mod codes {
    crate::error_codes! {
        /// what has only a text: the page says before it what failed (`failedText` of ui/errors.js)
        FAILED = "app.failed" => Act,
        LOGIN_FAILED = "app.login_failed" => Show,
        SESSION_NOT_RESTORED = "app.session_not_restored" => Show,
        UPDATE_FAILED = "app.update_failed" => Show,
    }
}

/// the codes of a call of the api, in a window that signs in
pub mod api_codes {
    crate::error_codes! {
        /// no session any more: the page shows the sign-in
        SIGNED_OUT = "app.signed_out" => Act,
        /// a sign-in may still be in the keychain: the page offers to try again
        SIGN_OUT_FAILED = "app.sign_out_failed" => Act,
    }
}

/// never empty
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ErrorResponse {
    errors: Vec<ErrorItem>,
}

/// `data` never has a secret
#[derive(Clone, Debug, PartialEq, Serialize)]
struct ErrorItem {
    code: String,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

// no `From<String>`: a `?` would give any text a code that says nothing
impl ErrorResponse {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self::of(code, message.into(), None)
    }

    /// with what the page needs besides the message
    pub fn with_data(code: Code, message: impl Into<String>, data: Value) -> Self {
        Self::of(code, message.into(), Some(data))
    }

    /// for `map_err` of what has only a text
    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(codes::FAILED, message)
    }

    fn of(code: Code, message: String, data: Option<Value>) -> Self {
        ErrorResponse {
            errors: vec![ErrorItem {
                code: code.name.to_string(),
                message,
                data,
            }],
        }
    }

    pub fn has(&self, code: Code) -> bool {
        self.errors.iter().any(|error| error.code == code.name)
    }

    /// the messages as one text, as the page shows them (`errorText` of ui/errors.js)
    pub fn text(&self) -> String {
        let messages: Vec<&str> = self.errors.iter().map(|e| e.message.as_str()).collect();
        messages.join(" ")
    }
}

/// the errors of the api as they are, so the page shows each at its field (UX-15)
#[cfg(feature = "sign-in")]
impl From<ApiError> for ErrorResponse {
    fn from(error: ApiError) -> Self {
        match error {
            ApiError::SignedOut => Self::new(api_codes::SIGNED_OUT, t!("ui.login.restore.expired")),
            ApiError::Refused { status, errors } if errors.is_empty() => {
                Self::failed(status.to_string())
            }
            ApiError::Refused { errors, .. } => ErrorResponse {
                errors: errors.into_iter().map(ErrorItem::from).collect(),
            },
            ApiError::Failed { message } => Self::failed(message),
        }
    }
}

#[cfg(feature = "sign-in")]
impl From<ApiErrorMessage> for ErrorItem {
    fn from(ApiErrorMessage { code, message }: ApiErrorMessage) -> Self {
        // an instance can not make the page do what only a code of the app does
        let code = match code.starts_with(PREFIX) {
            true => codes::FAILED.name.to_string(),
            false => code,
        };
        ErrorItem {
            code,
            message,
            data: None,
        }
    }
}

/// the test that the page and the codes of its window agree, in the test module it is called in:
/// `codes` are the lists of `error_codes!` the window uses, `ui` and `unused` as for `command_tests!`
#[macro_export]
macro_rules! error_code_tests {
    (codes: $codes:expr, ui: $ui:expr, unused: $unused:expr $(,)?) => {
        #[test]
        fn the_page_acts_on_each_code_that_needs_it_and_on_no_other() {
            let mismatches =
                $crate::response::mismatches(&$codes, std::path::Path::new($ui), &$unused);
            assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
        }
    };
}

/// what the codes of a window and the scripts of its page do not agree on, each as a sentence. It
/// finds a code in quotes, it can not tell whether the page does the right thing
pub fn mismatches(lists: &[&[Code]], ui: &Path, unused: &[&str]) -> Vec<String> {
    let scripts: Vec<(String, String)> = scripts(ui)
        .into_iter()
        .filter(|(file, _)| !unused.iter().any(|u| *file == format!("shared/{u}")))
        .collect();
    compare(&lists.concat(), &scripts)
}

fn compare(codes: &[Code], scripts: &[(String, String)]) -> Vec<String> {
    let mut mismatches = Vec::new();
    let mut names = BTreeSet::new();
    for Code { name, .. } in codes {
        if !name.starts_with(PREFIX) {
            mismatches.push(format!("{name} does not start with {PREFIX}"));
        }
        if !names.insert(*name) {
            mismatches.push(format!("two codes have the name {name}"));
        }
    }
    let mut used = BTreeSet::new();
    for (file, source) in scripts {
        for name in quoted(source) {
            match codes.iter().find(|code| code.name == name) {
                None => mismatches.push(format!("{file} names {name}, no code of the window")),
                Some(code) if code.handling == Handling::Show => mismatches.push(format!(
                    "{file} names {name}, whose message the page only shows"
                )),
                Some(_) => {}
            }
            used.insert(name);
        }
    }
    for code in codes {
        if code.handling == Handling::Act && !used.contains(code.name) {
            mismatches.push(format!("no script of the page names {}", code.name));
        }
    }
    mismatches
}

/// the codes of the apps in quotes in a script, without its lines of comments
fn quoted(source: &str) -> BTreeSet<String> {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.split(['\'', '"', '`']).skip(1).step_by(2))
        // the start alone is no code (ui/errors.js)
        .filter(|text| text.starts_with(PREFIX) && *text != PREFIX)
        .map(String::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ACT: Code = Code {
        name: "app.act",
        handling: Handling::Act,
    };
    const SHOW: Code = Code {
        name: "app.show",
        handling: Handling::Show,
    };

    #[test]
    fn an_error_has_the_form_of_the_api_with_data_only_when_there_is_some() {
        let json = |error: &ErrorResponse| serde_json::to_value(error).unwrap();
        let shown = ErrorResponse::new(SHOW, "It failed.");
        assert_eq!(
            json(&shown),
            json!({ "errors": [{ "code": "app.show", "message": "It failed." }] })
        );
        assert!(shown.has(SHOW) && !shown.has(ACT));
        assert_eq!(
            json(&ErrorResponse::with_data(
                ACT,
                "Locked.",
                json!({ "by": "PID 7" })
            )),
            json!({ "errors": [
                { "code": "app.act", "message": "Locked.", "data": { "by": "PID 7" } }
            ] })
        );
    }

    /// what the api answers (API-1) reaches the page as it is, each error with its code
    #[cfg(feature = "sign-in")]
    #[test]
    fn the_errors_of_the_api_keep_their_codes_and_none_is_one_of_the_app() {
        let answer = r#"[
            { "code": "restic.plan_exists", "message": "It exists." },
            { "code": "app.signed_out", "message": "Not from an instance." }
        ]"#;
        let refused = ErrorResponse::from(ApiError::Refused {
            status: 400,
            errors: serde_json::from_str(answer).unwrap(),
        });
        assert_eq!(
            serde_json::to_value(&refused).unwrap(),
            json!({ "errors": [
                { "code": "restic.plan_exists", "message": "It exists." },
                { "code": "app.failed", "message": "Not from an instance." },
            ] })
        );
        assert_eq!(refused.text(), "It exists. Not from an instance.");
        // never without an error
        let empty = ErrorResponse::from(ApiError::Refused {
            status: 502,
            errors: vec![],
        });
        assert_eq!(empty, ErrorResponse::failed("502"));
        let failed = ErrorResponse::from(ApiError::Failed {
            message: "no connection".to_string(),
        });
        assert_eq!(failed, ErrorResponse::failed("no connection"));
        let signed_out = ErrorResponse::from(ApiError::SignedOut);
        assert!(signed_out.has(api_codes::SIGNED_OUT));
        assert!(!signed_out.text().is_empty() && !signed_out.text().starts_with("ui."));
    }

    #[test]
    fn a_code_the_page_misses_misspells_or_need_not_name_is_found() {
        let page = |source: &str| vec![("run.js".to_string(), source.to_string())];
        let codes = [ACT, SHOW];
        assert_eq!(
            compare(&codes, &page("if (errorOf(failure, 'app.act')) {}")),
            Vec::<String>::new()
        );
        // a comment handles nothing
        assert_eq!(
            compare(&codes, &page("// 'app.act' shows the sign-in")),
            ["no script of the page names app.act"]
        );
        assert_eq!(
            compare(
                &codes,
                &page("const ACTS = { 'app.act': 1, 'app.atc': 2 };")
            ),
            ["run.js names app.atc, no code of the window"]
        );
        assert_eq!(
            compare(
                &codes,
                &page("errorOf(f, 'app.act'); errorOf(f, \"app.show\");")
            ),
            ["run.js names app.show, whose message the page only shows"]
        );
        let other = Code {
            name: "other",
            handling: Handling::Show,
        };
        assert_eq!(
            compare(&[SHOW, SHOW, other], &[]),
            [
                "two codes have the name app.show",
                "other does not start with app."
            ]
        );
    }
}
