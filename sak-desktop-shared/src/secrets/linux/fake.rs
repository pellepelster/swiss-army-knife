//! a Secret Service with one locked entry, whose prompt ends only when the test answers it. On a
//! d-bus of its own: the last part of `mise run desktop:test:keychain`

use super::*;
use crate::secrets::{OPERATION_LIMIT, OnFailure, Secrets};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const SERVICE: &str = "/org/freedesktop/secrets";
const ITEM: &str = "/org/freedesktop/secrets/collection/login/1";
const PROMPT: &str = "/org/freedesktop/secrets/prompt/1";
const ACCOUNT: &str = "https://sak.example.org/";

type Secret = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

fn path(path: &'static str) -> OwnedObjectPath {
    ObjectPath::from_static_str(path).unwrap().into()
}

struct Service;

#[zbus::interface(name = "org.freedesktop.Secret.Service")]
impl Service {
    fn open_session(&self, _algorithm: &str, _input: Value<'_>) -> (OwnedValue, OwnedObjectPath) {
        // a public key: nothing here reads a secret
        let key = Value::from(vec![2u8; 128]).try_to_owned().unwrap();
        (key, path("/org/freedesktop/secrets/session/1"))
    }

    fn search_items(
        &self,
        _attributes: HashMap<String, String>,
    ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
        (Vec::new(), vec![path(ITEM)])
    }

    fn unlock(&self, _objects: Vec<OwnedObjectPath>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
        (Vec::new(), path(PROMPT))
    }
}

/// how often the prompt was shown
struct Prompt(Arc<AtomicUsize>);

#[zbus::interface(name = "org.freedesktop.Secret.Prompt")]
impl Prompt {
    fn prompt(&self, _window: &str) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }

    fn dismiss(&self) {}

    #[zbus(signal)]
    async fn completed(
        emitter: &SignalEmitter<'_>,
        dismissed: bool,
        result: Value<'_>,
    ) -> zbus::Result<()>;
}

/// how many secrets the entry was given
struct Entry(Arc<AtomicUsize>);

#[zbus::interface(name = "org.freedesktop.Secret.Item")]
impl Entry {
    fn set_secret(&self, _secret: Secret) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
#[ignore = "needs a d-bus of its own, run by mise run desktop:test:keychain"]
async fn fake_a_prompt_that_is_answered_too_late_writes_nothing() {
    assert_eq!(
        std::env::var("SAK_TEST_KEYCHAIN").as_deref(),
        Ok("fake"),
        "only in mise run desktop:test:keychain"
    );
    let keychain = Arc::new(Keychain::new("io.pelle.sak.test", "address"));
    let read = || {
        let keychain = keychain.clone();
        tokio::task::spawn_blocking(move || keychain.read(ACCOUNT))
    };
    // a d-bus without a keychain
    assert_eq!(read().await.unwrap(), Err(NO_KEYCHAIN.to_string()));

    let (prompts, secrets_given) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let service = zbus::connection::Builder::session()
        .unwrap()
        .serve_at(SERVICE, Service)
        .unwrap()
        .serve_at(PROMPT, Prompt(prompts.clone()))
        .unwrap()
        .serve_at(ITEM, Entry(secrets_given.clone()))
        .unwrap()
        .name("org.freedesktop.secrets")
        .unwrap()
        .build()
        .await
        .unwrap();
    let answer = async || {
        let emitter = SignalEmitter::new(&service, PROMPT).unwrap();
        Prompt::completed(&emitter, false, Value::from(""))
            .await
            .unwrap();
    };
    let write = || {
        let keychain = keychain.clone();
        tokio::task::spawn_blocking(move || keychain.write(ACCOUNT, "secret"))
    };

    // answered in time: the entry gets the secret
    let written = write();
    while prompts.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    answer().await;
    assert_eq!(written.await.unwrap(), Ok(()));
    assert_eq!(secrets_given.load(Ordering::SeqCst), 1);

    // too late: it gets none, not even once the keychain is unlocked
    let began = Instant::now();
    assert_eq!(write().await.unwrap(), Err(NO_ANSWER.to_string()));
    assert!(began.elapsed() >= PROMPT_LIMIT);
    assert_eq!(prompts.load(Ordering::SeqCst), 2);
    answer().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(secrets_given.load(Ordering::SeqCst), 1);

    // a sign-in that can neither write nor undo ends in the time of one operation
    let began = Instant::now();
    let secrets = Secrets::new(keychain);
    let token = Zeroizing::new("token".to_string());
    let stored = secrets.store(ACCOUNT, token, OnFailure::Remove).await;
    let after = began.elapsed();
    assert!(
        matches!(&stored, Err(crate::secrets::StoreError::Uncertain(cause)) if cause.contains(NO_ANSWER)),
        "{stored:?}"
    );
    assert!(after >= OPERATION_LIMIT, "{after:?}");
    assert!(
        after < PROMPT_LIMIT * 3 - Duration::from_secs(1),
        "{after:?}"
    );
    answer().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(secrets_given.load(Ordering::SeqCst), 1);
}
