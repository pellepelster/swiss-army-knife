//! the sak deployments of a cloud project: the resources with the name label, grouped by its
//! value.
//!
//! `discover` finds the deployments, `spec` declares the resources of one, `state` compares
//! them, `domain` holds the root domains and the dns mode, `settings` the user mode and the acme
//! ca, `records` the dns records of a deployment in the zones of the project

mod discover;
mod domain;
mod records;
mod settings;
mod spec;
mod state;

#[cfg(test)]
mod e2e;
#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod pinned;

pub use crate::core::dns_mode::DnsMode;
pub use discover::{DiscoveredDeployment, LeftOut, discover, discover_in};
#[cfg(test)]
pub use domain::DomainUse;
pub use domain::{RootDomain, RootDomainConflict, base_domain, frontend_host, root_domains};
pub use records::{
    DeploymentRecord, deployment_records, foreign_records, remove_records, stale_records,
};
pub use settings::{AcmeCa, UserMode};
pub use spec::{
    DATA_VOLUME_SUFFIX, DEFAULT_LOCATION, DataVolume, DeploymentSpec, MAX_NAME_LEN,
    RESOURCE_PREFIX, check_name,
};
pub use state::{DeploymentState, DeploymentStatus, ResourceKind, ResourceState, state};

use sak_cloud::api::{Error, Result};
use sak_cloud::hetzner::ManagedLabels;
use sak_cloud::hetzner::api::HetznerApi;
use sak_cloud::providers::hetzner::HetznerProviderRuntime;
use std::sync::Arc;

/// the name of the deployment, on every cloud resource of it (CLOUD-1)
pub const NAME_LABEL: &str = "sak.pelle.io/name";

/// the hash of the password of a deployment, on every resource of it; sakadmin checks a password
/// against it before it changes a deployment (CLOUD-3)
pub const PASSWORD_HASH_LABEL: &str = "sak.pelle.io/password-hash";

/// the version of sak that last created or deployed a deployment, `0.1.1`, on every resource of it
/// (CLOUD-2)
pub const VERSION_LABEL: &str = "sak.pelle.io/version";

/// the hash of the fingerprints of the ssh keys that a server was created with
pub const SSH_KEYS_LABEL: &str = "sak.pelle.io/ssh-keys";

/// the hash of the user data (cloud-init) that a server was created with
pub const USER_DATA_LABEL: &str = "sak.pelle.io/user-data";

/// the project of `api`, with the managed labels of the servers of every deployment: the one place
/// a provider is made, so no plan looks for their hashes under other keys
pub fn provider(api: Arc<HetznerApi>) -> HetznerProviderRuntime {
    HetznerProviderRuntime::from_api(
        api,
        ManagedLabels {
            ssh_keys: SSH_KEYS_LABEL,
            user_data: USER_DATA_LABEL,
        },
    )
}

/// sets each label to its value, or removes it for `None`, in one request; the other labels stay
pub async fn set_server_labels(
    api: &HetznerApi,
    id: u64,
    changes: &[(&str, Option<&str>)],
) -> Result<()> {
    api.servers()
        .set_labels(id, changes)
        .await?
        .ok_or_else(|| Error::message(format!("the server {id} is gone")))?;
    Ok(())
}
