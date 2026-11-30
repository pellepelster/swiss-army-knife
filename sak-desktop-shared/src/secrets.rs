//! where a desktop app keeps a secret: a session token of a SAK instance (SECURITY-4), a password of
//! a repository of sakbackup (BACKUP-3). Every secret goes through `write_checked`: it counts as
//! kept only when it was read back and is the same. `Secrets` does it for the keychain of the
//! system, one entry per account, and leaves what was there when it fails

#[cfg(target_os = "linux")]
mod linux;

use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// how long a change of an entry waits for the one of another process
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// how long an operation of `Secrets` gets for all its steps together, with its wait for another one
/// and, after a failure, the undo: each step alone could wait for a prompt
const OPERATION_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 120 });
/// what a step gets when that time is over, so the undo is still tried
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const LAST_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });

thread_local! {
    /// when the time of the operation that runs on this thread is over
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// how long a step that may take `limit` gets in the operation of this thread. Only linux can end a
/// step that waits: the calls of the other keychains can not be cancelled
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn time_left(limit: Duration) -> Duration {
    match DEADLINE.get() {
        Some(deadline) => {
            let left = deadline.saturating_duration_since(Instant::now());
            limit.min(left.max(LAST_LIMIT))
        }
        None => limit,
    }
}

/// runs `operation` on this thread with a new `OPERATION_LIMIT`
fn with_deadline<T>(operation: impl FnOnce() -> T) -> T {
    /// the threads are used again, also after a panic
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            DEADLINE.set(None);
        }
    }
    DEADLINE.set(Some(Instant::now() + OPERATION_LIMIT));
    let _reset = Reset;
    operation()
}

/// the error of a place on a computer that has none: nothing can be kept there
pub const NO_KEYCHAIN: &str = "no keychain";

/// where secrets are, by their account. `Secrets` is the way to change one: these operations check
/// nothing
pub trait SecretPlace: Send + Sync {
    /// the secret of the account, none when there is none; an error when that is not known
    fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String>;
    fn write(&self, account: &str, secret: &str) -> Result<(), String>;
    /// removes the secret, also when there is none
    fn remove(&self, account: &str) -> Result<(), String>;
    /// what the user sees an entry as that a `write` makes from now on, where a place has such a
    /// name. One that is there keeps its name
    fn name(&self, _account: &str, _name: &str) {}
}

/// the attribute of linux with the account of a session token, the SAK address (`Keychain::new`)
pub const ADDRESS: &str = "address";

/// the keychain of the system: the Secret Service on linux (linux.rs), the Keychain on macOS, the
/// Credential Manager on windows. An entry is the service (e.g. the identifier of the app) and an
/// account: the address of an instance for a session token, or what else an app keeps (sakbackup:
/// the passwords of its repositories)
pub struct Keychain {
    service: String,
    /// what linux calls the account of an entry; the others have a fixed name for it
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    attribute: &'static str,
    /// the names of new entries by their account (`SecretPlace::name`), only linux has some: on
    /// windows the name is what an entry is found by
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    names: Mutex<HashMap<String, String>>,
}

impl Keychain {
    /// the entries of `service`, whose account linux has as `attribute`. Both find an entry: with
    /// another one it is not found any more
    pub fn new(service: &str, attribute: &'static str) -> Self {
        Keychain {
            service: service.to_string(),
            attribute,
            names: Mutex::default(),
        }
    }

    // a new one for each operation, so a secret is never read back from the one that wrote it
    #[cfg(not(target_os = "linux"))]
    fn entry(&self, account: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, account).map_err(|error| error.to_string())
    }
}

#[cfg(not(target_os = "linux"))]
impl SecretPlace for Keychain {
    fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        match self.entry(account)?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn write(&self, account: &str, secret: &str) -> Result<(), String> {
        self.entry(account)?
            .set_password(secret)
            .map_err(|error| error.to_string())
    }

    fn remove(&self, account: &str) -> Result<(), String> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// whether two secrets are the same, in constant time for secrets of the same length (SEC-36)
pub fn same(one: &[u8], other: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    one.ct_eq(other).into()
}

/// the one way a secret is kept, wherever it goes: `write`, then `read_back`, which must give
/// `secret`. What was there before is up to the caller
pub fn write_checked(
    secret: &[u8],
    write: impl FnOnce() -> Result<(), String>,
    read_back: impl FnOnce() -> Result<Option<Zeroizing<Vec<u8>>>, String>,
) -> Result<(), String> {
    write()?;
    match read_back()? {
        Some(read) if same(&read, secret) => Ok(()),
        Some(_) => Err("another secret was read back than the one written".to_string()),
        None => Err("the secret written was not there when read back".to_string()),
    }
}

/// what is in an entry after a secret could not be kept in it
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnFailure {
    /// what was there before: it may be the only copy of a password
    Restore,
    /// nothing: the token of a sign-in before would sign in the user of that one
    Remove,
}

/// why a secret is not kept; the text is the cause, never the secret
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// the entry is as `OnFailure` says, checked
    NotStored(String),
    /// what the entry has now is not known
    Uncertain(String),
}

impl StoreError {
    pub fn cause(&self) -> &str {
        match self {
            StoreError::NotStored(cause) | StoreError::Uncertain(cause) => cause,
        }
    }
}

/// the secrets in a place, changed only with a check. The operations run away from the async
/// threads, as the Secret Service may wait for d-bus
#[derive(Clone)]
pub struct Secrets {
    place: Arc<dyn SecretPlace>,
    /// one change at a time in this process
    changing: Arc<Mutex<()>>,
    /// the directory of the lock files, for one change of an entry at a time among the processes
    locks: Option<PathBuf>,
}

impl Secrets {
    pub fn new(place: Arc<dyn SecretPlace>) -> Self {
        Secrets {
            place,
            changing: Arc::default(),
            locks: None,
        }
    }

    /// the sign-ins of the app of `identifier`, for its window and its command line
    pub fn of_sessions(identifier: &str) -> Self {
        Secrets::new(Arc::new(Keychain::new(identifier, ADDRESS)))
            .with_locks(crate::cli::config_dir(identifier).join("locks"))
    }

    /// also one change of an entry at a time among the processes of the user, by a file in `locks`
    pub fn with_locks(self, locks: PathBuf) -> Self {
        Secrets {
            locks: Some(locks),
            ..self
        }
    }

    /// what the user sees a new entry of the account as (`SecretPlace::name`)
    pub fn name(&self, account: &str, name: &str) {
        self.place.name(account, name);
    }

    /// the secret of the account, none when there is none; an error when that is not known
    pub async fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        self.blocking(account, |secrets, account| secrets.place.read(account))
            .await?
    }

    /// keeps the secret: written, read back and compared. With `OnFailure::Restore` an entry that
    /// can not be read is never written
    pub async fn store(
        &self,
        account: &str,
        secret: Zeroizing<String>,
        on_failure: OnFailure,
    ) -> Result<(), StoreError> {
        self.blocking(account, move |secrets, account| {
            let _lock = secrets.lock(account).map_err(StoreError::NotStored)?;
            store(secrets.place.as_ref(), account, &secret, on_failure)
        })
        .await
        .map_err(StoreError::Uncertain)?
    }

    /// removes the secret, also when there is none, and checks that it is gone
    pub async fn remove(&self, account: &str) -> Result<(), String> {
        self.blocking(account, |secrets, account| {
            let _lock = secrets.lock(account)?;
            remove(secrets.place.as_ref(), account)
        })
        .await?
    }

    /// removes the secret when it is `secret`, checked as `remove`, with no other change in between
    pub async fn remove_if(&self, account: &str, secret: Zeroizing<String>) -> Result<(), String> {
        self.blocking(account, move |secrets, account| {
            let _lock = secrets.lock(account)?;
            match secrets.place.read(account)? {
                Some(there) if same(there.as_bytes(), secret.as_bytes()) => {
                    remove(secrets.place.as_ref(), account)
                }
                _ => Ok(()),
            }
        })
        .await?
    }

    async fn blocking<T: Send + 'static>(
        &self,
        account: &str,
        operation: impl FnOnce(&Secrets, &str) -> T + Send + 'static,
    ) -> Result<T, String> {
        let (secrets, account) = (self.clone(), account.to_string());
        tokio::task::spawn_blocking(move || with_deadline(|| operation(&secrets, &account)))
            .await
            .map_err(|error| error.to_string())
    }

    /// held during a change of the entry
    fn lock(&self, account: &str) -> Result<Lock<'_>, String> {
        // a change that panicked left its entry as it is, which the next one reads first
        let changing = self
            .changing
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(dir) = &self.locks else {
            return Ok(Lock {
                _file: None,
                _changing: changing,
            });
        };
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        // a hash: the name of the file tells no address
        let name = crate::encoding::hex(&Sha256::digest(account.as_bytes()));
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("secret-{name}.lock")))
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + LOCK_WAIT;
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(Lock {
                        _file: Some(file),
                        _changing: changing,
                    });
                }
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(std::fs::TryLockError::WouldBlock) => {
                    return Err("another process changes the secret".to_string());
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(error.to_string()),
            }
        }
    }
}

struct Lock<'a> {
    _file: Option<std::fs::File>,
    _changing: std::sync::MutexGuard<'a, ()>,
}

fn write_to(place: &dyn SecretPlace, account: &str, secret: &str) -> Result<(), String> {
    write_checked(
        secret.as_bytes(),
        || place.write(account, secret),
        || {
            let read = place.read(account)?;
            Ok(read.map(|read| Zeroizing::new(read.as_bytes().to_vec())))
        },
    )
}

fn remove(place: &dyn SecretPlace, account: &str) -> Result<(), String> {
    place.remove(account)?;
    match place.read(account)? {
        None => Ok(()),
        Some(_) => Err("the secret removed is still there".to_string()),
    }
}

fn store(
    place: &dyn SecretPlace,
    account: &str,
    secret: &str,
    on_failure: OnFailure,
) -> Result<(), StoreError> {
    let before = match on_failure {
        OnFailure::Restore => place.read(account).map_err(StoreError::NotStored)?,
        OnFailure::Remove => None,
    };
    if let Some(before) = &before
        && same(before.as_bytes(), secret.as_bytes())
    {
        return Ok(());
    }
    let Err(cause) = write_to(place, account, secret) else {
        return Ok(());
    };
    let undone = match (&before, place.read(account)) {
        // the write changed nothing: not written again, that could fail half way
        (Some(before), Ok(Some(now))) if same(before.as_bytes(), now.as_bytes()) => Ok(()),
        (None, Ok(None)) => Ok(()),
        (Some(before), _) => write_to(place, account, before),
        (None, _) => remove(place, account),
    };
    Err(match undone {
        Ok(()) => StoreError::NotStored(cause),
        Err(undo) => StoreError::Uncertain(format!("{cause}; not undone: {undo}")),
    })
}

/// the secrets in memory, for the tests of the apps too; `failing` makes every operation fail like a
/// missing keychain
#[derive(Default)]
pub struct Memory {
    pub tokens: Mutex<HashMap<String, String>>,
    /// the names of new entries (`SecretPlace::name`)
    pub names: Mutex<HashMap<String, String>>,
    pub failing: bool,
}

impl SecretPlace for Memory {
    fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        self.fails()?;
        let tokens = self.tokens.lock().unwrap();
        Ok(tokens.get(account).cloned().map(Zeroizing::new))
    }

    fn write(&self, account: &str, secret: &str) -> Result<(), String> {
        self.fails()?;
        let mut tokens = self.tokens.lock().unwrap();
        tokens.insert(account.to_string(), secret.to_string());
        Ok(())
    }

    fn remove(&self, account: &str) -> Result<(), String> {
        self.fails()?;
        self.tokens.lock().unwrap().remove(account);
        Ok(())
    }

    fn name(&self, account: &str, name: &str) {
        let mut names = self.names.lock().unwrap();
        names.insert(account.to_string(), name.to_string());
    }
}

impl Memory {
    fn fails(&self) -> Result<(), String> {
        if self.failing {
            Err(NO_KEYCHAIN.to_string())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCOUNT: &str = "https://sak.example.org/";

    /// what an operation does instead of its work
    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        Error,
        /// answers that it is done and does nothing
        Ignored,
        /// writes another secret, or answers one
        Wrong,
        /// does its work and answers an error
        DoneButError,
    }

    /// one entry whose operations fail one after the other as `faults` says, by the first letter
    /// of the operation (r, w, d); without a fault left they work
    struct Faulty {
        entry: Mutex<Option<String>>,
        faults: Mutex<Vec<(char, Fault)>>,
        calls: Mutex<String>,
    }

    impl Faulty {
        fn new(entry: Option<&str>, faults: &[(char, Fault)]) -> Arc<Self> {
            Arc::new(Faulty {
                entry: Mutex::new(entry.map(String::from)),
                faults: Mutex::new(faults.to_vec()),
                calls: Mutex::default(),
            })
        }

        fn fault(&self, operation: char) -> Fault {
            self.calls.lock().unwrap().push(operation);
            let mut faults = self.faults.lock().unwrap();
            match faults.iter().position(|(of, _)| *of == operation) {
                Some(at) => faults.remove(at).1,
                None => Fault::None,
            }
        }

        fn entry(&self) -> Option<String> {
            self.entry.lock().unwrap().clone()
        }

        fn calls(&self) -> String {
            self.calls.lock().unwrap().clone()
        }
    }

    impl SecretPlace for Faulty {
        fn read(&self, _: &str) -> Result<Option<Zeroizing<String>>, String> {
            match self.fault('r') {
                Fault::None => Ok(self.entry().map(Zeroizing::new)),
                Fault::Wrong => Ok(Some(Zeroizing::new("something else".to_string()))),
                Fault::Ignored => Ok(None),
                Fault::Error | Fault::DoneButError => Err("locked".to_string()),
            }
        }

        fn write(&self, _: &str, secret: &str) -> Result<(), String> {
            let fault = self.fault('w');
            match fault {
                Fault::None | Fault::DoneButError => {
                    *self.entry.lock().unwrap() = Some(secret.to_string())
                }
                Fault::Wrong => *self.entry.lock().unwrap() = Some("cut".to_string()),
                Fault::Error | Fault::Ignored => {}
            }
            match fault {
                Fault::Error | Fault::DoneButError => Err("full".to_string()),
                _ => Ok(()),
            }
        }

        fn remove(&self, _: &str) -> Result<(), String> {
            let fault = self.fault('d');
            if matches!(fault, Fault::None | Fault::DoneButError) {
                *self.entry.lock().unwrap() = None;
            }
            match fault {
                Fault::Error | Fault::DoneButError => Err("denied".to_string()),
                _ => Ok(()),
            }
        }
    }

    async fn stored(place: &Arc<Faulty>, on_failure: OnFailure) -> Result<(), StoreError> {
        let secret = Zeroizing::new("new secret".to_string());
        let secrets = Secrets::new(place.clone());
        secrets.store(ACCOUNT, secret, on_failure).await
    }

    #[test]
    fn the_steps_of_an_operation_share_its_time_and_the_last_ones_get_a_little() {
        let long = OPERATION_LIMIT * 10;
        assert_eq!(time_left(long), long);
        with_deadline(|| {
            assert!(time_left(long) <= OPERATION_LIMIT);
            assert!(time_left(long) > OPERATION_LIMIT - Duration::from_secs(1));
            assert_eq!(time_left(LAST_LIMIT / 2), LAST_LIMIT / 2);
            DEADLINE.set(Some(Instant::now()));
            assert_eq!(time_left(long), LAST_LIMIT);
        });
        // the thread is used again
        assert_eq!(time_left(long), long);
        assert!(
            std::panic::catch_unwind(|| with_deadline(|| panic!("a failed operation"))).is_err()
        );
        assert_eq!(time_left(long), long);
    }

    #[tokio::test]
    async fn a_secret_is_kept_once_it_was_read_back() {
        for before in [None, Some("old secret")] {
            let place = Faulty::new(before, &[]);
            assert_eq!(stored(&place, OnFailure::Restore).await, Ok(()));
            assert_eq!(place.entry().as_deref(), Some("new secret"));
            // read, written, read back
            assert_eq!(place.calls(), "rwr");
        }
        // the one that is there already is not written again
        let place = Faulty::new(Some("new secret"), &[]);
        assert_eq!(stored(&place, OnFailure::Restore).await, Ok(()));
        assert_eq!(place.calls(), "r");
    }

    #[tokio::test]
    async fn an_entry_that_can_not_be_read_is_never_written() {
        let place = Faulty::new(Some("old secret"), &[('r', Fault::Error)]);
        assert!(matches!(
            stored(&place, OnFailure::Restore).await,
            Err(StoreError::NotStored(_))
        ));
        assert_eq!(place.entry().as_deref(), Some("old secret"));
        assert_eq!(place.calls(), "r");
    }

    #[tokio::test]
    async fn a_secret_that_is_not_kept_leaves_what_was_there() {
        let read_back = |fault| vec![('r', Fault::None), ('r', fault)];
        for before in [None, Some("old secret")] {
            for faults in [
                vec![('w', Fault::Error)],
                vec![('w', Fault::Ignored)],
                vec![('w', Fault::Wrong)],
                vec![('w', Fault::DoneButError)],
                read_back(Fault::Error),
                read_back(Fault::Wrong),
                read_back(Fault::Ignored),
            ] {
                let place = Faulty::new(before, &faults);
                let result = stored(&place, OnFailure::Restore).await;
                let Err(StoreError::NotStored(cause)) = result else {
                    panic!("{result:?} {}", place.calls());
                };
                assert_eq!(place.entry().as_deref(), before);
                assert!(!cause.contains("secret\""), "{cause}");
                assert!(!cause.contains("new secret") && !cause.contains("old secret"));
            }
        }
    }

    #[tokio::test]
    async fn what_can_not_be_undone_is_uncertain() {
        // written wrong, and the old one can not be written again
        let place = Faulty::new(
            Some("old secret"),
            &[('w', Fault::Wrong), ('w', Fault::Error)],
        );
        let result = stored(&place, OnFailure::Restore).await;
        assert!(matches!(&result, Err(StoreError::Uncertain(_))));
        let cause = result.unwrap_err().cause().to_string();
        assert!(cause.contains("not undone: full"), "{cause}");
        assert!(!cause.contains("old secret"), "{cause}");
        // written wrong where there was none, and it can not be removed, or only says it is
        for fault in [Fault::Error, Fault::Ignored] {
            let place = Faulty::new(None, &[('w', Fault::Wrong), ('d', fault)]);
            assert!(matches!(
                stored(&place, OnFailure::Restore).await,
                Err(StoreError::Uncertain(_))
            ));
        }
    }

    #[tokio::test]
    async fn a_token_that_is_not_kept_never_brings_back_the_one_before() {
        for fault in [
            Fault::Error,
            Fault::Ignored,
            Fault::Wrong,
            Fault::DoneButError,
        ] {
            let place = Faulty::new(Some("token of another user"), &[('w', fault)]);
            assert!(matches!(
                stored(&place, OnFailure::Remove).await,
                Err(StoreError::NotStored(_))
            ));
            assert_eq!(place.entry(), None);
        }
    }

    #[tokio::test]
    async fn a_secret_is_removed_once_it_is_gone() {
        for (faults, gone) in [
            (vec![], true),
            (vec![('d', Fault::Error)], false),
            (vec![('d', Fault::Ignored)], false),
            // not known whether it is gone
            (vec![('r', Fault::Error)], false),
        ] {
            let place = Faulty::new(Some("secret"), &faults);
            let removed = Secrets::new(place.clone()).remove(ACCOUNT).await;
            assert_eq!(removed.is_ok(), gone, "{removed:?}");
        }
        // also when there is none
        let none = Secrets::new(Faulty::new(None, &[]));
        assert_eq!(none.remove(ACCOUNT).await, Ok(()));
    }

    #[tokio::test]
    async fn a_secret_is_removed_only_when_it_is_the_one_meant() {
        for (meant, left) in [("secret", None), ("another", Some("secret"))] {
            let place = Faulty::new(Some("secret"), &[]);
            let meant = Zeroizing::new(meant.to_string());
            let secrets = Secrets::new(place.clone());
            assert_eq!(secrets.remove_if(ACCOUNT, meant).await, Ok(()));
            assert_eq!(place.entry().as_deref(), left);
        }
    }

    #[tokio::test]
    async fn one_process_changes_an_entry_at_a_time() {
        let locks = std::env::temp_dir().join(format!(
            "sak-secret-locks-{}-{}",
            std::process::id(),
            crate::encoding::random_hex::<8>().unwrap()
        ));
        let place = Faulty::new(None, &[]);
        // another process: the files are opened on their own, as by a process of its own
        let other = Secrets::new(place.clone()).with_locks(locks.clone());
        let held = other.lock(ACCOUNT).unwrap();
        let waiting = tokio::spawn({
            let secrets = Secrets::new(place.clone()).with_locks(locks.clone());
            async move {
                let secret = Zeroizing::new("new secret".to_string());
                secrets.store(ACCOUNT, secret, OnFailure::Restore).await
            }
        });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(place.calls(), "");
        drop(held);
        assert_eq!(waiting.await.unwrap(), Ok(()));
        assert_eq!(place.entry().as_deref(), Some("new secret"));
        // the name of a lock file tells no address
        for file in std::fs::read_dir(&locks).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            assert!(!name.contains("example"), "{name}");
        }
        let _ = std::fs::remove_dir_all(&locks);
    }

    /// the keychain of this computer: a random secret is kept, read back and removed. Only on
    /// request, it may ask to unlock the keychain:
    /// `cargo test the_keychain_of_this_computer -- --ignored`
    #[tokio::test]
    #[ignore = "changes the keychain of this computer"]
    async fn the_keychain_of_this_computer_keeps_a_secret() {
        let random = || crate::encoding::random_hex::<16>().unwrap();
        let account = format!("test-{}", random());
        let keychain = || Secrets::new(Arc::new(Keychain::new("io.pelle.sak.test", ADDRESS)));
        let mut kept = Vec::new();
        // the second one replaces the first
        for _ in 0..2 {
            let secret = Zeroizing::new(random());
            kept.push(
                keychain()
                    .store(&account, secret.clone(), OnFailure::Restore)
                    .await
                    .map(|()| secret),
            );
        }
        let read = keychain().read(&account).await;
        // removed whatever happened
        let removed = keychain().remove(&account).await;
        assert!(kept.iter().all(Result::is_ok));
        assert_eq!(read.unwrap().as_ref(), kept[1].as_ref().ok());
        assert_eq!(removed, Ok(()));
        assert_eq!(keychain().read(&account).await, Ok(None));
    }
}
