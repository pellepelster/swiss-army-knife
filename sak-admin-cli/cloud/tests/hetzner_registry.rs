//! the whole thing against the real api: a backend with all it needs, an ssh key, a data volume, a primary ipv4 and ipv6, a firewall and a server, diffed, applied,
//! recreated after a change of its user data and destroyed through the registry

mod support;

use sak_cloud::api::{Applied, DiffStatus, Labels, Resource};
use sak_cloud::hetzner::firewall::{HetznerFirewall, inbound_icmp, inbound_tcp};
use sak_cloud::hetzner::primary_ip::HetznerPrimaryIp;
use sak_cloud::hetzner::server::HetznerServer;
use sak_cloud::hetzner::ssh_key::HetznerSshKey;
use sak_cloud::hetzner::volume::HetznerVolume;
use sak_cloud::providers::hetzner::HetznerProviderRuntime;
use support::{HetznerTest, MANAGED, TEST_ID_LABEL};

const PUBLIC_KEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIE+u0dEVRZDzzp4E1teCqF49r8ig3YEk8eaPqNWfDcPb pelle@fry";

#[tokio::test]
async fn backend_flow() {
    let Some(hetzner) = HetznerTest::start() else {
        return;
    };

    hetzner
        .run(|hetzner| async move {
            let cloud_name = format!("test-{}", hetzner.test_id);
            // the owner of every resource, checked by their lookups
            let identity = Labels::from([(TEST_ID_LABEL.to_string(), hetzner.test_id.clone())]);
            let location = hetzner.location();
            let server_type = hetzner.server_type();
            let provider = HetznerProviderRuntime::from_api(hetzner.api.clone(), MANAGED);

            let declare = |user_data: &str, recreatable: bool| {
                let labels = || hetzner.labels.clone();
                let owner = || identity.clone();
                let key = HetznerSshKey::new(&cloud_name, PUBLIC_KEY)
                    .with_labels(labels())
                    .with_identity(owner());
                let volume = HetznerVolume::new(&format!("{cloud_name}-data"), location, 16)
                    .with_labels(labels())
                    .with_identity(owner());
                let ipv4 = HetznerPrimaryIp::ipv4(&format!("{cloud_name}-ipv4"), location)
                    .with_labels(labels())
                    .with_identity(owner());
                let ipv6 = HetznerPrimaryIp::ipv6(&format!("{cloud_name}-ipv6"), location)
                    .with_labels(labels())
                    .with_identity(owner());
                let firewall = HetznerFirewall::new(
                    &cloud_name,
                    vec![inbound_tcp("22"), inbound_tcp("443"), inbound_icmp()],
                )
                .applied_to(owner())
                .with_labels(labels())
                .with_identity(owner());
                let server = HetznerServer::new(&cloud_name, location, server_type, user_data)
                    .with_image("debian-13")
                    .with_ssh_keys(vec![key.as_lookup()])
                    .with_volumes(vec![volume.as_lookup()])
                    .with_ipv4(ipv4.as_lookup())
                    .with_ipv6(ipv6.as_lookup())
                    .with_labels(labels())
                    .with_identity(owner());
                let server_ref = server.resource_ref();
                let mut registry = provider.registry().owned_by(owner());
                // the server first on purpose, the registry orders by dependencies
                registry.add(server).unwrap();
                registry.add(firewall).unwrap();
                registry.add(key).unwrap();
                registry.add(volume).unwrap();
                registry.add(ipv4).unwrap();
                registry.add(ipv6).unwrap();
                if recreatable {
                    registry = registry.recreatable(server_ref);
                }
                registry
            };

            let registry = declare("#cloud-config\n", true);
            let diffs = registry.diff_all().await.unwrap();
            let statuses: Vec<DiffStatus> = diffs.iter().map(|diff| diff.status).collect();
            assert_eq!(
                statuses,
                vec![
                    DiffStatus::Missing,
                    DiffStatus::Missing,
                    DiffStatus::Missing,
                    DiffStatus::Missing,
                    DiffStatus::ParentMissing,
                    DiffStatus::Missing
                ],
                "{diffs:?}"
            );
            assert_eq!(diffs[4].resource.log_text, format!("server '{cloud_name}'"));

            let results = registry.apply_all().await.unwrap();
            let order: Vec<String> = results
                .iter()
                .map(|result| result.resource.log_text.clone())
                .collect();
            assert_eq!(
                order,
                vec![
                    format!("ssh key '{cloud_name}'"),
                    format!("volume '{cloud_name}-data'"),
                    format!("primary ip '{cloud_name}-ipv4'"),
                    format!("primary ip '{cloud_name}-ipv6'"),
                    format!("server '{cloud_name}'"),
                    format!("firewall '{cloud_name}'"),
                ]
            );
            assert!(
                results
                    .iter()
                    .all(|result| result.applied == Applied::Created)
            );

            let diffs = registry.diff_all().await.unwrap();
            assert!(
                diffs.iter().all(|diff| diff.status == DiffStatus::UpToDate),
                "{diffs:?}"
            );
            let results = registry.apply_all().await.unwrap();
            assert!(
                results
                    .iter()
                    .all(|result| result.applied == Applied::Unchanged)
            );

            // the server is not recreatable unless declared so: the plan refuses it
            let refused = declare("#cloud-config\npackage_update: true\n", false);
            let error = refused.diff_all().await.unwrap_err();
            assert!(
                matches!(error, sak_cloud::api::Error::RecreateRefused { .. }),
                "{error}"
            );

            let changed = declare("#cloud-config\npackage_update: true\n", true);
            let diffs = changed.diff_all().await.unwrap();
            let server = diffs
                .iter()
                .find(|diff| diff.resource.log_text.starts_with("server"))
                .unwrap();
            assert_eq!(server.status, DiffStatus::HasChanges);
            assert!(server.needs_recreate());
            assert_eq!(server.changes[0].name, "user data checksum");

            let results = changed.apply_all().await.unwrap();
            let server = results
                .iter()
                .find(|result| result.resource.log_text.starts_with("server"))
                .unwrap();
            assert_eq!(server.applied, Applied::Recreated);
            assert_eq!(
                results
                    .iter()
                    .filter(|result| result.applied == Applied::Unchanged)
                    .count(),
                5
            );
            let diffs = changed.diff_all().await.unwrap();
            assert!(
                diffs.iter().all(|diff| diff.status == DiffStatus::UpToDate),
                "{diffs:?}"
            );

            let destroyed = changed.destroy_all().await.unwrap();
            assert_eq!(destroyed.len(), 6);
            assert_eq!(destroyed[0].log_text, format!("firewall '{cloud_name}'"));
            assert_eq!(destroyed[1].log_text, format!("server '{cloud_name}'"));
            let diffs = changed.diff_all().await.unwrap();
            assert!(diffs.iter().all(|diff| matches!(
                diff.status,
                DiffStatus::Missing | DiffStatus::ParentMissing
            )));
        })
        .await;
}
