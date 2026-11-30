//! a deployment made ready for its plan

use super::*;

#[tokio::test]
async fn nothing_is_created_in_a_location_this_sakadmin_does_not_know() {
    let unknown = DeploymentRequest {
        location: Location::unknown,
        ..deploy()
    };
    let Err(error) = DeploymentManager.prepare(Vec::new(), &unknown).await else {
        panic!("a deploy into an unknown location was prepared");
    };
    assert_eq!(error.exit_code(), crate::core::error::EXIT_USAGE);
    assert!(error.message.contains("alpha"), "{}", error.message);
}

#[tokio::test]
async fn a_wrong_name_is_a_usage_error_before_the_provider_is_asked() {
    let manager = DeploymentManager;
    let error = manager
        .check_password(Vec::new(), "Not A Name", "p")
        .await
        .unwrap_err();
    assert_eq!(error.exit_code(), crate::core::error::EXIT_USAGE);
    // a valid name without a provider token fails as such
    let error = manager
        .check_password(Vec::new(), "alpha", "p")
        .await
        .unwrap_err();
    assert_eq!(error.exit_code(), crate::core::error::EXIT_FAILED);
    assert_eq!(
        error.message,
        t!("common.deployments.no_provider").to_string()
    );
}

#[test]
fn the_user_data_installs_the_host_key() {
    let host_key = crate::core::keys::derive_host_key("alpha", "a password of sixteen").unwrap();
    let user_data = user_data(&host_key);
    assert!(user_data.starts_with("#cloud-config\nssh_deletekeys: true\nssh_genkeytypes: []\nssh_keys:\n  ed25519_private: |\n    -----BEGIN OPENSSH PRIVATE KEY-----\n"));
    assert!(user_data.ends_with(&format!("  ed25519_public: {}\n", host_key.public_key())));
}

#[test]
fn multi_user_has_a_mail_server_and_maybe_an_admin_single_user_neither() {
    let error = |result: Result<Users, SakadminError>| match result {
        Err(error) => error,
        Ok(users) => panic!("{:?}", users.mode()),
    };
    assert_eq!(
        error(users(None, None, None)),
        SakadminError::from(t!("common.deployments.no_user_mode").to_string())
            .with_hint(Hint::UserMode)
    );
    // single user has no e-mail login: a mail server is not used, an address is refused
    assert!(matches!(
        users(Some(UserMode::Single), Some(&smtp("", 0)), None),
        Ok(Users::Single)
    ));
    assert!(matches!(
        users(Some(UserMode::Single), None, Some("  ")),
        Ok(Users::Single)
    ));
    assert_eq!(
        error(users(
            Some(UserMode::Single),
            None,
            Some("admin@example.org")
        )),
        SakadminError::from(t!("common.deployments.admin_email_single").to_string())
            .with_hint(Hint::AdminEmailSingle)
    );
    assert_eq!(
        error(users(
            Some(UserMode::Multi),
            None,
            Some("admin@example.org")
        )),
        SakadminError::from(t!("common.deployments.invalid_smtp_host").to_string())
            .with_hint(Hint::SmtpHost)
    );
    assert_eq!(
        error(users(
            Some(UserMode::Multi),
            Some(&smtp("mail.example.org", 0)),
            None
        )),
        t!("common.deployments.invalid_smtp_port")
            .to_string()
            .into()
    );
    assert_eq!(
        error(users(
            Some(UserMode::Multi),
            Some(&smtp("mail.example.org", 587)),
            Some("admin")
        )),
        SakadminError::from(t!("common.deployments.invalid_admin_email").to_string())
            .with_hint(Hint::AdminEmail)
    );
    let Ok(Users::Multi {
        smtp: server,
        admin_email,
    }) = users(
        Some(UserMode::Multi),
        Some(&smtp("mail.example.org", 587)),
        Some(" Admin@Example.org "),
    )
    else {
        panic!("multi user");
    };
    assert_eq!(server.host, "mail.example.org");
    assert_eq!(admin_email.as_deref(), Some("admin@example.org"));
    // the admin always signs in with the password, the address is optional
    let Ok(Users::Multi { admin_email, .. }) = users(
        Some(UserMode::Multi),
        Some(&smtp("mail.example.org", 587)),
        None,
    ) else {
        panic!("multi user without an admin");
    };
    assert_eq!(admin_email, None);
}
