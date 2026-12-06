//! the tests of the deployments

mod apply;
mod detect;
mod dns;
mod input;
mod password;
pub(crate) mod plan;
mod prepare;

use super::messages::*;
use super::password::*;
use super::prepare::*;
use super::*;
use crate::core::ansible_roles::AnsibleRolesProvisioner;
use crate::core::container::ContainerRuntime;
use crate::core::deployments::model::PASSWORD_HASH_LABEL;
use crate::core::deployments::model::{
    DeploymentSpec, DiscoveredDeployment, DnsMode, MAX_NAME_LEN, ResourceKind, RootDomain,
};
use crate::core::error::{ErrorKind, SakadminError};
use crate::core::events::AnsibleEvent;
use crate::core::i18n::Hint;
use crate::core::progress::task_event;
use crate::core::providers::ProviderType;
use crate::core::smtp::{MAX_ADDRESS_LEN, MAX_HOST_LEN, check_smtp};
use crate::core::smtp::{default_sender, is_address};
use rust_i18n::t;
use sak_cloud::api::DiffStatus;
use sak_cloud::api::Resource;
use sak_cloud::hetzner::api::{HetznerApi, Location, ServerType};
use sak_cloud::hetzner::labels::HetznerLabels;
use std::sync::Arc;

/// a deployment of `alpha` whose server carries the password hash of `password`, and whose dns
/// records are in the zone of `domain` in its dns mode
fn deployment_with(password: &str, domain: Option<(&str, DnsMode)>) -> DiscoveredDeployment {
    let mut labels = serde_json::json!({});
    labels[PASSWORD_HASH_LABEL] =
        serde_json::json!(crate::core::keys::password_hash("alpha", password).unwrap());
    let server: sak_cloud::hetzner::api::servers::Server =
        serde_json::from_value(serde_json::json!({
            "id": 1, "name": "sak-alpha", "status": "running", "server_type": { "id": 1, "name": "cx23" },
            "image": { "id": 2, "name": "debian-13" }, "location": { "id": 3, "name": "nbg1" },
            "protection": { "delete": false, "rebuild": false }, "volumes": [],
            "public_net": { "ipv4": null, "ipv6": null }, "private_net": [],
            "labels": labels
        }))
        .unwrap();
    DiscoveredDeployment {
        name: "alpha".to_string(),
        server: Some(server.into()),
        domain: domain.map(|(root_domain, mode)| (root_domain.to_string(), mode)),
        ..Default::default()
    }
}

/// what a multi user deployment answers at `/v1/deployment`, the password of its mail server
/// when the backend tells it
fn running(
    smtp_password: Option<&str>,
    password_set: bool,
) -> crate::core::config::DeploymentSettings {
    crate::core::config::DeploymentSettings {
        name: "alpha".into(),
        dns_mode: "domain".into(),
        root_domain: "pelle.io".into(),
        user_mode: "multi".into(),
        admin_email: Some("admin@example.org".into()),
        smtp: Some(crate::core::config::RunningSmtp {
            host: "smtp.example.org".into(),
            port: 465,
            username: Some("user".into()),
            password_set,
            password: smtp_password.map(String::from),
            from: "sak@pelle.io".into(),
            tls: true,
            starttls: false,
        }),
        acme_ca: Some(acme_directory(AcmeCa::Staging).unwrap().to_string()),
    }
}

fn deploy() -> DeploymentRequest {
    DeploymentRequest {
        name: "alpha".into(),
        password: zeroize::Zeroizing::new("p".into()),
        password_repeat: zeroize::Zeroizing::new("p".into()),
        location: Location::nbg1,
        dns_mode: None,
        root_domain: None,
        intent: Intent::Deploy,
        delete_data: false,
        user_mode: None,
        acme_ca: None,
        smtp: None,
        admin_email: None,
        force: true,
    }
}

fn smtp(host: &str, port: u16) -> Smtp {
    Smtp {
        host: host.to_string(),
        port,
        username: "user".to_string(),
        password: "secret".to_string(),
        starttls: true,
        from: String::new(),
    }
}

/// settings as this version keeps them, of a multi user deployment with a mail server
fn kept() -> LocalSettings {
    LocalSettings {
        location: Some(Location::nbg1),
        dns_mode: Some(DnsMode::Subdomain),
        root_domain: Some("pelle.io".into()),
        user_mode: Some(UserMode::Multi),
        admin_email: None,
        smtp: Some(Smtp {
            host: "smtp.example.org".into(),
            port: 587,
            username: "sak".into(),
            password: "kept".into(),
            starttls: true,
            from: "sak@example.org".into(),
        }),
        acme_ca: Some(AcmeCa::Production),
        version: Some("1.0.0".into()),
        deployed_at: Some("2026-11-01T12:00:00+00:00".into()),
    }
}
