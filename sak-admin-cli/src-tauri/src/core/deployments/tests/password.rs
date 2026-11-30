//! the password of a deployment, and its api that needs it

use super::*;

#[test]
fn the_password_of_a_deployment_is_checked_against_its_server_or_its_key() {
    let name = "alpha";
    let password = "a password of sixteen";
    let hash = crate::core::keys::password_hash(name, password).unwrap();
    let key = crate::core::keys::derive_public_key(name, password).unwrap();
    let server: sak_cloud::hetzner::api::servers::Server =
        serde_json::from_value(serde_json::json!({
            "id": 1, "name": name, "status": "running", "server_type": { "id": 1, "name": "cx23" },
            "image": { "id": 2, "name": "debian-13" }, "location": { "id": 3, "name": "hel1" },
            "protection": { "delete": false, "rebuild": false }, "volumes": [],
            "public_net": { "ipv4": null, "ipv6": null }, "private_net": [],
            "labels": { PASSWORD_HASH_LABEL: hash }
        }))
        .unwrap();
    let blob = key.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    let ssh_key: sak_cloud::hetzner::api::ssh_keys::SshKey =
        serde_json::from_value(serde_json::json!({
            "id": 7, "name": name, "fingerprint": "aa", "public_key": blob, "labels": {}
        }))
        .unwrap();

    let with_server = DiscoveredDeployment {
        name: name.to_string(),
        server: Some(server.into()),
        ..Default::default()
    };
    assert!(verify_password(&with_server, name, password).is_ok());
    assert!(verify_password(&with_server, name, "another password here").is_err());

    let with_key = DiscoveredDeployment {
        name: name.to_string(),
        ssh_key: Some(ssh_key.into()),
        ..Default::default()
    };
    assert!(verify_password(&with_key, name, password).is_ok());
    assert!(verify_password(&with_key, name, "another password here").is_err());
}

#[test]
fn the_api_is_below_the_root_domain_and_dns_mode_of_the_records() {
    let password = "a password of sixteen";
    let domain = deployment_with(password, Some(("pelle.io", DnsMode::Domain)));
    let subdomain = deployment_with(password, Some(("pelle.io", DnsMode::Subdomain)));

    let (url, key) = config_endpoint(&domain, "alpha", password).unwrap();
    assert_eq!(url, "https://api.pelle.io");
    assert_eq!(
        key.public_key(),
        crate::core::keys::api_key("alpha", password)
            .unwrap()
            .public_key()
    );
    assert_eq!(
        config_endpoint(&subdomain, "alpha", password).unwrap().0,
        "https://api.alpha.pelle.io"
    );
}

#[test]
fn config_show_refuses_a_wrong_password_before_any_request() {
    let deployment = deployment_with("a password of sixteen", Some(("pelle.io", DnsMode::Domain)));
    // no address and no key come out of it, so nothing is sent
    assert_eq!(
        config_endpoint(&deployment, "alpha", "another password here").err(),
        Some(
            t!("common.deployments.wrong_password", name = "alpha")
                .to_string()
                .into()
        )
    );
}

#[test]
fn a_deployment_without_dns_records_has_no_api_and_says_so() {
    let password = "a password of sixteen";
    let deployment = deployment_with(password, None);
    assert_eq!(
        config_endpoint(&deployment, "alpha", password).err(),
        Some(
            SakadminError::from(t!("common.config.no_root_domain", name = "alpha").to_string())
                .with_hint(Hint::RootDomain)
        )
    );
}

#[test]
fn config_show_refuses_a_deployment_with_nothing_to_check_the_password_against() {
    let deployment = DiscoveredDeployment {
        name: "alpha".to_string(),
        ..Default::default()
    };
    assert_eq!(
        config_endpoint(&deployment, "alpha", "a password of sixteen").err(),
        Some(
            t!("common.deployments.unverifiable", name = "alpha")
                .to_string()
                .into()
        )
    );
}

#[test]
fn every_hash_on_the_resources_has_to_match() {
    let (name, password) = ("alpha", "a password of sixteen");
    let hash = crate::core::keys::password_hash(name, password).unwrap();
    let other = crate::core::keys::password_hash(name, "another password here").unwrap();
    assert!(check_password(&[hash.clone(), hash.clone()], None, name, password).is_ok());
    // one resource of another password is enough to stop
    assert!(check_password(&[hash.clone(), other], None, name, password).is_err());
    // a hash wins over the key, a key of another password is not asked
    assert!(check_password(&[hash], Some("ssh-ed25519 AAAA"), name, password).is_ok());
    // nothing to check against, a data volume left without a hash: refused, not any password
    assert_eq!(
        check_password(&[], None, name, password),
        Err(t!("common.deployments.unverifiable", name = name).to_string())
    );
}
