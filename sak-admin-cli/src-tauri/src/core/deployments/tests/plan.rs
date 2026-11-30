//! what a plan shows and what it refuses

use super::*;

/// the page shows a plan by these words (`common.resource_status.<status>`, `common.plan.<action>`,
/// `common.working.<working>` in run.js); each has its text
#[test]
fn the_words_of_a_plan_are_those_of_the_texts() {
    let word = |value: serde_json::Value| value.as_str().unwrap().to_string();
    for status in [
        ResourceStatus::UpToDate,
        ResourceStatus::Missing,
        ResourceStatus::HasChanges,
    ] {
        let key = format!("common.resource_status.{}", word(serde_json::json!(status)));
        assert_eq!(key, status.text_key());
    }
    for action in [
        PlanAction::WillCreate,
        PlanAction::WillUpdate,
        PlanAction::WillDestroy,
        PlanAction::WillKeep,
        PlanAction::AlreadyDeleted,
        PlanAction::WillRun,
        PlanAction::RunsWhenForced,
    ] {
        let key = format!("common.plan.{}", word(serde_json::json!(action)));
        assert_eq!(key, action.text_key());
    }
    for working in [
        Working::Create,
        Working::Update,
        Working::Recreate,
        Working::Check,
        Working::Destroy,
    ] {
        let key = format!("common.working.{}", word(serde_json::json!(working)));
        assert_eq!(key, working.text_key());
    }
    // the kind of a planned resource is the word of its text
    assert_eq!(serde_json::json!(PlannedKind::Provisioning), "provisioning");
    assert_eq!(
        serde_json::json!(PlannedKind::Resource(ResourceKind::SshKey)),
        "ssh_key"
    );
    // and every key has a text
    let texts = crate::_rust_i18n_backend()
        .messages_for_locale("en")
        .unwrap_or_default();
    for key in [
        "common.plan.will_run",
        "common.working.working_check",
        "common.done.created",
    ] {
        assert!(texts.iter().any(|(known, _)| &**known == key), "{key}");
    }
}

#[test]
fn the_start_of_an_apply_says_what_is_done_to_the_resource() {
    assert_eq!(
        working(Intent::Create, DiffStatus::Missing, false, false),
        Working::Create
    );
    assert_eq!(
        working(Intent::Deploy, DiffStatus::HasChanges, false, false),
        Working::Update
    );
    assert_eq!(
        working(Intent::Deploy, DiffStatus::HasChanges, true, false),
        Working::Recreate
    );
    assert_eq!(
        working(Intent::Deploy, DiffStatus::UpToDate, false, false),
        Working::Check
    );
    assert_eq!(
        working(Intent::Destroy, DiffStatus::UpToDate, false, false),
        Working::Destroy
    );
    // a dns record of the old dns mode goes on a deploy
    assert_eq!(
        working(Intent::Deploy, DiffStatus::UpToDate, false, true),
        Working::Destroy
    );
}

/// a project where only the data volume of the spec is left, of `size` GB in its location, and
/// nothing else
async fn only_the_volume(spec: &DeploymentSpec, size: u64) -> wiremock::MockServer {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, ResponseTemplate};
    let server = wiremock::MockServer::start().await;
    let mut labels = HetznerLabels::new();
    labels.add_all(&spec.identity()).unwrap();
    let volume = serde_json::json!({
        "id": 3, "name": spec.data_volume().name, "format": "ext4",
        "linux_device": "/dev/disk/by-id/scsi-0HC_Volume_3", "size": size,
        "protection": { "delete": true }, "server": null, "status": "available",
        "location": { "id": 2, "name": spec.location.to_string() }, "labels": labels.into_raw()
    });
    Mock::given(method("GET"))
        .and(path("/volumes"))
        .and(query_param("name", spec.data_volume().name))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "volumes": [volume],
            "meta": { "pagination": { "page": 1, "per_page": 50, "next_page": null, "total_entries": 1 } }
        })))
        .mount(&server)
        .await;
    for kind in ["ssh_keys", "volumes", "primary_ips", "firewalls", "servers"] {
        Mock::given(method("GET"))
            .and(path(format!("/{kind}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                kind: [],
                "meta": { "pagination": { "page": 1, "per_page": 50, "next_page": null, "total_entries": 0 } }
            })))
            .mount(&server)
            .await;
    }
    server
}

#[tokio::test]
async fn a_destroy_plans_without_refusing_a_volume_smaller_than_today() {
    // the volume was made 16 GB; a later sakadmin declares 32
    let mut spec = DeploymentSpec::new(
        "alpha",
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIE+u0dEVRZDzzp4E1teCqF49r8ig3YEk8eaPqNWfDcPb alpha",
        Location::nbg1,
        ServerType::cx23,
    )
    .unwrap();
    spec.data_volume_gb = 32;
    let server = only_the_volume(&spec, 16).await;
    let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(
        sak_cloud::hetzner::api::Backoff::new(
            1,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        ),
    );
    let key = crate::core::keys::derive_key("alpha", "a password of sixteen").unwrap();
    let api = Arc::new(api);
    let prepared = |purpose| Prepared {
        provider: ProviderType::Hetzner,
        runtime: crate::core::deployments::model::provider(api.clone()),
        spec: spec.clone(),
        stale_records: Vec::new(),
        purpose,
        left_out: Vec::new(),
        local_key: crate::core::keys::local_settings_key("alpha", "a password of sixteen").unwrap(),
    };
    let deploy = prepared(Purpose::Deploy {
        provisioning: Provisioning {
            root_domain: "example.com".to_string(),
            users: Users::Single,
            acme_ca: AcmeCa::default(),
            client_key: key.clone(),
            host_key: key,
            api_public_key: String::new(),
            admin_password_hash: String::new(),
            force: false,
        },
    });
    let destroy = prepared(Purpose::Destroy { delete_data: false });
    let roles = |run, force| AnsibleRolesProvisioner {
        run,
        runtime: ContainerRuntime::default(),
        force,
        events: None,
    };

    // a deploy must not replace the volume: refused
    let deploy = deploy.registry(roles).unwrap();
    assert!(deploy.diff_all().await.is_err());
    // a destroy creates nothing: its plan goes through, the volume still shows
    let destroy = destroy.registry(roles).unwrap();
    let diffs = destroy.diff_all().await.unwrap();
    assert!(
        diffs
            .iter()
            .any(|diff| diff.resource.name == "sak-alpha-data"
                && diff.status == DiffStatus::HasChanges),
        "{diffs:?}"
    );
}

#[tokio::test]
async fn the_window_fixtures_apply_in_the_order_of_the_registry() {
    let spec = crate::core::deployments::window_fixtures::spec();
    let server = only_the_volume(&spec, 16).await;
    let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(
        sak_cloud::hetzner::api::Backoff::new(
            1,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        ),
    );
    let runtime = crate::core::deployments::model::provider(Arc::new(api));
    let diffs = spec.registry(&runtime).unwrap().diff_all().await.unwrap();
    let applied: Vec<String> = diffs
        .iter()
        .map(|diff| diff.resource.log_text.clone())
        .collect();
    let fixtures: Vec<String> = crate::core::deployments::window_fixtures::resources(&spec)
        .iter()
        .map(|resource| resource.log_text.clone())
        .collect();
    assert_eq!(fixtures, applied);
}

#[tokio::test]
async fn the_plan_of_a_destroy_shows_a_second_server_it_leaves() {
    let spec = crate::core::deployments::window_fixtures::spec();
    let server = only_the_volume(&spec, 16).await;
    let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(
        sak_cloud::hetzner::api::Backoff::new(
            1,
            std::time::Duration::ZERO,
            std::time::Duration::ZERO,
        ),
    );
    let prepared = Prepared {
        provider: ProviderType::Hetzner,
        runtime: crate::core::deployments::model::provider(Arc::new(api)),
        spec,
        stale_records: Vec::new(),
        purpose: Purpose::Destroy { delete_data: false },
        left_out: vec![crate::core::deployments::model::LeftOut {
            kind: ResourceKind::Server,
            name: "sak-example1-2".to_string(),
            labels: Default::default(),
        }],
        local_key: crate::core::keys::local_settings_key("alpha", "a password of sixteen").unwrap(),
    };
    let plan = DeploymentManager
        .plan_prepared(prepared, &ContainerRuntime::default())
        .await
        .unwrap()
        .plan;
    let second = plan
        .resources
        .iter()
        .find(|resource| resource.name == "sak-example1-2")
        .expect("the second server in the plan");
    assert_eq!(second.kind, PlannedKind::Resource(ResourceKind::Server));
    assert_eq!(second.status, DiffStatus::Duplicate);
    assert_eq!(second.action, Some(PlanAction::WillKeep));
    assert!(second.keep);
}

#[test]
fn the_changes_of_a_plan_are_what_the_apply_changes_not_the_resource_status() {
    let stale = |intent| {
        let zone = sak_cloud::hetzner::dns_zone::HetznerDnsZoneLookup::new("example.com");
        let record = sak_cloud::hetzner::dns_record::HetznerDnsRecord::new(
            "old",
            zone,
            sak_cloud::hetzner::api::zones::RRType::A,
            Vec::new(),
        );
        PlannedResource::of_stale_record(&record.as_lookup(), intent)
    };
    let second = |intent| {
        PlannedResource::of_left_out(
            &crate::core::deployments::model::LeftOut {
                kind: ResourceKind::Server,
                name: "sak-alpha-2".to_string(),
                labels: Default::default(),
            },
            intent,
        )
    };
    let plan = |resources| PlanResponse::new("alpha".into(), String::new(), resources);

    // an old record alone is up-to-date and goes: a deploy has something to do, and asks first
    let old_record = stale(Intent::Deploy);
    assert_eq!(old_record.resource_status, ResourceStatus::UpToDate);
    let plan_of_record = plan(vec![old_record]);
    assert_eq!(plan_of_record.changes, 1);
    assert!(plan_of_record.destroys());
    // a second server alone has changes and stays: nothing to do, also for a destroy
    let second_server = second(Intent::Deploy);
    assert_eq!(second_server.resource_status, ResourceStatus::HasChanges);
    assert_eq!(plan(vec![second_server]).changes, 0);
    assert_eq!(plan(vec![second(Intent::Destroy)]).changes, 0);
    let both = plan(vec![stale(Intent::Deploy), second(Intent::Deploy)]);
    assert_eq!(both.changes, 1);
    // the page gets the count
    assert_eq!(serde_json::to_value(&both).unwrap()["changes"], 1);

    for (action, changes) in [
        (PlanAction::WillCreate, true),
        (PlanAction::WillUpdate, true),
        (PlanAction::WillDestroy, true),
        (PlanAction::WillRun, true),
        (PlanAction::RunsWhenForced, false),
        (PlanAction::WillKeep, false),
        (PlanAction::AlreadyDeleted, false),
    ] {
        assert_eq!(action.changes(), changes, "{action:?}");
    }
}

#[test]
fn what_a_plan_shows_leaves_out_the_provisioning_a_forced_deploy_changes() {
    let row = |kind, resource: &str, status, action| PlannedResource {
        resource: resource.to_string(),
        kind,
        name: resource.to_string(),
        resource_status: ResourceStatus::of(status),
        action,
        working: Working::Check,
        status,
        keep: false,
        changes: Vec::new(),
    };
    let plan = |provisioning_status, provisioning_action, server_status| {
        PlanResponse::new(
            "alpha".into(),
            String::new(),
            vec![
                row(
                    PlannedKind::Resource(ResourceKind::Server),
                    "server 'sak-alpha'",
                    server_status,
                    None,
                ),
                row(
                    PlannedKind::Provisioning,
                    "provisioning",
                    provisioning_status,
                    provisioning_action,
                ),
            ],
        )
    };
    let checked = plan(
        DiffStatus::UpToDate,
        Some(PlanAction::RunsWhenForced),
        DiffStatus::UpToDate,
    );
    // forced, the provisioning runs: the same resources
    let forced = plan(
        DiffStatus::HasChanges,
        Some(PlanAction::WillRun),
        DiffStatus::UpToDate,
    );
    assert_eq!(checked.seen(), forced.seen());
    // the server changed since the check: another plan
    let changed = plan(
        DiffStatus::UpToDate,
        Some(PlanAction::RunsWhenForced),
        DiffStatus::HasChanges,
    );
    assert_ne!(checked.seen(), changed.seen());
}
