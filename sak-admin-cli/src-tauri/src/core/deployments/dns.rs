//! the root domains a deployment can use, and the dns mode it is deployed in

use super::input::Intent;
use crate::core::deployments::model::{DnsMode, RootDomain, RootDomainConflict};
use crate::core::error::{ErrorKind, SakadminError};
use crate::core::i18n::Hint;
use rust_i18n::t;
use serde::Serialize;

/// a dns zone of the project as a root domain, with the dns modes the deployment can use it in
/// (none when another deployment manages it in domain mode)
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RootDomainResponse {
    pub(crate) name: String,
    pub(crate) dns_modes: Vec<DnsMode>,
    /// why a mode is not possible, none when both are
    pub(crate) note: Option<String>,
}

pub(crate) fn root_domain_response(domain: &RootDomain, name: &str) -> RootDomainResponse {
    let note = DnsMode::ALL
        .into_iter()
        .find_map(|mode| domain.check(name, mode).err())
        .map(|conflict| conflict_text(&domain.name, &conflict));
    RootDomainResponse {
        name: domain.name.clone(),
        dns_modes: domain.dns_modes(name),
        note,
    }
}

/// the deployments that use a root domain, `beta, gamma`; one without a name as such
pub(super) fn by_text(by: &[Option<String>]) -> String {
    by.iter()
        .map(|name| match name {
            Some(name) => name.clone(),
            None => t!("common.deployments.unnamed").to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(super) fn conflict_text(domain: &str, conflict: &RootDomainConflict) -> String {
    let (key, by) = match conflict {
        RootDomainConflict::DomainTaken { by } => ("common.deployments.domain_taken", by),
        RootDomainConflict::MixedModes {
            used: DnsMode::Domain,
            by,
        } => ("common.deployments.domain_mixed", by),
        RootDomainConflict::MixedModes {
            used: DnsMode::Subdomain,
            by,
        } => ("common.deployments.subdomain_only", by),
    };
    t!(key, domain = domain, by = by_text(by)).to_string()
}

pub(super) fn conflict_kind(conflict: &RootDomainConflict) -> ErrorKind {
    match conflict {
        RootDomainConflict::DomainTaken { .. } => ErrorKind::DomainTaken,
        RootDomainConflict::MixedModes { .. } => ErrorKind::MixedDnsModes,
    }
}

/// `chosen` is a zone of the project without a conflict with the deployments that use it
pub(super) fn check_root_domain(
    domains: &[RootDomain],
    chosen: Option<&str>,
    name: &str,
    dns_mode: DnsMode,
) -> Result<String, SakadminError> {
    if domains.is_empty() {
        return Err(t!("common.deployments.no_zones").to_string().into());
    }
    let known = || {
        domains
            .iter()
            .map(|domain| domain.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let Some(chosen) = chosen.map(str::trim).filter(|chosen| !chosen.is_empty()) else {
        return Err(t!("common.deployments.no_root_domain", domains = known())
            .to_string()
            .into());
    };
    let Some(domain) = domains.iter().find(|domain| domain.name == chosen) else {
        return Err(t!(
            "common.deployments.unknown_root_domain",
            domain = chosen,
            domains = known()
        )
        .to_string()
        .into());
    };
    domain.check(name, dns_mode).map_err(|conflict| {
        SakadminError::new(
            conflict_text(&domain.name, &conflict),
            conflict_kind(&conflict),
        )
    })?;
    Ok(domain.name.clone())
}

/// the given values, else for a deploy those on the labels; the mode defaults to subdomain. A
/// deploy without a root domain is refused, a destroy needs neither
pub(super) fn resolve_dns(
    name: &str,
    intent: Intent,
    given_mode: Option<DnsMode>,
    given_domain: Option<&str>,
    labeled_mode: Option<DnsMode>,
    labeled_domain: Option<String>,
) -> Result<(DnsMode, Option<String>), SakadminError> {
    let given_domain = given_domain
        .map(str::trim)
        .filter(|domain| !domain.is_empty())
        .map(str::to_string);
    match intent {
        Intent::Destroy => Ok((DnsMode::default(), None)),
        Intent::Create => Ok((given_mode.unwrap_or_default(), given_domain)),
        Intent::Deploy => {
            let domain = given_domain.or(labeled_domain).ok_or_else(|| {
                SakadminError::from(
                    t!("common.deployments.deploy_without_root_domain", name = name).to_string(),
                )
                .with_hint(Hint::RootDomain)
            })?;
            Ok((
                given_mode.or(labeled_mode).unwrap_or_default(),
                Some(domain),
            ))
        }
    }
}
