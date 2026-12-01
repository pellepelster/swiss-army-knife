//! the resources of the Hetzner Cloud

pub mod api;
pub mod change;
pub mod dns_record;
pub mod dns_zone;
pub mod firewall;
pub mod kind;
pub mod labels;
pub mod lookup;
pub mod primary_ip;
pub mod server;
pub mod ssh_key;
pub mod volume;

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

use crate::api::{DiffItem, Labeled, label_diff};

/// the keys of the labels the server provisioner keeps on a server in addition to the declared
/// ones. There is no default on purpose: a server whose hashes are under other keys is recreated
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManagedLabels {
    /// the hash of the fingerprints of the ssh keys that a server was created with
    pub ssh_keys: &'static str,
    /// the hash of the user data (cloud-init) that a server was created with
    pub user_data: &'static str,
}

impl ManagedLabels {
    /// whether `key` is one of them
    pub fn contains(&self, key: &str) -> bool {
        key == self.ssh_keys || key == self.user_data
    }
}

/// the label diff without the managed and the info labels. The kinds of labels:
///
/// - identity: checked by every lookup, compared; a label of none of these kinds is a change that
///   deletes it
/// - managed (`ManagedLabels`): the hashes of the ssh keys and the user data, never compared
/// - info (`Labeled::info`), e.g. a version: written with the other labels, never compared
pub(crate) fn hetzner_label_diff(
    resource: &impl Labeled,
    runtime: &impl Labeled,
    managed: &ManagedLabels,
) -> Vec<DiffItem> {
    let info = resource.info();
    label_diff(resource.labels(), runtime.labels(), |key| {
        managed.contains(key) || info.contains_key(key)
    })
}

/// whether the labels are written: every one is compared, also an info label, whose difference alone
/// is no change of the plan but goes with one
pub(crate) fn write_labels(resource: &impl Labeled, runtime: &impl Labeled) -> bool {
    resource.labels() != runtime.labels()
}

impl From<api::ApiError> for crate::api::Error {
    fn from(error: api::ApiError) -> Self {
        crate::api::Error::Provider(Box::new(error))
    }
}

#[cfg(test)]
mod label_kind_tests {
    use super::*;
    use crate::api::Labels;
    use crate::hetzner::test_support::{MANAGED, labels};

    const NAME_LABEL: &str = "example.com/name";
    const PASSWORD_HASH_LABEL: &str = "example.com/hash";
    const VERSION_LABEL: &str = "example.com/version";

    struct Live(Labels);

    impl Labeled for Live {
        fn labels(&self) -> &Labels {
            &self.0
        }
    }

    #[test]
    fn the_managed_and_the_info_labels_are_no_diff_the_others_are() {
        let resource = volume::HetznerVolume::new("data", api::Location::nbg1, 16)
            .with_labels(labels(&[
                (NAME_LABEL, "alpha"),
                (PASSWORD_HASH_LABEL, "hash"),
            ]))
            .with_info(labels(&[(VERSION_LABEL, "0.1.2")]));
        let live = |pairs: &[(&str, &str)]| Live(labels(pairs));

        // another version, the hashes of the server
        let same = live(&[
            (NAME_LABEL, "alpha"),
            (PASSWORD_HASH_LABEL, "hash"),
            (VERSION_LABEL, "0.1.1"),
            ("example.com/user-data", "abc"),
        ]);
        assert_eq!(hetzner_label_diff(&resource, &same, &MANAGED), vec![]);
        // no version yet: a resource from before the label
        let before = live(&[(NAME_LABEL, "alpha"), (PASSWORD_HASH_LABEL, "hash")]);
        assert_eq!(hetzner_label_diff(&resource, &before, &MANAGED), vec![]);
        // an identity label is compared
        let other = live(&[(NAME_LABEL, "alpha"), (PASSWORD_HASH_LABEL, "another")]);
        assert_eq!(
            hetzner_label_diff(&resource, &other, &MANAGED),
            vec![
                DiffItem::changed(format!("label '{PASSWORD_HASH_LABEL}'"), "hash", "another")
                    .of_label()
            ]
        );
        // a label that is not declared is deleted
        let older = live(&[
            (NAME_LABEL, "alpha"),
            (PASSWORD_HASH_LABEL, "hash"),
            ("example.com/setting", "domain"),
        ]);
        assert_eq!(
            hetzner_label_diff(&resource, &older, &MANAGED),
            vec![DiffItem::removed("label 'example.com/setting'").of_label()]
        );
    }
}
