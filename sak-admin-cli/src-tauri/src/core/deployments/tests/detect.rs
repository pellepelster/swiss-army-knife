//! the settings a deploy takes from the deployment, and those kept on this machine

use super::*;

#[tokio::test]
async fn a_deploy_is_completed_only_when_something_is_not_given_and_a_failed_read_is_the_error() {
    // no provider token: a deploy that needs the deployment read fails, one that does not
    // never asks
    let single = DeploymentRequest {
        user_mode: Some(UserMode::Single),
        acme_ca: Some(AcmeCa::Production),
        ..deploy()
    };
    let completed = DeploymentManager
        .completed(Vec::new(), single, "")
        .await
        .unwrap();
    assert_eq!(completed.user_mode, Some(UserMode::Single));

    let given = DeploymentRequest {
        user_mode: Some(UserMode::Multi),
        acme_ca: Some(AcmeCa::Production),
        admin_email: Some("admin@example.com".into()),
        smtp: Some(Smtp {
            host: "smtp.example.com".into(),
            port: 587,
            username: "sak".into(),
            password: "secret".into(),
            starttls: true,
            from: String::new(),
        }),
        ..deploy()
    };
    assert!(
        DeploymentManager
            .completed(Vec::new(), given, "")
            .await
            .is_ok()
    );

    // the mail server is missing: the error is why the deployment cannot be read
    let Err(error) = DeploymentManager.completed(Vec::new(), deploy(), "").await else {
        panic!("a deploy without its mail server was completed without the deployment");
    };
    assert_eq!(
        error.message,
        t!("common.deployments.no_provider").to_string()
    );
}

#[test]
fn a_backend_that_does_not_answer_is_the_error_when_its_settings_are_needed() {
    let unread = |user_mode| Detected {
        user_mode,
        unread: Some("connection refused".to_string().into()),
        ..Detected::default()
    };
    // multi user on the label, the mail server unknown: the cause, not "invalid smtp host"
    let error = match completed_from(deploy(), &unread(Some(UserMode::Multi)), "") {
        Err(error) => error.message,
        Ok(_) => panic!("completed without the mail server"),
    };
    assert!(
        error.contains("alpha") && error.contains("connection refused"),
        "{error}"
    );
    // no label: the user mode itself is unknown
    assert!(completed_from(deploy(), &unread(None), "").is_err());
    // what is given needs nothing of the backend
    let given = DeploymentRequest {
        user_mode: Some(UserMode::Multi),
        admin_email: Some("admin@example.com".into()),
        smtp: Some(Smtp {
            host: "smtp.example.com".into(),
            port: 587,
            username: "sak".into(),
            password: "secret".into(),
            starttls: true,
            from: String::new(),
        }),
        ..deploy()
    };
    let complete = |deployment: &DeploymentRequest, acme_ca, detected: &Detected| {
        let deployment = DeploymentRequest {
            acme_ca,
            user_mode: deployment.user_mode,
            admin_email: deployment.admin_email.clone(),
            smtp: deployment.smtp.clone(),
            ..deploy()
        };
        completed_from(deployment, detected, "").map_err(|error| error.message)
    };
    let production = Some(AcmeCa::Production);
    assert!(complete(&given, production, &unread(Some(UserMode::Multi))).is_ok());
    let single = DeploymentRequest {
        user_mode: Some(UserMode::Single),
        ..deploy()
    };
    assert!(complete(&single, production, &unread(None)).is_ok());
    // the acme ca is never guessed
    for deployment in [&given, &single] {
        let Err(error) = complete(deployment, None, &unread(None)) else {
            panic!("completed without the acme ca");
        };
        assert!(
            error.contains("connection refused") && error.contains("--acme-ca"),
            "{error}"
        );
    }

    // the settings this machine kept have no admin: it has none. Without them it is not known, and
    // a deploy would remove it
    let kept = Detected {
        unread: Some("connection refused".to_string().into()),
        ..Detected::from_local(LocalSettings {
            admin_email: None,
            ..kept()
        })
    };
    let Ok(completed) = complete(&deploy(), None, &kept) else {
        panic!("not completed from the settings without an admin");
    };
    assert_eq!(completed.admin_email, None);
    assert_eq!(completed.acme_ca, kept.acme_ca);
    assert!(completed.smtp.is_some());
    let no_admin = DeploymentRequest {
        admin_email: None,
        ..given
    };
    for user_mode in [None, Some(UserMode::Multi)] {
        assert!(complete(&no_admin, production, &unread(user_mode)).is_err());
    }
}

#[test]
fn the_settings_come_from_the_running_deployment_else_from_this_machine_else_from_the_records() {
    // the running deployment tells all of them
    let multi = Detected::from_running(running(Some("secret"), true), None);
    assert_eq!(multi.source, Some(SettingsSource::Running));
    assert_eq!(
        (
            multi.dns_mode,
            multi.root_domain.as_deref(),
            multi.acme_ca,
            multi.user_mode
        ),
        (
            Some(DnsMode::Domain),
            Some("pelle.io"),
            Some(AcmeCa::Staging),
            Some(UserMode::Multi)
        )
    );
    assert_eq!(multi.admin_email.as_deref(), Some("admin@example.org"));
    let smtp = multi.smtp.unwrap();
    assert_eq!(smtp.password.as_deref(), Some("secret"));
    // the password never shows, not in a {:?} either
    assert!(!format!("{smtp:?}").contains("secret"));
    assert!(!format!("{:?}", running(Some("secret"), true)).contains("secret"));
    // single user: no admin and no mail server; no acme directory is the production ca
    let single = Detected::from_running(
        crate::core::config::DeploymentSettings {
            user_mode: "single".into(),
            acme_ca: None,
            ..running(None, false)
        },
        None,
    );
    assert_eq!(
        (single.user_mode, single.smtp, single.admin_email),
        (Some(UserMode::Single), None, None)
    );
    assert_eq!(single.acme_ca, Some(AcmeCa::Production));

    // what this machine kept, with when
    let local = Detected::from_local(kept());
    assert_eq!(local.source, Some(SettingsSource::Local));
    assert_eq!(
        local.deployed_at.as_deref(),
        Some("2026-11-01T12:00:00+00:00")
    );
    assert_eq!(
        local
            .smtp
            .as_ref()
            .and_then(|smtp| smtp.password.as_deref()),
        Some("kept")
    );
    assert_eq!(
        local.smtp.as_ref().map(|smtp| smtp.from.as_str()),
        Some("sak@example.org")
    );
    assert_eq!(local.admin_email, None);

    // the records tell the root domain and the dns mode only
    let records = Detected::from_records(&deployment_with(
        "a password of sixteen",
        Some(("pelle.io", DnsMode::Subdomain)),
    ));
    assert_eq!(records.source, Some(SettingsSource::Records));
    assert_eq!(
        (records.dns_mode, records.root_domain.as_deref()),
        (Some(DnsMode::Subdomain), Some("pelle.io"))
    );
    assert_eq!((records.user_mode, records.acme_ca), (None, None));
    assert_eq!(
        Detected::from_records(&deployment_with("a password of sixteen", None)),
        Detected::default()
    );
}

#[test]
fn a_deploy_takes_what_it_is_not_told_from_the_detected_settings() {
    let detected = Detected::from_running(running(Some("secret"), true), None);

    let completed = complete(deploy(), &detected, "").unwrap();
    assert_eq!(completed.user_mode, Some(UserMode::Multi));
    assert_eq!(completed.acme_ca, Some(AcmeCa::Staging));
    assert_eq!(
        (completed.dns_mode, completed.root_domain.as_deref()),
        (Some(DnsMode::Domain), Some("pelle.io"))
    );
    assert_eq!(completed.admin_email.as_deref(), Some("admin@example.org"));
    let smtp = completed.smtp.unwrap();
    // the sender of the running deployment stays
    assert_eq!(smtp.sender("pelle.io"), "sak@pelle.io");
    assert_eq!(
        (
            smtp.host.as_str(),
            smtp.port,
            smtp.username.as_str(),
            smtp.password.as_str()
        ),
        ("smtp.example.org", 465, "user", "secret")
    );
    // what is given wins: the mode, the admin, the password of the mail server
    let mut single = deploy();
    single.user_mode = Some(UserMode::Single);
    assert!(complete(single, &detected, "").unwrap().smtp.is_none());
    let mut own = deploy();
    own.admin_email = Some("other@example.org".into());
    assert_eq!(
        complete(own, &detected, "").unwrap().admin_email.as_deref(),
        Some("other@example.org")
    );
    assert_eq!(
        complete(deploy(), &detected, "given")
            .unwrap()
            .smtp
            .unwrap()
            .password,
        "given"
    );
    // a backend that tells no password: it has to be given
    let before = Detected::from_running(running(None, true), None);
    assert_eq!(
        complete(deploy(), &before, "")
            .err()
            .map(|error| error.exit_code()),
        Some(crate::core::error::EXIT_USAGE)
    );
}

/// the running deployment answers `pelle.io` in the dns mode `domain` (`running`); its dns records
/// are in the zone of `domain` in the dns mode `mode`
fn running_with_records(domain: &str, mode: DnsMode) -> Detected {
    Detected::from_running(
        running(Some("secret"), true),
        Some((domain.to_string(), mode)),
    )
}

#[test]
fn records_and_server_that_agree_complete_the_deploy_as_before() {
    let detected = running_with_records("pelle.io", DnsMode::Domain);
    assert_eq!(detected.differing, None);
    assert_eq!(
        detected,
        Detected::from_running(running(Some("secret"), true), None)
    );
    let completed = completed_from(deploy(), &detected, "").unwrap();
    assert_eq!(
        (completed.dns_mode, completed.root_domain.as_deref()),
        (Some(DnsMode::Domain), Some("pelle.io"))
    );
    assert_eq!(completed.user_mode, Some(UserMode::Multi));
    assert_eq!(completed.acme_ca, Some(AcmeCa::Staging));
    assert_eq!(
        completed.smtp.map(|smtp| (smtp.host, smtp.password)),
        Some(("smtp.example.org".to_string(), "secret".to_string()))
    );
}

#[test]
fn the_root_domain_and_dns_mode_come_from_the_records_and_another_answer_of_the_server_stops_the_deploy()
 {
    let en = |result: Result<DeploymentRequest, SakadminError>| match result {
        Err(error) => {
            assert_eq!(error.kind, ErrorKind::Failed);
            assert_eq!(error.hint, Some(Hint::RootDomain));
            error.message
        }
        Ok(_) => panic!("completed with what only the server tells"),
    };

    // another zone of the project: the records win, the deploy stops and names both
    let other_zone = running_with_records("example.com", DnsMode::Domain);
    assert_eq!(other_zone.root_domain.as_deref(), Some("example.com"));
    assert_eq!(other_zone.dns_mode, Some(DnsMode::Domain));
    let message = en(completed_from(deploy(), &other_zone, ""));
    assert_eq!(
        message,
        t!(
            "common.deployments.running_domain_differs",
            name = "alpha",
            running_domain = "pelle.io",
            running_mode = "domain",
            domain = "example.com",
            mode = "domain"
        )
    );

    // the dns mode domain against subdomain records in the same zone
    let other_mode = running_with_records("pelle.io", DnsMode::Subdomain);
    assert_eq!(other_mode.dns_mode, Some(DnsMode::Subdomain));
    let message = en(completed_from(deploy(), &other_mode, ""));
    assert!(
        message.contains("subdomain") && message.contains("domain"),
        "{message}"
    );

    // the user mode, the admin, the mail server and the acme ca still come from the server
    for detected in [&other_zone, &other_mode] {
        assert_eq!(detected.user_mode, Some(UserMode::Multi));
        assert_eq!(detected.acme_ca, Some(AcmeCa::Staging));
        assert_eq!(detected.admin_email.as_deref(), Some("admin@example.org"));
        assert_eq!(
            detected.smtp.as_ref().map(|smtp| smtp.host.as_str()),
            Some("smtp.example.org")
        );
    }

    // what the user gives is not taken from the server: no error
    let given = DeploymentRequest {
        root_domain: Some("pelle.io".into()),
        ..deploy()
    };
    let completed = completed_from(given, &other_zone, "").unwrap();
    assert_eq!(completed.root_domain.as_deref(), Some("pelle.io"));
    assert_eq!(completed.dns_mode, Some(DnsMode::Domain));
    assert_eq!(
        completed.smtp.map(|smtp| smtp.password),
        Some("secret".to_string())
    );
    // a given root domain does not let the dns mode of the server through
    let given_domain_only = DeploymentRequest {
        root_domain: Some("pelle.io".into()),
        ..deploy()
    };
    en(completed_from(given_domain_only, &other_mode, ""));
    let given_mode = DeploymentRequest {
        dns_mode: Some(DnsMode::Domain),
        ..deploy()
    };
    assert!(completed_from(given_mode, &other_mode, "").is_ok());
}

/// the check of the page stops before its plan, so no record is planned in the zone the server
/// tells; without the stop the plan would fail on the missing provider token
#[tokio::test]
async fn the_check_stops_before_its_plan_when_the_server_tells_another_root_domain() {
    let container = crate::core::container::ContainerRuntime::default();
    let mut errors = Vec::new();
    for (domain, mode) in [
        ("example.com", DnsMode::Domain),
        ("pelle.io", DnsMode::Domain),
    ] {
        let detected = running_with_records(domain, mode);
        let result = DeploymentManager
            .check(
                Vec::new(),
                "alpha",
                "a password of sixteen",
                Location::nbg1,
                &detected,
                &container,
            )
            .await;
        errors.push(result.err().map(|error| error.message).unwrap_or_default());
    }
    assert!(
        errors[0].contains("example.com") && errors[0].contains("pelle.io"),
        "{}",
        errors[0]
    );
    assert_eq!(errors[1], t!("common.deployments.no_provider").to_string());
}

/// the settings of another version, older or newer: what is missing or not known is none, a
/// field this version does not know is ignored, the rest still counts
#[test]
fn the_settings_of_another_version_of_sakadmin_are_read_as_far_as_they_go() {
    let written = serde_json::to_value(kept().clone()).unwrap();
    let read = |json: serde_json::Value| -> Detected {
        Detected::from_local(serde_json::from_value::<LocalSettings>(json).unwrap())
    };

    // as written, it reads back
    let same = read(written.clone());
    assert_eq!(same.user_mode, Some(UserMode::Multi));
    assert_eq!(
        same.smtp.as_ref().map(|smtp| smtp.from.as_str()),
        Some("sak@example.org")
    );

    // an older sakadmin: no sender, no acme ca, no version
    let mut older = written.clone();
    older["smtp"].as_object_mut().unwrap().remove("from");
    for field in ["acmeCa", "version"] {
        older.as_object_mut().unwrap().remove(field);
    }
    let older = read(older);
    assert_eq!(
        older
            .smtp
            .as_ref()
            .map(|smtp| (smtp.host.as_str(), smtp.from.as_str())),
        Some(("smtp.example.org", ""))
    );
    assert_eq!(older.acme_ca, None);
    assert_eq!(older.root_domain.as_deref(), Some("pelle.io"));

    // a newer sakadmin: fields and values this version does not know
    let mut newer = written.clone();
    newer["somethingNew"] = serde_json::json!({ "nested": [1, 2, 3] });
    newer["smtp"]["oauth"] = serde_json::json!(true);
    newer["dnsMode"] = serde_json::json!("galaxy");
    newer["userMode"] = serde_json::json!(42);
    let newer = read(newer);
    assert_eq!(newer.dns_mode, None);
    assert_eq!(newer.user_mode, None);
    assert_eq!(newer.root_domain.as_deref(), Some("pelle.io"));
    assert_eq!(newer.acme_ca, Some(AcmeCa::Production));

    // a mail server it cannot read is none, the rest stays
    let mut damaged = written;
    damaged["smtp"] = serde_json::json!({ "port": "not a port" });
    let damaged = serde_json::from_value::<LocalSettings>(damaged).unwrap();
    assert!(damaged.smtp.is_none());
    assert_eq!(
        damaged.deployed_at.as_deref(),
        Some("2026-11-01T12:00:00+00:00")
    );

    // even an empty object is settings, of nothing
    let empty = read(serde_json::json!({}));
    assert_eq!(
        (empty.root_domain, empty.user_mode, empty.smtp.is_none()),
        (None, None, true)
    );
}
