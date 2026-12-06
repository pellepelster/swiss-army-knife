//! the events of an apply, its errors, and the settings it keeps and deletes

use super::*;

#[test]
fn a_task_event_names_the_task_without_its_role() {
    assert!(matches!(
        task_event(
            "row",
            AnsibleEvent::TaskStart {
                task: "pelle_io.sak.common : Install nftables".into()
            }
        ),
        Some(DeploymentEvent::TaskStarted { task, .. }) if task == "Install nftables"
    ));
}

#[test]
fn the_tasks_of_the_playbook_show_on_the_row_of_the_provisioning() {
    let row = "provisioning 'sak-alpha'";
    let done = |event| match task_event(row, event) {
        Some(DeploymentEvent::TaskDone {
            resource,
            outcome,
            message,
            ..
        }) => {
            assert_eq!(resource, row);
            (outcome, message)
        }
        _ => panic!("no task done"),
    };
    let ok = |changed| AnsibleEvent::Ok {
        host: "alpha".into(),
        task: "t".into(),
        changed,
    };
    assert_eq!(done(ok(false)), (TaskOutcome::Ok, None));
    assert_eq!(done(ok(true)), (TaskOutcome::Changed, None));
    let failed = |ignore_errors| AnsibleEvent::Failed {
        host: "alpha".into(),
        task: "t".into(),
        msg: Some("no".into()),
        ignore_errors,
    };
    assert_eq!(
        done(failed(false)),
        (TaskOutcome::Failed, Some("no".into()))
    );
    assert_eq!(
        done(failed(true)),
        (TaskOutcome::Ignored, Some("no".into()))
    );
    assert!(matches!(
        task_event(row, AnsibleEvent::TaskStart { task: "t".into() }),
        Some(DeploymentEvent::TaskStarted { task, .. }) if task == "t"
    ));
    assert!(task_event(row, AnsibleEvent::PlayStart { play: "p".into() }).is_none());
    // the window reads the events by these names
    assert_eq!(
        serde_json::to_value(DeploymentEvent::ProvisionFailed {
            resource: row.into(),
            task: None,
            message: "no".into()
        })
        .unwrap()["event"],
        "provisionFailed"
    );
    assert_eq!(
        serde_json::to_value(TaskOutcome::Unreachable).unwrap(),
        "unreachable"
    );
}

#[test]
fn a_resource_of_someone_else_ends_with_its_own_exit_code() {
    let not_owned = cloud_failure(
        "common.deployments.destroy_failed",
        ProviderType::Hetzner,
        sak_cloud::api::Error::NotOwned {
            resource: "server 'web'".to_string(),
            reason: "it has no label 'sak.pelle.io/name'".to_string(),
        },
    );
    assert_eq!(not_owned.exit_code(), crate::core::error::EXIT_NOT_OWNED);
    assert!(not_owned.message.starts_with(
        "server 'web' exists and does not belong to this owner: it has no label 'sak.pelle.io/name'"
    ));
    let refused = cloud_failure(
        "common.deployments.create_failed",
        ProviderType::Hetzner,
        sak_cloud::api::Error::RecreateRefused {
            resource: "volume 'web-data'".to_string(),
            changes: "location should be 'hel1' but was 'nbg1'".to_string(),
        },
    );
    assert_eq!(
        refused.exit_code(),
        crate::core::error::EXIT_RECREATE_REFUSED
    );
    assert!(
        refused
            .message
            .starts_with("volume 'web-data' would have to be replaced")
    );
    // any other failure of the provider is a plain failure
    let other = cloud_failure(
        "common.deployments.destroy_failed",
        ProviderType::Hetzner,
        sak_cloud::api::Error::message("timeout"),
    );
    assert_eq!(other.exit_code(), sak_desktop_shared::exit::EXIT_FAILED);
    assert!(other.message.contains("timeout"));
}

#[tokio::test]
async fn a_failed_request_to_the_provider_says_its_cause() {
    // a port nothing listens on: the connection is refused
    let address = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let api = HetznerApi::with_base_url("token", &format!("http://{address}")).with_retry(
        sak_cloud::hetzner::api::Backoff::new(
            1,
            std::time::Duration::from_millis(1),
            std::time::Duration::from_millis(1),
        ),
    );
    let refused = || async { api.ssh_keys().get(7).await.unwrap_err() };
    let mut error: &dyn std::error::Error = &refused().await;
    while let Some(source) = error.source() {
        error = source;
    }
    let cause = error.to_string();
    assert!(!refused().await.to_string().contains(&cause), "{cause}");

    let listed = failed(ProviderType::Hetzner, refused().await);
    assert!(listed.contains(&cause), "{listed}");
    let planned = cloud_failure(
        "common.deployments.plan_failed",
        ProviderType::Hetzner,
        refused().await.into(),
    );
    assert!(planned.message.contains(&cause), "{}", planned.message);
}

#[test]
fn a_destroy_deletes_only_the_settings_its_password_opens_and_says_what_stays() {
    use crate::core::deployments::apply::delete_settings;
    let work = std::env::temp_dir().join(format!("sak-settings-{}", std::process::id()));
    let path = work.join("config.json");
    std::fs::create_dir_all(&work).unwrap();
    let key = |password| crate::core::keys::local_settings_key("alpha", password).unwrap();
    let (right, wrong) = (key("a password of sixteen"), key("another one of sixteen"));
    let write = || {
        let encrypted = age::encrypt(&right.identity().to_public(), b"{}").unwrap();
        std::fs::write(&path, encrypted).unwrap();
    };
    let stays = |key, parts: &[&str]| {
        let error = delete_settings("alpha", &path, key).unwrap_err();
        assert_eq!(error.exit_code(), sak_desktop_shared::exit::EXIT_FAILED);
        for part in parts {
            assert!(error.message.contains(part), "{}", error.message);
        }
        assert!(path.exists());
    };

    // e.g. the token of another project: never told to delete the file without a check
    write();
    stays(
        &wrong,
        &["right project and password", path.to_str().unwrap()],
    );

    // deleted, then gone already, whatever the password
    for key in [&right, &right, &wrong] {
        assert_eq!(delete_settings("alpha", &path, key), Ok(()));
        assert!(!path.exists());
    }
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_file_that_cannot_be_deleted_is_named() {
    let work = std::env::temp_dir().join(format!("sak-not-deleted-{}", std::process::id()));
    // a folder is no file that can be deleted, whoever runs the test
    std::fs::create_dir_all(&work).unwrap();
    let error = crate::core::local::delete_file(&work).unwrap_err();
    assert!(error.contains(work.to_str().unwrap()), "{error}");
    std::fs::remove_dir(&work).unwrap();
}

#[test]
fn a_deploy_goes_on_without_its_settings_only_when_they_have_no_password() {
    use crate::core::deployments::apply::settings_message;
    let failed = || Err("no space left".to_string());
    let with_password = |password: &str| {
        let mut settings = kept();
        settings.smtp.as_mut().unwrap().password = password.to_string();
        settings
    };
    let stopped = settings_message(&with_password("secret"), failed()).unwrap_err();
    assert!(stopped.message.contains("nothing was changed"));
    assert!(!stopped.message.contains("secret"));
    // no password, or no mail server: it says so and goes on
    let mut without = kept();
    without.smtp = None;
    for settings in [with_password(""), without] {
        let said = settings_message(&settings, failed()).unwrap();
        assert!(said.contains("no space left"), "{said}");
    }
    let path = std::path::PathBuf::from("/home/anna/.sak/alpha/config.json");
    assert!(settings_message(&with_password("secret"), Ok(path)).is_ok());
}
