//! what failed, as the window shows it and the command line ends with: a message, what the user
//! does next (`Hint`) and the exit code of the process. Failures a script must tell apart (a root domain that cannot be used, a
//! resource of someone else, a refused recreate) have a code of their own

use crate::core::i18n::Hint;

/// the command did what it should
pub const EXIT_OK: i32 = 0;
/// anything else failed: a check, a password, the provider, the provisioning
pub const EXIT_FAILED: i32 = 1;
/// the arguments are wrong: what the argument parser refuses, a name that is not valid, a
/// password or token missing without a terminal
pub const EXIT_USAGE: i32 = 2;
/// domain mode asked, but another deployment manages the root domain in domain mode already
pub const EXIT_DOMAIN_TAKEN: i32 = 3;
/// the dns mode asked is not the one the other deployments of the root domain use
pub const EXIT_MIXED_DNS_MODES: i32 = 4;
/// a resource with a name the deployment declares exists and belongs to someone else (it does
/// not have the name label or the password hash of the deployment); nothing of it was changed
pub const EXIT_NOT_OWNED: i32 = 5;
/// a resource that must stay (the data volume, a primary ip) would have to be replaced and
/// lose what it holds; nothing was changed
pub const EXIT_RECREATE_REFUSED: i32 = 6;
/// `sakadmin update --check`: a newer release of sakadmin exists
pub const EXIT_UPDATE_AVAILABLE: i32 = 7;

/// what failed, as far as someone must tell it apart: a script by the exit code, the window by its
/// own code (gui/errors.rs)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Failed,
    Usage,
    DomainTaken,
    MixedDnsModes,
    NotOwned,
    RecreateRefused,
}

impl ErrorKind {
    pub fn exit_code(self) -> i32 {
        match self {
            ErrorKind::Failed => EXIT_FAILED,
            ErrorKind::Usage => EXIT_USAGE,
            ErrorKind::DomainTaken => EXIT_DOMAIN_TAKEN,
            ErrorKind::MixedDnsModes => EXIT_MIXED_DNS_MODES,
            ErrorKind::NotOwned => EXIT_NOT_OWNED,
            ErrorKind::RecreateRefused => EXIT_RECREATE_REFUSED,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SakadminError {
    pub message: String,
    /// said after the message by the command line or the window, each in its own way (`text`)
    pub hint: Option<Hint>,
    pub kind: ErrorKind,
}

impl SakadminError {
    pub fn new(message: impl ToString, kind: ErrorKind) -> Self {
        SakadminError {
            message: message.to_string(),
            hint: None,
            kind,
        }
    }

    pub fn exit_code(&self) -> i32 {
        self.kind.exit_code()
    }

    pub fn with_hint(self, hint: Hint) -> Self {
        SakadminError {
            hint: Some(hint),
            ..self
        }
    }

    /// the message and its hint as `hint_text` says it. There is no Display: it would lose the hint
    pub fn text(&self, hint_text: impl Fn(&Hint) -> String) -> String {
        match &self.hint {
            Some(hint) => format!("{} {}", self.message, hint_text(hint)),
            None => self.message.clone(),
        }
    }
}

impl From<String> for SakadminError {
    fn from(message: String) -> Self {
        SakadminError::new(message, ErrorKind::Failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// scripts use them, they stay
    #[test]
    fn every_kind_keeps_its_exit_code() {
        for (kind, code) in [
            (ErrorKind::Failed, 1),
            (ErrorKind::Usage, 2),
            (ErrorKind::DomainTaken, 3),
            (ErrorKind::MixedDnsModes, 4),
            (ErrorKind::NotOwned, 5),
            (ErrorKind::RecreateRefused, 6),
        ] {
            assert_eq!(kind.exit_code(), code);
        }
        assert_eq!((EXIT_OK, EXIT_UPDATE_AVAILABLE), (0, 7));
    }

    #[test]
    fn an_error_is_its_message_with_its_hint_and_fails_with_one_unless_told() {
        let error = SakadminError::from("no".to_string());
        assert_eq!(error.exit_code(), EXIT_FAILED);
        assert_eq!(error.text(|_| "hint".to_string()), "no");
        // a value of the page that is an error (`Detected::unread`) is its text with the hint of the window
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            serde_json::json!("no")
        );
        let error = SakadminError::new("taken", ErrorKind::DomainTaken).with_hint(Hint::RootDomain);
        assert_eq!(error.exit_code(), EXIT_DOMAIN_TAKEN);
        assert_eq!(
            error.text(|hint| hint.key().to_string()),
            "taken root_domain"
        );
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            serde_json::json!(format!(
                "taken {}",
                crate::gui::hint_text(&Hint::RootDomain)
            ))
        );
    }
}
