//! what a deployment is given, and its defaults

use super::*;

#[test]
fn a_name_is_checked_once_and_a_wrong_one_is_a_usage_error() {
    assert_eq!(checked_name(" alpha-1 "), Ok("alpha-1"));
    for wrong in ["", "Alpha", "-alpha", "a_b", &"a".repeat(MAX_NAME_LEN + 1)] {
        assert_eq!(
            checked_name(wrong),
            Err(SakadminError::new(
                t!("common.deployments.invalid_name", max = MAX_NAME_LEN),
                ErrorKind::Usage
            )),
            "{wrong}"
        );
    }
}

#[test]
fn an_address_is_plain_enough_for_backend_env_and_yaml() {
    for address in [
        "admin@example.org",
        "first.last+sak@mail.example.co.uk",
        " a@b.de ",
    ] {
        assert!(is_address(address), "{address}");
    }
    for address in [
        "",
        "admin",
        "@example.org",
        "admin@",
        "admin@example",
        "a@b@example.org",
        "admin@.example.org",
        "admin@example.org.",
        "ad min@example.org",
        "admin@example.org\nSAK_X=1",
        "admin:x@example.org",
        &format!("{}@example.org", "a".repeat(MAX_ADDRESS_LEN)),
    ] {
        assert!(!is_address(address), "{address:?}");
    }
}

#[test]
fn a_user_mode_is_single_or_multi() {
    assert_eq!(UserMode::parse("single"), Some(UserMode::Single));
    assert_eq!(UserMode::parse(" Multi "), Some(UserMode::Multi));
    assert_eq!(UserMode::parse("many"), None);
}

#[test]
fn a_value_with_a_line_break_is_refused() {
    let mut with_break = smtp("smtp.example.org", 587);
    with_break.password = "secret\nSAK_ADMIN_PASSWORD_HASH=x".to_string();
    assert_eq!(
        check_smtp(&with_break),
        Err(t!("common.deployments.invalid_smtp_value")
            .to_string()
            .into())
    );
}

#[test]
fn a_mail_server_needs_a_host_and_a_port() {
    assert!(check_smtp(&smtp("smtp.example.org", 587)).is_ok());
    // a sender address is one, or empty for noreply@<root domain>
    let from = |from: &str| Smtp {
        from: from.to_string(),
        ..smtp("smtp.example.org", 587)
    };
    assert!(check_smtp(&from("sak@example.org")).is_ok());
    assert!(check_smtp(&from("")).is_ok());
    assert_eq!(
        check_smtp(&from("sak at example.org")),
        Err(SakadminError::from(
            t!(
                "common.deployments.invalid_smtp_from",
                from = "sak at example.org"
            )
            .to_string()
        )
        .with_hint(Hint::SmtpFrom))
    );
    assert!(check_smtp(&smtp(" smtp.example.org ", 465)).is_ok());
    assert_eq!(
        check_smtp(&smtp("", 587)),
        Err(
            SakadminError::from(t!("common.deployments.invalid_smtp_host").to_string())
                .with_hint(Hint::SmtpHost)
        )
    );
    assert!(check_smtp(&smtp("smtp example.org", 587)).is_err());
    assert!(check_smtp(&smtp(&"a".repeat(MAX_HOST_LEN + 1), 587)).is_err());
    assert_eq!(
        check_smtp(&smtp("smtp.example.org", 0)),
        Err(t!("common.deployments.invalid_smtp_port")
            .to_string()
            .into())
    );
}

#[test]
fn a_flag_is_true_or_false_in_the_usual_spellings() {
    for value in ["true", "TRUE", "1", "yes", "on"] {
        assert_eq!(parse_flag(value), Ok(true), "{value}");
    }
    for value in ["false", "0", "no", "Off"] {
        assert_eq!(parse_flag(value), Ok(false), "{value}");
    }
    assert!(parse_flag("maybe").is_err());
}

#[test]
fn the_page_gets_the_mail_server_of_the_environment() {
    let defaults = DeploymentDefaults {
        name: None,
        password: None,
        location: None,
        location_error: None,
        smtp_host: Some("smtp.example.org".to_string()),
        smtp_port: Some("465".to_string()),
        smtp_username: Some("user".to_string()),
        smtp_password: Some("secret".to_string()),
        smtp_starttls: Some(false),
        smtp_from: Some("sak@example.org".to_string()),
        admin_email: Some("admin@example.org".to_string()),
        user_mode: Some(UserMode::Multi),
    };
    let json = serde_json::to_value(&defaults).unwrap();
    assert_eq!(json["userMode"], "multi");
    assert_eq!(json["smtpHost"], "smtp.example.org");
    assert_eq!(json["smtpPort"], "465");
    assert_eq!(json["smtpStarttls"], false);
    assert_eq!(json["smtpFrom"], "sak@example.org");
    // and reads it back from the page, the user name and password may be left out; an empty
    // sender is noreply@<root domain>
    let page: Smtp = serde_json::from_value(serde_json::json!({
        "host": "smtp.example.org", "port": 587, "starttls": true, "from": ""
    }))
    .unwrap();
    assert_eq!((page.port, page.username.as_str()), (587, ""));
    assert_eq!(page.sender("example.org"), "noreply@example.org");
    let given = Smtp {
        from: " sak@example.org ".to_string(),
        ..page
    };
    assert_eq!(given.sender("example.org"), "sak@example.org");
}

#[test]
fn the_server_type_follows_the_location() {
    assert_eq!(server_type_for(Location::hel1), ServerType::cx23);
    assert_eq!(server_type_for(Location::sin), ServerType::cpx21);
    assert_eq!(LOCATIONS[0].id, Location::nbg1);
}

#[test]
fn the_location_of_the_environment_is_a_known_one_or_an_error_and_never_another_one() {
    // SAFETY: nextest runs each test in a process of its own, nothing reads the variable
    // at the same time
    unsafe { std::env::remove_var(LOCATION_VARIABLE) };
    assert_eq!(default_location().unwrap(), DEFAULT_LOCATION);
    assert_eq!(defaults().location_error, None);
    for (value, location) in [(" hel1 ", Location::hel1), ("  ", DEFAULT_LOCATION)] {
        unsafe { std::env::set_var(LOCATION_VARIABLE, value) };
        assert_eq!(default_location().unwrap(), location, "{value:?}");
        assert_eq!(defaults().location_error, None);
    }
    // `unknown` is a location of the api of sak-cloud, none sakadmin offers
    for value in ["hel2", "unknown"] {
        unsafe { std::env::set_var(LOCATION_VARIABLE, value) };
        let error = default_location().unwrap_err();
        assert_eq!(error.exit_code(), sak_desktop_shared::exit::EXIT_USAGE);
        for part in ["SAK_LOCATION", value, "nbg1, hel1, fsn1, ash, hil, sin"] {
            assert!(error.message.contains(part), "{}", error.message);
        }
        assert_eq!(defaults().location_error, Some(error.message));
    }
}

// the form shows the sender while the root domain is chosen, so the page has it too
#[test]
fn the_page_has_the_default_sender_once_and_the_same() {
    let pages = [
        include_str!("../../../../../ui/create-mail.js"),
        include_str!("../../../../../ui/create.js"),
        include_str!("../../../../../ui/create-domain.js"),
        include_str!("../../../../../ui/create-prefill.js"),
        include_str!("../../../../../ui/deployment.js"),
    ];
    let code = pages.map(|page| page.matches("`noreply@").count());
    assert_eq!(code, [1, 0, 0, 0, 0]);
    let sender = default_sender("${rootDomain}");
    assert!(pages[0].contains(&format!("`{sender}`")), "{sender}");
}

#[test]
fn a_deploy_keeps_the_type_of_the_server() {
    // resized in the console: a deploy declares the larger type, not the one of the location
    assert_eq!(
        server_type_of(Some(ServerType::cx33), Location::nbg1),
        ServerType::cx33
    );
    assert_eq!(server_type_of(None, Location::sin), ServerType::cpx21);
    assert_eq!(
        server_type_of(Some(ServerType::unknown), Location::hel1),
        ServerType::cx23
    );
}
