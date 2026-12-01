//! a deployment made ready for its plan: the request checked, the keys derived, the resources
//! laid out

use super::dns::{check_root_domain, resolve_dns};
use super::input::{
    DeploymentRequest, Intent, MIN_PASSWORD_CHARS, acme_directory, checked_name, server_type_of,
};
use super::manager::{DeploymentManager, failed};
use super::password::{check_password, verify_password};
use crate::core::ansible_roles::{AnsibleRoles, AnsibleRolesProvisioner};
use crate::core::deployments::model::{
    AcmeCa, DeploymentRecord, DeploymentSpec, DiscoveredDeployment, DnsMode, PASSWORD_HASH_LABEL,
    RootDomain, UserMode, deployment_records, discover, foreign_records, stale_records,
};
use crate::core::error::{ErrorKind, SakadminError};
use crate::core::i18n::Hint;
use crate::core::keys::DerivedKey;
use crate::core::providers::ProviderType;
use crate::core::provision::ProvisionRun;
use crate::core::smtp::{Smtp, check_smtp, is_address};
use rust_i18n::t;
use sak_cloud::api::Resource;
use sak_cloud::hetzner::api::{HetznerApi, Location, ServerType};
use sak_cloud::hetzner::dns_record::HetznerDnsRecordLookup;
use sak_cloud::hetzner::dns_zone::HetznerDnsZoneListing;
use sak_cloud::providers::hetzner::HetznerProviderRuntime;
use std::sync::Arc;

/// the cloud-init of the server: it installs the derived host key, and no other, before sshd
/// first starts, so sakadmin verifies the first connection against it
pub fn user_data(host_key: &DerivedKey) -> String {
    let private = host_key
        .private_key()
        .lines()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "#cloud-config\nssh_deletekeys: true\nssh_genkeytypes: []\nssh_keys:\n  ed25519_private: |\n{private}\n  ed25519_public: {public}\n",
        public = host_key.public_key()
    )
}

/// a deployment checked and ready to plan and apply. The command line plans and applies the same
/// one (`Planned`); the window prepares again for the apply, as the user can wait long on the check
pub struct Prepared {
    pub(super) provider: ProviderType,
    pub(super) runtime: HetznerProviderRuntime,
    pub(super) spec: DeploymentSpec,
    /// the dns records of the deployment that the apply removes
    pub(super) stale_records: Vec<HetznerDnsRecordLookup>,
    /// a create or deploy with what it provisions the server with, or a destroy
    pub(super) purpose: Purpose<Provisioning>,
    /// a second server, ssh key or firewall: the plan shows it, nothing changes it
    pub(super) left_out: Vec<crate::core::deployments::model::LeftOut>,
    /// the key of the settings on this machine (`local`): a create or deploy keeps them with it, a
    /// destroy deletes only those it opens
    pub(super) local_key: crate::core::keys::BackupKey,
}

/// what a plan or an apply is for: a create and a deploy with `P`, what they provision with; a
/// destroy with whether the data volume goes too. `prepare` builds it from the `Intent`
pub(super) enum Purpose<P> {
    Create { provisioning: P },
    Deploy { provisioning: P },
    Destroy { delete_data: bool },
}

impl<P> Purpose<P> {
    pub(super) fn intent(&self) -> Intent {
        match self {
            Purpose::Create { .. } => Intent::Create,
            Purpose::Deploy { .. } => Intent::Deploy,
            Purpose::Destroy { .. } => Intent::Destroy,
        }
    }

    /// what a create or deploy provisions with; none for a destroy
    pub(super) fn provisioning(&self) -> Option<&P> {
        match self {
            Purpose::Create { provisioning } | Purpose::Deploy { provisioning } => {
                Some(provisioning)
            }
            Purpose::Destroy { .. } => None,
        }
    }

    /// the same purpose with what `next` makes of the provisioning; a destroy goes as it is
    pub(super) fn then<Q, E>(self, next: impl FnOnce(P) -> Result<Q, E>) -> Result<Purpose<Q>, E> {
        Ok(match self {
            Purpose::Create { provisioning } => Purpose::Create {
                provisioning: next(provisioning)?,
            },
            Purpose::Deploy { provisioning } => Purpose::Deploy {
                provisioning: next(provisioning)?,
            },
            Purpose::Destroy { delete_data } => Purpose::Destroy { delete_data },
        })
    }
}

/// who signs in: the admin always with the password; in multi user also the users by an e-mail
/// link, which needs the mail server, and the admin by e-mail when its address is given
pub(super) enum Users {
    Single,
    Multi {
        smtp: Smtp,
        admin_email: Option<String>,
    },
}

impl Users {
    pub(super) fn mode(&self) -> UserMode {
        match self {
            Users::Single => UserMode::Single,
            Users::Multi { .. } => UserMode::Multi,
        }
    }
}

/// who signs in, from the user mode: multi user needs the mail server, single user refuses an
/// address of the admin, which it would not use
pub(super) fn users(
    user_mode: Option<UserMode>,
    smtp: Option<&Smtp>,
    admin_email: Option<&str>,
) -> Result<Users, SakadminError> {
    match user_mode {
        None => Err(
            SakadminError::from(t!("common.deployments.no_user_mode").to_string())
                .with_hint(Hint::UserMode),
        ),
        Some(UserMode::Single) => match admin_email
            .map(str::trim)
            .filter(|address| !address.is_empty())
        {
            None => Ok(Users::Single),
            Some(_) => Err(SakadminError::from(
                t!("common.deployments.admin_email_single").to_string(),
            )
            .with_hint(Hint::AdminEmailSingle)),
        },
        Some(UserMode::Multi) => {
            let smtp = smtp.cloned().ok_or_else(|| {
                SakadminError::from(t!("common.deployments.invalid_smtp_host").to_string())
                    .with_hint(Hint::SmtpHost)
            })?;
            check_smtp(&smtp)?;
            let admin_email = match admin_email
                .map(str::trim)
                .filter(|address| !address.is_empty())
            {
                None => None,
                Some(address) if is_address(address) => Some(address.to_lowercase()),
                Some(_) => {
                    return Err(SakadminError::from(
                        t!("common.deployments.invalid_admin_email").to_string(),
                    )
                    .with_hint(Hint::AdminEmail));
                }
            };
            Ok(Users::Multi { smtp, admin_email })
        }
    }
}

/// what a create or deploy provisions the server with, checked by `prepare`; a destroy has none
pub(super) struct Provisioning {
    /// the root domain, a zone of the project the deployment can use in its dns mode
    pub(super) root_domain: String,
    pub(super) users: Users,
    /// where the certificates come from; it sets what sakadmin trusts when it waits for the api
    pub(super) acme_ca: AcmeCa,
    pub(super) client_key: DerivedKey,
    pub(super) host_key: DerivedKey,
    /// the public half of the api key; the backend checks a signed request with it
    pub(super) api_public_key: String,
    /// the argon2id hash of the admin password (the deployment password)
    pub(super) admin_password_hash: String,
    /// the playbook runs even when the provisioning is up to date
    pub(super) force: bool,
}

impl Prepared {
    /// what the playbook gets; the provisioner adds the addresses of the server and the device of
    /// the volume as it finds them
    pub(super) fn provision_run(&self, provisioning: &Provisioning) -> ProvisionRun {
        let (admin_email, smtp) = match &provisioning.users {
            Users::Single => (String::new(), None),
            Users::Multi { smtp, admin_email } => {
                (admin_email.clone().unwrap_or_default(), Some(smtp.clone()))
            }
        };
        ProvisionRun {
            name: self.spec.name.clone(),
            dns_mode: self.spec.dns_mode,
            root_domain: provisioning.root_domain.clone(),
            api_public_key: provisioning.api_public_key.clone(),
            target: crate::core::ssh::SshTarget {
                host: String::new(),
                host_ipv6: None,
                client_key: provisioning.client_key.clone(),
                host_key: provisioning.host_key.clone(),
            },
            storage_device: String::new(),
            admin_email,
            smtp,
            admin_password_hash: provisioning.admin_password_hash.clone(),
            acme_ca: acme_directory(provisioning.acme_ca).map(String::from),
        }
    }

    /// the resources of the spec and, after the server and the volume, the roles of the playbook
    /// (`core::ansible_roles`). A destroy has no roles and creates nothing, so it refuses no
    /// recreate (e.g. of a volume smaller than today)
    pub(super) fn registry(
        &self,
        provisioner: impl FnOnce(ProvisionRun, bool) -> AnsibleRolesProvisioner,
    ) -> Result<sak_cloud::api::Registry, String> {
        let mut registry = self
            .spec
            .registry(&self.runtime)
            .map_err(|error| error.to_string())?;
        let Some(provisioning) = self.purpose.provisioning() else {
            let spec = &self.spec;
            let resources = [
                spec.ssh_key().resource_ref(),
                spec.data_volume().resource_ref(),
                spec.ipv4().resource_ref(),
                spec.ipv6().resource_ref(),
                spec.firewall().resource_ref(),
                spec.server().resource_ref(),
            ]
            .into_iter()
            .chain(
                spec.dns_records()
                    .into_iter()
                    .map(|record| record.resource_ref()),
            );
            for resource in resources {
                registry = registry.recreatable(resource);
            }
            return Ok(registry);
        };
        registry.register::<AnsibleRoles, AnsibleRolesProvisioner>(Arc::new(provisioner(
            self.provision_run(provisioning),
            provisioning.force,
        )));
        registry
            .add(AnsibleRoles {
                name: self.spec.resource_name(),
                server: self.spec.server().as_lookup(),
                volume: self.spec.data_volume().as_lookup(),
            })
            .map_err(|error| error.to_string())?;
        Ok(registry)
    }
}

impl DeploymentManager {
    /// checks the name (free for a create, existing otherwise), the password (hard to guess for a
    /// create, the one of the deployment otherwise) and, but for a destroy, the root domain (a zone
    /// that allows the dns mode). Then derives the keys and lays out the resource group
    pub async fn prepare(
        &self,
        tokens: Vec<(ProviderType, String)>,
        deployment: &DeploymentRequest,
    ) -> Result<Prepared, SakadminError> {
        let name = checked_request(deployment)?;
        let (password, intent) = (deployment.password.as_str(), deployment.intent);
        let (provider, api) = hetzner_api(&tokens)?;
        let existing = existing(&api, provider, name).await?;
        let (purpose, acme_ca) = users_and_acme_ca(deployment)?;
        let (dns_mode, root_domain) = resolve_dns(
            name,
            intent,
            deployment.dns_mode,
            deployment.root_domain.as_deref(),
            existing.as_ref().and_then(DiscoveredDeployment::dns_mode),
            existing
                .as_ref()
                .and_then(DiscoveredDeployment::root_domain),
        )?;
        let runtime = crate::core::deployments::model::provider(api);
        // one read of the zones: the root domains, the records of the deployment, those in the way
        let listings = runtime
            .dns_zones()
            .list_all()
            .await
            .map_err(|error| failed(provider, error))?;
        let records = deployment_records(&listings, name);
        let left_out = existing
            .as_ref()
            .map(|existing| existing.left_out.clone())
            .unwrap_or_default();
        let server_type = existing
            .as_ref()
            .and_then(|existing| existing.server.as_ref())
            .map(|server| server.server_type);
        let location = location_of(
            name,
            password,
            intent,
            existing,
            deployment.location,
            &records,
        )?;
        let purpose = purpose.then(|users| {
            let domains: Vec<RootDomain> = listings.iter().map(RootDomain::of).collect();
            Ok::<_, SakadminError>(Settings {
                users,
                root_domain: check_root_domain(&domains, root_domain.as_deref(), name, dns_mode)?,
            })
        })?;
        let (spec, keys) = laid_out(
            name,
            password,
            location,
            server_type_of(server_type, location),
            dns_mode,
            purpose.provisioning(),
            acme_ca,
        )?;
        let stale_records = stale_records(&records, &spec.dns_records(), &spec.identity());
        if intent != Intent::Destroy {
            check_records_in_the_way(&listings, &spec)?;
        }
        // not for a destroy: the argon2id of the admin password is slow
        let purpose =
            purpose.then(|settings| provisioning(deployment, name, settings, keys, acme_ca))?;
        Ok(Prepared {
            provider,
            runtime,
            spec,
            stale_records,
            purpose,
            left_out,
            local_key: crate::core::keys::local_settings_key(name, password)?,
        })
    }
}

/// the deployment `name` as the project has it, none when it has none
async fn existing(
    api: &HetznerApi,
    provider: ProviderType,
    name: &str,
) -> Result<Option<DiscoveredDeployment>, SakadminError> {
    Ok(discover(api)
        .await
        .map_err(|error| failed(provider, error))?
        .into_iter()
        .find(|deployment| deployment.name == name))
}

/// what a create or deploy provisions the server with, from its checked settings and its keys
fn provisioning(
    deployment: &DeploymentRequest,
    name: &str,
    settings: Settings,
    keys: Keys,
    acme_ca: AcmeCa,
) -> Result<Provisioning, SakadminError> {
    Ok(Provisioning {
        root_domain: settings.root_domain,
        users: settings.users,
        acme_ca,
        client_key: keys.client_key,
        host_key: keys.host_key,
        api_public_key: keys.api_public_key,
        admin_password_hash: crate::core::keys::admin_password_hash(name, &deployment.password)?,
        force: deployment.force,
    })
}

/// the checks that need nothing of the project: the name, the location and the password. Gives
/// the name, trimmed
fn checked_request(deployment: &DeploymentRequest) -> Result<&str, SakadminError> {
    let DeploymentRequest {
        name,
        password,
        password_repeat,
        location,
        intent,
        ..
    } = deployment;
    let name = checked_name(name)?;
    // a location Hetzner added after this release can be read, but nothing is created in it
    if *location == Location::unknown && *intent != Intent::Destroy {
        return Err(SakadminError::new(
            t!("common.deployments.unknown_location", name = name),
            ErrorKind::Usage,
        ));
    }
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(t!(
            "common.deployments.short_password",
            min = MIN_PASSWORD_CHARS
        )
        .to_string()
        .into());
    }
    if password != password_repeat {
        return Err(t!("common.deployments.password_mismatch")
            .to_string()
            .into());
    }
    // whoever reads the project can guess offline against the label and the public keys
    if *intent == Intent::Create
        && let Some(hint) = crate::core::keys::weak_password(name, password)
    {
        return Err(t!("common.deployments.weak_password", hint = hint)
            .to_string()
            .into());
    }
    Ok(name)
}

/// the api of the first hetzner project of `tokens`
pub(super) fn hetzner_api(
    tokens: &[(ProviderType, String)],
) -> Result<(ProviderType, Arc<HetznerApi>), SakadminError> {
    let Some((provider, token)) = tokens
        .iter()
        .find(|(provider, _)| *provider == ProviderType::Hetzner)
    else {
        return Err(t!("common.deployments.no_provider").to_string().into());
    };
    Ok((*provider, Arc::new(HetznerApi::new(token))))
}

/// the purpose with who signs in, and the acme ca, as the request has them. Only a create takes
/// production by default: a deploy is completed before (`completed`), and never changes it
fn users_and_acme_ca(
    deployment: &DeploymentRequest,
) -> Result<(Purpose<Users>, AcmeCa), SakadminError> {
    let user_mode = deployment.user_mode;
    let acme_ca = match (deployment.acme_ca, deployment.intent) {
        (None, Intent::Deploy) => {
            return Err(t!("common.deployments.no_acme_ca", name = deployment.name)
                .to_string()
                .into());
        }
        (acme_ca, _) => acme_ca.unwrap_or_default(),
    };
    let users = || {
        users(
            user_mode,
            deployment.smtp.as_ref(),
            deployment.admin_email.as_deref(),
        )
    };
    let purpose = match deployment.intent {
        Intent::Destroy => Purpose::Destroy {
            delete_data: deployment.delete_data,
        },
        Intent::Create => Purpose::Create {
            provisioning: users()?,
        },
        Intent::Deploy => Purpose::Deploy {
            provisioning: users()?,
        },
    };
    Ok((purpose, acme_ca))
}

/// where the deployment goes, once its existence fits the intent; the password checked against
/// the `existing` deployment, or for a destroy of what is left against its `records`. An existing
/// deployment stays where it is; `given` counts only when none of its server, volume and addresses
/// exists
fn location_of(
    name: &str,
    password: &str,
    intent: Intent,
    existing: Option<DiscoveredDeployment>,
    given: Location,
    records: &[DeploymentRecord],
) -> Result<Location, SakadminError> {
    match (intent, existing) {
        (Intent::Create, Some(_)) => Err(t!("common.deployments.name_taken", name = name)
            .to_string()
            .into()),
        (Intent::Create, None) => Ok(given),
        (Intent::Deploy, None) => Err(t!("common.deployments.not_found", name = name)
            .to_string()
            .into()),
        // destroyed already, maybe with records left. A destroy removes only records with the
        // hash of the password, so records without one need no check
        (Intent::Destroy, None) => {
            let hashes: Vec<String> = records
                .iter()
                .filter_map(|record| record.labels.get(PASSWORD_HASH_LABEL).cloned())
                .collect();
            if !hashes.is_empty() {
                check_password(&hashes, None, name, password)?;
            }
            Ok(given)
        }
        (Intent::Deploy | Intent::Destroy, Some(existing)) => {
            verify_password(&existing, name, password)?;
            Ok(existing
                .location()
                .map_err(|resources| {
                    t!(
                        "common.deployments.mixed_locations",
                        name = name,
                        resources = resources
                    )
                    .to_string()
                })?
                .unwrap_or(given))
        }
    }
}

/// what a create or deploy is set up with, its root domain checked against the zones
struct Settings {
    users: Users,
    root_domain: String,
}

/// the keys derived from the name and the password that a provisioning needs
struct Keys {
    client_key: DerivedKey,
    host_key: DerivedKey,
    /// the public half of the api key
    api_public_key: String,
}

/// the keys of `name` and `password` and the resource group they lay out: every resource with the
/// dns mode and the hash of the password, the server with the cloud-init of its host key. With
/// `settings` (none for a destroy) also the root domain, user mode, acme ca and version, so a
/// deploy keeps them
fn laid_out(
    name: &str,
    password: &str,
    location: Location,
    server_type: ServerType,
    dns_mode: DnsMode,
    settings: Option<&Settings>,
    acme_ca: AcmeCa,
) -> Result<(DeploymentSpec, Keys), SakadminError> {
    let client_key = crate::core::keys::derive_key(name, password)?;
    let host_key = crate::core::keys::derive_host_key(name, password)?;
    let public_key = client_key.public_key();
    let password_hash = crate::core::keys::password_hash(name, password)?;
    let api_public_key = crate::core::keys::api_key(name, password)?.public_key();
    let mut spec = DeploymentSpec::new(name, &public_key, location, server_type)
        .map_err(|error| error.to_string())?
        .with_dns_mode(dns_mode)
        .with_password_hash(&password_hash);
    if let Some(settings) = settings {
        spec = spec
            .with_root_domain(&settings.root_domain)
            .with_user_mode(settings.users.mode())
            .with_acme_ca(acme_ca)
            .with_version(crate::core::VERSION);
    }
    spec.user_data = user_data(&host_key);
    let keys = Keys {
        client_key,
        host_key,
        api_public_key,
    };
    Ok((spec, keys))
}

/// a record of another owner on a name of the deployment stops a create or deploy before anything
/// is created
fn check_records_in_the_way(
    listings: &[HetznerDnsZoneListing],
    spec: &DeploymentSpec,
) -> Result<(), SakadminError> {
    let in_the_way = foreign_records(listings, spec);
    if in_the_way.is_empty() {
        return Ok(());
    }
    Err(SakadminError::new(
        t!(
            "common.deployments.not_owned",
            error = t!(
                "common.deployments.records_in_the_way",
                records = in_the_way.join(", ")
            )
        ),
        ErrorKind::NotOwned,
    ))
}
