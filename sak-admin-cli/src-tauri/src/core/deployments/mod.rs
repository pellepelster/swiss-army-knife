//! the sak deployments at the providers: the resources grouped by their name label and diffed
//! against the resource group of a deployment, planned and applied from its name and password.
//! Listed and read in `queries`, prepared in `prepare`, planned, created, deployed and destroyed in
//! `apply`; every call gets the tokens, so a token added later counts at once

pub mod apply;
mod detect;
mod dns;
mod input;
mod messages;
pub mod model;
mod password;
mod plan;
mod prepare;
pub mod queries;
#[cfg(test)]
pub(crate) mod tests;

use crate::core::deployments::model::{
    DeploymentState, DeploymentStatus, DiscoveredDeployment, DnsMode, ResourceState,
};
pub use crate::core::progress::{DeploymentEvent, TaskOutcome};
use crate::core::providers::{ProviderType, ProviderTypeResponse};
pub use crate::core::smtp::{DEFAULT_SMTP_PORT, DEFAULT_SMTP_STARTTLS, Smtp};
pub use detect::*;
pub use dns::*;
pub use input::*;
pub use plan::*;
use sak_cloud::hetzner::api::Location;
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeploymentResponse {
    pub(crate) provider: ProviderTypeResponse,
    pub(crate) name: String,
    pub(crate) status: DeploymentStatus,
    pub(crate) location: Option<Location>,
    /// the dns mode on its resources, if any
    pub(crate) dns_mode: Option<DnsMode>,
    /// the root domain on its resources, if any
    pub(crate) root_domain: Option<String>,
    /// where its frontend is, `https://sak.<base domain>`; none without a root domain
    pub(crate) frontend_url: Option<String>,
    pub(crate) resources: Vec<ResourceState>,
    /// why the deployment could not be compared with its declaration (status `unknown`)
    pub(crate) error: Option<String>,
}

impl DeploymentResponse {
    fn of(
        provider: ProviderType,
        state: DeploymentState,
        deployment: &DiscoveredDeployment,
    ) -> Self {
        DeploymentResponse {
            provider: provider.response(),
            name: state.name,
            status: state.status,
            location: state.location,
            dns_mode: state.dns_mode,
            root_domain: deployment.root_domain(),
            frontend_url: deployment.frontend_url(),
            resources: state.resources,
            error: state.error,
        }
    }
}
