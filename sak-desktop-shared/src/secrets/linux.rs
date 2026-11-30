//! the keychain of linux: an entry of the Secret Service (GNOME Keyring, KWallet, KeePassXC) is found
//! by its attributes, the service and the account. Its label is only what the user sees

use super::{Keychain, SecretPlace};
use secret_service::blocking::{Item, SecretService};
use secret_service::{EncryptionType, Error};
use std::collections::HashMap;
use zeroize::Zeroizing;

const CONTENT_TYPE: &str = "application/octet-stream";

fn text(error: Error) -> String {
    error.to_string()
}

// a new connection for each operation, so a secret is never read back from the one that wrote it
fn connect() -> Result<SecretService<'static>, String> {
    SecretService::connect(EncryptionType::Dh).map_err(text)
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
    fn find<'a>(
        &self,
        service: &'a SecretService<'a>,
        account: &str,
    ) -> Result<Option<Item<'a>>, String> {
        let found = service
            .search_items(self.attributes(account))
            .map_err(text)?;
        if !found.locked.is_empty() {
            let locked: Vec<&Item> = found.locked.iter().collect();
            service.unlock_all(&locked).map_err(text)?;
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
        let service = connect()?;
        let Some(item) = self.find(&service, account)? else {
            return Ok(None);
        };
        let secret = Zeroizing::new(item.get_secret().map_err(text)?);
        let secret = std::str::from_utf8(&secret).map_err(|_| "the secret is no text")?;
        Ok(Some(Zeroizing::new(secret.to_string())))
    }

    fn write(&self, account: &str, secret: &str) -> Result<(), String> {
        let service = connect()?;
        if let Some(item) = self.find(&service, account)? {
            return item
                .set_secret(secret.as_bytes(), CONTENT_TYPE)
                .map_err(text);
        }
        let collection = service.get_default_collection().map_err(text)?;
        if collection.is_locked().map_err(text)? {
            collection.unlock().map_err(text)?;
        }
        collection
            .create_item(
                &self.label(account),
                self.attributes(account),
                secret.as_bytes(),
                true,
                CONTENT_TYPE,
            )
            .map(|_| ())
            .map_err(text)
    }

    fn remove(&self, account: &str) -> Result<(), String> {
        let service = connect()?;
        match self.find(&service, account)? {
            Some(item) => item.delete().map_err(text),
            None => Ok(()),
        }
    }

    fn name(&self, account: &str, name: &str) {
        let mut names = self.names.lock().unwrap_or_else(|e| e.into_inner());
        names.insert(account.to_string(), name.to_string());
    }
}

/// With a Secret Service of their own: `mise run desktop:test:keychain` starts it, with a d-bus and
/// directories of its own. Never with the keychain of this computer, so they check for it first
#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{OnFailure, Secrets};

    /// not the one of a sign-in: the attribute is the one `Keychain::new` gets
    const ATTRIBUTE: &str = "repository";
    use std::sync::Arc;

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
    fn entries(service_name: &str) -> Vec<(String, HashMap<String, String>)> {
        let service = connect().unwrap();
        let found = service
            .search_items(HashMap::from([("service", service_name)]))
            .unwrap();
        let items = found.unlocked.iter();
        let mut entries: Vec<_> = items
            .map(|item| (item.get_label().unwrap(), item.get_attributes().unwrap()))
            .collect();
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
            let all = entries(&service_name);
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
        let all = entries(&service_name);
        let label = format!("keyring:https://other.example.org/@{service_name}");
        assert!(all.iter().any(|entry| entry.0 == label), "{all:?}");

        for account in [ADDRESS, "https://other.example.org/"] {
            assert_eq!(secrets.remove(account).await, Ok(()));
            assert_eq!(secrets.read(account).await, Ok(None));
        }
        assert_eq!(secrets.remove(ADDRESS).await, Ok(()));
        assert!(entries(&service_name).is_empty());
    }

    #[tokio::test]
    #[ignore = "needs a Secret Service of its own, run by mise run desktop:test:keychain"]
    async fn keychain_two_entries_of_an_account_are_an_error_and_stay() {
        isolated();
        let service_name = format!("{SERVICE}.two");
        for label in ["one", "two"] {
            let service = connect().unwrap();
            let collection = service.get_default_collection().unwrap();
            let attributes = HashMap::from([
                ("service", service_name.as_str()),
                (ATTRIBUTE, ADDRESS),
                ("copy", label),
            ]);
            collection
                .create_item(label, attributes, label.as_bytes(), false, CONTENT_TYPE)
                .unwrap();
        }
        let secrets = Secrets::new(Arc::new(Keychain::new(&service_name, ATTRIBUTE)));
        let error = secrets.read(ADDRESS).await.unwrap_err();
        assert!(error.contains("more than one"), "{error}");
        let secret = Zeroizing::new("new".to_string());
        let stored = secrets.store(ADDRESS, secret, OnFailure::Restore).await;
        assert!(stored.is_err());
        assert!(secrets.remove(ADDRESS).await.is_err());
        assert_eq!(entries(&service_name).len(), 2);
    }
}
