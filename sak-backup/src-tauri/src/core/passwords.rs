//! the passwords of the repositories (BACKUP-3): typed, from SAK_BACKUP_REPO_PASSWORD, or kept in
//! the keychain of the system when the user asked for it, one entry per repository, named by the
//! address of its REST backend; never in a file. The window and the command line take the variable
//! or a kept password before they ask. A kept one restic refuses is said and stays: it may be the
//! only copy, only the user forgets it

use crate::core::run::{RunError, failed};
use sak_desktop_shared::secrets::{Keychain, OnFailure, Secrets};
use sak_desktop_shared::session::SessionManager;
use std::sync::Arc;
use zeroize::Zeroizing;

/// the variable of the password of the repositories, for the command line and the window
pub const PASSWORD_VARIABLE: &str = "SAK_BACKUP_REPO_PASSWORD";

/// the keychain entries of the passwords, apart from the one of the session (sak-desktop-shared)
const SERVICE: &str = "io.pelle.sak.backup.repositories";

/// the passwords by the address of the REST backend of their repository, kept with a check
/// (sak_desktop_shared::secrets). A keychain that fails to read or to keep a password stops nothing:
/// the failure goes to `report`, which the window and the command line each give, and the password
/// is asked for
#[derive(Clone)]
pub struct PasswordStore {
    secrets: Secrets,
    report: fn(&str),
}

impl PasswordStore {
    /// the passwords in the keychain of the system
    pub fn keychain(report: fn(&str)) -> Self {
        let locks = sak_desktop_shared::cli::config_dir(crate::core::IDENTIFIER).join("locks");
        let secrets = Secrets::new(Arc::new(Keychain::new(SERVICE))).with_locks(locks);
        PasswordStore::new(secrets, report)
    }

    fn new(secrets: Secrets, report: fn(&str)) -> Self {
        PasswordStore { secrets, report }
    }

    pub async fn get(&self, repository: &str) -> Option<String> {
        match self.secrets.read(repository).await {
            Ok(password) => password.map(|password| password.to_string()),
            Err(error) => {
                (self.report)(&error);
                None
            }
        }
    }

    pub async fn set(&self, repository: &str, password: String) {
        let stored = self
            .secrets
            .store(repository, Zeroizing::new(password), OnFailure::Restore)
            .await;
        if let Err(error) = stored {
            (self.report)(error.cause());
        }
    }

    /// the one failure the user must know: the password is still kept
    pub async fn delete(&self, repository: &str) -> Result<(), String> {
        self.secrets.remove(repository).await
    }
}

/// the password of SAK_BACKUP_REPO_PASSWORD; none when it is not set or empty
pub(crate) fn env_password() -> Option<String> {
    std::env::var(PASSWORD_VARIABLE)
        .ok()
        .filter(|password| !password.is_empty())
}

/// whether a password of the repository is kept in the keychain
pub async fn kept(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
) -> Result<bool, RunError> {
    let account = crate::core::restic::base(sessions, repository_id)?.to_string();
    Ok(passwords.get(&account).await.is_some())
}

/// deletes the kept password of the repository
pub async fn forget(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
) -> Result<(), RunError> {
    let account = crate::core::restic::base(sessions, repository_id)?.to_string();
    passwords.delete(&account).await.map_err(failed)
}

/// the password a call gives: typed, or none for the one of SAK_BACKUP_REPO_PASSWORD or the kept
/// one; and whether a typed one is kept when restic takes it. No Debug, it holds the password
#[derive(Clone, Default)]
pub struct Given {
    pub typed: Option<String>,
    pub remember: bool,
}

/// where a password came from
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Typed,
    Environment,
    Kept,
}

/// the password of a repository: the one typed, else the one of SAK_BACKUP_REPO_PASSWORD, else the
/// one kept in the keychain for it
pub(crate) async fn password_of(
    passwords: &PasswordStore,
    account: &str,
    typed: Option<String>,
) -> Option<(String, Source)> {
    if let Some(typed) = typed.filter(|password| !password.is_empty()) {
        return Some((typed, Source::Typed));
    }
    if let Some(password) = env_password() {
        return Some((password, Source::Environment));
    }
    passwords
        .get(account)
        .await
        .map(|password| (password, Source::Kept))
}

/// runs restic with the password away from the async threads, then settles the password (`settle`)
pub(crate) async fn run_with<T: Send + 'static>(
    passwords: &PasswordStore,
    account: &str,
    (password, source): (String, Source),
    remember: bool,
    run: impl FnOnce(&str) -> Result<T, RunError> + Send + 'static,
) -> Result<T, RunError> {
    let (result, password) = tokio::task::spawn_blocking(move || {
        let result = run(&password);
        (result, password)
    })
    .await
    .map_err(failed)?;
    settle(passwords, account, password, source, remember, result).await
}

/// after restic: a typed password kept when the user asked for it and restic took it; the error of
/// a refused password by where it came from. A kept one restic refused stays kept
async fn settle<T>(
    passwords: &PasswordStore,
    account: &str,
    password: String,
    source: Source,
    remember: bool,
    result: Result<T, RunError>,
) -> Result<T, RunError> {
    match (result, source) {
        (Ok(value), Source::Typed) => {
            if remember {
                passwords.set(account, password).await;
            }
            Ok(value)
        }
        (Err(RunError::WrongPassword), Source::Environment) => {
            Err(RunError::WrongEnvironmentPassword)
        }
        (Err(RunError::WrongPassword), Source::Kept) => Err(RunError::WrongKeptPassword),
        (result, _) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sak_desktop_shared::secrets::Memory;
    use std::sync::Mutex;

    #[tokio::test(flavor = "multi_thread")]
    async fn a_password_is_the_typed_one_else_the_kept_one_and_kept_only_when_asked() {
        // the variable would win over a kept one; the tests run without it
        assert!(env_password().is_none());
        let memory = Arc::new(Memory::default());
        let passwords = PasswordStore::new(Secrets::new(memory.clone()), |error| panic!("{error}"));
        let account = "https://api.example.org/restic/7/";
        let typed = || ("typed".to_string(), Source::Typed);
        assert_eq!(password_of(&passwords, account, None).await, None);
        assert_eq!(
            password_of(&passwords, account, Some("typed".to_string())).await,
            Some(typed())
        );

        // restic took it, but the user did not ask to keep it
        run_with(&passwords, account, typed(), false, |_| Ok(()))
            .await
            .unwrap();
        assert_eq!(password_of(&passwords, account, None).await, None);
        // kept when asked, used without typing then; restic got the password
        let used = run_with(&passwords, account, typed(), true, |password| {
            Ok(password.to_string())
        })
        .await;
        assert_eq!(used, Ok("typed".to_string()));
        assert_eq!(
            password_of(&passwords, account, None).await,
            Some(("typed".to_string(), Source::Kept))
        );
        // a refused one is never kept
        let refused = run_with(
            &passwords,
            "https://other/",
            ("x".to_string(), Source::Typed),
            true,
            |_| Err::<(), _>(RunError::WrongPassword),
        )
        .await;
        assert_eq!(refused, Err(RunError::WrongPassword));
        assert_eq!(memory.tokens.lock().unwrap().get("https://other/"), None);
        // a kept one restic refuses is told apart and stays: it may be the only copy
        let refused = run_with(
            &passwords,
            account,
            ("typed".to_string(), Source::Kept),
            false,
            |_| Err::<(), _>(RunError::WrongPassword),
        )
        .await;
        assert_eq!(refused, Err(RunError::WrongKeptPassword));
        assert_eq!(
            password_of(&passwords, account, None).await,
            Some(("typed".to_string(), Source::Kept))
        );
        // one typed and kept replaces it, only the user forgets it
        run_with(
            &passwords,
            account,
            ("another".to_string(), Source::Typed),
            true,
            |_| Ok(()),
        )
        .await
        .unwrap();
        assert_eq!(
            password_of(&passwords, account, None).await,
            Some(("another".to_string(), Source::Kept))
        );
        passwords.delete(account).await.unwrap();
        assert_eq!(password_of(&passwords, account, None).await, None);
        // one of the variable is told apart
        let refused = run_with(
            &passwords,
            account,
            ("env".to_string(), Source::Environment),
            true,
            |_| Err::<(), _>(RunError::WrongPassword),
        )
        .await;
        assert_eq!(refused, Err(RunError::WrongEnvironmentPassword));
    }

    #[tokio::test]
    async fn a_failing_keychain_is_reported_stops_no_run_and_does_not_say_it_forgot() {
        static REPORTED: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let failing = Memory {
            failing: true,
            ..Default::default()
        };
        let passwords = PasswordStore::new(Secrets::new(Arc::new(failing)), |error| {
            REPORTED.lock().unwrap().push(error.to_string())
        });
        assert_eq!(password_of(&passwords, "r", None).await, None);
        let typed = ("typed".to_string(), Source::Typed);
        let done = run_with(&passwords, "r", typed, true, |_| Ok(1)).await;
        assert_eq!(done, Ok(1));
        assert_eq!(*REPORTED.lock().unwrap(), ["no keychain", "no keychain"]);
        assert_eq!(passwords.delete("r").await, Err("no keychain".to_string()));
    }
}
