use super::*;
use crate::core::keys::{derive_host_key, derive_key};

pub(crate) fn run() -> ProvisionRun {
    ProvisionRun {
        name: "alpha".to_string(),
        dns_mode: crate::core::deployments::model::DnsMode::Domain,
        root_domain: "pelle.io".to_string(),
        api_public_key: "PUBLIC+KEY/=".to_string(),
        target: SshTarget {
            host: "203.0.113.1".to_string(),
            host_ipv6: Some("2001:db8::1".to_string()),
            client_key: derive_key("alpha", "a password of sixteen").unwrap(),
            host_key: derive_host_key("alpha", "a password of sixteen").unwrap(),
        },
        storage_device: "/dev/disk/by-id/scsi-0HC_Volume_1".to_string(),
        admin_email: "admin@example.org".to_string(),
        smtp: Some(crate::core::deployments::Smtp {
            host: "smtp.example.org".to_string(),
            port: 465,
            username: "user".to_string(),
            password: "p@$$ w0rd#!".to_string(),
            starttls: false,
            from: String::new(),
        }),
        admin_password_hash: "$argon2id$v=19$m=19456,t=2,p=1$salt$hash".to_string(),
        acme_ca: Some("https://acme-staging-v02.api.letsencrypt.org/directory".to_string()),
    }
}

#[test]
fn a_failure_that_stops_the_run_names_its_task() {
    let failed = |ignore_errors| AnsibleEvent::Failed {
        host: "alpha".into(),
        task: "Start the backend".into(),
        msg: Some("no".into()),
        ignore_errors,
    };
    assert_eq!(
        failure_of(&failed(false)),
        Some(("Start the backend".into(), Some("no".into())))
    );
    assert_eq!(failure_of(&failed(true)), None);
    assert!(
        failure_of(&AnsibleEvent::Unreachable {
            host: "alpha".into(),
            task: "Gathering Facts".into(),
            msg: None
        })
        .is_some()
    );
}

#[cfg(unix)]
#[test]
fn a_failed_run_names_the_task_that_failed_first() {
    use std::os::unix::process::ExitStatusExt;
    let failed = std::process::ExitStatus::from_raw(2 << 8);
    let pumped = |timed_out| Pumped {
        failed: Some(("Start the backend".into(), Some("no".into()))),
        timed_out,
        ..Pumped::default()
    };
    let failure = outcome(failed, pumped(false)).unwrap_err();
    assert_eq!(failure.task.as_deref(), Some("Start the backend"));
    assert!(failure.message.contains("Start the backend"), "{failure:?}");
    // a timeout says so, the task stays
    let failure = outcome(failed, pumped(true)).unwrap_err();
    assert_eq!(failure.task.as_deref(), Some("Start the backend"));
    // a run that ends well has no failure, whatever its events told
    let ok = std::process::ExitStatus::from_raw(0);
    assert_eq!(outcome(ok, pumped(false)), Ok(()));
    // without a task the status tells
    let failure = outcome(failed, Pumped::default()).unwrap_err();
    assert_eq!(failure.task, None);
}

#[test]
fn the_container_reaches_the_events_endpoint_on_the_loopback() {
    let (args, host) = events_host("docker");
    if cfg!(target_os = "linux") {
        assert_eq!((args, host), (vec!["--network", "host"], "127.0.0.1"));
    }
}

#[test]
fn the_backend_gets_the_admin_password_hash_the_addresses_and_the_mail_server() {
    let env = run().backend_env();
    assert_eq!(
        env,
        "SAK_ADMIN_PASSWORD_HASH=$argon2id$v=19$m=19456,t=2,p=1$salt$hash\n\
             SAK_IPV4=203.0.113.1\nSAK_IPV6=2001:db8::1\n\
             SAK_SMTP_HOST=smtp.example.org\nSAK_SMTP_PORT=465\nSAK_SMTP_USERNAME=user\n\
             SAK_SMTP_PASSWORD=p@$$ w0rd#!\nSAK_SMTP_FROM=noreply@pelle.io\n"
    );
    // no key of a secret: the database is plain until it is encrypted as a whole
    assert!(!env.contains("SECRET_KEY"));

    let without_smtp = ProvisionRun {
        smtp: None,
        ..run()
    };
    assert!(!without_smtp.backend_env().contains("SAK_SMTP"));
}

#[test]
fn the_inventory_tells_the_backend_role_the_admin_and_the_mail_server() {
    let inventory = run().inventory(&[]);
    assert!(inventory.contains("      sak_admin_email: \"admin@example.org\"\n"));
    assert!(inventory.contains(
        "      sak_acme_ca: \"https://acme-staging-v02.api.letsencrypt.org/directory\"\n"
    ));
    assert!(inventory.contains("      sak_smtp_enabled: \"true\"\n"));
    // without starttls implicit tls, never plain text
    assert!(
        inventory.contains("      sak_smtp_tls: \"true\"\n      sak_smtp_starttls: \"false\"\n")
    );
    assert!(inventory.contains("      backend_env_src: \"/run/sak/backend.env\"\n"));
    assert!(inventory.contains(&format!(
        "      sak_version: \"{}\"\n",
        crate::core::VERSION
    )));

    let mut given = run();
    if let Some(smtp) = given.smtp.as_mut() {
        smtp.starttls = true;
    }
    let inventory = given.inventory(&[]);
    assert!(
        inventory.contains("      sak_smtp_tls: \"false\"\n      sak_smtp_starttls: \"true\"\n")
    );

    let without_smtp = ProvisionRun {
        smtp: None,
        ..run()
    }
    .inventory(&[]);
    assert!(without_smtp.contains("      sak_smtp_enabled: \"false\"\n"));
}

#[test]
fn the_inventory_hands_the_server_the_images_by_their_verified_digests() {
    let digest = format!("sha256:{}", "a".repeat(64));
    let pinned = [(
        "backend_image",
        format!("ghcr.io/pellepelster/sak-backend@{digest}"),
    )];
    let inventory = run().inventory(&pinned);
    assert!(inventory.contains(&format!(
        "      backend_image: \"ghcr.io/pellepelster/sak-backend@{digest}\"\n"
    )));
    // the plan names the images by their tags: the digests change no fingerprint
    let markers = |inventory: &str| {
        inventory
            .split("sak_role_markers:")
            .nth(1)
            .unwrap()
            .to_string()
    };
    assert_eq!(markers(&inventory), markers(&run().inventory(&[])));
}

#[test]
fn the_inventory_names_the_host_its_key_and_its_volume() {
    let inventory = run().inventory(&[]);
    assert!(inventory.contains("    alpha:\n      ansible_host: 203.0.113.1\n"));
    // what the backend role writes into the configuration of the backend
    assert!(inventory.contains(
            "      sak_name: \"alpha\"\n      sak_dns_mode: \"domain\"\n      sak_root_domain: \"pelle.io\"\n      sak_acme_ca: \"https://acme-staging-v02.api.letsencrypt.org/directory\"\n      sak_api_public_key: \"PUBLIC+KEY/=\"\n"
        ));
    // no private key file, the key is in the agent of the container
    assert!(!inventory.contains("private_key_file"));
    assert!(
        run()
            .ssh_config()
            .contains("IdentityFile /run/sak/id_ed25519.pub\n")
    );
    assert!(inventory.contains("storage_device: \"/dev/disk/by-id/scsi-0HC_Volume_1\""));
}

#[test]
fn the_known_hosts_hold_the_host_key_for_both_addresses() {
    let run = run();
    let known = run.target.known_hosts();
    let key = run.target.host_key.public_key();
    assert_eq!(known, format!("203.0.113.1 {key}\n2001:db8::1 {key}\n"));
    // and ansible notices a connection that is gone, as the other ssh do
    let config = run.ssh_config();
    for (option, value) in CONNECTION {
        assert!(
            config.contains(&format!("\n  {option} {value}\n")),
            "{config}"
        );
    }
    assert!(config.contains("StrictHostKeyChecking yes"));
    assert!(config.contains("ServerAliveInterval 15"));
}

#[cfg(unix)]
#[test]
fn a_stopped_run_is_stopped_while_it_runs_and_fails_as_stopped() {
    let start = |script: &str| {
        std::process::Command::new("sh")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let pump = |child: &mut std::process::Child, stopped: bool| {
        let (sender, receiver) = mpsc::channel();
        let mut stops = 0;
        let mut lines = Vec::new();
        let pumped = pump_output(
            child,
            sender,
            &receiver,
            std::time::Duration::from_secs(60),
            &|| stopped,
            &mut || stops += 1,
            &mut |output| {
                if let ProvisionOutput::Line(line) = output {
                    lines.push(line);
                }
            },
        );
        (pumped, stops, lines)
    };

    // the container started after the stop: it is removed and killed, not waited for
    let started = std::time::Instant::now();
    let mut child = start("echo started; exec sleep 30");
    let (pumped, stops, _) = pump(&mut child, true);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(pumped.stopped && !pumped.timed_out);
    assert_eq!(stops, 1);
    let failure = outcome(child.wait().unwrap(), pumped).unwrap_err();
    assert_eq!(failure.message, t!("common.provision.stopped"));

    // a run not stopped runs to its end
    let mut child = start("echo one; echo two");
    let (pumped, stops, lines) = pump(&mut child, false);
    assert!(!pumped.stopped && !pumped.timed_out);
    assert_eq!(
        (stops, lines),
        (0, vec!["one".to_string(), "two".to_string()])
    );
    assert!(outcome(child.wait().unwrap(), pumped).is_ok());
}
