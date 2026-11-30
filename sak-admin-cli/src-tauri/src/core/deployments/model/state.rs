//! a deployment compared with what a deploy declares, for the list of deployments

use crate::core::config::with_causes;
use crate::core::deployments::model::spec::ObservedSpec;
use crate::core::deployments::model::{DiscoveredDeployment, DnsMode};
use sak_cloud::api::{DiffStatus, ResourceRef, Result};
use sak_cloud::hetzner::api::Location;
use sak_cloud::hetzner::dns_record::HetznerDnsRecordLookup;
use sak_cloud::hetzner::firewall::HetznerFirewallLookup;
use sak_cloud::hetzner::primary_ip::HetznerPrimaryIpLookup;
use sak_cloud::hetzner::server::HetznerServerLookup;
use sak_cloud::hetzner::ssh_key::HetznerSshKeyLookup;
use sak_cloud::hetzner::volume::HetznerVolumeLookup;
use sak_cloud::providers::hetzner::HetznerProviderRuntime;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    SshKey,
    Volume,
    PrimaryIp,
    Firewall,
    Server,
    DnsRecord,
}

impl ResourceKind {
    /// the kind of a declared resource, by the lookup type of its reference
    pub fn of(resource: &ResourceRef) -> Option<ResourceKind> {
        use std::any::TypeId;
        let kinds = [
            (TypeId::of::<HetznerSshKeyLookup>(), ResourceKind::SshKey),
            (TypeId::of::<HetznerVolumeLookup>(), ResourceKind::Volume),
            (
                TypeId::of::<HetznerPrimaryIpLookup>(),
                ResourceKind::PrimaryIp,
            ),
            (
                TypeId::of::<HetznerFirewallLookup>(),
                ResourceKind::Firewall,
            ),
            (TypeId::of::<HetznerServerLookup>(), ResourceKind::Server),
            (
                TypeId::of::<HetznerDnsRecordLookup>(),
                ResourceKind::DnsRecord,
            ),
        ];
        kinds
            .into_iter()
            .find(|(type_id, _)| *type_id == resource.type_id)
            .map(|(_, kind)| kind)
    }
}

/// the state of one resource of the group
#[derive(Clone, Debug, Serialize)]
pub struct ResourceState {
    pub kind: ResourceKind,
    pub name: String,
    /// none when the deployment could not be compared (`DeploymentStatus::Unknown`)
    pub status: Option<DiffStatus>,
    /// the changes, as log texts of the diff
    pub changes: Vec<String>,
    /// e.g. the address of a server or the fingerprint of a key (`detail`)
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentStatus {
    /// every resource of the group exists as declared, also next to one that is left out
    Ok,
    /// a resource of the group is missing
    Incomplete,
    /// a resource differs from its declaration
    Changed,
    /// the deployment could not be compared, `DeploymentState::error` says why
    Unknown,
}

/// a deployment compared with its declared resource group
#[derive(Clone, Debug, Serialize)]
pub struct DeploymentState {
    pub name: String,
    pub status: DeploymentStatus,
    /// the location of the server, else of a volume or a primary ip; none without them
    pub location: Option<Location>,
    /// the dns mode its dns records tell; none without records
    pub dns_mode: Option<DnsMode>,
    pub resources: Vec<ResourceState>,
    /// with `DeploymentStatus::Unknown`
    pub error: Option<String>,
}

/// every resource a deploy declares, declared from what the resources tell (`ObservedSpec`) and
/// diffed as a plan does. A deployment that cannot be compared (resources in two locations, a
/// resource of its name that belongs to someone else, a failed request) is `Unknown` with the
/// error and the resources found; it never fails a list of deployments
pub async fn state(
    provider: &HetznerProviderRuntime,
    deployment: &DiscoveredDeployment,
) -> DeploymentState {
    match compare(provider, deployment).await {
        Ok(mut resources) => {
            let status = if resources.iter().any(|resource| {
                matches!(
                    resource.status,
                    Some(DiffStatus::Missing | DiffStatus::ParentMissing)
                )
            }) {
                DeploymentStatus::Incomplete
            } else if resources
                .iter()
                .any(|resource| resource.status != Some(DiffStatus::UpToDate))
            {
                DeploymentStatus::Changed
            } else {
                DeploymentStatus::Ok
            };
            // after the status: a deploy leaves them alone, so they would be a change for ever
            resources.extend(left_out(deployment));
            deployment_state(deployment, status, resources, None)
        }
        Err(error) => deployment_state(
            deployment,
            DeploymentStatus::Unknown,
            found(deployment)
                .into_iter()
                .chain(left_out(deployment))
                .collect(),
            Some(with_causes(&error)),
        ),
    }
}

async fn compare(
    provider: &HetznerProviderRuntime,
    deployment: &DiscoveredDeployment,
) -> Result<Vec<ResourceState>> {
    // a list applies nothing: a duplicate or a refused recreate shows, it does not fail
    let diffs = ObservedSpec::of(deployment)?.compare(provider).await?;
    Ok(diffs
        .into_iter()
        .filter_map(|diff| {
            let kind = ResourceKind::of(&diff.resource)?;
            let detail = detail(deployment, kind, &diff.resource.name);
            let name = diff.resource.name;
            Some(ResourceState {
                kind,
                name,
                status: Some(diff.status),
                // a duplicate says which resource it duplicates
                changes: diff
                    .changes
                    .iter()
                    .map(|change| change.log_text())
                    .chain(diff.duplicate_message.clone())
                    .collect(),
                detail,
            })
        })
        .collect())
}

/// a deploy uses the first resource of a kind, the user removes the others
fn left_out(deployment: &DiscoveredDeployment) -> Vec<ResourceState> {
    deployment
        .left_out
        .iter()
        .map(|left_out| ResourceState {
            kind: left_out.kind,
            name: left_out.name.clone(),
            status: Some(DiffStatus::Duplicate),
            changes: vec![format!(
                "{} is a second one of the deployment, a deploy leaves it alone",
                left_out.name
            )],
            detail: Some("duplicate".to_string()),
        })
        .collect()
}

/// the resources as found, without a diff
fn found(deployment: &DiscoveredDeployment) -> Vec<ResourceState> {
    let mut found: Vec<(ResourceKind, &str)> = Vec::new();
    found.extend(
        deployment
            .ssh_key
            .iter()
            .map(|key| (ResourceKind::SshKey, key.name.as_str())),
    );
    found.extend(
        deployment
            .data_volume
            .iter()
            .map(|volume| (ResourceKind::Volume, volume.name.as_str())),
    );
    found.extend(
        deployment
            .primary_ips()
            .map(|ip| (ResourceKind::PrimaryIp, ip.name.as_str())),
    );
    found.extend(
        deployment
            .firewall
            .iter()
            .map(|firewall| (ResourceKind::Firewall, firewall.name.as_str())),
    );
    found.extend(
        deployment
            .server
            .iter()
            .map(|server| (ResourceKind::Server, server.name.as_str())),
    );
    found
        .into_iter()
        .map(|(kind, name)| ResourceState {
            kind,
            name: name.to_string(),
            status: None,
            changes: Vec::new(),
            detail: detail(deployment, kind, name),
        })
        .collect()
}

fn deployment_state(
    deployment: &DiscoveredDeployment,
    status: DeploymentStatus,
    resources: Vec<ResourceState>,
    error: Option<String>,
) -> DeploymentState {
    DeploymentState {
        name: deployment.name.clone(),
        status,
        // of the server, else of a volume or a primary ip; the first when they differ, the error
        // of the state names them
        location: deployment
            .locations()
            .first()
            .map(|(_, location)| *location),
        dns_mode: deployment.dns_mode(),
        resources,
        error,
    }
}

/// the fingerprint of the key, the size of the volume, the address of a primary ip, the number of
/// firewall rules, the type, location and address of the server
fn detail(deployment: &DiscoveredDeployment, kind: ResourceKind, name: &str) -> Option<String> {
    match kind {
        ResourceKind::SshKey => deployment
            .ssh_key
            .as_ref()
            .filter(|key| key.name == name)
            .map(|key| key.fingerprint.clone()),
        ResourceKind::Volume => deployment
            .data_volume
            .as_ref()
            .filter(|volume| volume.name == name)
            .map(|volume| format!("{} GB", volume.size_gb)),
        ResourceKind::PrimaryIp => deployment
            .primary_ips()
            .find(|ip| ip.name == name)
            .map(|ip| ip.ip.clone()),
        ResourceKind::Firewall => deployment
            .firewall
            .as_ref()
            .filter(|firewall| firewall.name == name)
            .map(|firewall| format!("{} rules", firewall.rules.len())),
        ResourceKind::Server => deployment
            .server
            .as_ref()
            .filter(|server| server.name == name)
            .map(|server| {
                format!(
                    "{} in {}{}",
                    server.server_type,
                    server.location,
                    server
                        .public_ipv4
                        .as_ref()
                        .map(|ip| format!(", {ip}"))
                        .unwrap_or_default()
                )
            }),
        ResourceKind::DnsRecord => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::deployments::model::NAME_LABEL;
    use crate::core::deployments::model::fixtures::*;
    use crate::core::deployments::model::*;
    use sak_cloud::api::DiffStatus;
    use sak_cloud::hetzner::test_support::mock_api_all;
    use serde_json::json;

    #[tokio::test]
    async fn a_deployment_that_kept_only_its_volume_is_incomplete() {
        // a destroy without --delete-data keeps the volume with the name label, and no ssh key
        let (_server, api) = mock_api_all(&[
            ("servers", vec![]),
            ("ssh_keys", vec![]),
            ("firewalls", vec![]),
            (
                "volumes",
                vec![volume(3, "sak-gamma-data", "nbg1", named("gamma"))],
            ),
            ("primary_ips", vec![]),
        ])
        .await;
        let provider = crate::core::deployments::model::provider(api.clone());
        let deployments = discover(&api).await.unwrap();

        let gamma = state(&provider, &deployments[0]).await;

        assert_eq!(
            gamma.status,
            DeploymentStatus::Incomplete,
            "{:?}",
            gamma.error
        );
        assert_eq!(gamma.error, None);
        let key = gamma
            .resources
            .iter()
            .find(|resource| resource.kind == ResourceKind::SshKey)
            .unwrap();
        assert_eq!(key.status, Some(DiffStatus::Missing));
    }

    #[tokio::test]
    async fn a_deployment_that_cannot_be_compared_is_unknown_with_what_was_found() {
        // the volume and a primary ip in two locations: a deploy must not guess the location
        let (_server, api) = mock_api_all(&[
            ("servers", vec![]),
            ("ssh_keys", vec![key(8, "sak-delta", named("delta"))]),
            ("firewalls", vec![]),
            (
                "volumes",
                vec![volume(3, "sak-delta-data", "nbg1", named("delta"))],
            ),
            (
                "primary_ips",
                vec![ip(11, "sak-delta-ipv4", "ipv4", "hel1", named("delta"))],
            ),
        ])
        .await;
        let provider = crate::core::deployments::model::provider(api.clone());
        let deployments = discover(&api).await.unwrap();

        let delta = state(&provider, &deployments[0]).await;

        assert_eq!(delta.status, DeploymentStatus::Unknown);
        let error = delta.error.unwrap();
        assert!(error.contains("hel1") && error.contains("nbg1"), "{error}");
        let found: Vec<(ResourceKind, &str, Option<DiffStatus>)> = delta
            .resources
            .iter()
            .map(|resource| (resource.kind, resource.name.as_str(), resource.status))
            .collect();
        assert_eq!(
            found,
            vec![
                (ResourceKind::SshKey, "sak-delta", None),
                (ResourceKind::Volume, "sak-delta-data", None),
                (ResourceKind::PrimaryIp, "sak-delta-ipv4", None),
            ]
        );
        assert_eq!(delta.resources[1].detail.as_deref(), Some("16 GB"));
    }

    #[tokio::test]
    async fn the_state_shows_every_resource_a_deploy_declares() {
        let (_server, api) = project().await;
        let provider = crate::core::deployments::model::provider(api.clone());
        let deployments = discover(&api).await.unwrap();

        // beta has only its ssh key: all other resources that a deploy declares are missing
        let beta = state(&provider, &deployments[1]).await;
        assert_eq!(beta.status, DeploymentStatus::Incomplete);
        let resources: Vec<(ResourceKind, &str, DiffStatus)> = beta
            .resources
            .iter()
            .map(|resource| {
                (
                    resource.kind,
                    resource.name.as_str(),
                    resource.status.unwrap(),
                )
            })
            .collect();
        assert_eq!(
            resources,
            vec![
                (ResourceKind::SshKey, "sak-beta", DiffStatus::UpToDate),
                (ResourceKind::Volume, "sak-beta-data", DiffStatus::Missing),
                (
                    ResourceKind::PrimaryIp,
                    "sak-beta-ipv4",
                    DiffStatus::Missing
                ),
                (
                    ResourceKind::PrimaryIp,
                    "sak-beta-ipv6",
                    DiffStatus::Missing
                ),
                (ResourceKind::Firewall, "sak-beta", DiffStatus::Missing),
                (ResourceKind::Server, "sak-beta", DiffStatus::ParentMissing),
            ]
        );
    }

    #[tokio::test]
    async fn the_state_shows_the_dns_records_of_a_deployment_with_a_root_domain() {
        let labels = json!({ NAME_LABEL: "alpha" });
        let (_server, api) = mock_api_all(&[
            ("servers", vec![]),
            ("ssh_keys", vec![key(7, "sak-alpha", labels)]),
            ("firewalls", vec![]),
            ("volumes", vec![]),
            ("primary_ips", vec![]),
        ])
        .await;
        let provider = crate::core::deployments::model::provider(api.clone());
        let mut deployments = discover(&api).await.unwrap();
        // as its records in the zone tell (discover)
        deployments[0].domain = Some(("pelle.io".to_string(), DnsMode::Domain));

        let alpha = state(&provider, &deployments[0]).await;

        let records: Vec<&str> = alpha
            .resources
            .iter()
            .filter(|resource| resource.kind == ResourceKind::DnsRecord)
            .map(|resource| resource.name.as_str())
            .collect();
        // @ and * of the domain mode, each an A and an AAAA record
        assert_eq!(records.len(), 4, "{:?}", alpha.resources);
    }

    #[tokio::test]
    async fn a_server_created_with_another_key_is_a_change() {
        let mut other_key = key(7, "sak-alpha", named("alpha"));
        other_key["fingerprint"] = json!("aa:bb");
        let (_server, api) = mock_api_all(&[
            ("servers", vec![server(1, "sak-alpha", named("alpha"))]),
            ("ssh_keys", vec![other_key]),
            ("firewalls", vec![firewall(5, "sak-alpha", named("alpha"))]),
            (
                "volumes",
                vec![json!({
                    "id": 3, "name": "sak-alpha-data", "format": "ext4", "linux_device": "/dev/x", "size": 16,
                    "protection": { "delete": true }, "server": 1, "status": "available",
                    "location": { "id": 3, "name": "hel1" }, "labels": named("alpha")
                })],
            ),
            (
                "primary_ips",
                ["ipv4", "ipv6"]
                    .iter()
                    .enumerate()
                    .map(|(index, ip_type)| {
                        json!({
                            "id": 11 + index, "name": format!("sak-alpha-{ip_type}"), "ip": "1.2.3.4", "type": ip_type,
                            "assignee_id": 1, "assignee_type": "server", "auto_delete": false,
                            "protection": { "delete": true }, "location": { "id": 3, "name": "hel1" },
                            "labels": named("alpha")
                        })
                    })
                    .collect(),
            ),
        ])
        .await;
        let provider = crate::core::deployments::model::provider(api.clone());
        let deployments = discover(&api).await.unwrap();

        let alpha = state(&provider, &deployments[0]).await;

        // the labels of the server show that it was created with another key
        assert_eq!(
            alpha.status,
            DeploymentStatus::Changed,
            "{:?}",
            alpha.resources
        );
        let server = alpha
            .resources
            .iter()
            .find(|resource| resource.kind == ResourceKind::Server)
            .unwrap();
        assert!(
            server
                .changes
                .iter()
                .any(|change| change.starts_with("ssh keys should be")),
            "{:?}",
            server.changes
        );
        assert_eq!(server.detail.as_deref(), Some("cx23 in hel1, 1.2.3.4"));
    }

    #[tokio::test]
    async fn a_key_that_was_renamed_is_a_duplicate_that_names_it_and_its_server_misses_it() {
        let (_server, api) = mock_api_all(&[
            ("servers", vec![server(1, "sak-alpha", named("alpha"))]),
            // renamed in the console: a deploy would replace the key, Hetzner refuses it
            ("ssh_keys", vec![key(7, "sak-alpha-old", named("alpha"))]),
            ("firewalls", vec![firewall(5, "sak-alpha", named("alpha"))]),
            (
                "volumes",
                vec![volume(3, "sak-alpha-data", "hel1", named("alpha"))],
            ),
            (
                "primary_ips",
                vec![
                    ip(11, "sak-alpha-ipv4", "ipv4", "hel1", named("alpha")),
                    ip(12, "sak-alpha-ipv6", "ipv6", "hel1", named("alpha")),
                ],
            ),
        ])
        .await;
        let provider = crate::core::deployments::model::provider(api.clone());
        let deployments = discover(&api).await.unwrap();

        let alpha = state(&provider, &deployments[0]).await;

        // the key is a duplicate that names the renamed one, the server misses its key
        assert_eq!(
            alpha.status,
            DeploymentStatus::Incomplete,
            "{:?}",
            alpha.error
        );
        let key = alpha
            .resources
            .iter()
            .find(|resource| resource.kind == ResourceKind::SshKey && resource.name == "sak-alpha")
            .unwrap();
        assert_eq!(key.status, Some(DiffStatus::Duplicate));
        assert!(
            key.changes
                .iter()
                .any(|change| change.contains("sak-alpha-old")),
            "{:?}",
            key.changes
        );
        let server = alpha
            .resources
            .iter()
            .find(|resource| resource.kind == ResourceKind::Server)
            .unwrap();
        assert_eq!(server.status, Some(DiffStatus::ParentMissing));
    }

    #[test]
    fn kinds_and_statuses_are_snake_case_in_json() {
        assert_eq!(
            serde_json::to_value(ResourceKind::DnsRecord).unwrap(),
            json!("dns_record")
        );
        assert_eq!(
            serde_json::to_value(DeploymentStatus::Changed).unwrap(),
            json!("changed")
        );
    }

    #[tokio::test]
    async fn a_failed_request_says_its_cause() {
        // a port nothing listens on: the connection is refused
        let address = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let zero = std::time::Duration::ZERO;
        let api = sak_cloud::hetzner::api::HetznerApi::with_base_url(
            "token",
            &format!("http://{address}"),
        )
        .with_retry(sak_cloud::hetzner::api::Backoff::new(1, zero, zero));
        let error = api.ssh_keys().get(7).await.unwrap_err();
        let mut cause: &dyn std::error::Error = &error;
        while let Some(source) = cause.source() {
            cause = source;
        }
        let provider = crate::core::deployments::model::provider(std::sync::Arc::new(api));

        let state = state(&provider, &DiscoveredDeployment::new("alpha")).await;

        assert_eq!(state.status, DeploymentStatus::Unknown);
        let said = state.error.unwrap();
        assert!(said.contains(&cause.to_string()), "{said}");
    }

    #[tokio::test]
    async fn a_second_server_is_listed_but_does_not_change_the_status() {
        use crate::core::deployments::model::pinned;
        let mut second = server(2, "sak-web-2", json!({}));
        second["labels"] = pinned::labels();
        for (second, firewall, status) in [
            (None, true, DeploymentStatus::Ok),
            (Some(second.clone()), true, DeploymentStatus::Ok),
            // what is missing still counts next to it
            (Some(second), false, DeploymentStatus::Incomplete),
        ] {
            let mut resources = pinned::others();
            for (kind, items) in &mut resources {
                if *kind == "firewalls" && !firewall {
                    items.clear();
                }
            }
            let servers = std::iter::once(pinned::existing_today())
                .chain(second.clone())
                .collect();
            resources.push(("servers", servers));
            let (_server, api) = mock_api_all(&resources).await;
            let provider = crate::core::deployments::model::provider(api.clone());
            let deployments = discover(&api).await.unwrap();

            let web = state(&provider, &deployments[0]).await;

            assert_eq!(web.status, status, "{:?}", web.resources);
            let listed = web.resources.iter().any(|resource| {
                resource.name == "sak-web-2" && resource.status == Some(DiffStatus::Duplicate)
            });
            assert_eq!(listed, second.is_some());
        }
    }
}
