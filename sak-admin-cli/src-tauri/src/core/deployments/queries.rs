//! what is read of the deployments: the list, the settings, the server and the root domains

use super::DeploymentResponse;
use super::detect::{Detected, LocalSettings, completed_from};
use super::dns::{RootDomainResponse, root_domain_response};
use super::input::{DeploymentRequest, checked_name};
use super::manager::{DeploymentManager, failed};
use super::password::{Endpoint, deployment_settings_of, endpoint, verify_password};
use super::plan::PlanResponse;
use super::prepare::hetzner_api;
use crate::core::container::ContainerRuntime;
use crate::core::deployments::model::{
    DiscoveredDeployment, UserMode, discover, root_domains, state,
};
use crate::core::error::SakadminError;
use crate::core::providers::ProviderType;
use rust_i18n::t;
use sak_cloud::hetzner::api::{HetznerApi, Location};
use sak_cloud::hetzner::dns_record::first_address;
use std::sync::Arc;

impl DeploymentManager {
    /// the deployments at every provider with a token, by provider and name
    pub async fn list(
        &self,
        tokens: Vec<(ProviderType, String)>,
    ) -> Result<Vec<DeploymentResponse>, String> {
        let mut deployments = Vec::new();
        for (provider, token) in tokens {
            match provider {
                ProviderType::Hetzner => {
                    let api = Arc::new(HetznerApi::new(&token));
                    let runtime = crate::core::deployments::model::provider(api.clone());
                    let discovered = discover(&api)
                        .await
                        .map_err(|error| failed(provider, error))?;
                    for deployment in &discovered {
                        // a deployment that cannot be compared says why, the others still show
                        let state = state(&runtime, deployment).await;
                        deployments.push(DeploymentResponse::of(provider, state, deployment));
                    }
                }
            }
        }
        Ok(deployments)
    }

    /// the check of the page of a deployment: a deploy of the deployment as it is, completed from
    /// it, and its plan. An apply of the check applies that deploy
    pub async fn check(
        &self,
        tokens: Vec<(ProviderType, String)>,
        name: &str,
        password: &str,
        location: Location,
        detected: &Detected,
        container: &ContainerRuntime,
    ) -> Result<(DeploymentRequest, PlanResponse), SakadminError> {
        let deployment = completed_with(
            DeploymentRequest::as_it_is(name, password, location),
            detected,
            "",
        )?;
        let plan = self.plan(tokens, &deployment, container).await?;
        Ok((deployment, plan))
    }

    /// a deploy with what is not given taken from the deployment (`detected`): the user mode, the
    /// acme ca and, for multi user, the admin and the mail server. A complete deploy reads nothing
    pub async fn completed(
        &self,
        tokens: Vec<(ProviderType, String)>,
        deployment: DeploymentRequest,
        smtp_password: &str,
    ) -> Result<DeploymentRequest, SakadminError> {
        if !incomplete(&deployment) {
            return Ok(deployment);
        }
        let detected = self
            .detected(tokens, &deployment.name, &deployment.password)
            .await?;
        completed_from(deployment, &detected, smtp_password)
    }

    /// the deployment `name` at the hetzner project; a wrong name is a usage error (`EXIT_USAGE`)
    pub(super) async fn find(
        &self,
        tokens: &[(ProviderType, String)],
        name: &str,
    ) -> Result<DiscoveredDeployment, SakadminError> {
        let name = checked_name(name)?;
        let (provider, api) = hetzner_api(tokens)?;
        discover(&api)
            .await
            .map_err(|error| failed(provider, error))?
            .into_iter()
            .find(|deployment| deployment.name == name)
            .ok_or_else(|| {
                t!("common.deployments.not_found", name = name)
                    .to_string()
                    .into()
            })
    }

    /// the settings a deploy can take from a deployment: what it answers (`GET /v1/deployment`,
    /// signed with the api key); else what this machine kept (`~/.sak/<name>/config.json`), else
    /// the root domain and dns mode of its dns records. Why it did not answer is `unread`
    pub async fn detected(
        &self,
        tokens: Vec<(ProviderType, String)>,
        name: &str,
        password: &str,
    ) -> Result<Detected, SakadminError> {
        let deployment = self.find(&tokens, name).await?;
        verify_password(&deployment, &deployment.name, password)?;
        Ok(match deployment_settings_of(&deployment, password).await {
            Ok(running) => Detected::from_running(running),
            Err(error) => Detected {
                unread: Some(error),
                ..local_settings(&deployment.name, password)
                    .map(Detected::from_local)
                    .unwrap_or_else(|| Detected::from_records(&deployment))
            },
        })
    }

    /// whether `password` is the one of the deployment `name`, by the password hashes on its
    /// resources or its ssh key
    pub async fn check_password(
        &self,
        tokens: Vec<(ProviderType, String)>,
        name: &str,
        password: &str,
    ) -> Result<(), SakadminError> {
        let deployment = self.find(&tokens, name).await?;
        Ok(verify_password(&deployment, &deployment.name, password)?)
    }

    /// the server of the deployment `name` and the keys of `password` to reach it, password checked
    pub async fn ssh_target(
        &self,
        tokens: Vec<(ProviderType, String)>,
        name: &str,
        password: &str,
    ) -> Result<crate::core::ssh::SshTarget, SakadminError> {
        let deployment = self.find(&tokens, name).await?;
        let name = deployment.name.as_str();
        verify_password(&deployment, name, password)?;
        let server = deployment
            .server
            .as_ref()
            .ok_or_else(|| t!("common.ssh.no_server", name = name).to_string())?;
        Ok(crate::core::ssh::SshTarget {
            host: server
                .public_ipv4
                .clone()
                .ok_or_else(|| t!("common.provision.no_address", name = name).to_string())?,
            host_ipv6: server
                .public_ipv6
                .clone()
                .map(|network| first_address(&network)),
            client_key: crate::core::keys::derive_key(name, password)?,
            host_key: crate::core::keys::derive_host_key(name, password)?,
        })
    }

    /// where the deployment `name` answers its users, password checked
    pub async fn public_endpoint(
        &self,
        tokens: Vec<(ProviderType, String)>,
        name: &str,
        password: &str,
    ) -> Result<Endpoint, SakadminError> {
        let deployment = self.find(&tokens, name).await?;
        endpoint(&deployment, password)
    }

    /// the dns zones of the first hetzner project, each with the dns modes the deployment
    /// `name` can use it in
    pub async fn root_domains(
        &self,
        tokens: Vec<(ProviderType, String)>,
        name: &str,
    ) -> Result<Vec<RootDomainResponse>, String> {
        let (provider, api) = hetzner_api(&tokens).map_err(|error| error.message)?;
        let runtime = crate::core::deployments::model::provider(api);
        let domains = root_domains(&runtime)
            .await
            .map_err(|error| failed(provider, error))?;
        Ok(domains
            .iter()
            .map(|domain| root_domain_response(domain, name.trim()))
            .collect())
    }
}

/// the settings this machine kept of `name`, none when they do not open with the password
pub(super) fn local_settings(name: &str, password: &str) -> Option<LocalSettings> {
    let key = crate::core::keys::local_settings_key(name, password).ok()?;
    crate::core::local::read_settings(name, &key).ok().flatten()
}

/// whether a deploy lacks what only the deployment tells: its user mode, its acme ca, and for
/// multi user the admin and the mail server
fn incomplete(deployment: &DeploymentRequest) -> bool {
    deployment.user_mode.is_none()
        || deployment.acme_ca.is_none()
        || (deployment.user_mode == Some(UserMode::Multi)
            && (deployment.smtp.is_none() || deployment.admin_email.is_none()))
}

/// `completed` with the settings of the deployment read before: nothing is read again
pub fn completed_with(
    deployment: DeploymentRequest,
    detected: &Detected,
    smtp_password: &str,
) -> Result<DeploymentRequest, SakadminError> {
    if !incomplete(&deployment) {
        return Ok(deployment);
    }
    completed_from(deployment, detected, smtp_password)
}
