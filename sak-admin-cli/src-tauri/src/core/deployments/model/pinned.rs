//! the labels of the servers that exist, written out on purpose and not by the constants of the
//! code: with another key or value the plan of every existing server would recreate it

use crate::core::deployments::model::DeploymentSpec;
use crate::core::deployments::model::fixtures::*;
use sak_cloud::api::{DiffStatus, Labels, Resource};
use sak_cloud::hetzner::test_support::mock_api_all;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, ResponseTemplate};

/// the sha256 of the fingerprint of the ssh key of the tests
const SSH_KEYS: &str = "b500b5a03c1ddbd8b64d477d406ab9a11f985ad382d14fefa45541094599fcb9";

/// the sha256 of `#cloud-config\n`
const USER_DATA: &str = "88c95955b024402aa9572b663f7eeb134f01343bb92af27b50e97e72b22c565f";

fn declared() -> DeploymentSpec {
    let mut spec = web().with_version("0.1.2");
    spec.user_data = "#cloud-config\n".to_string();
    spec.public_key = key(7, "sak-web", labels())["public_key"]
        .as_str()
        .unwrap()
        .to_string();
    spec
}

/// the labels of every resource; its version is the one of an older sakadmin
pub(super) fn labels() -> Value {
    json!({
        "sak.pelle.io/name": "web",
        "sak.pelle.io/password-hash": "any-password-hash",
        "sak.pelle.io/version": "0.1.1",
    })
}

/// the resources of `web` as they exist, but for its server
pub(super) fn others() -> Vec<(&'static str, Vec<Value>)> {
    let firewall = json!({
        "id": 5, "name": "sak-web", "labels": labels(),
        "rules": declared().firewall().rules,
        "applied_to": [{
            "type": "label_selector",
            "label_selector": { "selector": "sak.pelle.io/name==web" },
        }],
    });
    vec![
        ("ssh_keys", vec![key(7, "sak-web", labels())]),
        ("firewalls", vec![firewall]),
        ("volumes", vec![volume(3, "sak-web-data", "hel1", labels())]),
        (
            "primary_ips",
            vec![
                ip(11, "sak-web-ipv4", "ipv4", "hel1", labels()),
                ip(12, "sak-web-ipv6", "ipv6", "hel1", labels()),
            ],
        ),
    ]
}

/// the server of `web` with the labels of its hashes as given
fn existing(hashes: Value) -> Value {
    let mut all = labels();
    for (key, value) in hashes.as_object().unwrap() {
        all[key] = value.clone();
    }
    let mut server = server(1, "sak-web", json!({}));
    server["labels"] = all;
    server["volumes"] = json!([3]);
    server["public_net"] = json!({
        "ipv4": { "id": 11, "ip": "1.2.3.4" }, "ipv6": { "id": 12, "ip": "2001:db8::/64" },
    });
    server
}

/// the hashes as they are written today
fn hashes() -> Value {
    json!({
        "sak.pelle.io/ssh-keys": &SSH_KEYS[..60],
        "sak.pelle.io/user-data": &USER_DATA[..60],
    })
}

/// the server of `web` as it exists today
pub(super) fn existing_today() -> Value {
    existing(hashes())
}

async fn statuses(server: Value) -> Vec<(String, DiffStatus, Vec<String>)> {
    let mut resources = others();
    resources.push(("servers", vec![server]));
    let (_mock, api) = mock_api_all(&resources).await;
    let provider = crate::core::deployments::model::provider(api);
    declared()
        .registry(&provider)
        .unwrap()
        .diff_all()
        .await
        .unwrap()
        .into_iter()
        .map(|diff| {
            let changes = diff.changes.iter().map(|change| change.log_text());
            (diff.resource.log_text, diff.status, changes.collect())
        })
        .collect()
}

#[tokio::test]
async fn an_existing_deployment_has_no_changes() {
    for hashes in [
        hashes(),
        // the full hashes of an older sakadmin, in two chunks
        json!({
            "sak.pelle.io/ssh-keys_0": &SSH_KEYS[..62],
            "sak.pelle.io/ssh-keys_1": &SSH_KEYS[62..],
            "sak.pelle.io/user-data_0": &USER_DATA[..62],
            "sak.pelle.io/user-data_1": &USER_DATA[62..],
        }),
    ] {
        let found = statuses(existing(hashes.clone())).await;
        assert_eq!(found.len(), 6);
        for (resource, status, changes) in found {
            assert_eq!(
                status,
                DiffStatus::UpToDate,
                "{resource}: {changes:?} with {hashes}"
            );
        }
    }
}

/// the check above can fail: with its hashes under other keys the plan recreates the server
#[tokio::test]
async fn a_server_with_its_hashes_under_other_keys_would_be_recreated() {
    let found = statuses(existing(json!({
        "other/ssh-keys": &SSH_KEYS[..60],
        "other/user-data": &USER_DATA[..60],
    })))
    .await;
    let (_, status, changes) = found
        .iter()
        .find(|(resource, ..)| resource == "server 'sak-web'")
        .unwrap();
    assert_eq!(*status, DiffStatus::HasChanges);
    for name in ["ssh keys", "user data checksum"] {
        assert!(
            changes.iter().any(|change| change.contains(name)),
            "{changes:?}"
        );
    }
}

#[tokio::test]
async fn a_new_server_is_created_with_these_labels() {
    let mut resources = others();
    resources.push(("servers", vec![]));
    let (mock, api) = mock_api_all(&resources).await;
    let available = volume(3, "sak-web-data", "hel1", labels());
    Mock::given(method("GET"))
        .and(path("/volumes/3"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "volume": available })))
        .mount(&mock)
        .await;
    // the request is all the test needs, its answer ends the apply
    Mock::given(method("POST"))
        .and(path("/servers"))
        .respond_with(
            ResponseTemplate::new(422).set_body_json(
                json!({ "error": { "code": "invalid_input", "message": "enough" } }),
            ),
        )
        .mount(&mock)
        .await;
    let provider = crate::core::deployments::model::provider(api);
    let server = declared().server();
    let name = server.as_lookup().name;
    let registry = declared().registry(&provider).unwrap();
    let error = registry.apply_all().await.unwrap_err();

    let created: Value = mock
        .received_requests()
        .await
        .unwrap()
        .iter()
        .find(|request| {
            request.method == wiremock::http::Method::POST && request.url.path() == "/servers"
        })
        .map(|request| request.body_json().unwrap())
        .unwrap_or_else(|| panic!("no create of the server: {error}"));
    assert_eq!(created["name"], json!(name));
    let sent: Labels = serde_json::from_value(created["labels"].clone()).unwrap();
    let expected: Labels = serde_json::from_value(json!({
        "sak.pelle.io/name": "web",
        "sak.pelle.io/password-hash": "any-password-hash",
        "sak.pelle.io/version": "0.1.2",
        "sak.pelle.io/ssh-keys": &SSH_KEYS[..60],
        "sak.pelle.io/user-data": &USER_DATA[..60],
    }))
    .unwrap();
    assert_eq!(sent, expected);
}
