//! the client against a mock of the api: paths, bodies and the token of the requests,
//! pagination, the rate limit retry, action polling and the errors

mod actions;
mod kinds;
mod requests;
mod retry;

use super::firewalls::{FirewallRule, RuleDirection, RuleProtocol};
use super::primary_ips::{AssigneeType, PrimaryIpCreate, PrimaryIpType};
use super::servers::{PublicNetCreate, ServerCreate};
use super::ssh_keys::SshKeyCreate;
use super::volumes::{VolumeCreate, VolumeFormat, VolumeUpdate};
use super::{ApiError, Backoff, ErrorCode, HetznerApi, ListQuery, Location, ServerType};
use serde_json::{Value, json};
use std::time::Duration;
use wiremock::matchers::{body_json, body_partial_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const TOKEN: &str = "the-token";

fn api(server: &MockServer) -> HetznerApi {
    let fast = Backoff::new(3, Duration::from_millis(1), Duration::from_millis(2));
    HetznerApi::with_base_url(TOKEN, &server.uri())
        .with_retry(fast)
        .with_wait(fast)
}

fn ssh_key(id: u64, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "fingerprint": "99:fc:9b:f4:04:69:2c:9d:30:d5:2c:d9:1e:ca:b2:76",
        "public_key": "ssh-ed25519 AAAA",
        "labels": { "app": "sak" },
        "created": "2026-01-01T00:00:00+00:00"
    })
}

fn action(id: u64, status: &str) -> Value {
    json!({
        "action": {
            "id": id, "command": "create_server", "status": status, "progress": if status == "running" { 50 } else { 100 },
            "started": "2026-01-01T00:00:00+00:00", "finished": null, "error": null,
            "resources": [{ "id": 1, "type": "server" }]
        }
    })
}

fn error(status: u16, code: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .set_body_json(json!({ "error": { "code": code, "message": "busy" } }))
}

fn volume(id: u64, name: &str) -> Value {
    json!({
        "id": id, "name": name, "format": "ext4", "linux_device": format!("/dev/disk/by-id/scsi-0HC_Volume_{id}"),
        "size": 10, "protection": { "delete": false }, "server": null, "status": "available",
        "location": { "id": 3, "name": "nbg1" }, "labels": {}
    })
}
