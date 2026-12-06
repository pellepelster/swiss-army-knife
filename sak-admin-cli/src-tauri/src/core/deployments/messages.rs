//! the messages of a failed call of a provider

use crate::core::error::{ErrorKind, SakadminError};
use crate::core::providers::ProviderType;
use rust_i18n::t;
use sak_desktop_shared::errors::with_causes;

pub(super) fn failed(provider: ProviderType, error: impl std::error::Error) -> String {
    message("common.deployments.failed", provider, error)
}

/// a failure of the provider in a plan or an apply. A resource of someone else and a refused
/// recreate each have their own exit code; nothing of them changed. A failed playbook keeps its
/// own message, without the provider
pub(super) fn cloud_failure(
    key: &str,
    provider: ProviderType,
    error: sak_cloud::api::Error,
) -> SakadminError {
    match error {
        sak_cloud::api::Error::NotOwned { .. } => SakadminError::new(
            t!("common.deployments.not_owned", error = error.to_string()),
            ErrorKind::NotOwned,
        ),
        sak_cloud::api::Error::RecreateRefused { .. } => SakadminError::new(
            t!(
                "common.deployments.recreate_refused",
                error = error.to_string()
            ),
            ErrorKind::RecreateRefused,
        ),
        sak_cloud::api::Error::Provisioning { message, .. } => message.into(),
        error => message(key, provider, error).into(),
    }
}

/// a message about the provider with the causes of the error: `key` names what failed (list,
/// plan, apply)
pub(super) fn message(key: &str, provider: ProviderType, error: impl std::error::Error) -> String {
    t!(key, provider = provider.name(), error = with_causes(&error)).to_string()
}
