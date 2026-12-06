//! the settings a deploy takes from the deployment when they are not given: from the running
//! deployment (`GET /v1/deployment`), else what this machine kept (`~/.sak/<name>/config.json`),
//! else its dns records (root domain and dns mode only). The dns records win over the running
//! deployment for the root domain and the dns mode

use super::input::{DeploymentRequest, acme_directory};
use crate::core::deployments::model::{AcmeCa, DiscoveredDeployment, DnsMode, UserMode};
use crate::core::error::{ErrorKind, SakadminError};
use crate::core::i18n::Hint;
use crate::core::smtp::Smtp;
use rust_i18n::t;
use sak_cloud::hetzner::api::Location;
use serde::{Deserialize, Serialize};
use std::fmt;

/// where the settings of a deployment came from, for its page and the config form
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SettingsSource {
    Running,
    Local,
    /// root domain and dns mode only
    Records,
}

/// what a create or deploy keeps on this machine (`local`), encrypted for the password, for the
/// config form when the deployment does not answer. No Debug: it holds the smtp password.
///
/// An older or newer sakadmin may have written it, so every field is read on its own: a missing or
/// unknown value is none, an unknown field is ignored
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalSettings {
    #[serde(default, deserialize_with = "lenient")]
    pub location: Option<Location>,
    #[serde(default, deserialize_with = "lenient")]
    pub dns_mode: Option<DnsMode>,
    #[serde(default, deserialize_with = "lenient")]
    pub root_domain: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub user_mode: Option<UserMode>,
    #[serde(default, deserialize_with = "lenient")]
    pub admin_email: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub smtp: Option<Smtp>,
    #[serde(default, deserialize_with = "lenient")]
    pub acme_ca: Option<AcmeCa>,
    /// of the sakadmin that wrote them
    #[serde(default, deserialize_with = "lenient")]
    pub version: Option<String>,
    /// when the create or deploy that kept them started, rfc 3339
    #[serde(default, deserialize_with = "lenient")]
    pub deployed_at: Option<String>,
}

/// none when this version cannot read the field
fn lenient<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

/// `DeploymentManager::detected`
#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    /// where they came from; none when nothing was found
    pub source: Option<SettingsSource>,
    /// when the create or deploy that kept them started, for `SettingsSource::Local`
    pub deployed_at: Option<String>,
    pub dns_mode: Option<DnsMode>,
    pub root_domain: Option<String>,
    pub acme_ca: Option<AcmeCa>,
    pub user_mode: Option<UserMode>,
    pub admin_email: Option<String>,
    pub smtp: Option<DetectedSmtp>,
    /// why the running deployment could not be read
    pub unread: Option<SakadminError>,
    /// the root domain and the dns mode the running deployment answers when they differ from its
    /// dns records, which win: a deploy that would take them stops (`complete`). Root on the server
    /// must not move the records of the deployment to another zone
    #[serde(skip)]
    pub differing: Option<RunningDomain>,
}

/// the root domain and the dns mode as the running deployment answers them, `Detected::differing`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningDomain {
    pub root_domain: String,
    /// as answered, maybe no dns mode
    pub dns_mode: String,
}

/// the detected mail server, with its password when the source has it. Debug hides the password
#[derive(Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DetectedSmtp {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub password_set: bool,
    pub starttls: bool,
    pub from: String,
}

impl fmt::Debug for DetectedSmtp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DetectedSmtp")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("password_set", &self.password_set)
            .field("starttls", &self.starttls)
            .field("from", &self.from)
            .finish()
    }
}

impl Detected {
    /// the settings the running deployment answers; the root domain and the dns mode of its dns
    /// records (`labeled`, `DiscoveredDeployment::domain`) win. Without records, e.g. after a create
    /// that stopped before them or when they were deleted, those of the answer count
    pub(super) fn from_running(
        running: crate::core::config::DeploymentSettings,
        labeled: Option<(String, DnsMode)>,
    ) -> Self {
        let user_mode = UserMode::parse(&running.user_mode);
        let multi = user_mode == Some(UserMode::Multi);
        let answered_mode = DnsMode::parse(&running.dns_mode);
        let differing = labeled
            .as_ref()
            .filter(|(root_domain, dns_mode)| {
                *root_domain != running.root_domain || Some(*dns_mode) != answered_mode
            })
            .map(|_| RunningDomain {
                root_domain: running.root_domain.clone(),
                dns_mode: running.dns_mode.clone(),
            });
        let (root_domain, dns_mode) = match labeled {
            Some((root_domain, dns_mode)) => (root_domain, Some(dns_mode)),
            None => (running.root_domain, answered_mode),
        };
        Detected {
            source: Some(SettingsSource::Running),
            dns_mode,
            root_domain: Some(root_domain),
            differing,
            acme_ca: Some(acme_ca_of(running.acme_ca.as_deref())),
            user_mode,
            admin_email: running.admin_email.filter(|_| multi),
            smtp: running.smtp.filter(|_| multi).map(|smtp| DetectedSmtp {
                host: smtp.host,
                port: smtp.port,
                username: smtp.username.unwrap_or_default(),
                password: smtp.password,
                password_set: smtp.password_set,
                starttls: smtp.starttls,
                from: smtp.from,
            }),
            ..Detected::default()
        }
    }

    pub(super) fn from_local(local: LocalSettings) -> Self {
        let multi = local.user_mode == Some(UserMode::Multi);
        Detected {
            source: Some(SettingsSource::Local),
            deployed_at: local.deployed_at,
            dns_mode: local.dns_mode,
            root_domain: local.root_domain.filter(|domain| !domain.trim().is_empty()),
            acme_ca: local.acme_ca,
            user_mode: local.user_mode,
            admin_email: local.admin_email.filter(|_| multi),
            smtp: local.smtp.filter(|_| multi).map(|smtp| DetectedSmtp {
                password_set: !smtp.password.is_empty(),
                password: Some(smtp.password),
                host: smtp.host,
                port: smtp.port,
                username: smtp.username,
                starttls: smtp.starttls,
                from: smtp.from,
            }),
            ..Detected::default()
        }
    }

    pub(super) fn from_records(deployment: &DiscoveredDeployment) -> Self {
        let Some(root_domain) = deployment.root_domain() else {
            return Detected::default();
        };
        Detected {
            source: Some(SettingsSource::Records),
            dns_mode: deployment.dns_mode(),
            root_domain: Some(root_domain),
            ..Detected::default()
        }
    }
}

/// the acme ca of an acme directory as the backend has it: none is the production ca
fn acme_ca_of(directory: Option<&str>) -> AcmeCa {
    match directory {
        Some(directory) if acme_directory(AcmeCa::Staging) == Some(directory) => AcmeCa::Staging,
        _ => AcmeCa::Production,
    }
}

/// a deploy completed from `detected`; when it still lacks the user mode, the mail server or the
/// admin of multi user, or the acme ca, the error is why the deployment could not be read, not a
/// missing value. Settings of multi user without an admin say that it has none; without them it is
/// not known, and a deploy would remove it
pub(super) fn completed_from(
    deployment: DeploymentRequest,
    detected: &Detected,
    smtp_password: &str,
) -> Result<DeploymentRequest, SakadminError> {
    let deployment = complete(deployment, detected, smtp_password)?;
    let lacking = match deployment.user_mode {
        None => true,
        Some(UserMode::Multi) => {
            deployment.smtp.is_none()
                || (deployment.admin_email.is_none()
                    && (detected.user_mode != Some(UserMode::Multi) || detected.smtp.is_none()))
        }
        Some(UserMode::Single) => false,
    };
    match &detected.unread {
        Some(error) if lacking => Err(SakadminError {
            hint: error.hint.clone(),
            ..t!(
                "common.deployments.settings_unread",
                name = deployment.name,
                error = error.message
            )
            .to_string()
            .into()
        }),
        Some(error) if deployment.acme_ca.is_none() => Err(SakadminError {
            hint: error.hint.clone(),
            ..t!(
                "common.deployments.acme_ca_unread",
                name = deployment.name,
                error = error.message
            )
            .to_string()
            .into()
        }),
        _ => Ok(deployment),
    }
}

/// the running deployment answers a root domain or dns mode that the deploy would take but that
/// its dns records do not have
fn check_differing(
    deployment: &DeploymentRequest,
    detected: &Detected,
) -> Result<(), SakadminError> {
    let Some(running) = &detected.differing else {
        return Ok(());
    };
    let root_domain = detected.root_domain.as_deref().unwrap_or_default();
    let dns_mode = detected.dns_mode.map(DnsMode::as_str).unwrap_or_default();
    let taken = (deployment.root_domain.is_none() && running.root_domain != root_domain)
        || (deployment.dns_mode.is_none() && running.dns_mode != dns_mode);
    if !taken {
        return Ok(());
    }
    Err(SakadminError::new(
        t!(
            "common.deployments.running_domain_differs",
            name = deployment.name.trim(),
            running_domain = running.root_domain,
            running_mode = running.dns_mode,
            domain = root_domain,
            mode = dns_mode
        ),
        ErrorKind::Failed,
    )
    .with_hint(Hint::RootDomain))
}

/// a deploy completed from `detected` where a value is not given. A given `smtp_password` wins.
/// A password that is set but not detected must be given: a deploy without it removes it. A root
/// domain or dns mode that is not given while the running deployment answers another one than its
/// dns records is an error (`Detected::differing`)
pub(super) fn complete(
    mut deployment: DeploymentRequest,
    detected: &Detected,
    smtp_password: &str,
) -> Result<DeploymentRequest, SakadminError> {
    check_differing(&deployment, detected)?;
    if deployment.dns_mode.is_none() {
        deployment.dns_mode = detected.dns_mode;
    }
    if deployment.root_domain.is_none() {
        deployment.root_domain = detected.root_domain.clone();
    }
    if deployment.acme_ca.is_none() {
        deployment.acme_ca = detected.acme_ca;
    }
    if deployment.user_mode.is_none() {
        deployment.user_mode = detected.user_mode;
    }
    if deployment.user_mode != Some(UserMode::Multi) {
        return Ok(deployment);
    }
    if deployment.admin_email.is_none() {
        deployment.admin_email = detected.admin_email.clone();
    }
    if deployment.smtp.is_none()
        && let Some(smtp) = &detected.smtp
    {
        let password = match (smtp_password, &smtp.password) {
            ("", Some(running)) => running.clone(),
            ("", None) if smtp.password_set => {
                return Err(SakadminError::new(
                    t!("common.deployments.smtp_password_needed"),
                    ErrorKind::Usage,
                )
                .with_hint(Hint::SmtpPassword));
            }
            (given, _) => given.to_string(),
        };
        deployment.smtp = Some(Smtp {
            host: smtp.host.clone(),
            port: smtp.port,
            username: smtp.username.clone(),
            password,
            starttls: smtp.starttls,
            from: smtp.from.clone(),
        });
    }
    Ok(deployment)
}
