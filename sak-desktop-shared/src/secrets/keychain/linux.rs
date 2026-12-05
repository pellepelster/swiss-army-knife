//! the keychain of linux: an entry of the Secret Service (GNOME Keyring, KWallet, KeePassXC) is found
//! by its attributes, the service and the account. Its label is only what the user sees

use super::{Keychain, NO_KEYCHAIN, SecretPlace, time_left};
use secret_service::{EncryptionType, Error, Item, SecretService};
use std::collections::HashMap;
use std::time::Duration;
use zeroize::Zeroizing;

const CONTENT_TYPE: &str = "application/octet-stream";

/// how long the Secret Service gets for a step that does not ask the user; d-bus may start it first
const STEP_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 30 });
/// and for one that may ask the user for the password of the keychain. Without someone who can answer
/// (ssh, a timer) no prompt ever ends
const PROMPT_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 120 });

const NO_ANSWER: &str = "the keychain did not answer";

/// what d-bus answers when no program has the Secret Service and it can start none
const NO_SERVICE: &str = "org.freedesktop.DBus.Error.ServiceUnknown";

fn text(error: Error) -> String {
    let said = error.to_string();
    match error {
        Error::Unavailable => NO_KEYCHAIN.to_string(),
        _ if said.contains(NO_SERVICE) => NO_KEYCHAIN.to_string(),
        _ => said,
    }
}

/// `step`, at most for `limit` and the time its operation has left. After that it is dropped, and the
/// steps after it never start: a keychain that is unlocked later gets no secret that counts as not
/// kept. Only a call already sent can still be done
async fn limited<T>(
    limit: Duration,
    step: impl Future<Output = Result<T, Error>>,
) -> Result<T, String> {
    match tokio::time::timeout(time_left(limit), step).await {
        Ok(done) => done.map_err(text),
        Err(_) => Err(NO_ANSWER.to_string()),
    }
}

/// runs `operation` on this thread, one for blocking work (`Secrets::blocking`)
fn run<T>(operation: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(|error| error.to_string())?
        .block_on(operation)
}

// a new connection for each operation, so a secret is never read back from the one that wrote it
async fn connect() -> Result<SecretService<'static>, String> {
    limited(STEP_LIMIT, SecretService::connect(EncryptionType::Dh)).await
}

impl Keychain {
    fn attributes<'a>(&'a self, account: &'a str) -> HashMap<&'a str, &'a str> {
        HashMap::from([
            ("service", self.service.as_str()),
            (self.attribute, account),
        ])
    }

    /// the label of a new entry; without a name of its own its account and its service
    fn label(&self, account: &str) -> String {
        let names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        names
            .get(account)
            .cloned()
            .unwrap_or_else(|| format!("keyring:{account}@{}", self.service))
    }

    /// the entry of the account, unlocked; none when there is none. Two entries are an error: either
    /// can be the right one
    async fn find<'a>(
        &self,
        service: &'a SecretService<'a>,
        account: &str,
    ) -> Result<Option<Item<'a>>, String> {
        let found = limited(STEP_LIMIT, service.search_items(self.attributes(account))).await?;
        if !found.locked.is_empty() {
            let locked: Vec<&Item> = found.locked.iter().collect();
            limited(PROMPT_LIMIT, service.unlock_all(&locked)).await?;
        }
        let mut items = found.unlocked.into_iter().chain(found.locked);
        match (items.next(), items.next()) {
            (item, None) => Ok(item),
            (_, Some(_)) => Err("the keychain has more than one entry of it".to_string()),
        }
    }
}

impl SecretPlace for Keychain {
    fn read(&self, account: &str) -> Result<Option<Zeroizing<String>>, String> {
        run(async {
            let service = connect().await?;
            let Some(item) = self.find(&service, account).await? else {
                return Ok(None);
            };
            let secret = Zeroizing::new(limited(STEP_LIMIT, item.get_secret()).await?);
            let secret = std::str::from_utf8(&secret).map_err(|_| "the secret is no text")?;
            Ok(Some(Zeroizing::new(secret.to_string())))
        })
    }

    fn write(&self, account: &str, secret: &str) -> Result<(), String> {
        run(async {
            let service = connect().await?;
            let secret = secret.as_bytes();
            if let Some(item) = self.find(&service, account).await? {
                return limited(STEP_LIMIT, item.set_secret(secret, CONTENT_TYPE)).await;
            }
            let collection = limited(STEP_LIMIT, service.get_default_collection()).await?;
            if limited(STEP_LIMIT, collection.is_locked()).await? {
                limited(PROMPT_LIMIT, collection.unlock()).await?;
            }
            let (label, attributes) = (self.label(account), self.attributes(account));
            let create = collection.create_item(&label, attributes, secret, true, CONTENT_TYPE);
            limited(PROMPT_LIMIT, create).await.map(|_| ())
        })
    }

    fn remove(&self, account: &str) -> Result<(), String> {
        run(async {
            let service = connect().await?;
            match self.find(&service, account).await? {
                Some(item) => limited(PROMPT_LIMIT, item.delete()).await,
                None => Ok(()),
            }
        })
    }

    fn name(&self, account: &str, name: &str) {
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        names.insert(account.to_string(), name.to_string());
    }
}

#[cfg(test)]
mod fake;

/// With a Secret Service of their own: `mise run desktop:test:keychain` starts it, with a d-bus and
/// directories of its own. Never with the keychain of this computer, so they check for it first
#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::keychain::{LAST_LIMIT, OPERATION_LIMIT, OnFailure, Secrets, StoreError};

    /// not the one of a sign-in: the attribute is the one `Keychain::new` gets
    const ATTRIBUTE: &str = "repository";
    use std::sync::Arc;
    use std::time::Instant;

    const SERVICE: &str = "io.pelle.sak.test";
    const ADDRESS: &str = "https://sak.example.org/";

    fn isolated() {
        assert_eq!(
            std::env::var("SAK_TEST_KEYCHAIN").as_deref(),
            Ok("isolated"),
            "only in mise run desktop:test:keychain"
        );
    }

    /// the label and the attributes of each entry of the service
    async fn entries(service_name: &str) -> Vec<(String, HashMap<String, String>)> {
        let service = connect().await.unwrap();
        let found = service
            .search_items(HashMap::from([("service", service_name)]))
            .await
            .unwrap();
        let mut entries = Vec::new();
        for item in &found.unlocked {
            let label = item.get_label().await.unwrap();
            entries.push((label, item.get_attributes().await.unwrap()));
        }
        entries.sort_by(|one, other| one.0.cmp(&other.0));
        entries
    }

    #[tokio::test]
    #[ignore = "needs a Secret Service of its own, run by mise run desktop:test:keychain"]
    async fn keychain_an_entry_has_its_name_and_its_address_and_keeps_its_name() {
        isolated();
        let service_name = format!("{SERVICE}.name");
        let secrets = Secrets::new(Arc::new(Keychain::new(&service_name, ATTRIBUTE)));
        let store = |account: &'static str, secret: &str| {
            let (secrets, secret) = (secrets.clone(), Zeroizing::new(secret.to_string()));
            async move { secrets.store(account, secret, OnFailure::Restore).await }
        };
        secrets.name(ADDRESS, "SAK https://sak.example.org Restic backup photos");
        for secret in ["first", "second"] {
            assert_eq!(store(ADDRESS, secret).await, Ok(()));
            let read = secrets.read(ADDRESS).await.unwrap().unwrap();
            assert_eq!(read.as_str(), secret);
            let all = entries(&service_name).await;
            assert_eq!(all.len(), 1, "{all:?}");
            assert_eq!(all[0].0, "SAK https://sak.example.org Restic backup photos");
            assert_eq!(all[0].1[ATTRIBUTE], ADDRESS);
            for other in ["username", "address"] {
                assert!(!all[0].1.contains_key(other), "{all:?}");
            }
            // another name is for a new entry only
            secrets.name(ADDRESS, "another name");
        }
        // without a name of its own
        assert_eq!(store("https://other.example.org/", "third").await, Ok(()));
        let all = entries(&service_name).await;
        let label = format!("keyring:https://other.example.org/@{service_name}");
        assert!(all.iter().any(|entry| entry.0 == label), "{all:?}");

        for account in [ADDRESS, "https://other.example.org/"] {
            assert_eq!(secrets.remove(account).await, Ok(()));
            assert_eq!(secrets.read(account).await, Ok(None));
        }
        assert_eq!(secrets.remove(ADDRESS).await, Ok(()));
        assert!(entries(&service_name).await.is_empty());
    }

    #[tokio::test]
    #[ignore = "needs a Secret Service of its own, run by mise run desktop:test:keychain"]
    async fn keychain_two_entries_of_an_account_are_an_error_and_stay() {
        isolated();
        let service_name = format!("{SERVICE}.two");
        for label in ["one", "two"] {
            let service = connect().await.unwrap();
            let collection = service.get_default_collection().await.unwrap();
            let attributes = HashMap::from([
                ("service", service_name.as_str()),
                (ATTRIBUTE, ADDRESS),
                ("copy", label),
            ]);
            collection
                .create_item(label, attributes, label.as_bytes(), false, CONTENT_TYPE)
                .await
                .unwrap();
        }
        let secrets = Secrets::new(Arc::new(Keychain::new(&service_name, ATTRIBUTE)));
        let error = secrets.read(ADDRESS).await.unwrap_err();
        assert!(error.contains("more than one"), "{error}");
        let secret = Zeroizing::new("new".to_string());
        let stored = secrets.store(ADDRESS, secret, OnFailure::Restore).await;
        assert!(stored.is_err());
        assert!(secrets.remove(ADDRESS).await.is_err());
        assert_eq!(entries(&service_name).await.len(), 2);
    }

    /// the isolated keychain stopped, until this goes
    struct Frozen(String);

    impl Frozen {
        fn new() -> Self {
            isolated();
            let process = std::env::var("SAK_TEST_KEYCHAIN_PROCESS").unwrap();
            let frozen = Frozen(process);
            frozen.signal("-STOP");
            frozen
        }

        fn signal(&self, signal: &str) {
            let sent = std::process::Command::new("kill")
                .args([signal, &self.0])
                .status();
            assert!(sent.unwrap().success());
        }
    }

    impl Drop for Frozen {
        fn drop(&mut self) {
            self.signal("-CONT");
        }
    }

    #[tokio::test]
    #[ignore = "needs a Secret Service of its own, run by mise run desktop:test:keychain"]
    async fn keychain_one_that_does_not_answer_holds_up_nothing_and_gets_nothing_late() {
        isolated();
        let service_name = format!("{SERVICE}.frozen");
        let secrets = Secrets::new(Arc::new(Keychain::new(&service_name, ATTRIBUTE)));
        let store = |secret: &str, on_failure| {
            let (secrets, secret) = (secrets.clone(), Zeroizing::new(secret.to_string()));
            async move { secrets.store(ADDRESS, secret, on_failure).await }
        };
        assert_eq!(store("first", OnFailure::Restore).await, Ok(()));

        let frozen = Frozen::new();
        let began = Instant::now();
        let read = secrets.read(ADDRESS).await;
        let restore = store("late", OnFailure::Restore).await;
        let read_and_restore = began.elapsed();
        // the one of a sign-in, which also tries to undo its write
        let began = Instant::now();
        let sign_in = store("late", OnFailure::Remove).await;
        let sign_in_after = began.elapsed();
        let removed = secrets.remove(ADDRESS).await;
        drop(frozen);

        let no_answer = NO_ANSWER.to_string();
        assert_eq!(read, Err(no_answer.clone()));
        assert_eq!(restore, Err(StoreError::NotStored(no_answer.clone())));
        assert!(
            matches!(sign_in, Err(StoreError::Uncertain(_))),
            "{sign_in:?}"
        );
        assert_eq!(removed, Err(no_answer));
        assert!(read_and_restore < STEP_LIMIT * 3, "{read_and_restore:?}");
        let limit = OPERATION_LIMIT + LAST_LIMIT * 2;
        assert!(sign_in_after < limit, "{sign_in_after:?}");
        // it answers again, and nothing comes late
        tokio::time::sleep(Duration::from_secs(1)).await;
        let read = secrets.read(ADDRESS).await;
        assert_eq!(read, Ok(Some(Zeroizing::new("first".to_string()))));
        assert_eq!(secrets.remove(ADDRESS).await, Ok(()));
    }
}
