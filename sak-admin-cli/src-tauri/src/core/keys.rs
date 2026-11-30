//! everything a deployment derives from its name and password: the ssh client and host keys, the
//! password hash label, the api key, the backup key and the admin password hash. The same values on
//! every machine, so sakadmin keeps no key; what it keeps (`local`) is encrypted with values derived
//! here.
//!
//! One strong argon2id (`MASTER_PARAMS`) gives the master key; hkdf-sha256 expands each value from
//! it with a purpose of its own, so no value gives away another. Whoever reads the project (the
//! label, the public keys) must compute the argon2id for every guess. The admin password hash is
//! the exception: the backend checks a typed password against it, so it is an argon2id of the
//! password itself

use crate::core::encoding::hex;
use argon2::{Algorithm, Argon2, Params, Version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{SigningKey, VerifyingKey};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use unicode_normalization::UnicodeNormalization;
use zeroize::{Zeroize, Zeroizing};

/// the argon2id of the master key: 256 MiB, 3 passes, one lane; about half a second
const MASTER_PARAMS: (u32, u32, u32) = (256 * 1024, 3, 1);

/// the argon2id of the admin password hash: 64 MiB, 3 passes, one lane. Less than the master key,
/// because the backend computes it on a small server for every password login
const ADMIN_PASSWORD_PARAMS: (u32, u32, u32) = (64 * 1024, 3, 1);

/// what the salts and purposes start with; a new version changes every value
const VERSION: &str = "sak.pelle.io/v2";

fn argon2((memory, passes, lanes): (u32, u32, u32)) -> Result<Argon2<'static>, String> {
    let params = Params::new(memory, passes, lanes, None).map_err(|e| e.to_string())?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// the password as nfc, so the same characters give the same bytes on every system; wiped on drop
fn normalized(password: &str) -> Zeroizing<String> {
    Zeroizing::new(password.nfc().collect())
}

/// the master keys this process derived, by the name and a sha-256 of the password, so the
/// argon2id runs once for all values of a deployment
#[allow(clippy::type_complexity)]
static MASTER_KEYS: Mutex<Vec<(String, [u8; 32], [u8; 32])>> = Mutex::new(Vec::new());

/// the names of the deployments an argon2id ran for, for the tests that count the runs
#[cfg(test)]
static DERIVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// the most master keys kept; the oldest goes first
const MASTER_KEYS_KEPT: usize = 16;

fn master_key(name: &str, password: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let password = normalized(password);
    let id: [u8; 32] = Sha256::digest(Zeroizing::new(format!(
        "{VERSION}/master-key-id/{name}\0{}",
        password.as_str()
    )))
    .into();
    if let Some(key) = kept_master_key(name, &id) {
        return Ok(key);
    }
    derive_alone(|| {
        // the one before may have derived it
        if let Some(key) = kept_master_key(name, &id) {
            return Ok(key);
        }
        #[cfg(test)]
        if let Ok(mut derived) = DERIVED.lock() {
            derived.push(name.to_string());
        }
        let mut key = Zeroizing::new([0u8; 32]);
        argon2(MASTER_PARAMS)?
            .hash_password_into(
                password.as_bytes(),
                format!("{VERSION}/master-key/{name}").as_bytes(),
                key.as_mut(),
            )
            .map_err(|e| e.to_string())?;
        if let Ok(mut keys) = MASTER_KEYS.lock() {
            if keys.len() >= MASTER_KEYS_KEPT {
                keys.remove(0).2.zeroize();
            }
            keys.push((name.to_string(), id, *key));
        }
        Ok(key)
    })
}

fn kept_master_key(name: &str, id: &[u8; 32]) -> Option<Zeroizing<[u8; 32]>> {
    let keys = MASTER_KEYS.lock().ok()?;
    keys.iter()
        .find(|(n, i, _)| n == name && i == id)
        .map(|(.., key)| Zeroizing::new(*key))
}

/// held while an argon2id runs. Not the lock of the kept keys, they are there meanwhile
static DERIVING: Mutex<()> = Mutex::new(());

/// how many argon2id run now, and the most that ran at the same time, for the tests
#[cfg(test)]
static AT_ONCE: Mutex<(usize, usize)> = Mutex::new((0, 0));

/// one argon2id at a time in this process, so they take 256 MiB together however many passwords
/// are checked; the async tasks beside it go on. One that panicked keeps none from running
fn derive_alone<T>(derive: impl FnOnce() -> T) -> T {
    crate::core::runtime::blocking(|| {
        let _alone = DERIVING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        #[cfg(test)]
        {
            let mut at_once = AT_ONCE.lock().unwrap();
            at_once.0 += 1;
            at_once.1 = at_once.1.max(at_once.0);
        }
        let derived = derive();
        #[cfg(test)]
        {
            AT_ONCE.lock().unwrap().0 -= 1;
        }
        derived
    })
}

/// `N` bytes of the master key for `purpose`, wiped when they go (SEC-24)
fn expand<const N: usize>(
    name: &str,
    password: &str,
    purpose: &str,
) -> Result<Zeroizing<[u8; N]>, String> {
    let master = master_key(name, password)?;
    let mut out = Zeroizing::new([0u8; N]);
    Hkdf::<Sha256>::from_prk(master.as_ref())
        .map_err(|e| e.to_string())?
        .expand(
            format!("{VERSION}/{purpose}/{name}").as_bytes(),
            out.as_mut(),
        )
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// an ed25519 ssh key derived from the master key: the client key the server is created with,
/// or the host key the server identifies itself with
#[derive(Clone)]
pub struct DerivedKey {
    key: SigningKey,
    comment: String,
}

impl DerivedKey {
    /// `ssh-ed25519 <base64> <comment>`
    pub fn public_key(&self) -> String {
        encode_public_key(&self.key.verifying_key(), &self.comment)
    }

    /// the private key as openssh writes it, unencrypted; wiped when it goes
    pub fn private_key(&self) -> Zeroizing<String> {
        encode_private_key(&self.key, &self.comment)
    }
}

fn derive(name: &str, password: &str, purpose: &str, comment: &str) -> Result<DerivedKey, String> {
    Ok(DerivedKey {
        key: SigningKey::from_bytes(&*expand::<32>(name, password, purpose)?),
        comment: comment.to_string(),
    })
}

/// the client key of a deployment: the server is created with its public half, sakadmin logs in
/// with its private half through an ssh-agent (`core::provision`)
pub fn derive_key(name: &str, password: &str) -> Result<DerivedKey, String> {
    derive(name, password, "client-key", &format!("sak-{name}"))
}

/// `ssh-ed25519 <base64> sak-<name>`
pub fn derive_public_key(name: &str, password: &str) -> Result<String, String> {
    Ok(derive_key(name, password)?.public_key())
}

/// the host key of the server: cloud-init installs it, so sakadmin verifies the first connection
pub fn derive_host_key(name: &str, password: &str) -> Result<DerivedKey, String> {
    derive(name, password, "host-key", &format!("sak-{name}-host"))
}

/// the label sak.pelle.io/password-hash on every resource of the deployment: 30 bytes of the
/// master key as hex, short enough for one label value. sakadmin checks a password against it
pub fn password_hash(name: &str, password: &str) -> Result<String, String> {
    Ok(hex(&*expand::<30>(name, password, "password-hash")?))
}

/// the ed25519 key sakadmin signs its requests to the admin api with (`config::signed_text`). The
/// backend knows only its public half, so no request carries a secret. No Debug
pub struct ApiKey(SigningKey);

impl ApiKey {
    /// the public half, 32 bytes as base64, as the configuration of the backend holds it
    pub fn public_key(&self) -> String {
        STANDARD.encode(self.0.verifying_key().as_bytes())
    }

    /// the ed25519 signature of `message`, its 64 bytes as base64
    pub fn sign(&self, message: &[u8]) -> String {
        use ed25519_dalek::Signer;
        STANDARD.encode(self.0.sign(message).to_bytes())
    }
}

pub fn api_key(name: &str, password: &str) -> Result<ApiKey, String> {
    Ok(ApiKey(SigningKey::from_bytes(&*expand::<32>(
        name, password, "api-key",
    )?)))
}

/// an age x25519 key: the server encrypts a backup to its `recipient`, only sakadmin decrypts. No
/// Debug
pub struct BackupKey(age::x25519::Identity);

impl BackupKey {
    /// the public half, `age1…`, as `age -r` takes it
    pub fn recipient(&self) -> String {
        self.0.to_public().to_string()
    }

    /// what decrypts a backup
    pub fn identity(&self) -> &age::x25519::Identity {
        &self.0
    }
}

/// the backup key of a deployment: 32 bytes of the master key as an age identity
/// (`AGE-SECRET-KEY-1…`, bech32)
pub fn backup_key(name: &str, password: &str) -> Result<BackupKey, String> {
    let secret = expand::<32>(name, password, "backup")?;
    age_identity(&secret)
}

/// the age identity of 32 secret bytes (`AGE-SECRET-KEY-1…`, bech32); the texts it is made of are
/// wiped when they go (SEC-24), the identity wipes itself
fn age_identity(secret: &[u8; 32]) -> Result<BackupKey, String> {
    use std::str::FromStr;
    let hrp = bech32::Hrp::parse("age-secret-key-").map_err(|e| e.to_string())?;
    let encoded =
        Zeroizing::new(bech32::encode::<bech32::Bech32>(hrp, secret).map_err(|e| e.to_string())?);
    let upper = Zeroizing::new(encoded.to_uppercase());
    age::x25519::Identity::from_str(&upper)
        .map(BackupKey)
        .map_err(|e| e.to_string())
}

/// the key of the settings sakadmin keeps on this machine (`local`): a purpose of its own, so it
/// opens no backup and a backup key opens no settings
pub fn local_settings_key(name: &str, password: &str) -> Result<BackupKey, String> {
    let secret = expand::<32>(name, password, "local-settings")?;
    age_identity(&secret)
}

/// the hash the backend checks a password login against, argon2id as a phc string. The salt
/// comes from the name, so every deploy gives the same hash and the backend configuration stays
pub fn admin_password_hash(name: &str, password: &str) -> Result<String, String> {
    use argon2::PasswordHasher;
    // 16 bytes of salt, the recommended length
    let digest = Sha256::digest(format!("{VERSION}/admin-password/{name}"));
    let argon2 = argon2(ADMIN_PASSWORD_PARAMS)?;
    let password = normalized(password);
    derive_alone(|| {
        argon2
            .hash_password_with_salt(password.as_bytes(), &digest[..16])
            .map(|hash| hash.to_string())
            .map_err(|e| e.to_string())
    })
}

/// the lowest zxcvbn score (0 to 4) of a new password: 3 needs at least 10^8 guesses
const MIN_PASSWORD_SCORE: u8 = 3;

/// what zxcvbn suggests when a new password is too easy to guess, none otherwise. The name of
/// the deployment counts as known
pub fn weak_password(name: &str, password: &str) -> Option<String> {
    let estimate = zxcvbn::zxcvbn(password, &[name, "sak", "pelle"]);
    (u8::from(estimate.score()) < MIN_PASSWORD_SCORE).then(|| {
        estimate
            .feedback()
            .and_then(|feedback| feedback.suggestions().first().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

/// the openssh form of a public key, `ssh-ed25519 <base64 blob> <comment>`
pub fn encode_public_key(key: &VerifyingKey, comment: &str) -> String {
    format!(
        "ssh-ed25519 {} {comment}",
        STANDARD.encode(public_blob(key))
    )
}

// a string of the ssh wire format: its length, then its bytes
fn put(buffer: &mut Vec<u8>, bytes: &[u8]) {
    buffer.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buffer.extend_from_slice(bytes);
}

fn public_blob(key: &VerifyingKey) -> Vec<u8> {
    let mut blob = Vec::new();
    put(&mut blob, b"ssh-ed25519");
    put(&mut blob, key.as_bytes());
    blob
}

/// the openssh private key format (PROTOCOL.key of openssh), unencrypted: the magic, no cipher
/// and no kdf, one key, its public blob, then the private section with the check values, the key,
/// the comment and the padding
///
/// Every buffer with the key is wiped (SEC-24), and has the room for all of it from the start: one
/// that grows leaves a copy behind that nothing wipes
fn encode_private_key(key: &SigningKey, comment: &str) -> Zeroizing<String> {
    const LINE: usize = 70;
    // more than what is around the comment, and around the private section
    const ROOM: usize = 256;
    let public = key.verifying_key();
    // the two check values must only be equal; a derived key has nothing to hide with them
    let check = 0x5a5a_5a5au32.to_be_bytes();
    let mut private = Zeroizing::new(Vec::with_capacity(ROOM + comment.len()));
    let room = private.capacity();
    private.extend_from_slice(&check);
    private.extend_from_slice(&check);
    put(&mut private, b"ssh-ed25519");
    put(&mut private, public.as_bytes());
    // the private half, then the public one
    put(&mut private, &*Zeroizing::new(key.to_keypair_bytes()));
    put(&mut private, comment.as_bytes());
    let mut padding = 1u8;
    while private.len() % 8 != 0 {
        private.push(padding);
        padding += 1;
    }
    debug_assert_eq!(private.capacity(), room);

    let mut blob = Zeroizing::new(Vec::with_capacity(ROOM + private.len()));
    let room = blob.capacity();
    blob.extend_from_slice(b"openssh-key-v1\0");
    put(&mut blob, b"none");
    put(&mut blob, b"none");
    put(&mut blob, b"");
    blob.extend_from_slice(&1u32.to_be_bytes());
    put(&mut blob, &public_blob(&public));
    put(&mut blob, &private);
    debug_assert_eq!(blob.capacity(), room);

    let encoded = Zeroizing::new(STANDARD.encode(&*blob));
    let lines = encoded.len().div_ceil(LINE);
    let mut text = Zeroizing::new(String::with_capacity(ROOM + encoded.len() + lines));
    let room = text.capacity();
    text.push_str("-----BEGIN OPENSSH PRIVATE KEY-----\n");
    for line in encoded.as_bytes().chunks(LINE) {
        text.push_str(std::str::from_utf8(line).unwrap_or_default());
        text.push('\n');
    }
    text.push_str("-----END OPENSSH PRIVATE KEY-----\n");
    debug_assert_eq!(text.capacity(), room);
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_name_and_password_give_the_same_key() {
        let key = derive_public_key("alpha", "a password of sixteen").unwrap();

        assert_eq!(
            derive_public_key("alpha", "a password of sixteen").unwrap(),
            key
        );
        assert!(key.starts_with("ssh-ed25519 "));
        assert!(key.ends_with(" sak-alpha"));
    }

    #[test]
    fn the_private_key_is_an_openssh_key() {
        let private = derive_key("alpha", "a password of sixteen")
            .unwrap()
            .private_key();
        assert!(private.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----\n"));
        assert!(private.ends_with("-----END OPENSSH PRIVATE KEY-----\n"));
    }

    #[test]
    fn the_host_key_differs_from_the_client_key() {
        let client = derive_key("alpha", "a password of sixteen").unwrap();
        let host = derive_host_key("alpha", "a password of sixteen").unwrap();
        assert_ne!(client.public_key(), host.public_key());
        assert!(host.public_key().ends_with(" sak-alpha-host"));
        assert_eq!(
            derive_host_key("alpha", "a password of sixteen")
                .unwrap()
                .public_key(),
            host.public_key()
        );
    }

    #[test]
    fn the_password_hash_fits_one_label_and_tells_names_apart() {
        let hash = password_hash("alpha", "a password of sixteen").unwrap();

        assert_eq!(hash.len(), 60);
        assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            password_hash("alpha", "a password of sixteen").unwrap(),
            hash
        );
        assert_ne!(
            password_hash("beta", "a password of sixteen").unwrap(),
            hash
        );
        assert_ne!(
            password_hash("alpha", "another password here").unwrap(),
            hash
        );
    }

    #[test]
    fn the_api_key_is_its_own_and_the_server_gets_its_public_half() {
        let (name, password) = ("alpha", "a password of sixteen");
        let key = api_key(name, password).unwrap();
        // the same on every machine, 32 bytes as base64
        assert_eq!(
            key.public_key(),
            api_key(name, password).unwrap().public_key()
        );
        assert_eq!(STANDARD.decode(key.public_key()).unwrap().len(), 32);
        // another name or password, another key
        assert_ne!(
            key.public_key(),
            api_key("beta", password).unwrap().public_key()
        );
        assert_ne!(
            key.public_key(),
            api_key(name, "another password here").unwrap().public_key()
        );
        // a signature the public half verifies, of 64 bytes
        use ed25519_dalek::Verifier;
        let signature = STANDARD.decode(key.sign(b"message")).unwrap();
        let signature = ed25519_dalek::Signature::from_slice(&signature).unwrap();
        assert!(key.0.verifying_key().verify(b"message", &signature).is_ok());
        assert!(key.0.verifying_key().verify(b"other", &signature).is_err());
    }

    /// the public half of the api key of `alpha` with `a password of sixteen`: the same constant
    /// is in the tests of the backend (`ApiSignatureTest`), which checks the signature of
    /// `SIGNATURE_VECTOR` in core/config.rs against it
    pub const API_PUBLIC_KEY_VECTOR: &str = "zQsVaUWSE58kHpvnSflQK13SMb1VdS23SZ9PAf7DvGQ=";

    /// a change of a salt, a parameter or an encoding changes these values and locks every
    /// deployment out of its servers, its labels and its api. The values are pinned, so such a
    /// change fails here
    #[test]
    fn the_derived_values_are_pinned() {
        let (name, password) = ("alpha", "a password of sixteen");
        assert_eq!(
            api_key(name, password).unwrap().public_key(),
            API_PUBLIC_KEY_VECTOR
        );
        assert_eq!(
            password_hash(name, password).unwrap(),
            "f626bbc390d38eadf6ee6576b4a717f76e323180e1c88656fede1d6265d0"
        );
        assert_eq!(
            derive_public_key(name, password).unwrap(),
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIBiDxOhcFnVmeF0YFh/GLVuXgpwr90d5my8JgIIHY8Lv sak-alpha"
        );
        assert_eq!(
            derive_host_key(name, password).unwrap().public_key(),
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIEzpXNtaORpHCLULOXhT2P1xI/Rfz5sO8QWnF8s60izX sak-alpha-host"
        );
    }

    /// the api key, the seeds of both ssh keys and the password hash come from the same master
    /// key, each with a purpose of its own, so no value gives away another
    #[test]
    fn the_api_key_shares_no_bytes_with_the_ssh_keys_or_the_hash() {
        let (name, password) = ("alpha", "a password of sixteen");
        let token = api_key(name, password).unwrap().0.to_bytes();
        let client = derive_key(name, password).unwrap().key.to_bytes();
        let host = derive_host_key(name, password).unwrap().key.to_bytes();
        let hash: Vec<u8> = (0..30)
            .map(|index| {
                let hex = password_hash(name, password).unwrap();
                u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).unwrap()
            })
            .collect();
        for other in [&client[..], &host[..], &hash[..]] {
            assert_ne!(&token[..other.len()], other);
            // not even a run of 8 bytes in common
            assert!(
                !token
                    .windows(8)
                    .any(|window| other.windows(8).any(|part| part == window))
            );
        }
    }

    /// the backup key is an age identity of its own: the same for the same name and password,
    /// and its recipient is what `age-keygen -y` gives for it (checked with age 1.3.1)
    #[test]
    fn the_backup_key_is_a_stable_age_identity() {
        use age::secrecy::ExposeSecret;
        let key = backup_key("alpha", "a password of sixteen").unwrap();
        assert_eq!(key.recipient(), BACKUP_RECIPIENT_VECTOR);
        assert!(
            key.identity()
                .to_string()
                .expose_secret()
                .starts_with("AGE-SECRET-KEY-1")
        );
        assert_ne!(
            backup_key("beta", "a password of sixteen")
                .unwrap()
                .recipient(),
            key.recipient()
        );
        let client = derive_key("alpha", "a password of sixteen").unwrap();
        let secret = key.identity().to_string();
        assert!(
            !secret
                .expose_secret()
                .contains(&STANDARD.encode(client.key.to_bytes()))
        );
    }

    /// the recipient of the backup key of `alpha` with `a password of sixteen`
    const BACKUP_RECIPIENT_VECTOR: &str =
        "age1f5ztyfa7v24uaakhdrkfzaqzadfeyfydvv36yjtwef5gqna7v93sk5cz7z";

    /// the hash of the admin password of `alpha` with `a password of sixteen`: the same constant is
    /// in the tests of the backend (`AdminPasswordTest`), which checks a password against it
    pub const ADMIN_PASSWORD_VECTOR: &str = "$argon2id$v=19$m=65536,t=3,p=1$al/AGZtQJD5CTnS21yvIXg$L7n0a0d/Gu4awCZm7tuz99SWhVvUedmj0UABpTBu6l4";

    #[test]
    fn the_admin_password_hash_is_a_stable_argon2id_phc_string() {
        let hash = admin_password_hash("alpha", "a password of sixteen").unwrap();
        assert!(
            hash.starts_with("$argon2id$v=19$m=65536,t=3,p=1$"),
            "{hash}"
        );
        assert_eq!(
            hash,
            admin_password_hash("alpha", "a password of sixteen").unwrap()
        );
        assert_ne!(
            hash,
            admin_password_hash("beta", "a password of sixteen").unwrap()
        );
        assert_eq!(hash, ADMIN_PASSWORD_VECTOR);
    }

    /// the same characters give the same values, composed or with combining marks (as macos may
    /// type them); the backend takes a password login as nfc too (`AdminPasswordTest`)
    #[test]
    fn the_password_counts_as_nfc() {
        let (composed, combining) = (
            "Gr\u{fc}\u{df}e aus dem S\u{fc}den, sechzehn",
            "Gru\u{308}\u{df}e aus dem Su\u{308}den, sechzehn",
        );
        assert_eq!(
            derive_public_key("alpha", composed).unwrap(),
            derive_public_key("alpha", combining).unwrap()
        );
        assert_eq!(
            admin_password_hash("alpha", composed).unwrap(),
            admin_password_hash("alpha", combining).unwrap()
        );
        assert_eq!(
            admin_password_hash("alpha", composed).unwrap(),
            "$argon2id$v=19$m=65536,t=3,p=1$al/AGZtQJD5CTnS21yvIXg$SpIVgiuAa4G3pa2GALp3BEwmy4mqb2K4iHx7SxgijdA"
        );
    }

    #[test]
    fn a_password_easy_to_guess_is_weak_the_name_counts_as_known() {
        assert!(weak_password("alpha", "a password of sixteen").is_none());
        assert!(weak_password("alpha", "correct horse battery staple").is_none());
        for weak in [
            "aaaaaaaaaaaaaaaa",
            "password12345678",
            "alphaalphaalpha1",
            "1234567890123456",
        ] {
            assert!(weak_password("alpha", weak).is_some(), "{weak}");
        }
    }

    /// one argon2id for all values of a deployment, also when many values are asked for
    #[test]
    fn the_master_key_is_derived_once() {
        // a name only this test uses, so the tests running beside it do not count
        let (name, password) = ("derived-once", "a password only this test uses");
        let runs = || {
            DERIVED
                .lock()
                .unwrap()
                .iter()
                .filter(|derived| *derived == name)
                .count()
        };
        derive_key(name, password).unwrap();
        for _ in 0..5 {
            password_hash(name, password).unwrap();
            api_key(name, password).unwrap();
        }
        assert_eq!(runs(), 1);
        // another password is another master key
        derive_key(name, "another password only this test uses").unwrap();
        assert_eq!(runs(), 2);
    }

    #[test]
    fn the_same_key_asked_for_at_once_is_derived_once_and_never_two_at_a_time() {
        let name = "derived-at-once";
        let start = std::sync::Barrier::new(6);
        std::thread::scope(|scope| {
            for password in ["the same", "the same", "the same", "another", "a third"] {
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    derive_key(name, password).unwrap();
                });
            }
            // the hash of the admin password takes its turn too
            let start = &start;
            scope.spawn(move || {
                start.wait();
                admin_password_hash(name, "the same").unwrap();
            });
        });
        let derived = DERIVED.lock().unwrap();
        assert_eq!(derived.iter().filter(|n| *n == name).count(), 3);
        assert_eq!(AT_ONCE.lock().unwrap().1, 1);
    }

    #[test]
    fn a_derivation_that_panics_keeps_no_other_from_running() {
        let panicked = std::thread::spawn(|| derive_alone(|| panic!("on purpose"))).join();
        assert!(panicked.is_err());
        assert_eq!(derive_alone(|| 42), 42);
    }

    /// a window has async commands beside the one that derives, on the same worker
    #[test]
    fn the_tasks_beside_a_derivation_go_on() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static TICKS: AtomicUsize = AtomicUsize::new(0);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.spawn(async {
            loop {
                TICKS.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            }
        });
        let derived = runtime.spawn(async {
            while TICKS.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
            let before = TICKS.load(Ordering::SeqCst);
            derive_key("derived-beside", "a password of sixteen").unwrap();
            TICKS.load(Ordering::SeqCst) - before
        });
        let ticks = runtime.block_on(derived).unwrap();
        assert!(ticks > 1, "{ticks}");
    }

    #[test]
    fn another_name_or_password_gives_another_key() {
        let key = derive_public_key("alpha", "a password of sixteen").unwrap();

        assert_ne!(
            derive_public_key("beta", "a password of sixteen").unwrap(),
            key
        );
        assert_ne!(
            derive_public_key("alpha", "another password here").unwrap(),
            key
        );
    }

    /// the integration tests (`mise run admin-cli:test:integration`), they need ssh-keygen
    mod integration {
        use super::*;

        /// ssh-keygen reads the private key back and derives the same public key from it
        #[test]
        fn the_private_key_is_what_openssh_reads() {
            let key = derive_key("alpha", "a password of sixteen").unwrap();
            let private = key.private_key();
            let dir = std::env::temp_dir().join(format!("sakadmin-keys-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("id_ed25519");
            std::fs::write(&path, &private).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            let read = std::process::Command::new("ssh-keygen")
                .args(["-y", "-f"])
                .arg(&path)
                .output();
            std::fs::remove_dir_all(&dir).unwrap();
            let output = read.expect("the integration tests need ssh-keygen");
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let public = String::from_utf8_lossy(&output.stdout);
            assert_eq!(public.trim(), key.public_key());
        }
    }
}
