//! the plan of a create, deploy or destroy as the window and the command line show it: each
//! resource, its status, what the plan does to it and what the apply does when it starts

use super::input::Intent;
use crate::core::ansible_roles::is_provisioning;
use crate::core::deployments::model::ResourceKind;
use crate::core::error::SakadminError;
use rust_i18n::t;
use sak_cloud::api::{Applied, DiffStatus, Lookup, ResourceDiff};
use sak_cloud::hetzner::dns_record::HetznerDnsRecordLookup;
use serde::Serialize;

/// each resource of a plan with its status and its changes
pub type Seen = Vec<(String, DiffStatus, Vec<String>)>;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanResponse {
    pub(crate) name: String,
    pub(crate) public_key: String,
    pub(crate) resources: Vec<PlannedResource>,
    /// the apply removes or replaces a resource: both faces ask before it (SAKADMIN-10, SAKADMIN-15)
    pub(crate) destroys: bool,
    /// how many resources the apply changes (`PlanAction::changes`): what the window counts, not
    /// the resource status. An old dns record goes although it is up-to-date, a duplicate the
    /// deployment does not use stays although it has changes
    pub(crate) changes: usize,
}

impl PlanResponse {
    pub(crate) fn new(name: String, public_key: String, resources: Vec<PlannedResource>) -> Self {
        let destroys = resources.iter().any(|resource| {
            resource.action == Some(PlanAction::WillDestroy)
                || resource.working == Working::Recreate
        });
        let changes = resources
            .iter()
            .filter(|resource| resource.action.is_some_and(PlanAction::changes))
            .count();
        PlanResponse {
            name,
            public_key,
            resources,
            destroys,
            changes,
        }
    }

    pub fn destroys(&self) -> bool {
        self.destroys
    }

    /// to tell whether the project changed since. Without the provisioning: a forced deploy
    /// changes its row on purpose
    pub fn seen(&self) -> Seen {
        self.resources
            .iter()
            .filter(|resource| resource.kind != PlannedKind::Provisioning)
            .map(|resource| {
                (
                    resource.resource.clone(),
                    resource.status,
                    resource.changes.clone(),
                )
            })
            .collect()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedResource {
    /// `server 'alpha'`, the name the events of the apply use for it
    pub(crate) resource: String,
    /// the kind and the name at the provider, which the ui shows in its language
    pub(crate) kind: PlannedKind,
    pub(crate) name: String,
    /// the resource status of the glossary
    pub(crate) resource_status: ResourceStatus,
    /// what the plan does to it; none for a resource that stays as it is
    pub(crate) action: Option<PlanAction>,
    pub(crate) working: Working,
    pub(crate) status: DiffStatus,
    /// a destroy keeps it: the data volume, unless `delete_data` is set
    pub(crate) keep: bool,
    pub(crate) changes: Vec<String>,
}

impl PlannedResource {
    /// a row that stays as it is
    fn unchanged(resource: String, kind: PlannedKind, name: String, status: DiffStatus) -> Self {
        PlannedResource {
            resource,
            kind,
            name,
            resource_status: ResourceStatus::of(status),
            action: None,
            working: Working::Check,
            status,
            keep: false,
            changes: Vec::new(),
        }
    }

    /// the row of a resource of the registry, or of the provisioning, which runs also when it is
    /// up to date with `force`. A destroy keeps the data volume `volume` without `delete_data`
    pub(super) fn of(
        diff: &ResourceDiff,
        intent: Intent,
        volume: &str,
        delete_data: bool,
        force: bool,
    ) -> Result<Self, SakadminError> {
        let keep = intent == Intent::Destroy && !delete_data && diff.resource.name == volume;
        let provisioning = is_provisioning(&diff.resource);
        let kind = match ResourceKind::of(&diff.resource) {
            Some(kind) => PlannedKind::Resource(kind),
            None if provisioning => PlannedKind::Provisioning,
            // the registry is built in `Prepared::registry`, of the kinds above only
            None => {
                return Err(SakadminError::from(format!(
                    "{} is of no kind sakadmin knows",
                    diff.resource.log_text
                )));
            }
        };
        Ok(PlannedResource {
            action: if provisioning {
                Some(if diff.status == DiffStatus::UpToDate && !force {
                    PlanAction::RunsWhenForced
                } else {
                    PlanAction::WillRun
                })
            } else {
                action(intent, diff.status, diff.needs_recreate(), keep, false)
            },
            working: working(intent, diff.status, diff.needs_recreate(), false),
            keep,
            // a destroy removes everything, so the changes are of no interest
            changes: match intent {
                Intent::Destroy => Vec::new(),
                Intent::Create | Intent::Deploy => diff
                    .changes
                    .iter()
                    .map(|change| change.log_text())
                    .collect(),
            },
            ..Self::unchanged(
                diff.resource.log_text.clone(),
                kind,
                diff.resource.name.clone(),
                diff.status,
            )
        })
    }

    /// the row of a dns record that the apply removes
    pub(crate) fn of_stale_record(record: &HetznerDnsRecordLookup, intent: Intent) -> Self {
        PlannedResource {
            action: action(intent, DiffStatus::UpToDate, false, false, true),
            working: working(intent, DiffStatus::UpToDate, false, true),
            ..Self::unchanged(
                record.log_text(),
                PlannedKind::Resource(ResourceKind::DnsRecord),
                record.resource_ref().name,
                DiffStatus::UpToDate,
            )
        }
    }

    /// the row of a duplicate the deployment does not use: a deploy and a destroy leave it
    pub(crate) fn of_left_out(
        left_out: &crate::core::deployments::model::LeftOut,
        intent: Intent,
    ) -> Self {
        PlannedResource {
            action: (intent == Intent::Destroy).then_some(PlanAction::WillKeep),
            keep: intent == Intent::Destroy,
            changes: vec![t!("common.plan.left_out").to_string()],
            ..Self::unchanged(
                format!("{} '{}'", key(&left_out.kind), left_out.name),
                PlannedKind::Resource(left_out.kind),
                left_out.name.clone(),
                DiffStatus::Duplicate,
            )
        }
    }
}

/// a kind of the cloud, or the provisioning of the server; its text is
/// `common.deployments.resource.<kind>`
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlannedKind {
    Provisioning,
    #[serde(untagged)]
    Resource(ResourceKind),
}

/// the resource status of the glossary. A resource whose parent is missing is missing too; one of
/// someone else stops the plan before (NotOwned)
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ResourceStatus {
    UpToDate,
    Missing,
    HasChanges,
}

impl ResourceStatus {
    pub fn of(status: DiffStatus) -> Self {
        match status {
            DiffStatus::UpToDate => ResourceStatus::UpToDate,
            DiffStatus::Missing | DiffStatus::ParentMissing => ResourceStatus::Missing,
            DiffStatus::HasChanges | DiffStatus::Duplicate => ResourceStatus::HasChanges,
        }
    }

    pub fn text_key(self) -> &'static str {
        match self {
            ResourceStatus::UpToDate => "common.resource_status.up_to_date",
            ResourceStatus::Missing => "common.resource_status.missing",
            ResourceStatus::HasChanges => "common.resource_status.has_changes",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlanAction {
    WillCreate,
    WillUpdate,
    WillDestroy,
    /// a destroy keeps it: the data volume
    WillKeep,
    /// a destroy finds it gone already
    AlreadyDeleted,
    /// the playbook runs
    WillRun,
    /// the playbook is up to date, it runs on a forced deploy
    RunsWhenForced,
}

impl PlanAction {
    /// whether the apply changes something with it
    pub fn changes(self) -> bool {
        match self {
            PlanAction::WillCreate
            | PlanAction::WillUpdate
            | PlanAction::WillDestroy
            | PlanAction::WillRun => true,
            PlanAction::RunsWhenForced | PlanAction::WillKeep | PlanAction::AlreadyDeleted => false,
        }
    }

    pub fn text_key(self) -> &'static str {
        match self {
            PlanAction::WillCreate => "common.plan.will_create",
            PlanAction::WillUpdate => "common.plan.will_update",
            PlanAction::WillDestroy => "common.plan.will_destroy",
            PlanAction::WillKeep => "common.plan.will_keep",
            PlanAction::AlreadyDeleted => "common.plan.already_deleted",
            PlanAction::WillRun => "common.plan.will_run",
            PlanAction::RunsWhenForced => "common.plan.runs_when_forced",
        }
    }
}

/// what the apply does to a resource when it starts
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub enum Working {
    #[serde(rename = "working")]
    Create,
    #[serde(rename = "working_update")]
    Update,
    #[serde(rename = "working_recreate")]
    Recreate,
    /// compares it, it is up to date
    #[serde(rename = "working_check")]
    Check,
    #[serde(rename = "working_destroy")]
    Destroy,
}

impl Working {
    pub fn text_key(self) -> &'static str {
        match self {
            Working::Create => "common.working.working",
            Working::Update => "common.working.working_update",
            Working::Recreate => "common.working.working_recreate",
            Working::Check => "common.working.working_check",
            Working::Destroy => "common.working.working_destroy",
        }
    }
}

/// a resource replaced reads as created
pub(crate) fn applied_key(applied: Applied) -> &'static str {
    match applied {
        Applied::Created | Applied::Recreated => "common.done.created",
        Applied::Updated => "common.done.updated",
        Applied::Unchanged => ResourceStatus::UpToDate.text_key(),
    }
}

pub(super) fn destroyed_key(gone: bool) -> &'static str {
    if gone {
        "common.done.destroyed"
    } else {
        PlanAction::AlreadyDeleted.text_key()
    }
}

/// the serialized name of an enum value (`up_to_date`); the command line uses it as a text key
pub(crate) fn key<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// a stale dns record (`remove`) goes; a destroy keeps the data volume (`keep`) and removes the
/// rest; a create or deploy creates what is missing or must be recreated, updates what changed
pub(crate) fn action(
    intent: Intent,
    status: DiffStatus,
    recreate: bool,
    keep: bool,
    remove: bool,
) -> Option<PlanAction> {
    let missing = matches!(status, DiffStatus::Missing | DiffStatus::ParentMissing);
    match intent {
        _ if remove => Some(PlanAction::WillDestroy),
        Intent::Destroy if keep => Some(PlanAction::WillKeep),
        Intent::Destroy if missing => Some(PlanAction::AlreadyDeleted),
        Intent::Destroy => Some(PlanAction::WillDestroy),
        _ if missing || recreate => Some(PlanAction::WillCreate),
        _ if status == DiffStatus::UpToDate => None,
        _ => Some(PlanAction::WillUpdate),
    }
}

/// what the apply does to a resource when it starts
pub(crate) fn working(intent: Intent, status: DiffStatus, recreate: bool, remove: bool) -> Working {
    match (intent, status) {
        _ if remove => Working::Destroy,
        (Intent::Destroy, _) => Working::Destroy,
        (_, DiffStatus::Missing | DiffStatus::ParentMissing) => Working::Create,
        (_, DiffStatus::UpToDate) => Working::Check,
        _ if recreate => Working::Recreate,
        _ => Working::Update,
    }
}
