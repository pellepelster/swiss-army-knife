//! a mock of the hetzner api for the unit tests of the provisioners, and with the feature
//! `test-support` for those of a crate that declares resources. It lists the given
//! resources and applies the name filter, so the diffs run without a cloud

use crate::api::Labels;
use crate::hetzner::ManagedLabels;
use crate::hetzner::api::{Backoff, HetznerApi};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

/// the managed labels of the tests of the provisioners
pub const MANAGED: ManagedLabels = ManagedLabels {
    ssh_keys: "example.com/ssh-keys",
    user_data: "example.com/user-data",
};

/// one page with `items` under `key`, `{ "volumes": [...], "meta": {...} }`
pub fn page(key: &str, items: Vec<Value>) -> Value {
    json!({ key: items, "meta": { "pagination": { "page": 1, "per_page": 50, "next_page": null, "total_entries": items.len() } } })
}

/// a mock that lists `items` at `/<key>`: a request with a name filter gets the item of that
/// name or nothing, a request without it gets every item. Keep the server while the api is used
pub async fn mock_api(key: &str, items: Vec<Value>) -> (MockServer, Arc<HetznerApi>) {
    mock_api_all(&[(key, items)]).await
}

/// `mock_api` for several resource types at once
pub async fn mock_api_all(resources: &[(&str, Vec<Value>)]) -> (MockServer, Arc<HetznerApi>) {
    let server = MockServer::start().await;
    for (key, items) in resources {
        let endpoint = format!("/{key}");
        for item in items {
            Mock::given(method("GET"))
                .and(path(&endpoint))
                .and(query_param("name", item["name"].as_str().unwrap()))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(page(key, vec![item.clone()])),
                )
                .mount(&server)
                .await;
        }
        let any_name = |request: &Request| request.url.query_pairs().any(|(key, _)| key == "name");
        Mock::given(method("GET"))
            .and(path(&endpoint))
            .and(any_name)
            .respond_with(ResponseTemplate::new(200).set_body_json(page(key, vec![])))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(&endpoint))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(key, items.clone())))
            .mount(&server)
            .await;
    }
    // a project without dns zones, unless a test mounts its own (discover asks for them)
    if !resources.iter().any(|(key, _)| *key == "zones") {
        Mock::given(method("GET"))
            .and(path("/zones"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page("zones", vec![])))
            .with_priority(u8::MAX)
            .mount(&server)
            .await;
    }
    let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(Backoff::new(
        1,
        Duration::ZERO,
        Duration::ZERO,
    ));
    (server, Arc::new(api))
}

pub fn labels(pairs: &[(&str, &str)]) -> Labels {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

pub fn zone(id: u64, name: &str, labels: Value) -> Value {
    json!({ "id": id, "name": name, "mode": "primary", "ttl": 3600, "protection": { "delete": false }, "status": "ok", "labels": labels })
}

pub fn rrset(zone: u64, name: &str, labels: Value) -> Value {
    json!({ "id": format!("{name}/A"), "name": name, "type": "A", "ttl": null, "protection": { "change": false }, "records": [{ "value": "1.2.3.4" }], "zone": zone, "labels": labels })
}

/// a mock of the project: `zones`, each with its rrsets. Keep the server while the api is used
pub async fn mock_zones(zones: &[(Value, Vec<Value>)]) -> (MockServer, Arc<HetznerApi>) {
    let server = MockServer::start().await;
    let all: Vec<Value> = zones.iter().map(|(zone, _)| zone.clone()).collect();
    Mock::given(method("GET"))
        .and(path("/zones"))
        .respond_with(ResponseTemplate::new(200).set_body_json(page("zones", all)))
        .mount(&server)
        .await;
    for (zone, rrsets) in zones {
        let endpoint = format!("/zones/{}/rrsets", zone["name"].as_str().unwrap());
        Mock::given(method("GET"))
            .and(path(endpoint))
            .respond_with(ResponseTemplate::new(200).set_body_json(page("rrsets", rrsets.clone())))
            .mount(&server)
            .await;
    }
    let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(Backoff::new(
        1,
        Duration::ZERO,
        Duration::ZERO,
    ));
    (server, Arc::new(api))
}

/// answers each write with `body` and an action that is done, so an apply ends
pub async fn answer_writes(server: &MockServer, mut body: Value) {
    let action = json!({
        "id": 99, "command": "test", "status": "success", "progress": 100,
        "started": "2026-01-01T00:00:00+00:00", "finished": "2026-01-01T00:00:01+00:00",
        "error": null, "resources": []
    });
    body["action"] = action.clone();
    body["actions"] = json!([action.clone()]);
    Mock::given(method("GET"))
        .and(path_regex("/actions/99$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "action": action })))
        .mount(server)
        .await;
    for verb in ["POST", "PUT", "DELETE"] {
        Mock::given(method(verb))
            .respond_with(ResponseTemplate::new(200).set_body_json(body.clone()))
            .mount(server)
            .await;
    }
}

/// every write the api got, `<method> <path>`, in order
pub async fn writes(server: &MockServer) -> Vec<String> {
    let requests = server.received_requests().await.unwrap_or_default();
    requests
        .iter()
        .filter(|request| request.method.as_str() != "GET")
        .map(|request| format!("{} {}", request.method, request.url.path()))
        .collect()
}
