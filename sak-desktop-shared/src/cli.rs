//! what the command lines of the desktop apps share: when the arguments ask for the command line,
//! where the app keeps its files, the session a command runs with: the one of two variables
//! (scripts and tests), else the sign-in of the window kept in the keychain for the address used
//! last (DESKTOP-1), a secret typed on the terminal, the command `update`, a size for people and
//! the texts of what failed

#[cfg(feature = "sign-in")]
use crate::address::Address;
#[cfg(feature = "sign-in")]
use crate::api::ApiError;
use crate::exit::EXIT_OK;
#[cfg(feature = "sign-in")]
use crate::instances::{FILE_NAME, InstanceStore};
#[cfg(feature = "sign-in")]
use crate::secrets::Secrets;
#[cfg(feature = "sign-in")]
use crate::session::{LOGIN_TIMEOUT, RestoreError, SessionManager};
use crate::update::{App, EXIT_UPDATE_AVAILABLE};
use std::io::IsTerminal;
use std::path::PathBuf;
use zeroize::Zeroizing;

/// whether the arguments ask for the command line: a word (a command, a mistyped one too, which
/// clap answers with its usage error), help or the version as the first argument. Nothing, or
/// another flag (what a desktop passes, e.g. `-psn_…` on macOS), opens the window
pub fn is_command_line(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        Some("--help" | "-h" | "--version" | "-V") => true,
        Some(first) => !first.starts_with('-'),
        None => false,
    }
}

/// the config directory of the app of `identifier`, as tauri has it (`app_config_dir`), for a
/// command line that runs without tauri
pub fn config_dir(identifier: &str) -> PathBuf {
    let home = std::env::home_dir().unwrap_or_default();
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or(home)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"))
    };
    base.join(identifier)
}

#[cfg(feature = "sign-in")]
/// why a command has no session; the app says it in its own words
#[derive(Debug)]
pub enum SessionError {
    /// the address of the variable is none
    InvalidAddress(String),
    /// neither the variables nor a sign-in of the window
    NotSignedIn,
    Restore(RestoreError),
}

#[cfg(feature = "sign-in")]
/// the session of a command of the app of `identifier`: the address and the token of the two
/// variables when both are set, else the sign-in the window kept for the address it used last
pub async fn session(
    identifier: &str,
    address_variable: &str,
    token_variable: &str,
) -> Result<SessionManager, SessionError> {
    if let (Ok(address), Ok(token)) = (
        std::env::var(address_variable),
        std::env::var(token_variable),
    ) {
        let parsed =
            Address::parse(&address).map_err(|_| SessionError::InvalidAddress(address.clone()))?;
        let sessions = SessionManager::default();
        sessions
            .use_token(parsed, token)
            .await
            .map_err(SessionError::Restore)?;
        return Ok(sessions);
    }
    let instances = InstanceStore::new(config_dir(identifier).join(FILE_NAME));
    let address = instances.last().ok_or(SessionError::NotSignedIn)?;
    let sessions = SessionManager::new(Secrets::of_sessions(identifier), LOGIN_TIMEOUT);
    match sessions
        .restore(address.clone(), instances.api(&address))
        .await
    {
        Ok(Some(_)) => Ok(sessions),
        Ok(None) => Err(SessionError::NotSignedIn),
        Err(error) => Err(SessionError::Restore(error)),
    }
}

#[cfg(feature = "sign-in")]
/// the text of an error of the api: its messages, or what failed; `not_signed_in` says in the words
/// of the app how to sign in
pub fn api_message(error: &ApiError, not_signed_in: &str) -> String {
    match error {
        ApiError::SignedOut => not_signed_in.to_string(),
        ApiError::Refused { status, errors } if errors.is_empty() => {
            rust_i18n::t!("cli.refused", status = status).to_string()
        }
        ApiError::Refused { errors, .. } => errors
            .iter()
            .map(|error| error.message.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        ApiError::Failed { message } => failed_message(message),
    }
}

/// a secret typed on the terminal without echo after `prompt`, and once more after `repeat`, else
/// the same twice; the caller compares the two. Without a terminal the error of `no_terminal`
pub fn prompt_secret<E: From<String>>(
    prompt: &str,
    repeat: Option<&str>,
    no_terminal: impl FnOnce() -> E,
) -> Result<(Zeroizing<String>, Zeroizing<String>), E> {
    if !std::io::stdin().is_terminal() {
        return Err(no_terminal());
    }
    let typed = |prompt: &str| {
        rpassword::prompt_password(prompt)
            .map(Zeroizing::new)
            .map_err(|error| E::from(error.to_string()))
    };
    let first = typed(prompt)?;
    let second = match repeat {
        Some(repeat) => typed(repeat)?,
        None => first.clone(),
    };
    Ok((first, second))
}

/// the command `update` of the command line of `app`: compares it with the newest release on
/// github.com and, unless `check`, installs a newer one (`update::run`), each step a line for `log`.
/// It asks github, not the SAK instance: it needs no sign-in. A newer release `check` did not
/// install ends with `EXIT_UPDATE_AVAILABLE`
pub async fn update(app: &App, check: bool, log: &dyn Fn(String)) -> Result<i32, String> {
    Ok(match crate::update::run(app, check, log).await? {
        true => EXIT_UPDATE_AVAILABLE,
        false => EXIT_OK,
    })
}

/// bytes in the largest unit below 1024, as the window shows them: `812 B`, `3.4 MiB`
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// the text of something that failed with `error`
pub fn failed_message(error: impl std::fmt::Display) -> String {
    rust_i18n::t!("cli.failed", error = error.to_string()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &[&str]) -> Vec<String> {
        line.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn a_word_help_or_the_version_is_the_command_line_nothing_or_another_flag_the_window() {
        for command_line in [&["run"][..], &["--help"], &["-V"], &["typo", "--x"]] {
            assert!(is_command_line(&args(command_line)), "{command_line:?}");
        }
        for window in [&[][..], &["-psn_0_12345"], &["--some-flag"]] {
            assert!(!is_command_line(&args(window)), "{window:?}");
        }
    }

    #[test]
    fn without_a_terminal_no_secret_is_asked_for_and_the_error_is_the_one_of_the_app() {
        // nextest gives no terminal; cargo test in a terminal has one, nothing to test then
        if std::io::stdin().is_terminal() {
            return;
        }
        let typed = prompt_secret("Password: ", Some("Again: "), || "no terminal".to_string());
        assert_eq!(typed, Err("no terminal".to_string()));
    }

    #[cfg(feature = "sign-in")]
    #[test]
    fn an_error_of_the_api_says_its_messages_else_its_status_or_what_failed() {
        assert_eq!(api_message(&ApiError::SignedOut, "sign in"), "sign in");
        assert_eq!(
            api_message(
                &ApiError::Refused {
                    status: 503,
                    errors: vec![]
                },
                ""
            ),
            "The SAK instance refused it (503)."
        );
        assert_eq!(
            api_message(
                &ApiError::Failed {
                    message: "connection refused".to_string()
                },
                ""
            ),
            "It failed: connection refused"
        );
    }

    #[test]
    fn a_size_is_in_the_largest_unit_below_1024() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(812), "812 B");
        assert_eq!(size(2048), "2.0 KiB");
        assert_eq!(size(3 * 1024 * 1024 + 400 * 1024), "3.4 MiB");
        assert_eq!(size(5 * 1024u64.pow(5)), "5120.0 TiB");
    }

    #[test]
    fn the_config_directory_is_named_by_the_identifier() {
        assert!(config_dir("io.pelle.sak.backup").ends_with("io.pelle.sak.backup"));
    }
}
