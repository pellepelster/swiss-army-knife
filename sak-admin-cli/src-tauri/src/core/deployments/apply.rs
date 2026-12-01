//! the plan of a prepared deployment and its apply

use super::detect::LocalSettings;
use super::input::{DeploymentRequest, acme_trust};
use super::manager::{DeploymentManager, cloud_failure, failed};
use super::plan::{PlanResponse, PlannedResource, applied_key, destroyed_key};
use super::prepare::{Prepared, Provisioning, Purpose, Users};
use crate::core::ansible_roles::{AnsibleRolesProvisioner, is_provisioning};
use crate::core::container::ContainerRuntime;
use crate::core::deployments::model::{
    DataVolume, VERSION_LABEL, remove_records, set_server_labels,
};
use crate::core::error::SakadminError;
use crate::core::progress::DeploymentEvent;
use crate::core::providers::ProviderType;
use rust_i18n::t;
use sak_cloud::api::{Applied, ApplyEvent, Lookup, ResourceDiff};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// a prepared deployment with its plan: the apply applies its diffs, so the markers of the server
/// are read once for both. A destroy applies no diffs, it removes what it finds
pub struct Planned {
    pub plan: PlanResponse,
    prepared: Prepared,
    diffs: Vec<ResourceDiff>,
}

impl DeploymentManager {
    /// the resources diffed against the project, the roles against the markers of the server
    /// (read through ssh in the image of the tools)
    pub async fn plan(
        &self,
        tokens: Vec<(ProviderType, String)>,
        deployment: &DeploymentRequest,
        container: &ContainerRuntime,
    ) -> Result<PlanResponse, SakadminError> {
        let prepared = self.prepare(tokens, deployment).await?;
        Ok(self.plan_prepared(prepared, container).await?.plan)
    }

    /// the plan of a deployment prepared already, kept for its apply
    pub async fn plan_prepared(
        &self,
        prepared: Prepared,
        container: &ContainerRuntime,
    ) -> Result<Planned, SakadminError> {
        let intent = prepared.purpose.intent();
        let delete_data = matches!(prepared.purpose, Purpose::Destroy { delete_data: true });
        let force = prepared
            .purpose
            .provisioning()
            .is_some_and(|provisioning| provisioning.force);
        let volume = prepared.spec.data_volume().name;
        let registry = prepared.registry(|run, force| AnsibleRolesProvisioner {
            run,
            runtime: container.clone(),
            force,
            events: None,
        })?;
        // a destroy creates nothing, so no refused recreate stops its plan
        let diffs = match prepared.purpose {
            Purpose::Destroy { .. } => registry.compare_all().await,
            Purpose::Create { .. } | Purpose::Deploy { .. } => registry.diff_all().await,
        }
        .map_err(|error| {
            cloud_failure("common.deployments.plan_failed", prepared.provider, error)
        })?;
        let plan = PlanResponse::new(
            prepared.spec.name.clone(),
            prepared.spec.public_key.clone(),
            diffs
                .iter()
                .map(|diff| PlannedResource::of(diff, intent, &volume, delete_data, force))
                .chain(
                    prepared
                        .stale_records
                        .iter()
                        .map(|record| Ok(PlannedResource::of_stale_record(record, intent))),
                )
                .chain(
                    prepared
                        .left_out
                        .iter()
                        .map(|left_out| Ok(PlannedResource::of_left_out(left_out, intent))),
                )
                .collect::<Result<Vec<_>, SakadminError>>()?,
        );
        Ok(Planned {
            plan,
            prepared,
            diffs,
        })
    }

    /// the apply of a plan made already (`plan_prepared`). A create or deploy applies the resources by their dependencies, the roles after the server
    /// and the volume, then removes the dns records of an old dns mode or root domain, sets the
    /// version label and waits for the api. What is up to date stays, so a next run finishes a
    /// failed one. A destroy removes the dns records, then every resource, dependents first; the
    /// data volume only with `delete_data`
    pub async fn apply(
        &self,
        planned: Planned,
        container: &ContainerRuntime,
        on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
    ) -> Result<(), SakadminError> {
        let Planned {
            prepared, diffs, ..
        } = planned;
        self.apply_prepared(prepared, Some(diffs), container, on_event)
            .await
    }

    /// a create or deploy applies the `planned` diffs, or plans first without them
    async fn apply_prepared(
        &self,
        prepared: Prepared,
        planned: Option<Vec<ResourceDiff>>,
        container: &ContainerRuntime,
        on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
    ) -> Result<(), SakadminError> {
        let provisioning = match &prepared.purpose {
            Purpose::Create { provisioning } | Purpose::Deploy { provisioning } => provisioning,
            Purpose::Destroy { delete_data } => {
                let data_volume = if *delete_data {
                    DataVolume::Delete
                } else {
                    DataVolume::Keep
                };
                self.destroy(&prepared, data_volume, on_event).await?;
                // with its data the deployment is gone; else a create of the name finds them again
                if *delete_data {
                    let name = &prepared.spec.name;
                    let path = crate::core::local::settings_path(name)?;
                    return delete_settings(name, &path, &prepared.local_key);
                }
                return Ok(());
            }
        };
        // kept before anything changes: a deploy that fails or is cancelled leaves the config it
        // started with for a new try or the config form. A password that is not kept stops it
        keep_settings(&prepared, provisioning, on_event)?;
        let provisioned = self
            .apply_resources(&prepared, planned, container, on_event)
            .await?;
        // before anything else can fail: the markers say that it is provisioned, so a next deploy
        // sets the label no more
        let address = match provisioned {
            true => Some(self.set_version(&prepared).await?),
            false => None,
        };
        self.remove_records(&prepared, on_event)
            .await
            .map_err(|error| {
                cloud_failure("common.deployments.create_failed", prepared.provider, error)
            })?;
        if let Some(address) = address {
            wait_until_it_answers(&prepared, provisioning, address, on_event).await?;
        }
        Ok(())
    }

    /// the dns records of the deployment, then every resource, dependents first; the data volume
    /// only with `DataVolume::Delete`
    async fn destroy(
        &self,
        prepared: &Prepared,
        data_volume: DataVolume,
        on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
    ) -> Result<(), SakadminError> {
        let destroy_failed = |error| {
            cloud_failure(
                "common.deployments.destroy_failed",
                prepared.provider,
                error,
            )
        };
        self.remove_records(prepared, on_event)
            .await
            .map_err(destroy_failed)?;
        let registry = prepared
            .spec
            .destroy_registry(&prepared.runtime, data_volume)
            .map_err(|error| error.to_string())?;
        let mut report = |event: ApplyEvent| {
            let event = match event {
                ApplyEvent::Started(resource) => DeploymentEvent::Started {
                    resource: resource.log_text,
                },
                ApplyEvent::Destroyed(resource, gone) => DeploymentEvent::Destroyed {
                    resource: resource.log_text,
                    text: destroyed_key(gone),
                },
                ApplyEvent::Applied(_) => return,
            };
            on_event(event);
        };
        registry
            .destroy_all_with(&mut report)
            .await
            .map_err(destroy_failed)?;
        Ok(())
    }

    /// applies the resources and the roles; their events and those of the playbook go through one
    /// channel to `on_event`. Whether the roles ran
    async fn apply_resources(
        &self,
        prepared: &Prepared,
        planned: Option<Vec<ResourceDiff>>,
        container: &ContainerRuntime,
        on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
    ) -> Result<bool, SakadminError> {
        // the channel closes when the registry and its report are gone
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<DeploymentEvent>();
        let registry = prepared.registry(|run, force| AnsibleRolesProvisioner {
            run,
            runtime: container.clone(),
            force,
            events: Some(sender.clone()),
        })?;
        let provisioned = Arc::new(AtomicBool::new(false));
        let apply = {
            let provisioned = provisioned.clone();
            async move {
                let mut report = |event: ApplyEvent| {
                    let event = match event {
                        ApplyEvent::Started(resource) => DeploymentEvent::Started {
                            resource: resource.log_text,
                        },
                        ApplyEvent::Applied(result) => {
                            if is_provisioning(&result.resource)
                                && result.applied != Applied::Unchanged
                            {
                                provisioned.store(true, Ordering::SeqCst);
                            }
                            DeploymentEvent::Applied {
                                resource: result.resource.log_text,
                                text: applied_key(result.applied),
                            }
                        }
                        ApplyEvent::Destroyed(..) => return,
                    };
                    let _ = sender.send(event);
                };
                let result = match planned {
                    Some(diffs) => registry.apply_planned_with(diffs, &mut report).await,
                    None => registry.apply_all_with(&mut report).await,
                };
                drop(registry);
                result
            }
        };
        let forward = async {
            while let Some(event) = receiver.recv().await {
                on_event(event);
            }
        };
        let (result, ()) = tokio::join!(apply, forward);
        result.map_err(|error| {
            cloud_failure("common.deployments.create_failed", prepared.provider, error)
        })?;
        Ok(provisioned.load(Ordering::SeqCst))
    }

    /// sets the version label of the server; its address, none when it has none
    pub(super) async fn set_version(
        &self,
        prepared: &Prepared,
    ) -> Result<Option<std::net::IpAddr>, SakadminError> {
        let server = prepared
            .runtime
            .api
            .servers()
            .get_by_name(&prepared.spec.server().name)
            .await
            .map_err(|error| failed(prepared.provider, error))?
            .ok_or_else(|| {
                t!("common.deployments.not_found", name = prepared.spec.name).to_string()
            })?;
        set_server_labels(
            &prepared.runtime.api,
            server.id,
            &[(VERSION_LABEL, Some(crate::core::VERSION))],
        )
        .await
        .map_err(|error| failed(prepared.provider, error))?;
        Ok(server
            .public_net
            .ipv4
            .as_ref()
            .and_then(|ip| ip.ip.parse::<std::net::IpAddr>().ok()))
    }

    /// removes the stale dns records, with an event when each starts and when it is done
    pub(super) async fn remove_records(
        &self,
        prepared: &Prepared,
        on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
    ) -> sak_cloud::api::Result<()> {
        for record in &prepared.stale_records {
            on_event(DeploymentEvent::Started {
                resource: record.log_text(),
            });
        }
        remove_records(
            &prepared.runtime,
            &prepared.stale_records,
            &mut |record, gone| {
                on_event(DeploymentEvent::Destroyed {
                    resource: record.log_text(),
                    text: destroyed_key(gone),
                })
            },
        )
        .await
    }
}

/// waits until the deployment answers through its ingress with its certificate. A backend that did
/// not start or a missing certificate fails
async fn wait_until_it_answers(
    prepared: &Prepared,
    provisioning: &Provisioning,
    address: Option<std::net::IpAddr>,
    on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
) -> Result<(), SakadminError> {
    let api = crate::core::config::api_url(&crate::core::deployments::model::base_domain(
        &prepared.spec.name,
        prepared.spec.dns_mode,
        &provisioning.root_domain,
    ));
    on_event(DeploymentEvent::Provisioning {
        message: t!("common.deployments.waiting_for_api", url = api.as_str()).to_string(),
    });
    crate::core::config::wait_for_api(
        &api,
        address,
        acme_trust(provisioning.acme_ca),
        crate::core::config::API_WAIT,
        std::time::Duration::from_secs(5),
    )
    .await?;
    Ok(())
}

/// keeps the settings on this machine, encrypted for the password (`local`), for the config form
/// when the deployment does not answer. With the password of a mail server in them, a deploy goes on
/// only when they are kept, checked; without it a failed write only says so
fn keep_settings(
    prepared: &Prepared,
    provisioning: &Provisioning,
    on_event: &mut (dyn FnMut(DeploymentEvent) + Send),
) -> Result<(), SakadminError> {
    let (admin_email, smtp) = match &provisioning.users {
        Users::Single => (None, None),
        Users::Multi { smtp, admin_email } => (admin_email.clone(), Some(smtp.clone())),
    };
    let settings = LocalSettings {
        location: Some(prepared.spec.location),
        dns_mode: Some(prepared.spec.dns_mode),
        root_domain: Some(provisioning.root_domain.clone()),
        user_mode: Some(provisioning.users.mode()),
        admin_email,
        smtp,
        acme_ca: Some(provisioning.acme_ca),
        version: Some(crate::core::VERSION.to_string()),
        deployed_at: Some(chrono::Utc::now().to_rfc3339()),
    };
    let written =
        crate::core::local::write_settings(&prepared.spec.name, &prepared.local_key, &settings);
    let message = settings_message(&settings, written)?;
    on_event(DeploymentEvent::Provisioning { message });
    Ok(())
}

/// how a destroy with its data ends: its settings on this machine go, which are encrypted and can
/// hold the password of a mail server. Only those `key` opens: a destroy also ends well when it finds
/// nothing, e.g. with the token of another project, and they can be of a deployment that is there.
/// Settings that stay are an error, which stays on the page
pub(super) fn delete_settings(
    name: &str,
    path: &std::path::Path,
    key: &crate::core::keys::BackupKey,
) -> Result<(), SakadminError> {
    crate::core::local::check_opens(path, key).map_err(|error| {
        SakadminError::from(
            t!(
                "common.deployments.settings_not_opened",
                name = name,
                error = error
            )
            .to_string(),
        )
    })?;
    crate::core::local::delete_file(path).map_err(|error| {
        t!(
            "common.deployments.settings_not_deleted",
            name = name,
            error = error
        )
        .to_string()
        .into()
    })
}

/// what a deploy says of the settings `written`; an error stops it, before anything changed
pub(super) fn settings_message(
    settings: &LocalSettings,
    written: Result<std::path::PathBuf, String>,
) -> Result<String, SakadminError> {
    let has_password = settings
        .smtp
        .as_ref()
        .is_some_and(|smtp| !smtp.password.is_empty());
    match written {
        Ok(path) => Ok(t!("common.deployments.settings_kept", path = path.display()).to_string()),
        Err(error) if has_password => Err(t!(
            "common.deployments.settings_password_not_kept",
            error = error
        )
        .to_string()
        .into()),
        Err(error) => Ok(t!("common.deployments.settings_not_kept", error = error).to_string()),
    }
}
