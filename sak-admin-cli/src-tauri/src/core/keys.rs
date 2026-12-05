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
use hkdf::Hkdf;
use p384::ecdsa::{SigningKey, VerifyingKey};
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

/// the bytes of a p-384 key (`signing_key`)
pub(crate) const KEY_SEED: usize = 72;

/// the p-384 key of `KEY_SEED` bytes: their number modulo the order of the curve, as hash_to_field
/// of rfc 9380 reduces it. 72 bytes are 192 bits more than the order, so each key is as likely as
/// any other. Zero is no key, 72 random bytes give it with a chance of 2^-384
pub(crate) fn signing_key(seed: &[u8; KEY_SEED]) -> Result<SigningKey, String> {
    use p384::elliptic_curve::ops::Reduce;
    use p384::{FieldBytes, NonZeroScalar, Scalar};
    // the 36 bytes of each half as a scalar, each less than the order; the first counts 2^288 more
    let half = |bytes: &[u8]| {
        let mut repr = Zeroizing::new(FieldBytes::default());
        repr[12..].copy_from_slice(bytes);
        Zeroizing::new(Scalar::reduce(&*repr))
    };
    let mut shift = FieldBytes::default();
    shift[11] = 1;
    let scalar = Zeroizing::new(*half(&seed[..36]) * Scalar::reduce(&shift) + *half(&seed[36..]));
    Option::<NonZeroScalar>::from(NonZeroScalar::new(*scalar))
        .map(SigningKey::from)
        .ok_or_else(|| "the key is zero".to_string())
}

/// an ecdsa nistp384 ssh key derived from the master key: the client key the server is created
/// with, or the host key the server identifies itself with
#[derive(Clone)]
pub struct DerivedKey {
    key: SigningKey,
    comment: String,
}

impl DerivedKey {
    /// `ecdsa-sha2-nistp384 <base64> <comment>`
    pub fn public_key(&self) -> String {
        encode_public_key(self.key.verifying_key(), &self.comment)
    }

    /// the private key as openssh writes it, unencrypted; wiped when it goes
    pub fn private_key(&self) -> Zeroizing<String> {
        encode_private_key(&self.key, &self.comment)
    }
}

fn derive(name: &str, password: &str, purpose: &str, comment: &str) -> Result<DerivedKey, String> {
    Ok(DerivedKey {
        key: signing_key(&*expand::<KEY_SEED>(name, password, purpose)?)?,
        comment: comment.to_string(),
    })
}

/// the client key of a deployment: the server is created with its public half, sakadmin logs in
/// with its private half through an ssh-agent (`core::provision`)
pub fn derive_key(name: &str, password: &str) -> Result<DerivedKey, String> {
    derive(name, password, "client-key-p384", &format!("sak-{name}"))
}

/// `ecdsa-sha2-nistp384 <base64> sak-<name>`
pub fn derive_public_key(name: &str, password: &str) -> Result<String, String> {
    Ok(derive_key(name, password)?.public_key())
}

/// the host key of the server: cloud-init installs it, so sakadmin verifies the first connection
pub fn derive_host_key(name: &str, password: &str) -> Result<DerivedKey, String> {
    derive(name, password, "host-key-p384", &format!("sak-{name}-host"))
}

/// the label sak.pelle.io/password-hash on every resource of the deployment: 30 bytes of the
/// master key as hex, short enough for one label value. sakadmin checks a password against it
pub fn password_hash(name: &str, password: &str) -> Result<String, String> {
    Ok(hex(&*expand::<30>(name, password, "password-hash")?))
}

/// the ecdsa p-384 key sakadmin signs its requests to the admin api with (`config::signed_text`).
/// The backend knows only its public half, so no request carries a secret. No Debug
pub struct ApiKey(SigningKey);

impl ApiKey {
    /// the public half, the 97 bytes of the uncompressed sec1 point as base64, as the
    /// configuration of the backend holds it
    pub fn public_key(&self) -> String {
        STANDARD.encode(self.0.verifying_key().to_sec1_point(false).as_bytes())
    }

    /// the ecdsa signature of the sha-384 of `message`, deterministic (rfc 6979): r and s, 96
    /// bytes, as base64
    pub fn sign(&self, message: &[u8]) -> String {
        use p384::ecdsa::Signature;
        use p384::ecdsa::signature::Signer;
        let signature: Signature = self.0.sign(message);
        STANDARD.encode(signature.to_bytes())
    }
}

pub fn api_key(name: &str, password: &str) -> Result<ApiKey, String> {
    Ok(ApiKey(signing_key(&*expand::<KEY_SEED>(
        name,
        password,
        "api-key-p384",
    )?)?))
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

/// the key type of openssh (rfc 5656)
const KEY_TYPE: &str = "ecdsa-sha2-nistp384";
/// the name of the curve in the keys of openssh (rfc 5656)
const CURVE: &[u8] = b"nistp384";

/// the openssh form of a public key, `ecdsa-sha2-nistp384 <base64 blob> <comment>`
pub fn encode_public_key(key: &VerifyingKey, comment: &str) -> String {
    format!("{KEY_TYPE} {} {comment}", STANDARD.encode(public_blob(key)))
}

// a string of the ssh wire format: its length, then its bytes
fn put(buffer: &mut Vec<u8>, bytes: &[u8]) {
    buffer.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    buffer.extend_from_slice(bytes);
}

/// the type, the curve and the uncompressed point (rfc 5656 3.1)
fn public_blob(key: &VerifyingKey) -> Vec<u8> {
    let mut blob = Vec::new();
    put(&mut blob, KEY_TYPE.as_bytes());
    put(&mut blob, CURVE);
    put(&mut blob, key.to_sec1_point(false).as_bytes());
    blob
}

/// an mpint of the ssh wire format (rfc 4251 5) of a positive big-endian number: without its
/// leading zeros, with one zero before a first byte whose high bit is set
fn put_mpint(buffer: &mut Vec<u8>, bytes: &[u8]) {
    let start = bytes
        .iter()
        .position(|byte| *byte != 0)
        .unwrap_or(bytes.len());
    let bytes = &bytes[start..];
    let sign = bytes.first().is_some_and(|byte| byte & 0x80 != 0);
    buffer.extend_from_slice(&((bytes.len() + usize::from(sign)) as u32).to_be_bytes());
    if sign {
        buffer.push(0);
    }
    buffer.extend_from_slice(bytes);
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
    let public = *key.verifying_key();
    // the two check values must only be equal; a derived key has nothing to hide with them
    let check = 0x5a5a_5a5au32.to_be_bytes();
    let mut private = Zeroizing::new(Vec::with_capacity(ROOM + comment.len()));
    let room = private.capacity();
    private.extend_from_slice(&check);
    private.extend_from_slice(&check);
    put(&mut private, KEY_TYPE.as_bytes());
    put(&mut private, CURVE);
    put(&mut private, public.to_sec1_point(false).as_bytes());
    // the private scalar
    put_mpint(&mut private, &Zeroizing::new(key.to_bytes()));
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
        assert!(key.starts_with("ecdsa-sha2-nistp384 "));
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
        // the same on every machine, the uncompressed point (97 bytes) as base64
        assert_eq!(
            key.public_key(),
            api_key(name, password).unwrap().public_key()
        );
        let public = STANDARD.decode(key.public_key()).unwrap();
        assert_eq!((public.len(), public[0]), (97, 4));
        // another name or password, another key
        assert_ne!(
            key.public_key(),
            api_key("beta", password).unwrap().public_key()
        );
        assert_ne!(
            key.public_key(),
            api_key(name, "another password here").unwrap().public_key()
        );
        // a signature the public half verifies, of 96 bytes, the same for the same message
        use p384::ecdsa::signature::Verifier;
        let encoded = key.sign(b"message");
        assert_eq!(key.sign(b"message"), encoded);
        let signature = STANDARD.decode(encoded).unwrap();
        assert_eq!(signature.len(), 96);
        let signature = p384::ecdsa::Signature::from_slice(&signature).unwrap();
        let verifying = VerifyingKey::from_sec1_bytes(&public).unwrap();
        assert!(verifying.verify(b"message", &signature).is_ok());
        assert!(verifying.verify(b"other", &signature).is_err());
    }

    /// the public half of the api key of `alpha` with `a password of sixteen`: the same constant
    /// is in the tests of the backend (`ApiSignatureTest`), which checks the signature of
    /// `SIGNATURE_VECTOR` in core/config.rs against it
    pub const API_PUBLIC_KEY_VECTOR: &str = "BEI/FLlyoel43L571Mwpz6EwKzF/pnjEIbBOdn+cE/k9vGROaXLcxvej0MeNjZg3lYKWt9Ashq14ytJJnZCIqKs8SaYqfOCKMNjqKiiidzdQ4bz9dxP1zowVpH5mGU/9cw==";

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
            "ecdsa-sha2-nistp384 AAAAE2VjZHNhLXNoYTItbmlzdHAzODQAAAAIbmlzdHAzODQAAABhBOJJp93clpSj2FvjNOgLHFV/FPWg2b2nHlwDYfkBJxw5GJrxjTxNMwLpHi/AIkPeMLWrjaC6/xR73RS9sG/jf2uEsSqFBexubmVQu9M1oXIkf8qjOm2mBshPOYxXRmnhJQ== sak-alpha"
        );
        assert_eq!(
            derive_host_key(name, password).unwrap().public_key(),
            "ecdsa-sha2-nistp384 AAAAE2VjZHNhLXNoYTItbmlzdHAzODQAAAAIbmlzdHAzODQAAABhBNIF/EliT6XVyP44LRcxidTVDVWZkySDBVAmQYdnDLjwUABpk3ht92ElJn7WR7LEo+83k0T4MSO+VRZQiEwr3w0jJUT2+3Em6QVC31dlo0kEHB6ie9RIGFc1QQraTp1Pbw== sak-alpha-host"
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

    #[test]
    fn the_public_key_is_an_openssh_nistp384_key() {
        let key = derive_public_key("alpha", "a password of sixteen").unwrap();
        let blob = STANDARD.decode(key.split(' ').nth(1).unwrap()).unwrap();
        let mut expected = Vec::new();
        put(&mut expected, b"ecdsa-sha2-nistp384");
        put(&mut expected, b"nistp384");
        assert_eq!(&blob[..expected.len()], &expected[..]);
        // the length of the point, then the uncompressed point
        assert_eq!(&blob[expected.len()..expected.len() + 5], &[0, 0, 0, 97, 4]);
        assert_eq!(blob.len(), expected.len() + 4 + 97);
    }

    #[test]
    fn an_mpint_has_no_leading_zeros_and_a_zero_before_a_high_bit() {
        let mpint = |bytes: &[u8]| {
            let mut buffer = Vec::new();
            put_mpint(&mut buffer, bytes);
            buffer
        };
        assert_eq!(mpint(&[0, 0, 0x7f, 1]), [0, 0, 0, 2, 0x7f, 1]);
        assert_eq!(mpint(&[0, 0x80, 1]), [0, 0, 0, 3, 0, 0x80, 1]);
        assert_eq!(mpint(&[0, 0]), [0, 0, 0, 0]);
    }

    /// the seed counts as one number of 72 bytes, modulo the order n of p-384
    #[test]
    fn the_key_is_the_seed_modulo_the_order() {
        use p384::elliptic_curve::PrimeField;
        let key = |seed: [u8; KEY_SEED]| signing_key(&seed).map(|key| key.to_bytes().to_vec());
        let mut one = [0u8; KEY_SEED];
        one[KEY_SEED - 1] = 1;
        let mut expected = vec![0u8; 48];
        expected[47] = 1;
        assert_eq!(key(one).unwrap(), expected);
        // n itself and 2^288 * n are zero, no key
        let order: Vec<u8> = (-p384::Scalar::ONE).to_repr().to_vec();
        let mut n = [0u8; KEY_SEED];
        n[KEY_SEED - 48..].copy_from_slice(&order);
        n[KEY_SEED - 1] += 1;
        assert!(key(n).is_err());
        // n + 5 is 5
        n[KEY_SEED - 1] += 5;
        expected[47] = 5;
        assert_eq!(key(n).unwrap(), expected);
        // 2^288 counts in the first half
        let mut high = [0u8; KEY_SEED];
        high[35] = 1;
        let mut expected = vec![0u8; 48];
        expected[11] = 1;
        assert_eq!(key(high).unwrap(), expected);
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
            let path = dir.join("id_ecdsa");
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
