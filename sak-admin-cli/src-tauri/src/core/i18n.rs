/// what the user does next, e.g. what they give when a deploy lacks it. Core names it only; the
/// command line and the window each say it in their own way (`cli::hint_text`, `gui::hint_text`)
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Hint {
    UserMode,
    SmtpHost,
    AdminEmail,
    AdminEmailSingle,
    RootDomain,
    SmtpPassword,
    SmtpFrom,
    /// a reboot of the server of the deployment `name` is pending
    Reboot {
        name: String,
    },
}

impl Hint {
    /// the last part of the key of its text, `cli.hint.<key>` and `ui.hint.<key>`
    pub fn key(&self) -> &'static str {
        match self {
            Hint::UserMode => "user_mode",
            Hint::SmtpHost => "smtp_host",
            Hint::AdminEmail => "admin_email",
            Hint::AdminEmailSingle => "admin_email_single",
            Hint::RootDomain => "root_domain",
            Hint::SmtpPassword => "smtp_password",
            Hint::SmtpFrom => "smtp_from",
            Hint::Reboot { .. } => "reboot",
        }
    }

    /// the name of the deployment it is about, for its text; empty for a hint that names none
    pub fn name(&self) -> &str {
        match self {
            Hint::Reboot { name } => name,
            _ => "",
        }
    }
}

/// sets the language of the texts: the one of the system when there are texts for it, else english
pub fn init() {
    sak_desktop_shared::i18n::init_locale(&rust_i18n::available_locales!());
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_i18n::t;

    sak_desktop_shared::locale_tests!();

    fn keys(locale: &str) -> std::collections::BTreeSet<String> {
        sak_desktop_shared::i18n::keys(crate::_rust_i18n_backend(), locale)
    }

    #[test]
    fn a_hint_has_a_text_for_the_command_line_and_the_window() {
        let name = "alpha".to_string();
        let texts = keys("en");
        for hint in [
            Hint::UserMode,
            Hint::SmtpHost,
            Hint::AdminEmail,
            Hint::AdminEmailSingle,
            Hint::RootDomain,
            Hint::SmtpPassword,
            Hint::SmtpFrom,
            Hint::Reboot { name },
        ] {
            for face in ["cli", "ui"] {
                let key = format!("{face}.hint.{}", hint.key());
                assert!(texts.contains(&key), "{key}");
            }
        }
        // each face says it its own way
        assert!(crate::cli::hint_text(&Hint::UserMode).contains("--user-mode"));
        assert!(!crate::gui::hint_text(&Hint::UserMode).contains("--user-mode"));
        let reboot = Hint::Reboot {
            name: "alpha".to_string(),
        };
        assert!(crate::cli::hint_text(&reboot).contains("maintenance reboot alpha"));
    }

    #[test]
    fn the_texts_follow_the_locale() {
        assert_eq!(t!("ui.quit", locale = "de"), "Beenden");
        assert_eq!(t!("ui.quit", locale = "en"), "Quit");
    }
}
