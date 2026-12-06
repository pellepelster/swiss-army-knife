//! the passwords of the repositories (BACKUP-3): typed, from SAK_BACKUP_REPO_PASSWORD, or kept in
//! the keychain of the system when the user asked for it, one entry per repository, named by the
//! address of its REST backend; never in a file. The window and the command line take the variable
//! or a kept password before they ask. A kept one restic refuses is said and stays: it may be the
//! only copy, only the user forgets it.
//!
//! A typed password the user asks to remember is kept before restic does its work, which starts only
//! when the password was read back (`Secrets`). restic checks it first (`run_with`). It can not for a
//! repository that does not exist yet, and a kept password says that the repository had a config
//! (BK-6): the password of a new one is kept as its new password first, then the repository is
//! created, then the password becomes the kept one (`create`). What stops in between leaves the new
//! password, which the next use takes when restic takes it (`choose`)

use crate::core::run::{RunError, failed};
use crate::core::runs::Runs;
use sak_desktop_shared::secrets::{Keychain, OnFailure, Secrets, StoreError, same};
use sak_desktop_shared::session::SessionManager;
use serde::Serialize;
use std::sync::Arc;
use zeroize::Zeroizing;

/// the variable of the password of the repositories, for the command line and the window
pub const PASSWORD_VARIABLE: &str = "SAK_BACKUP_REPO_PASSWORD";

/// the keychain entries of the passwords, apart from the one of the session (sak-desktop-shared)
const SERVICE: &str = "io.pelle.sak.backup.repositories";

/// the attribute of linux with the account of a password, the address of the REST backend of its
/// repository
const REPOSITORY: &str = "repository";

/// the passwords by the address of the REST backend of their repository, kept with a check
/// (sak_desktop_shared::secrets). Why the keychain failed goes to `report`, which the window and the
/// command line each give
#[derive(Clone)]
pub struct PasswordStore {
    secrets: Secrets,
    report: fn(&str),
}

impl PasswordStore {
    /// the passwords in the keychain of the system
    pub fn keychain(report: fn(&str)) -> Self {
        let locks = sak_desktop_shared::cli::config_dir(crate::core::IDENTIFIER).join("locks");
        let secrets = Secrets::new(Arc::new(Keychain::new(SERVICE, REPOSITORY))).with_locks(locks);
        PasswordStore::new(secrets, report)
    }

    pub(crate) fn new(secrets: Secrets, report: fn(&str)) -> Self {
        PasswordStore { secrets, report }
    }

    /// the kept password of the repository
    async fn lookup(&self, account: &str) -> Lookup {
        match self.secrets.read(account).await {
            Ok(Some(password)) => Lookup::Kept(password),
            Ok(None) => Lookup::None,
            Err(error) => {
                (self.report)(&error);
                Lookup::Unavailable
            }
        }
    }

    /// keeps a password restic took; a new password that is the same is not needed any more
    async fn keep(&self, account: &str, password: &Zeroizing<String>) -> Result<(), RunError> {
        self.store(account, password).await?;
        self.drop_new(account, password).await;
        Ok(())
    }

    async fn store(&self, account: &str, password: &Zeroizing<String>) -> Result<(), RunError> {
        self.secrets
            .store(account, password.clone(), OnFailure::Restore)
            .await
            .map_err(|error| {
                (self.report)(error.cause());
                RunError::PasswordNotStored {
                    created: false,
                    uncertain: matches!(error, StoreError::Uncertain(_)),
                }
            })
    }

    /// removes the new password of the repository when it is `password`; one that stays does no
    /// harm, the next use removes it
    async fn drop_new(&self, account: &str, password: &Zeroizing<String>) {
        let new = new_of(account);
        if let Err(error) = self.secrets.remove_if(&new, password.clone()).await {
            (self.report)(&error);
        }
    }

    /// refuses another password than the new one that is left of a creation that stopped: the
    /// repository may have been created with it, e.g. while its data is not there
    pub(crate) async fn check_new(
        &self,
        account: &str,
        password: &Zeroizing<String>,
    ) -> Result<(), RunError> {
        match self.secrets.read(&new_of(account)).await {
            Ok(Some(new)) if !same(new.as_bytes(), password.as_bytes()) => {
                Err(RunError::OtherNewPassword)
            }
            Ok(_) => Ok(()),
            // nothing is written over it: what needs it kept fails on its own
            Err(error) => {
                (self.report)(&error);
                Ok(())
            }
        }
    }

    /// creates the repository with a typed password the user asks to remember: the password is kept
    /// as the new one, then `init`, then `check` says that restic takes it and it becomes the kept
    /// one. A cancel counts until `init`; from there the password is kept whatever comes
    pub(crate) async fn create(
        &self,
        account: &str,
        password: &Zeroizing<String>,
        cancelled: impl Fn() -> bool,
        init: impl FnOnce(&str) -> Result<(), RunError> + Send + 'static,
        check: Check,
    ) -> Result<(), RunError> {
        let not_stored = |error: String| {
            (self.report)(&error);
            RunError::PasswordNotStored {
                created: false,
                uncertain: false,
            }
        };
        match self.lookup(account).await {
            Lookup::None => {}
            Lookup::Kept(_) => return Err(RunError::RepositoryMissing),
            Lookup::Unavailable => {
                return Err(RunError::PasswordNotStored {
                    created: false,
                    uncertain: false,
                });
            }
        }
        let new = new_of(account);
        let before = self.secrets.read(&new).await.map_err(not_stored)?;
        if let Some(before) = &before
            && !same(before.as_bytes(), password.as_bytes())
        {
            return Err(RunError::OtherNewPassword);
        }
        self.store(&new, password).await?;
        if cancelled() {
            // one that was there before may be of a repository that was created
            if before.is_none() {
                self.drop_new(account, password).await;
            }
            return Err(RunError::Cancelled);
        }
        // a failed one may have created the repository all the same: the new password stays
        on_thread(password, init).await?;
        on_thread(password, move |password| check(password)).await?;
        self.keep(account, password).await.map_err(created)
    }

    async fn state(&self, account: &str) -> KeptState {
        let mut state = KeptState::None;
        for account in [account.to_string(), new_of(account)] {
            match self.lookup(&account).await {
                Lookup::Kept(_) => return KeptState::Kept,
                Lookup::Unavailable => state = KeptState::Unavailable,
                Lookup::None => {}
            }
        }
        state
    }

    /// removes the kept password and the new one left of a creation that stopped, both also when
    /// the other one fails; done only when both are gone, checked
    pub async fn delete(&self, account: &str) -> Result<(), String> {
        let kept = self.secrets.remove(account).await;
        let new = self.secrets.remove(&new_of(account)).await;
        kept.and(new)
    }
}

/// what the keychain shows the password of the repository as, before one is kept in a new entry
/// (`remember`): `SAK <address> Restic backup <repository>`. Only linux has such a name. It is only
/// to look at: without an answer of the instance the password is kept all the same
pub(crate) async fn name_entry(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
    account: &str,
    remember: bool,
) {
    if !remember || !cfg!(target_os = "linux") {
        return;
    }
    let (Some(address), Ok(repositories)) = (
        sessions.address(),
        crate::core::api::repositories(sessions).await,
    ) else {
        return;
    };
    let repository = repositories
        .iter()
        .find(|repository| repository["id"] == repository_id);
    if let Some(name) = repository.and_then(|repository| repository["name"].as_str()) {
        let name = format!("SAK {} Restic backup {name}", address.shown());
        passwords.secrets.name(account, &name);
        // left of a creation that stopped, both can be there
        let new = format!("{name} (new)");
        passwords.secrets.name(&new_of(account), &new);
    }
}

/// says whether the repository takes a password; blocks until restic ended
pub(crate) type Check = Arc<dyn Fn(&str) -> Result<(), RunError> + Send + Sync>;

/// what the keychain has of a repository
enum Lookup {
    Kept(Zeroizing<String>),
    None,
    /// the keychain can not be read: it may have one
    Unavailable,
}

/// the account of the new password of a repository (`PasswordStore::create`), apart from its kept one
fn new_of(account: &str) -> String {
    format!("{account}#new")
}

/// the password could not be kept, but its repository exists now
fn created(error: RunError) -> RunError {
    match error {
        RunError::PasswordNotStored { uncertain, .. } => RunError::PasswordNotStored {
            created: true,
            uncertain,
        },
        error => error,
    }
}

/// restic with the password, away from the async threads
async fn on_thread<T: Send + 'static>(
    password: &Zeroizing<String>,
    run: impl FnOnce(&str) -> Result<T, RunError> + Send + 'static,
) -> Result<T, RunError> {
    let password = password.clone();
    tokio::task::spawn_blocking(move || run(&password))
        .await
        .map_err(failed)?
}

/// the password of SAK_BACKUP_REPO_PASSWORD; none when it is not set or empty
pub(crate) fn env_password() -> Option<Zeroizing<String>> {
    std::env::var(PASSWORD_VARIABLE)
        .ok()
        .map(Zeroizing::new)
        .filter(|password| !password.is_empty())
}

/// what the keychain has of a repository that `forget` removes, as the page shows it
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeptState {
    Kept,
    None,
    /// the keychain can not be read: it may have a password
    Unavailable,
}

pub async fn kept(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
) -> Result<KeptState, RunError> {
    let account = crate::core::restic::base(sessions, repository_id)?.to_string();
    Ok(passwords.state(&account).await)
}

/// how the delete of a repository ended: it is gone either way
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedRepository {
    /// the keychain has nothing of it any more, checked
    pub password_forgotten: bool,
    /// where its password may still be, for a removal by hand
    pub keychain_entry: String,
}

/// a soft delete of a repository of the user with its backup plans (BACKUP-9), then of what the
/// keychain has of it: never before, a delete that fails must not cost the password. Refused while
/// anything else runs, also another sakbackup on the repository, e.g. `forget --prune`
pub async fn delete_repository(
    sessions: &SessionManager,
    runs: &Runs,
    passwords: &PasswordStore,
    repository_id: u64,
) -> Result<DeletedRepository, RunError> {
    let run = runs.begin()?;
    // none without a session, which the delete then says
    let account = crate::core::restic::base(sessions, repository_id)
        .map(|base| base.to_string())
        .unwrap_or_default();
    if !account.is_empty() {
        run.lock(&account)?;
    }
    crate::core::api::delete_repository(sessions, repository_id).await?;
    let forgotten = passwords.delete(&account).await;
    if let Err(error) = &forgotten {
        (passwords.report)(error);
    }
    Ok(DeletedRepository {
        password_forgotten: forgotten.is_ok(),
        keychain_entry: format!("{SERVICE}, {account}"),
    })
}

/// deletes what the keychain has of the repository, checked (`PasswordStore::delete`)
pub async fn forget(
    sessions: &SessionManager,
    passwords: &PasswordStore,
    repository_id: u64,
) -> Result<(), RunError> {
    let account = crate::core::restic::base(sessions, repository_id)?.to_string();
    passwords.delete(&account).await.map_err(failed)
}

/// the password a call gives: typed, or none for the one of SAK_BACKUP_REPO_PASSWORD or the kept
/// one; and whether a typed one is kept before restic does its work. No Debug, it holds the password
#[derive(Clone, Default)]
pub struct Given {
    pub typed: Option<Zeroizing<String>>,
    pub remember: bool,
}

/// where a password came from
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Typed,
    Environment,
    Kept,
}

/// the password of a repository and where it came from; no Debug, it holds the password
pub(crate) struct Chosen {
    pub password: Zeroizing<String>,
    pub source: Source,
}

/// what `choose` found
pub(crate) struct Choice {
    pub chosen: Option<Chosen>,
    /// the keychain was read, or it was not asked; else it may have a password
    pub readable: bool,
}

/// the password of a repository: the one typed, else the one of SAK_BACKUP_REPO_PASSWORD, else the
/// one kept in the keychain for it. For a repository that exists (`check`) also the new one left of
/// a creation that stopped, when restic takes it: it becomes the kept one first
pub(crate) async fn choose(
    passwords: &PasswordStore,
    account: &str,
    typed: Option<Zeroizing<String>>,
    check: Option<Check>,
) -> Result<Choice, RunError> {
    let given = match typed.filter(|password| !password.is_empty()) {
        Some(typed) => Some((typed, Source::Typed)),
        None => env_password().map(|password| (password, Source::Environment)),
    };
    let choice = |chosen: Option<(Zeroizing<String>, Source)>, readable| Choice {
        chosen: chosen.map(|(password, source)| Chosen { password, source }),
        readable,
    };
    if let Some((password, source)) = given {
        return Ok(choice(Some((password, source)), true));
    }
    match passwords.lookup(account).await {
        Lookup::Kept(password) => {
            passwords.drop_new(account, &password).await;
            return Ok(choice(Some((password, Source::Kept)), true));
        }
        Lookup::Unavailable => return Ok(choice(None, false)),
        Lookup::None => {}
    }
    let Some(check) = check else {
        return Ok(choice(None, true));
    };
    match passwords.lookup(&new_of(account)).await {
        Lookup::Kept(new) => match on_thread(&new, move |password| check(password)).await {
            Ok(()) => {
                passwords.keep(account, &new).await.map_err(created)?;
                Ok(choice(Some((new, Source::Kept)), true))
            }
            // it stays: only the user forgets it
            Err(RunError::WrongPassword) => Ok(choice(None, true)),
            Err(error) => Err(error),
        },
        Lookup::None => Ok(choice(None, true)),
        Lookup::Unavailable => Ok(choice(None, false)),
    }
}

/// runs restic with the password away from the async threads, the error of a refused password by
/// where it came from; a kept one restic refused stays kept. With `remember` a typed password is
/// checked with `check` and kept first: `run` starts only when that is done
pub(crate) async fn run_with<T: Send + 'static>(
    passwords: &PasswordStore,
    account: &str,
    chosen: Chosen,
    remember: bool,
    check: Check,
    run: impl FnOnce(&str) -> Result<T, RunError> + Send + 'static,
) -> Result<T, RunError> {
    let Chosen { password, source } = chosen;
    let typed = source == Source::Typed;
    if typed && remember {
        on_thread(&password, move |password| check(password)).await?;
        passwords.keep(account, &password).await?;
    }
    let result = on_thread(&password, run).await;
    if typed && !remember && result.is_ok() {
        // not to be remembered: the next use must not take it from a creation that stopped
        passwords.drop_new(account, &password).await;
    }
    result.map_err(|error| match (error, source) {
        (RunError::WrongPassword, Source::Environment) => RunError::WrongEnvironmentPassword,
        (RunError::WrongPassword, Source::Kept) => RunError::WrongKeptPassword,
        (error, _) => error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sak_desktop_shared::secrets::{Memory, SecretPlace};
    use std::sync::Mutex;

    const ACCOUNT: &str = "https://api.example.org/restic/7/";

    /// what happens, in its order: the keychain and restic write into the same list
    #[derive(Clone, Default)]
    struct Steps(Arc<Mutex<Vec<String>>>);

    impl Steps {
        fn add(&self, step: &str) {
            self.0.lock().unwrap().push(step.to_string());
        }

        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }

        /// the password restic takes is `right`
        fn check(&self, right: &'static str) -> Check {
            let steps = self.clone();
            Arc::new(move |password| {
                steps.add("check");
                if password == right {
                    Ok(())
                } else {
                    Err(RunError::WrongPassword)
                }
            })
        }

        fn run(
            &self,
            result: Result<(), RunError>,
        ) -> impl FnOnce(&str) -> Result<(), RunError> + Send + use<> {
            let steps = self.clone();
            move |_| {
                steps.add("run");
                result
            }
        }
    }

    /// a keychain that names its steps, `new` for the entry of a new password, and fails as told
    #[derive(Default)]
    struct Place {
        memory: Memory,
        steps: Steps,
        /// the step that fails, e.g. `write kept`, and whether it only says that it is done
        fault: Mutex<Option<(&'static str, bool)>>,
    }

    impl Place {
        fn step(&self, step: &str, account: &str) -> Result<bool, String> {
            let entry = if account.ends_with("#new") {
                "new"
            } else {
                "kept"
            };
            let step = format!("{step} {entry}");
            self.steps.add(&step);
            match *self.fault.lock().unwrap() {
                Some((fault, ignored)) if fault == step => {
                    if ignored {
                        Ok(false)
                    } else {
                        Err("locked".to_string())
                    }
                }
                _ => Ok(true),
            }
        }

        fn entry(&self, account: &str) -> Option<String> {
            self.memory.tokens.lock().unwrap().get(account).cloned()
        }

        fn with(entries: &[(&str, &str)]) -> Arc<Self> {
            let place = Place::default();
            for (account, password) in entries {
                let mut tokens = place.memory.tokens.lock().unwrap();
                tokens.insert(account.to_string(), password.to_string());
            }
            Arc::new(place)
        }

        fn fail(&self, step: &'static str, ignored: bool) {
            *self.fault.lock().unwrap() = Some((step, ignored));
        }

        fn works(&self) {
            *self.fault.lock().unwrap() = None;
        }
    }

    impl SecretPlace for Place {
        fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
            self.step("read", account)?;
            self.memory.read(account)
        }
        fn write(&self, account: &str, secret: &str) -> Result<(), String> {
            if self.step("write", account)? {
                self.memory.write(account, secret)?;
            }
            Ok(())
        }
        fn remove(&self, account: &str) -> Result<(), String> {
            if self.step("remove", account)? {
                self.memory.remove(account)?;
            }
            Ok(())
        }
    }

    fn store(place: &Arc<Place>) -> PasswordStore {
        // the error of the keychain never tells a password
        PasswordStore::new(Secrets::new(place.clone()), |error| {
            assert!(
                !error.contains("typed") && !error.contains("old"),
                "{error}"
            )
        })
    }

    fn secret(password: &str) -> Zeroizing<String> {
        Zeroizing::new(password.to_string())
    }

    fn chosen(password: &str, source: Source) -> Chosen {
        Chosen {
            password: secret(password),
            source,
        }
    }

    /// the password `choose` finds, and where
    async fn found(
        passwords: &PasswordStore,
        typed: Option<&str>,
        check: Option<Check>,
    ) -> Result<Option<(String, Source)>, RunError> {
        let choice = choose(passwords, ACCOUNT, typed.map(secret), check).await?;
        let found = choice.chosen;
        Ok(found.map(|chosen| (chosen.password.to_string(), chosen.source)))
    }

    fn not_stored(created: bool, uncertain: bool) -> RunError {
        RunError::PasswordNotStored { created, uncertain }
    }

    #[tokio::test]
    async fn a_password_is_the_typed_one_else_the_kept_one() {
        // the variable would win over a kept one; the tests run without it
        assert!(env_password().is_none());
        let passwords = store(&Place::with(&[(ACCOUNT, "old")]));
        assert_eq!(
            found(&passwords, Some("typed"), None).await,
            Ok(Some(("typed".to_string(), Source::Typed)))
        );
        for typed in [None, Some("")] {
            assert_eq!(
                found(&passwords, typed, None).await,
                Ok(Some(("old".to_string(), Source::Kept)))
            );
        }
        assert_eq!(found(&store(&Place::with(&[])), None, None).await, Ok(None));
    }

    #[tokio::test]
    async fn restic_starts_only_after_the_password_was_checked_kept_and_read_back() {
        for before in [vec![], vec![(ACCOUNT, "old")]] {
            let place = Place::with(&before);
            let steps = place.steps.clone();
            run_with(
                &store(&place),
                ACCOUNT,
                chosen("typed", Source::Typed),
                true,
                steps.check("typed"),
                steps.run(Ok(())),
            )
            .await
            .unwrap();
            assert_eq!(
                steps.take(),
                [
                    "check",
                    "read kept",
                    "write kept",
                    "read kept",
                    "read new",
                    "run"
                ]
            );
            assert_eq!(place.entry(ACCOUNT).as_deref(), Some("typed"));
        }
    }

    #[tokio::test]
    async fn a_password_that_is_not_kept_starts_nothing_and_leaves_the_one_before() {
        for before in [vec![], vec![(ACCOUNT, "old")]] {
            for (fault, ignored) in [
                ("read kept", false),
                ("write kept", false),
                ("write kept", true),
            ] {
                let place = Place::with(&before);
                place.fail(fault, ignored);
                let steps = place.steps.clone();
                let result = run_with(
                    &store(&place),
                    ACCOUNT,
                    chosen("typed", Source::Typed),
                    true,
                    steps.check("typed"),
                    steps.run(Ok(())),
                )
                .await;
                assert_eq!(result, Err(not_stored(false, false)), "{fault}");
                assert!(!steps.take().contains(&"run".to_string()), "{fault}");
                let left = before.first().map(|(_, password)| *password);
                assert_eq!(place.entry(ACCOUNT).as_deref(), left, "{fault}");
            }
        }
    }

    #[tokio::test]
    async fn a_wrong_password_is_never_kept_and_one_restic_took_stays_when_its_work_fails() {
        let place = Place::with(&[(ACCOUNT, "old")]);
        let steps = place.steps.clone();
        let run = |password, result| {
            let passwords = store(&place);
            let (check, run) = (steps.check("typed"), steps.run(result));
            async move {
                let chosen = chosen(password, Source::Typed);
                run_with(&passwords, ACCOUNT, chosen, true, check, run).await
            }
        };
        assert_eq!(run("wrong", Ok(())).await, Err(RunError::WrongPassword));
        assert_eq!(steps.take(), ["check"]);
        assert_eq!(place.entry(ACCOUNT).as_deref(), Some("old"));

        let failure = RunError::Failed {
            message: "no space".to_string(),
        };
        assert_eq!(run("typed", Err(failure.clone())).await, Err(failure));
        assert_eq!(place.entry(ACCOUNT).as_deref(), Some("typed"));
    }

    #[tokio::test]
    async fn only_a_typed_password_is_kept_and_only_when_asked() {
        for (source, remember, refused) in [
            (Source::Typed, false, RunError::WrongPassword),
            (
                Source::Environment,
                true,
                RunError::WrongEnvironmentPassword,
            ),
            (Source::Kept, true, RunError::WrongKeptPassword),
        ] {
            let place = Place::with(&[(ACCOUNT, "old")]);
            let steps = place.steps.clone();
            for (result, expected) in [
                (Ok(()), Ok(())),
                // told apart by where it came from; a kept one stays, it may be the only copy
                (Err(RunError::WrongPassword), Err(refused)),
            ] {
                let chosen = chosen("typed", source);
                let (check, run) = (steps.check("typed"), steps.run(result));
                let done = run_with(&store(&place), ACCOUNT, chosen, remember, check, run).await;
                assert_eq!(done, expected);
                let steps = steps.take();
                assert!(!steps.contains(&"check".to_string()));
                assert!(!steps.iter().any(|step| step.starts_with("write")));
            }
            assert_eq!(place.entry(ACCOUNT).as_deref(), Some("old"));
        }
    }

    /// creates the repository with the password `typed`; `init` says how it ends
    async fn create(
        place: &Arc<Place>,
        password: &str,
        cancelled: bool,
        init: Result<(), RunError>,
    ) -> Result<(), RunError> {
        let steps = place.steps.clone();
        let check = steps.check("typed");
        let init = move |_: &str| {
            steps.add("init");
            init
        };
        store(place)
            .create(ACCOUNT, &secret(password), || cancelled, init, check)
            .await
    }

    #[tokio::test]
    async fn a_repository_is_created_only_after_its_password_was_read_back() {
        let place = Place::with(&[]);
        assert_eq!(create(&place, "typed", false, Ok(())).await, Ok(()));
        assert_eq!(
            place.steps.take(),
            [
                "read kept",
                "read new",
                "read new",
                "write new",
                "read new",
                "init",
                "check",
                "read kept",
                "write kept",
                "read kept",
                "read new",
                "remove new",
                "read new",
            ]
        );
        assert_eq!(place.entry(ACCOUNT).as_deref(), Some("typed"));
        assert_eq!(place.entry(&new_of(ACCOUNT)), None);
    }

    #[tokio::test]
    async fn nothing_is_created_when_the_new_password_is_not_kept() {
        for (fault, ignored) in [
            ("read kept", false),
            ("read new", false),
            ("write new", false),
            ("write new", true),
        ] {
            let place = Place::with(&[]);
            place.fail(fault, ignored);
            let result = create(&place, "typed", false, Ok(())).await;
            assert_eq!(result, Err(not_stored(false, false)), "{fault}");
            assert!(!place.steps.take().contains(&"init".to_string()), "{fault}");
            assert_eq!(place.entry(ACCOUNT), None);
        }
    }

    #[tokio::test]
    async fn a_cancel_before_the_creation_leaves_nothing_but_what_was_there() {
        let place = Place::with(&[]);
        let result = create(&place, "typed", true, Ok(())).await;
        assert_eq!(result, Err(RunError::Cancelled));
        assert!(!place.steps.take().contains(&"init".to_string()));
        assert_eq!(place.entry(&new_of(ACCOUNT)), None);
        // the one of a creation before may be of a repository that exists
        let new = new_of(ACCOUNT);
        let place = Place::with(&[(new.as_str(), "typed")]);
        let result = create(&place, "typed", true, Ok(())).await;
        assert_eq!(result, Err(RunError::Cancelled));
        assert_eq!(place.entry(&new).as_deref(), Some("typed"));
    }

    #[tokio::test]
    async fn a_creation_that_stops_leaves_its_password_for_the_next_use() {
        let failure = || RunError::Failed {
            message: "no answer".to_string(),
        };
        let new = new_of(ACCOUNT);
        for (fault, init, expected) in [
            // restic failed, the repository may be there all the same
            (None, Err(failure()), failure()),
            (Some(("write kept", false)), Ok(()), not_stored(true, false)),
            (Some(("write kept", true)), Ok(()), not_stored(true, false)),
        ] {
            let place = Place::with(&[]);
            if let Some((step, ignored)) = fault {
                place.fail(step, ignored);
            }
            assert_eq!(create(&place, "typed", false, init).await, Err(expected));
            assert_eq!(place.entry(ACCOUNT), None);
            assert_eq!(place.entry(&new).as_deref(), Some("typed"));

            // the next start, the repository is not there: the new password does not count as a kept
            // one, so it is asked for and not said to be missing (BK-6); the same one goes on
            place.works();
            let passwords = store(&place);
            assert_eq!(found(&passwords, None, None).await, Ok(None));
            assert_eq!(passwords.check_new(ACCOUNT, &secret("typed")).await, Ok(()));
            // another one is refused, whether it is to be remembered or not
            let other = passwords.check_new(ACCOUNT, &secret("other")).await;
            assert_eq!(other, Err(RunError::OtherNewPassword));
            let other = create(&place, "other", false, Ok(())).await;
            assert_eq!(other, Err(RunError::OtherNewPassword));
            assert_eq!(place.entry(&new).as_deref(), Some("typed"));

            // it is there: restic takes the new password, which is the kept one from then on
            let check = place.steps.check("typed");
            assert_eq!(
                found(&passwords, None, Some(check)).await,
                Ok(Some(("typed".to_string(), Source::Kept)))
            );
            assert_eq!(place.entry(ACCOUNT).as_deref(), Some("typed"));
            assert_eq!(place.entry(&new), None);
        }
    }

    #[tokio::test]
    async fn a_new_password_restic_refuses_or_that_is_not_kept_then_stays() {
        let new = new_of(ACCOUNT);
        let place = Place::with(&[(new.as_str(), "typed")]);
        let passwords = store(&place);
        let refused = found(&passwords, None, Some(place.steps.check("another"))).await;
        assert_eq!(refused, Ok(None));
        assert_eq!(place.entry(&new).as_deref(), Some("typed"));
        assert_eq!(place.entry(ACCOUNT), None);

        place.fail("write kept", false);
        let failed = found(&passwords, None, Some(place.steps.check("typed"))).await;
        assert_eq!(failed, Err(not_stored(true, false)));
        assert_eq!(place.entry(&new).as_deref(), Some("typed"));
    }

    #[tokio::test]
    async fn what_is_left_of_a_creation_goes_once_it_is_not_needed() {
        let new = new_of(ACCOUNT);
        // its removal failed, the next use does it
        let place = Place::with(&[]);
        place.fail("remove new", true);
        assert_eq!(create(&place, "typed", false, Ok(())).await, Ok(()));
        assert_eq!(place.entry(ACCOUNT).as_deref(), Some("typed"));
        assert_eq!(place.entry(&new).as_deref(), Some("typed"));
        place.works();
        found(&store(&place), None, None).await.unwrap();
        assert_eq!(place.entry(&new), None);

        // the user does not want it remembered any more: gone after restic took it, not before
        for (result, left) in [
            (Err(RunError::WrongPassword), Some("typed")),
            (Ok(()), None),
        ] {
            let place = Place::with(&[(new.as_str(), "typed")]);
            let steps = place.steps.clone();
            let chosen = chosen("typed", Source::Typed);
            let (check, run) = (steps.check("typed"), steps.run(result));
            let _ = run_with(&store(&place), ACCOUNT, chosen, false, check, run).await;
            assert_eq!(place.entry(&new).as_deref(), left);
            assert_eq!(place.entry(ACCOUNT), None);
        }
    }

    #[tokio::test]
    async fn a_kept_password_stops_a_creation_and_an_unreadable_keychain_is_no_empty_one() {
        let place = Place::with(&[(ACCOUNT, "old")]);
        let result = create(&place, "typed", false, Ok(())).await;
        assert_eq!(result, Err(RunError::RepositoryMissing));
        assert_eq!(place.entry(ACCOUNT).as_deref(), Some("old"));

        place.fail("read kept", false);
        let choice = choose(&store(&place), ACCOUNT, None, None).await.unwrap();
        assert!(choice.chosen.is_none() && !choice.readable);
        place.works();
        let empty = store(&Place::with(&[]));
        let choice = choose(&empty, ACCOUNT, None, None).await.unwrap();
        assert!(choice.chosen.is_none() && choice.readable);
    }

    #[tokio::test]
    async fn a_password_that_is_not_gone_is_not_said_to_be_forgotten() {
        let new = new_of(ACCOUNT);
        for (fault, ignored) in [
            ("remove kept", false),
            ("remove kept", true),
            ("remove new", false),
            ("remove new", true),
        ] {
            let place = Place::with(&[(ACCOUNT, "old"), (new.as_str(), "typed")]);
            place.fail(fault, ignored);
            assert!(store(&place).delete(ACCOUNT).await.is_err(), "{fault}");
            // the other one is gone all the same
            let left = [place.entry(ACCOUNT), place.entry(&new)];
            assert_eq!(left.iter().flatten().count(), 1, "{fault}");
            place.works();
            assert_eq!(store(&place).delete(ACCOUNT).await, Ok(()));
            assert_eq!([place.entry(ACCOUNT), place.entry(&new)], [None, None]);
        }
    }

    /// an instance whose delete of the repository `id` answers `status`, and a session at it
    async fn instance(id: u64, status: u16) -> (wiremock::MockServer, SessionManager) {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        let known = serde_json::json!({ "api": format!("{}/api/v1", server.uri()) });
        let user = serde_json::json!({
            "username": "anna@example.org", "name": null, "expiresAt": null, "roles": ["user"]
        });
        for (verb, at, answer) in [
            (
                "GET",
                "/.well-known/sak.json".to_string(),
                ResponseTemplate::new(200).set_body_json(known),
            ),
            (
                "GET",
                "/api/v1/auth/who-am-i".to_string(),
                ResponseTemplate::new(200).set_body_json(user),
            ),
            (
                "DELETE",
                format!("/api/v1/restic/repositories/{id}"),
                ResponseTemplate::new(status),
            ),
        ] {
            Mock::given(method(verb))
                .and(path(at))
                .respond_with(answer)
                .mount(&server)
                .await;
        }
        let sessions = SessionManager::default();
        let address = sak_desktop_shared::address::Address::parse_with(&server.uri(), true);
        sessions
            .use_token(address.unwrap(), "token".to_string())
            .await
            .unwrap();
        (server, sessions)
    }

    #[tokio::test]
    async fn a_keychain_that_can_not_be_read_is_not_said_to_have_no_password() {
        let new = new_of(ACCOUNT);
        for (entries, fault, state) in [
            (vec![], None, KeptState::None),
            (vec![(ACCOUNT, "old")], None, KeptState::Kept),
            // the one of a creation that stopped can be forgotten too
            (vec![(new.as_str(), "typed")], None, KeptState::Kept),
            (vec![], Some("read kept"), KeptState::Unavailable),
            (vec![], Some("read new"), KeptState::Unavailable),
        ] {
            let place = Place::with(&entries);
            if let Some(fault) = fault {
                place.fail(fault, false);
            }
            assert_eq!(store(&place).state(ACCOUNT).await, state, "{fault:?}");
        }
        assert_eq!(serde_json::json!(KeptState::Unavailable), "unavailable");
    }

    /// the names the entries get, nothing else
    #[cfg(target_os = "linux")]
    #[derive(Default)]
    struct Names(Mutex<Vec<(String, String)>>);

    #[cfg(target_os = "linux")]
    impl SecretPlace for Names {
        fn read(&self, _: &str) -> Result<Option<Zeroizing<String>>, String> {
            panic!("a name reads nothing")
        }

        fn write(&self, _: &str, _: &str) -> Result<(), String> {
            panic!("a name writes nothing")
        }

        fn remove(&self, _: &str) -> Result<(), String> {
            panic!("a name removes nothing")
        }

        fn name(&self, account: &str, name: &str) {
            let named = (account.to_string(), name.to_string());
            self.0.lock().unwrap().push(named);
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_entry_is_named_by_its_instance_and_its_repository_only_to_remember_it() {
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        for (status, id, remember, named) in [
            (200, 7, true, true),
            (200, 7, false, false),
            // no such repository, no answer: the password is kept all the same
            (200, 8, true, false),
            (500, 7, true, false),
        ] {
            let server = MockServer::start().await;
            let get = |at: &str, answer: ResponseTemplate| {
                Mock::given(method("GET"))
                    .and(path(at.to_string()))
                    .respond_with(answer)
            };
            let ok = |json: serde_json::Value| ResponseTemplate::new(200).set_body_json(json);
            let api = serde_json::json!({ "api": format!("{}/api/v1", server.uri()) });
            get("/.well-known/sak.json", ok(api)).mount(&server).await;
            let user = serde_json::json!({
                "username": "anna", "name": null, "expiresAt": null, "roles": ["user"],
            });
            get("/api/v1/auth/who-am-i", ok(user)).mount(&server).await;
            let repositories = serde_json::json!({
                "items": [{ "id": 1, "name": "music" }, { "id": 7, "name": "photos" }],
                "pagination": { "offset": 0, "limit": 100, "total": 2 },
            });
            let answer = ResponseTemplate::new(status).set_body_json(repositories);
            get("/api/v1/restic/repositories", answer)
                .expect(u64::from(remember))
                .mount(&server)
                .await;
            let sessions = SessionManager::default();
            let address = sak_desktop_shared::address::Address::parse_with(&server.uri(), true);
            sessions
                .use_token(address.unwrap(), "token".to_string())
                .await
                .unwrap();
            let place = Arc::new(Names::default());
            let passwords = PasswordStore::new(Secrets::new(place.clone()), |_| {});

            name_entry(&sessions, &passwords, id, ACCOUNT, remember).await;

            let name = format!("SAK {} Restic backup photos", server.uri());
            let expected = match named {
                true => vec![
                    (ACCOUNT.to_string(), name.clone()),
                    (new_of(ACCOUNT), format!("{name} (new)")),
                ],
                false => vec![],
            };
            assert_eq!(*place.0.lock().unwrap(), expected, "{status} {id}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_password_of_a_repository_goes_after_the_repository_and_what_is_left_is_said() {
        for (status, fault, forgotten, left) in [
            (204, None, Some(true), None),
            (204, Some("remove kept"), Some(false), Some("old")),
            // not deleted: its password stays
            (500, None, None, Some("old")),
        ] {
            let (server, sessions) = instance(7, status).await;
            let account = format!("{}/restic/7/", server.uri());
            let place = Place::with(&[(account.as_str(), "old")]);
            if let Some(fault) = fault {
                place.fail(fault, false);
            }

            let deleted = delete_repository(&sessions, &Runs::default(), &store(&place), 7).await;

            let said = deleted.as_ref().ok();
            assert_eq!(said.map(|deleted| deleted.password_forgotten), forgotten);
            if let Some(deleted) = said {
                // an entry the user finds, without a secret
                assert!(deleted.keychain_entry.ends_with(&account));
                assert!(deleted.keychain_entry.starts_with(SERVICE));
            }
            assert_eq!(place.entry(&account).as_deref(), left);
        }
    }

    #[tokio::test]
    async fn a_repository_is_not_deleted_while_anything_runs_here_or_on_it_elsewhere() {
        let (server, sessions) = instance(8, 204).await;
        let account = format!("{}/restic/8/", server.uri());
        let place = Place::with(&[(account.as_str(), "old")]);
        let (runs, passwords) = (Runs::default(), store(&place));
        let deletes = async || {
            let requests = server.received_requests().await.unwrap();
            let deletes = requests
                .iter()
                .filter(|each| each.method.as_str() == "DELETE");
            deletes.count()
        };

        // a backup, a restore or the delete of a snapshot in this window
        let run = runs.begin().unwrap();
        let refused = delete_repository(&sessions, &runs, &passwords, 8).await;
        assert_eq!(refused, Err(RunError::Running));
        drop(run);
        // the command line of a timer, on this repository
        let elsewhere = Runs::default();
        let run = elsewhere.begin().unwrap();
        run.lock(&account).unwrap();
        let refused = delete_repository(&sessions, &runs, &passwords, 8).await;
        assert_eq!(refused, Err(RunError::RunningElsewhere));
        assert!(!runs.is_running(), "a refused one runs no more");
        assert_eq!(deletes().await, 0);
        assert_eq!(place.entry(&account).as_deref(), Some("old"));

        drop(run);
        let deleted = delete_repository(&sessions, &runs, &passwords, 8).await;
        assert!(deleted.unwrap().password_forgotten);
        assert_eq!(deletes().await, 1);
        assert!(!runs.is_running());
        let locks = format!("sakbackup-test-{}", std::process::id());
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(locks));
    }
}
