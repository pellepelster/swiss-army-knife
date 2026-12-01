//! the deployments of a project, found by the name label on their resources; their dns records
//! tell the root domain and the dns mode

use crate::core::deployments::model::ResourceKind;
use crate::core::deployments::model::spec::{IPV4_SUFFIX, IPV6_SUFFIX};
use crate::core::deployments::model::{
    DATA_VOLUME_SUFFIX, DnsMode, RESOURCE_PREFIX, frontend_host,
};
use crate::core::deployments::model::{NAME_LABEL, VERSION_LABEL};
use sak_cloud::api::{Labels, Result};
use sak_cloud::hetzner::api::zones::RRSet;
use sak_cloud::hetzner::api::{HetznerApi, ListQuery, Location};
use sak_cloud::hetzner::dns_zone::HetznerDnsZoneListing;
use sak_cloud::hetzner::firewall::HetznerFirewallRuntime;
use sak_cloud::hetzner::primary_ip::HetznerPrimaryIpRuntime;
use sak_cloud::hetzner::server::HetznerServerRuntime;
use sak_cloud::hetzner::ssh_key::HetznerSshKeyRuntime;
use sak_cloud::hetzner::volume::HetznerVolumeRuntime;
use std::collections::BTreeMap;

/// the resources of a deployment in the cloud: the resources with its name label
#[derive(Clone, Debug, Default)]
pub struct DiscoveredDeployment {
    pub name: String,
    pub ssh_key: Option<HetznerSshKeyRuntime>,
    pub firewall: Option<HetznerFirewallRuntime>,
    pub server: Option<HetznerServerRuntime>,
    /// the volume of its declared name, `sak-<name>-data`
    pub data_volume: Option<HetznerVolumeRuntime>,
    /// the primary ip of its declared name, `sak-<name>-ipv4`
    pub ipv4: Option<HetznerPrimaryIpRuntime>,
    /// the primary ip of its declared name, `sak-<name>-ipv6`
    pub ipv6: Option<HetznerPrimaryIpRuntime>,
    /// the other resources with its name label: a second server, ssh key or firewall, a volume or
    /// primary ip of another name. Kept so the list shows them and the password is checked against
    /// their hashes too
    pub left_out: Vec<LeftOut>,
    /// the root domain whose zone has its dns records and the dns mode their names tell; none
    /// without records
    pub domain: Option<(String, DnsMode)>,
}

/// see `DiscoveredDeployment::left_out`
#[derive(Clone, Debug)]
pub struct LeftOut {
    pub kind: ResourceKind,
    pub name: String,
    pub labels: Labels,
}

impl DiscoveredDeployment {
    pub(super) fn new(name: &str) -> Self {
        DiscoveredDeployment {
            name: name.to_string(),
            ..Default::default()
        }
    }

    /// the dns mode its dns records tell; none without records
    pub fn dns_mode(&self) -> Option<DnsMode> {
        self.domain.as_ref().map(|(_, mode)| *mode)
    }

    /// the root domain whose zone has its dns records; none without records
    pub fn root_domain(&self) -> Option<String> {
        self.domain
            .as_ref()
            .map(|(root_domain, _)| root_domain.clone())
    }

    /// the version of sak that last created or deployed it, as its resources tell
    pub fn version(&self) -> Option<String> {
        self.label(VERSION_LABEL).cloned()
    }

    /// the url of its frontend, `https://sak.<base domain>`; none without dns records
    pub fn frontend_url(&self) -> Option<String> {
        let root_domain = self.root_domain()?;
        let dns_mode = self.dns_mode().unwrap_or_default();
        Some(format!(
            "https://{}",
            frontend_host(&self.name, dns_mode, &root_domain)
        ))
    }

    /// the location of its server, else of its volume, else of its primary ips. Resources in
    /// different locations are an error that names them: a deploy must not guess
    pub fn location(&self) -> std::result::Result<Option<Location>, String> {
        let found = self.locations();
        let Some((_, location)) = found.first() else {
            return Ok(None);
        };
        if found.iter().any(|(_, other)| other != location) {
            let all: Vec<String> = found
                .iter()
                .map(|(resource, location)| format!("{resource} in {location}"))
                .collect();
            return Err(all.join(", "));
        }
        Ok(Some(*location))
    }

    fn leave_out(&mut self, kind: ResourceKind, name: String, labels: Labels) {
        self.left_out.push(LeftOut { kind, name, labels });
    }

    /// the location of each of its server, volume and primary ips, in this order
    pub(super) fn locations(&self) -> Vec<(String, Location)> {
        let mut found: Vec<(String, Location)> = Vec::new();
        found.extend(
            self.server
                .iter()
                .map(|server| (format!("server '{}'", server.name), server.location)),
        );
        found.extend(
            self.data_volume
                .iter()
                .map(|volume| (format!("volume '{}'", volume.name), volume.location)),
        );
        found.extend(
            self.primary_ips()
                .map(|ip| (format!("primary ip '{}'", ip.name), ip.location)),
        );
        found
    }

    /// its primary ips, ipv4 first
    pub(super) fn primary_ips(&self) -> impl Iterator<Item = &HetznerPrimaryIpRuntime> {
        self.ipv4.iter().chain(self.ipv6.iter())
    }

    /// the labels of each of its resources, in this order: server, ssh key, firewall, primary ips,
    /// volume, the ones left out
    pub fn labels(&self) -> Vec<&Labels> {
        let mut labels: Vec<&Labels> = Vec::new();
        labels.extend(self.server.iter().map(|server| &server.labels));
        labels.extend(self.ssh_key.iter().map(|key| &key.labels));
        labels.extend(self.firewall.iter().map(|firewall| &firewall.labels));
        labels.extend(self.primary_ips().map(|ip| &ip.labels));
        labels.extend(self.data_volume.iter().map(|volume| &volume.labels));
        labels.extend(self.left_out.iter().map(|left_out| &left_out.labels));
        labels
    }

    /// the value on the first resource that has it, in the order of `labels`
    pub(super) fn label(&self, key: &str) -> Option<&String> {
        self.labels().into_iter().find_map(|labels| labels.get(key))
    }
}

/// sorted by name. A deployment has the server, ssh key and firewall of its declared name, else the
/// first one found (one that was renamed is still reached), and the volume and primary ips of their
/// declared names; any other resource with its name label is `left_out`
pub async fn discover(api: &HetznerApi) -> Result<Vec<DiscoveredDeployment>> {
    let query = ListQuery::new().label_exists(NAME_LABEL);
    let mut deployments = find_resources(api, &query).await?;
    let zones = api.zones();
    for zone in zones.list(&ListQuery::new()).await? {
        for rrset in zones.rrsets(&zone.name).list(&query).await? {
            add_domain(&mut deployments, &zone.name, &rrset);
        }
    }
    Ok(deployments.into_values().collect())
}

/// `discover` with the zones read already, in the order of the api (`list_in_order`): a deployment
/// with records in two zones has the first one
pub async fn discover_in(
    api: &HetznerApi,
    zones: &[HetznerDnsZoneListing],
) -> Result<Vec<DiscoveredDeployment>> {
    let query = ListQuery::new().label_exists(NAME_LABEL);
    let mut deployments = find_resources(api, &query).await?;
    for listing in zones {
        for rrset in &listing.rrsets {
            add_domain(&mut deployments, &listing.zone.name, rrset);
        }
    }
    Ok(deployments.into_values().collect())
}

/// the deployments by their name, without their domains
async fn find_resources(
    api: &HetznerApi,
    query: &ListQuery,
) -> Result<BTreeMap<String, DiscoveredDeployment>> {
    let mut deployments: BTreeMap<String, DiscoveredDeployment> = BTreeMap::new();

    for server in api.servers().list(query).await? {
        let Some(deployment) = of(&mut deployments, &server.labels) else {
            continue;
        };
        let declared = declared(&deployment.name, "");
        let found = server.into();
        if let Some(other) = keep(&mut deployment.server, found, &declared, |found| {
            &found.name
        }) {
            deployment.leave_out(ResourceKind::Server, other.name, other.labels);
        }
    }
    for key in api.ssh_keys().list(query).await? {
        let Some(deployment) = of(&mut deployments, &key.labels) else {
            continue;
        };
        let declared = declared(&deployment.name, "");
        let found = key.into();
        if let Some(other) = keep(&mut deployment.ssh_key, found, &declared, |found| {
            &found.name
        }) {
            deployment.leave_out(ResourceKind::SshKey, other.name, other.labels);
        }
    }
    for firewall in api.firewalls().list(query).await? {
        let Some(deployment) = of(&mut deployments, &firewall.labels) else {
            continue;
        };
        let declared = declared(&deployment.name, "");
        let found = HetznerFirewallRuntime::from_firewall(firewall);
        if let Some(other) = keep(&mut deployment.firewall, found, &declared, |found| {
            &found.name
        }) {
            deployment.leave_out(ResourceKind::Firewall, other.name, other.labels);
        }
    }
    for volume in api.volumes().list(query).await? {
        let Some(deployment) = of(&mut deployments, &volume.labels) else {
            continue;
        };
        if volume.name == declared(&deployment.name, DATA_VOLUME_SUFFIX) {
            deployment.data_volume = Some(volume.into());
        } else {
            deployment.leave_out(ResourceKind::Volume, volume.name, volume.labels);
        }
    }
    for ip in api.primary_ips().list(query).await? {
        let Some(deployment) = of(&mut deployments, &ip.labels) else {
            continue;
        };
        if ip.name == declared(&deployment.name, IPV4_SUFFIX) {
            deployment.ipv4 = Some(ip.into());
        } else if ip.name == declared(&deployment.name, IPV6_SUFFIX) {
            deployment.ipv6 = Some(ip.into());
        } else {
            deployment.leave_out(ResourceKind::PrimaryIp, ip.name, ip.labels);
        }
    }
    Ok(deployments)
}

/// keeps `found` when there is none yet, or when it and not the one that is there has the `declared`
/// name; the other one of the two
fn keep<T>(kept: &mut Option<T>, found: T, declared: &str, name: impl Fn(&T) -> &str) -> Option<T> {
    match kept {
        None => kept.replace(found),
        Some(there) if name(there) != declared && name(&found) == declared => kept.replace(found),
        Some(_) => Some(found),
    }
}

/// the root domain and the dns mode of the deployment of the record, the first one found
fn add_domain(deployments: &mut BTreeMap<String, DiscoveredDeployment>, zone: &str, rrset: &RRSet) {
    let Some(deployment) = rrset
        .labels
        .get(NAME_LABEL)
        .and_then(|name| deployments.get_mut(name))
    else {
        return;
    };
    if let Some(mode) = DnsMode::of_record(&rrset.name, &deployment.name) {
        deployment.domain.get_or_insert((zone.to_string(), mode));
    }
}

/// `sak-<name><suffix>`; names are unique per kind in a project, so one resource has it at most
fn declared(name: &str, suffix: &str) -> String {
    format!("{RESOURCE_PREFIX}{name}{suffix}")
}

/// the deployment of the labels, added when it is not there yet; none without the name label
fn of<'a>(
    deployments: &'a mut BTreeMap<String, DiscoveredDeployment>,
    labels: &Labels,
) -> Option<&'a mut DiscoveredDeployment> {
    let name = labels.get(NAME_LABEL)?;
    Some(
        deployments
            .entry(name.clone())
            .or_insert_with(|| DiscoveredDeployment::new(name)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::deployments::model::fixtures::*;
    use crate::core::deployments::model::*;
    use sak_cloud::hetzner::api::{Location, ServerType};
    use sak_cloud::hetzner::test_support::mock_api_all;

    #[tokio::test]
    async fn a_second_server_is_left_out_listed_and_its_labels_count() {
        let mut second = named("alpha");
        second["sak.pelle.io/password-hash"] = json!("another");
        let (_server, api) = mock_api_all(&[
            (
                "servers",
                vec![
                    server(1, "sak-alpha", named("alpha")),
                    server(2, "sak-alpha-2", second),
                ],
            ),
            ("ssh_keys", vec![key(7, "sak-alpha", named("alpha"))]),
            ("firewalls", vec![]),
            ("volumes", vec![]),
            ("primary_ips", vec![]),
        ])
        .await;

        let deployments = discover(&api).await.unwrap();
        let alpha = &deployments[0];
        assert_eq!(alpha.server.as_ref().unwrap().name, "sak-alpha");
        assert_eq!(alpha.left_out.len(), 1);
        assert_eq!(alpha.left_out[0].kind, ResourceKind::Server);
        assert_eq!(alpha.left_out[0].name, "sak-alpha-2");
        // its hash is among the labels a password is checked against
        assert!(alpha.labels().iter().any(|labels| {
            labels.get("sak.pelle.io/password-hash") == Some(&"another".to_string())
        }));

        let provider = crate::core::deployments::model::provider(api.clone());
        let listed = state(&provider, alpha).await;
        assert!(
            listed
                .resources
                .iter()
                .any(|resource| resource.name == "sak-alpha-2"
                    && resource.status == Some(sak_cloud::api::DiffStatus::Duplicate))
        );
        assert_ne!(listed.status, DeploymentStatus::Ok);
    }
    use serde_json::json;

    /// whatever the order of the api: a second one is never taken for the one of the deployment
    #[tokio::test]
    async fn the_resource_of_the_declared_name_is_the_one_else_the_first_one_found() {
        let of = |kind: &str, names: &[&str]| -> Vec<serde_json::Value> {
            let make = |(at, name): (usize, &&str)| {
                let (id, labels) = (at as u64 + 1, named("alpha"));
                match kind {
                    "servers" => server(id, name, labels),
                    "ssh_keys" => key(id, name, labels),
                    _ => firewall(id, name, labels),
                }
            };
            names.iter().enumerate().map(make).collect()
        };
        for (names, kept, left_out) in [
            (
                &["sak-alpha-2", "sak-alpha", "other"][..],
                "sak-alpha",
                &["sak-alpha-2", "other"][..],
            ),
            (&["sak-alpha", "sak-alpha-2"], "sak-alpha", &["sak-alpha-2"]),
            // renamed in the console: ssh, the maintenance and a backup still reach the server
            (&["renamed", "other"], "renamed", &["other"]),
        ] {
            let (_server, api) = mock_api_all(&[
                ("servers", of("servers", names)),
                ("ssh_keys", of("ssh_keys", names)),
                ("firewalls", of("firewalls", names)),
                ("volumes", vec![]),
                ("primary_ips", vec![]),
            ])
            .await;

            let deployments = discover(&api).await.unwrap();

            assert_eq!(deployments.len(), 1);
            let alpha = &deployments[0];
            assert_eq!(alpha.server.as_ref().unwrap().name, kept);
            assert_eq!(alpha.ssh_key.as_ref().unwrap().name, kept);
            assert_eq!(alpha.firewall.as_ref().unwrap().name, kept);
            for kind in [
                ResourceKind::Server,
                ResourceKind::SshKey,
                ResourceKind::Firewall,
            ] {
                let others = alpha.left_out.iter().filter(|other| other.kind == kind);
                let others: Vec<&str> = others.map(|other| other.name.as_str()).collect();
                assert_eq!(others, left_out, "{kind:?}");
            }
        }
    }

    /// with records in two zones the first one of the api counts, not the first one by its name: the
    /// list and a deploy must not take another root domain
    #[tokio::test]
    async fn the_zones_read_before_tell_the_same_domain_in_the_order_of_the_api() {
        use sak_cloud::hetzner::test_support::{page, rrset, zone};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        let (server, api) = mock_api_all(&[
            ("servers", vec![]),
            ("ssh_keys", vec![key(7, "sak-alpha", named("alpha"))]),
            ("firewalls", vec![]),
            ("volumes", vec![]),
            ("primary_ips", vec![]),
            (
                "zones",
                vec![
                    zone(1, "z.example", json!({})),
                    zone(2, "a.example", json!({})),
                ],
            ),
        ])
        .await;
        for (id, zone, record) in [(1, "z.example", "@"), (2, "a.example", "alpha")] {
            let records = vec![
                rrset(id, "mail", json!({})),
                rrset(id, record, named("alpha")),
            ];
            Mock::given(method("GET"))
                .and(path(format!("/zones/{zone}/rrsets")))
                .respond_with(ResponseTemplate::new(200).set_body_json(page("rrsets", records)))
                .mount(&server)
                .await;
        }
        let provider = crate::core::deployments::model::provider(api.clone());

        let read = discover(&api).await.unwrap();
        let zones = provider.dns_zones().list_in_order().await.unwrap();
        let read_before = discover_in(&api, &zones).await.unwrap();

        let expected = Some(("z.example".to_string(), DnsMode::Domain));
        assert_eq!(read[0].domain, expected);
        assert_eq!(read_before[0].domain, expected);
    }

    #[tokio::test]
    async fn the_records_of_a_deployment_tell_its_root_domain_and_dns_mode() {
        use sak_cloud::hetzner::test_support::{rrset, zone};
        use wiremock::matchers::{method, path};
        use wiremock::{Mock, ResponseTemplate};
        let alpha = json!({ NAME_LABEL: "alpha" });
        let beta = json!({ NAME_LABEL: "beta" });
        let (server, api) = mock_api_all(&[
            ("servers", vec![]),
            (
                "ssh_keys",
                vec![
                    key(7, "sak-alpha", alpha.clone()),
                    key(8, "sak-beta", beta.clone()),
                ],
            ),
            ("firewalls", vec![]),
            ("volumes", vec![]),
            ("primary_ips", vec![]),
            ("zones", vec![zone(1, "pelle.io", json!({}))]),
        ])
        .await;
        Mock::given(method("GET"))
            .and(path("/zones/pelle.io/rrsets"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                sak_cloud::hetzner::test_support::page(
                    "rrsets",
                    vec![
                        rrset(1, "@", alpha.clone()),
                        rrset(1, "*", alpha),
                        rrset(1, "www", beta),
                    ],
                ),
            ))
            .mount(&server)
            .await;

        let deployments = discover(&api).await.unwrap();

        assert_eq!(deployments[0].root_domain().as_deref(), Some("pelle.io"));
        assert_eq!(deployments[0].dns_mode(), Some(DnsMode::Domain));
        assert_eq!(
            deployments[0].frontend_url().as_deref(),
            Some("https://sak.pelle.io")
        );
        // www is no name of the deployment beta: no root domain for it
        assert_eq!(deployments[1].root_domain(), None);
    }

    #[tokio::test]
    async fn a_volume_and_a_primary_ip_of_another_name_are_left_out_and_listed() {
        let labels = json!({ NAME_LABEL: "alpha" });
        let mut old = volume(4, "sak-alpha-old", "hel1", labels.clone());
        old["size"] = json!(64);
        let mut data = volume(3, "sak-alpha-data", "hel1", labels.clone());
        data["size"] = json!(32);
        let (_server, api) = mock_api_all(&[
            ("servers", vec![]),
            ("ssh_keys", vec![key(7, "sak-alpha", labels.clone())]),
            ("firewalls", vec![]),
            // listed first, the volume of another name must not set the declared size
            ("volumes", vec![old, data]),
            (
                "primary_ips",
                vec![
                    ip(10, "sak-alpha-old", "ipv4", "hel1", labels.clone()),
                    ip(11, "sak-alpha-ipv4", "ipv4", "hel1", labels.clone()),
                ],
            ),
        ])
        .await;

        let deployments = discover(&api).await.unwrap();
        let alpha = &deployments[0];
        assert_eq!(alpha.data_volume.as_ref().unwrap().name, "sak-alpha-data");
        assert_eq!(alpha.ipv4.as_ref().unwrap().name, "sak-alpha-ipv4");
        assert!(alpha.ipv6.is_none());
        let left_out: Vec<(ResourceKind, &str)> = alpha
            .left_out
            .iter()
            .map(|left_out| (left_out.kind, left_out.name.as_str()))
            .collect();
        assert_eq!(
            left_out,
            vec![
                (ResourceKind::Volume, "sak-alpha-old"),
                (ResourceKind::PrimaryIp, "sak-alpha-old"),
            ]
        );

        let provider = crate::core::deployments::model::provider(api.clone());
        let listed = state(&provider, alpha).await;
        assert_eq!(listed.error, None);
        let statuses: Vec<(ResourceKind, &str, Option<sak_cloud::api::DiffStatus>)> = listed
            .resources
            .iter()
            .filter(|resource| {
                matches!(
                    resource.kind,
                    ResourceKind::Volume | ResourceKind::PrimaryIp
                )
            })
            .map(|resource| (resource.kind, resource.name.as_str(), resource.status))
            .collect();
        use sak_cloud::api::DiffStatus::{Duplicate, Missing, UpToDate};
        assert_eq!(
            statuses,
            vec![
                (ResourceKind::Volume, "sak-alpha-data", Some(UpToDate)),
                (ResourceKind::PrimaryIp, "sak-alpha-ipv4", Some(UpToDate)),
                (ResourceKind::PrimaryIp, "sak-alpha-ipv6", Some(Missing)),
                (ResourceKind::Volume, "sak-alpha-old", Some(Duplicate)),
                (ResourceKind::PrimaryIp, "sak-alpha-old", Some(Duplicate)),
            ]
        );
    }

    #[tokio::test]
    async fn discover_groups_the_labeled_resources_by_name() {
        let (_server, api) = project().await;

        let deployments = discover(&api).await.unwrap();

        let names: Vec<&str> = deployments
            .iter()
            .map(|deployment| deployment.name.as_str())
            .collect();
        assert_eq!(names, vec!["alpha", "beta"]);
        assert!(
            deployments[0].server.is_some()
                && deployments[0].ssh_key.is_some()
                && deployments[0].firewall.is_some()
        );
        assert!(
            deployments[1].server.is_none()
                && deployments[1].ssh_key.is_some()
                && deployments[1].firewall.is_none()
        );
    }

    #[tokio::test]
    async fn a_server_of_an_unknown_type_location_and_status_is_listed_and_not_recreated() {
        // what Hetzner may answer after this release: a new type, location and status
        let mut alpha = server(1, "sak-alpha", named("alpha"));
        alpha["server_type"]["name"] = json!("cx99");
        alpha["location"]["name"] = json!("xyz1");
        alpha["status"] = json!("frozen");
        let (_server, api) = mock_api_all(&[
            ("servers", vec![alpha]),
            ("ssh_keys", vec![key(7, "sak-alpha", named("alpha"))]),
            ("firewalls", vec![]),
            ("volumes", vec![]),
            ("primary_ips", vec![]),
        ])
        .await;
        let deployments = discover(&api).await.unwrap();
        let server = deployments[0].server.as_ref().unwrap();
        assert_eq!(server.server_type, ServerType::unknown);
        assert_eq!(server.location, Location::unknown);

        let provider = crate::core::deployments::model::provider(api.clone());
        let alpha = state(&provider, &deployments[0]).await;
        assert_eq!(alpha.error, None);
        let changes: Vec<&String> = alpha
            .resources
            .iter()
            .filter(|resource| resource.kind == ResourceKind::Server)
            .flat_map(|resource| &resource.changes)
            .collect();
        assert!(
            changes
                .iter()
                .all(|change| !change.starts_with("type") && !change.starts_with("location")),
            "{changes:?}"
        );
    }

    #[test]
    fn the_location_of_a_deployment_is_its_servers_else_its_volumes_else_its_addresses() {
        let volume: sak_cloud::hetzner::api::volumes::Volume = serde_json::from_value(json!({
            "id": 3, "name": "sak-alpha-data", "format": "ext4", "linux_device": "/dev/x", "size": 16,
            "protection": { "delete": true }, "server": null, "status": "available",
            "location": { "id": 2, "name": "nbg1" }, "labels": {}
        }))
        .unwrap();
        let ip = |location: &str| -> sak_cloud::hetzner::api::primary_ips::PrimaryIp {
            serde_json::from_value(json!({
                "id": 11, "name": "sak-alpha-ipv4", "ip": "1.2.3.4", "type": "ipv4", "assignee_id": null,
                "assignee_type": "unassigned", "auto_delete": false, "protection": { "delete": true },
                "location": { "id": 3, "name": location }, "labels": {}
            }))
            .unwrap()
        };
        let mut deployment = DiscoveredDeployment::new("alpha");
        assert_eq!(deployment.location(), Ok(None));
        deployment.ipv4 = Some(ip("nbg1").into());
        assert_eq!(deployment.location(), Ok(Some(Location::nbg1)));
        // without a server, the volume gives the location
        deployment.data_volume = Some(volume.into());
        assert_eq!(deployment.location(), Ok(Some(Location::nbg1)));
        // resources in two locations: an error, no guess
        deployment.ipv4 = Some(ip("hel1").into());
        assert_eq!(
            deployment.location(),
            Err("volume 'sak-alpha-data' in nbg1, primary ip 'sak-alpha-ipv4' in hel1".to_string())
        );
    }
}
