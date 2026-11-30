use crate::api::error::{Error, Result};
use crate::api::resource::{Labeled, Labels};
use sha2::{Digest, Sha256};

/// the most characters of a label value and of the name of a key
const MAX_LENGTH: usize = 63;

/// the most characters of the prefix of a key
const MAX_PREFIX_LENGTH: usize = 253;

/// the prefix only Hetzner may use
const RESERVED_PREFIX: &str = "hetzner.cloud";

pub fn sha256_hex(value: &str) -> String {
    hex::encode(Sha256::digest(value.as_bytes()))
}

/// how many hex characters of a sha256 a hash label keeps: 240 of its 256 bits, so the hash fits
/// in one label value
pub const LABEL_HASH_LEN: usize = 60;

const _: () = assert!(LABEL_HASH_LEN <= MAX_LENGTH);

/// the sha256 of `value` cut to LABEL_HASH_LEN: the value of a hash label (user data, ssh key
/// fingerprints)
pub fn label_hash(value: &str) -> String {
    let mut hash = sha256_hex(value);
    hash.truncate(LABEL_HASH_LEN);
    hash
}

/// whether a hashed label still matches the value it was made from, with both hashes for
/// the diff
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HashComparison {
    pub matches: bool,
    pub expected: String,
    pub actual: Option<String>,
}

/// letters and digits, with `-`, `_` and `.` between them
fn is_name(text: &str) -> bool {
    let inside = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    text.len() <= MAX_LENGTH
        && text.chars().all(inside)
        && edge(text.chars().next())
        && edge(text.chars().next_back())
}

/// a dns subdomain
fn is_prefix(text: &str) -> bool {
    let is_label = |label: &str| {
        (1..=MAX_LENGTH).contains(&label.len())
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };
    text.len() <= MAX_PREFIX_LENGTH && text != RESERVED_PREFIX && text.split('.').all(is_label)
}

/// whether Hetzner takes the label: the rules of https://docs.hetzner.cloud, `Labels`
fn check_label(key: &str, value: &str) -> Result<()> {
    let key_is_valid = match key.split_once('/') {
        Some((prefix, name)) => is_prefix(prefix) && is_name(name),
        None => is_name(key),
    };
    if !key_is_valid {
        return Err(Error::InvalidLabel(format!("the key '{key}' is not valid")));
    }
    if !value.is_empty() && !is_name(value) {
        return Err(Error::InvalidLabel(format!(
            "the value '{value}' of '{key}' is not valid"
        )));
    }
    Ok(())
}

/// `check_label` for each label of a declared resource, before the first request for it: a label
/// Hetzner refuses would stop an apply half way
pub(crate) fn check_labels(resource: &impl Labeled) -> Result<()> {
    resource
        .labels()
        .iter()
        .try_for_each(|(key, value)| check_label(key, value))
}

/// the labels of a hetzner resource, with the hashes among them (`label_hash`)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HetznerLabels {
    raw: Labels,
}

impl HetznerLabels {
    pub fn new() -> Self {
        Self::default()
    }

    /// from the labels as the api reports them
    pub fn from_raw(raw: Labels) -> Self {
        HetznerLabels { raw }
    }

    pub fn raw(&self) -> &Labels {
        &self.raw
    }

    pub fn into_raw(self) -> Labels {
        self.raw
    }

    pub fn add_all(&mut self, labels: &Labels) -> Result<()> {
        labels
            .iter()
            .try_for_each(|(key, value)| self.add(key, value))
    }

    /// adds a label Hetzner takes, any other is an error
    pub fn add(&mut self, key: &str, value: &str) -> Result<()> {
        check_label(key, value)?;
        self.raw.insert(key.to_string(), value.to_string());
        Ok(())
    }

    /// stores the label hash of `value` under `key`; `hash_matches` compares it later
    pub fn add_hashed(&mut self, key: &str, value: &str) -> Result<()> {
        self.add(key, &label_hash(value))
    }

    pub fn hash_matches(&self, key: &str, value: &str) -> HashComparison {
        self.matches_hash(key, &label_hash(value))
    }

    /// `hash_matches` with the hash already made
    pub fn matches_hash(&self, key: &str, expected: &str) -> HashComparison {
        let actual = self.raw.get(key).cloned();
        let expected = expected.to_string();
        HashComparison {
            matches: actual.as_ref() == Some(&expected),
            expected,
            actual,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALLO_WELT_HASH: &str =
        "028fb9cd289c106642177d7bd4b6c5e107265b90f17f6b52a1cb0d7584264455";

    #[test]
    fn add_hashed_stores_the_hash_of_the_value_and_matches_it_back() {
        let mut labels = HetznerLabels::new();

        labels.add_hashed("hash-test", "hallo welt").unwrap();
        assert_eq!(
            labels.raw()["hash-test"],
            &HALLO_WELT_HASH[..LABEL_HASH_LEN]
        );

        assert!(labels.hash_matches("hash-test", "hallo welt").matches);
        let mismatch = labels.hash_matches("hash-test", "hallo welt1");
        assert!(!mismatch.matches);
        assert_eq!(
            mismatch.actual.as_deref(),
            Some(&HALLO_WELT_HASH[..LABEL_HASH_LEN])
        );
        assert_eq!(mismatch.expected, label_hash("hallo welt1"));
    }

    #[test]
    fn a_label_hash_fits_one_label_value() {
        assert_eq!(label_hash("hallo welt").len(), LABEL_HASH_LEN);
    }

    #[test]
    fn a_hash_that_only_starts_with_the_one_of_the_value_does_not_match() {
        let mut labels = HetznerLabels::new();
        let longer = format!("{}4", &HALLO_WELT_HASH[..LABEL_HASH_LEN]);
        labels.add("hash-test", &longer).unwrap();

        assert!(!labels.hash_matches("hash-test", "hallo welt").matches);
    }

    #[test]
    fn a_label_is_one_that_hetzner_takes() {
        let long = "a".repeat(63);
        let prefix = [long.as_str(), &long, &long, &"a".repeat(61)].join(".");
        assert_eq!(prefix.len(), 253);
        for (key, value) in [
            ("app", "sak"),
            ("a", ""),
            ("sak.pelle.io/version", "0.1.78"),
            ("sak.pelle.io/name", "my-app_1.x"),
            // no chunk of another label
            ("backup_1", "1"),
            (long.as_str(), long.as_str()),
            (&format!("{prefix}/a"), "a"),
        ] {
            assert!(check_label(key, value).is_ok(), "{key}: {value}");
        }
        let longer = "a".repeat(64);
        for (key, value) in [
            ("", "a"),
            ("-a", "a"),
            ("a.", "a"),
            ("a b", "a"),
            ("ä", "a"),
            ("a/b/c", "a"),
            ("/a", "a"),
            ("a/", "a"),
            ("a..b/c", "a"),
            ("-a.b/c", "a"),
            ("hetzner.cloud/a", "a"),
            (longer.as_str(), "a"),
            (&format!("{prefix}a/a"), "a"),
            ("a", longer.as_str()),
            // a version with what comes after a +
            ("a", "0.1.0+build"),
            ("a", "a b"),
            ("a", "-a"),
            ("a", "a_"),
        ] {
            let error = check_label(key, value);
            assert!(
                matches!(error, Err(Error::InvalidLabel(_))),
                "{key}: {value}"
            );
        }
    }

    #[test]
    fn a_label_is_never_cut_into_two() {
        let mut labels = HetznerLabels::new();
        assert!(labels.add("a", &"a".repeat(64)).is_err());
        assert!(labels.raw().is_empty());
    }

    #[test]
    fn a_hash_of_a_missing_label_does_not_match() {
        let labels = HetznerLabels::new();

        let comparison = labels.hash_matches("none", "value");
        assert!(!comparison.matches);
        assert_eq!(comparison.actual, None);
    }
}
