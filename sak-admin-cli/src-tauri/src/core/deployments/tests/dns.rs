//! the root domains and the dns modes

use super::*;

fn uses(name: &str, uses: &[(Option<&str>, DnsMode)]) -> RootDomain {
    RootDomain {
        name: name.to_string(),
        uses: uses
            .iter()
            .map(
                |(name, dns_mode)| crate::core::deployments::model::DomainUse {
                    name: name.map(str::to_string),
                    dns_mode: *dns_mode,
                },
            )
            .collect(),
    }
}

/// pelle.io managed by beta as domain, example.com shared by subdomain deployments,
/// free.org used by nobody
fn domains() -> Vec<RootDomain> {
    vec![
        uses("pelle.io", &[(Some("beta"), DnsMode::Domain)]),
        uses(
            "example.com",
            &[
                (Some("gamma"), DnsMode::Subdomain),
                (None, DnsMode::Subdomain),
            ],
        ),
        uses("free.org", &[]),
    ]
}

#[test]
fn a_root_domain_must_be_a_zone_of_the_project() {
    // a failure of its own, not one of the root domain conflicts
    let en = |result: Result<String, SakadminError>| {
        let error = result.unwrap_err();
        assert_eq!(error.exit_code(), sak_desktop_shared::exit::EXIT_FAILED);
        error.message
    };
    assert_eq!(
        en(check_root_domain(
            &[],
            Some("pelle.io"),
            "alpha",
            DnsMode::Subdomain
        )),
        t!("common.deployments.no_zones")
    );
    assert_eq!(
        en(check_root_domain(
            &domains(),
            None,
            "alpha",
            DnsMode::Subdomain
        )),
        t!(
            "common.deployments.no_root_domain",
            domains = "pelle.io, example.com, free.org"
        )
    );
    assert_eq!(
        en(check_root_domain(
            &domains(),
            Some("  "),
            "alpha",
            DnsMode::Subdomain
        )),
        t!(
            "common.deployments.no_root_domain",
            domains = "pelle.io, example.com, free.org"
        )
    );
    assert_eq!(
        en(check_root_domain(
            &domains(),
            Some("other.net"),
            "alpha",
            DnsMode::Subdomain
        )),
        t!(
            "common.deployments.unknown_root_domain",
            domain = "other.net",
            domains = "pelle.io, example.com, free.org"
        )
    );
    assert_eq!(
        check_root_domain(&domains(), Some(" free.org "), "alpha", DnsMode::Domain),
        Ok("free.org".to_string())
    );
}

#[test]
fn a_root_domain_of_a_domain_deployment_stops_every_other_deployment() {
    assert_eq!(
        check_root_domain(&domains(), Some("pelle.io"), "alpha", DnsMode::Domain),
        Err(SakadminError::new(
            t!(
                "common.deployments.domain_taken",
                domain = "pelle.io",
                by = "beta"
            ),
            ErrorKind::DomainTaken
        ))
    );
    assert_eq!(
        check_root_domain(&domains(), Some("pelle.io"), "alpha", DnsMode::Subdomain),
        Err(SakadminError::new(
            t!(
                "common.deployments.domain_mixed",
                domain = "pelle.io",
                by = "beta"
            ),
            ErrorKind::MixedDnsModes
        ))
    );
    // beta itself deploys again, or changes to subdomain
    for mode in DnsMode::ALL {
        assert!(check_root_domain(&domains(), Some("pelle.io"), "beta", mode).is_ok());
    }
}

#[test]
fn a_root_domain_of_subdomain_deployments_takes_only_the_subdomain_mode() {
    let by = format!("gamma, {}", t!("common.deployments.unnamed"));
    assert_eq!(
        check_root_domain(&domains(), Some("example.com"), "alpha", DnsMode::Domain),
        Err(SakadminError::new(
            t!(
                "common.deployments.subdomain_only",
                domain = "example.com",
                by = by
            ),
            ErrorKind::MixedDnsModes
        ))
    );
    assert_eq!(
        check_root_domain(&domains(), Some("example.com"), "alpha", DnsMode::Subdomain),
        Ok("example.com".to_string())
    );
}

#[test]
fn the_page_gets_the_modes_of_each_root_domain_and_why_one_is_not_possible() {
    let responses: Vec<RootDomainResponse> = domains()
        .iter()
        .map(|domain| root_domain_response(domain, "alpha"))
        .collect();
    assert!(responses[0].dns_modes.is_empty());
    assert_eq!(
        responses[0].note.as_deref(),
        Some(
            t!(
                "common.deployments.domain_taken",
                domain = "pelle.io",
                by = "beta"
            )
            .as_ref()
        )
    );
    assert_eq!(responses[1].dns_modes, vec![DnsMode::Subdomain]);
    assert!(responses[1].note.is_some());
    assert_eq!(responses[2].dns_modes, DnsMode::ALL.to_vec());
    assert_eq!(responses[2].note, None);
    assert_eq!(
        serde_json::to_value(&responses[1]).unwrap(),
        serde_json::json!({
            "name": "example.com",
            "dnsModes": ["subdomain"],
            "note": responses[1].note,
        })
    );
}

#[test]
fn a_deploy_keeps_the_dns_mode_and_root_domain_of_the_deployment_unless_given() {
    let labeled = || Some("pelle.io".to_string());
    // a deploy without them keeps what the deployment carries: no switch to subdomain
    assert_eq!(
        resolve_dns(
            "beta",
            Intent::Deploy,
            None,
            None,
            Some(DnsMode::Domain),
            labeled()
        ),
        Ok((DnsMode::Domain, labeled()))
    );
    // given, they change it
    assert_eq!(
        resolve_dns(
            "beta",
            Intent::Deploy,
            Some(DnsMode::Subdomain),
            Some("example.com"),
            Some(DnsMode::Domain),
            labeled()
        ),
        Ok((DnsMode::Subdomain, Some("example.com".to_string())))
    );
    // no labels: subdomain, and the root domain must be given
    assert_eq!(
        resolve_dns("beta", Intent::Deploy, None, Some(" pelle.io "), None, None),
        Ok((DnsMode::Subdomain, labeled()))
    );
    assert_eq!(
        resolve_dns("beta", Intent::Deploy, None, None, None, None),
        Err(SakadminError::from(
            t!(
                "common.deployments.deploy_without_root_domain",
                name = "beta"
            )
            .to_string()
        )
        .with_hint(Hint::RootDomain))
    );
    assert!(resolve_dns("beta", Intent::Deploy, None, Some("  "), None, None).is_err());
}

#[test]
fn a_create_is_a_subdomain_one_unless_given_and_a_destroy_needs_neither() {
    assert_eq!(
        resolve_dns("alpha", Intent::Create, None, Some("pelle.io"), None, None),
        Ok((DnsMode::Subdomain, Some("pelle.io".to_string())))
    );
    assert_eq!(
        resolve_dns(
            "alpha",
            Intent::Create,
            Some(DnsMode::Domain),
            None,
            None,
            None
        ),
        Ok((DnsMode::Domain, None))
    );
    assert_eq!(
        resolve_dns(
            "alpha",
            Intent::Destroy,
            None,
            None,
            Some(DnsMode::Domain),
            None
        ),
        Ok((DnsMode::Subdomain, None))
    );
}
