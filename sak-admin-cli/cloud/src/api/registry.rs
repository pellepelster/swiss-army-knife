//! a set of declared resources and the provisioners of their types. The registry diffs,
//! applies and destroys the set as a whole, in the order of the dependencies

use crate::api::context::{ApplyContext, DiffContext, DiffRun, LookupProviders};
use crate::api::diff::{DiffStatus, ResourceDiff};
use crate::api::error::{Error, Result};
use crate::api::identity;
use crate::api::lookup::Lookup;
use crate::api::provisioner::Provisioner;
use crate::api::resource::{Labels, Resource, ResourceRef};
use async_trait::async_trait;
use std::any::{Any, TypeId};
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::sync::Arc;
use tracing::info;

/// a declared resource with its type erased
trait AnyResource: Send + Sync {
    fn as_any(&self) -> &dyn Any;

    fn resource_ref(&self) -> ResourceRef;

    fn depends_on(&self) -> Vec<ResourceRef>;
}

impl<R: Resource> AnyResource for R {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn resource_ref(&self) -> ResourceRef {
        Resource::resource_ref(self)
    }

    fn depends_on(&self) -> Vec<ResourceRef> {
        Resource::depends_on(self)
    }
}

#[async_trait]
trait ErasedProvisioner: Send + Sync {
    async fn diff(
        &self,
        resource: &dyn AnyResource,
        context: &dyn DiffContext,
    ) -> Result<ResourceDiff>;

    async fn apply(&self, resource: &dyn AnyResource, context: &dyn ApplyContext) -> Result<()>;

    /// looks the resource up, checks it against the owner labels and destroys it; `false`
    /// when nothing has the name
    async fn destroy(
        &self,
        resource: &dyn AnyResource,
        context: &LookupProviders,
        owner: &Labels,
    ) -> Result<bool>;

    /// looks the resource up for the identity check only: a resource of the name that belongs
    /// to someone else fails here, also when the resource is not diffed. With `owner`, also one
    /// without the owner labels of the run
    async fn check_owned(
        &self,
        resource: &dyn AnyResource,
        context: &LookupProviders,
        owner: Option<&Labels>,
    ) -> Result<()>;
}

struct Erased<R, P> {
    provisioner: Arc<P>,
    resource: PhantomData<fn() -> R>,
}

impl<R: Resource, P: Provisioner<R>> Erased<R, P> {
    fn downcast<'a>(&self, resource: &'a dyn AnyResource) -> &'a R {
        resource
            .as_any()
            .downcast_ref::<R>()
            .expect("a resource is routed to the provisioner of its type")
    }
}

#[async_trait]
impl<R: Resource, P: Provisioner<R> + 'static> ErasedProvisioner for Erased<R, P> {
    async fn diff(
        &self,
        resource: &dyn AnyResource,
        context: &dyn DiffContext,
    ) -> Result<ResourceDiff> {
        self.provisioner
            .diff(self.downcast(resource), context)
            .await
    }

    async fn apply(&self, resource: &dyn AnyResource, context: &dyn ApplyContext) -> Result<()> {
        self.provisioner
            .apply(self.downcast(resource), context)
            .await?;
        Ok(())
    }

    async fn destroy(
        &self,
        resource: &dyn AnyResource,
        context: &LookupProviders,
        owner: &Labels,
    ) -> Result<bool> {
        let lookup = self.downcast(resource).as_lookup();
        // the lookup checks its identity labels; this checks the owner labels of the run too,
        // so a resource declared without its identity is not removed either
        let found = self.provisioner.lookup(&lookup, context).await?;
        let Some(runtime) = identity::check(found, owner, &lookup.log_text())? else {
            return Ok(false);
        };
        self.provisioner.destroy(&runtime, context).await?;
        Ok(true)
    }

    async fn check_owned(
        &self,
        resource: &dyn AnyResource,
        context: &LookupProviders,
        owner: Option<&Labels>,
    ) -> Result<()> {
        let lookup = self.downcast(resource).as_lookup();
        let found = self.provisioner.lookup(&lookup, context).await?;
        if let Some(owner) = owner {
            identity::check(found, owner, &lookup.log_text())?;
        }
        Ok(())
    }
}

/// what `apply_all` did to a resource
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Applied {
    Created,
    Updated,
    Recreated,
    Unchanged,
}

#[derive(Clone, Debug)]
pub struct ApplyResult {
    pub resource: ResourceRef,
    pub applied: Applied,
}

/// what `apply_all_with` and `destroy_all_with` report while they run: a resource started, a
/// resource done
#[derive(Clone, Debug)]
pub enum ApplyEvent {
    Started(ResourceRef),
    Applied(ApplyResult),
    /// by `destroy_all_with`: the resource is gone, or was gone already (`false`)
    Destroyed(ResourceRef, bool),
}

/// whether a plan stops at what an apply must not do: a duplicate, a recreate that is refused
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    Apply,
    None,
}

/// the resources declared for a run and the provisioners that reconcile them. There is one
/// provisioner per resource type and one resource per type and name
#[derive(Default)]
pub struct Registry {
    context: LookupProviders,
    provisioners: HashMap<TypeId, Box<dyn ErasedProvisioner>>,
    resources: Vec<Box<dyn AnyResource>>,
    /// the labels a resource must have before this registry destroys it; without them
    /// nothing is destroyed
    owner: Option<Labels>,
    /// the resources that may be destroyed and created again when their changes need it. No
    /// other resource is recreated, e.g. a volume with data or a primary ip
    recreatable: HashSet<ResourceRef>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// registers the provisioner of `R`, also as the lookup provider of its lookups
    pub fn register<R: Resource, P: Provisioner<R> + 'static>(&mut self, provisioner: Arc<P>) {
        self.context.register::<R::Lookup, P>(provisioner.clone());
        self.provisioners.insert(
            TypeId::of::<R>(),
            Box::new(Erased::<R, P> {
                provisioner,
                resource: PhantomData,
            }),
        );
    }

    /// the labels a resource must have before this registry destroys it, on a destroy and before
    /// a recreate; they must not be empty
    pub fn owned_by(mut self, owner: Labels) -> Self {
        self.owner = Some(owner);
        self
    }

    /// lets the resource be destroyed and created again when its changes need it. For any other
    /// resource, a plan or apply that needs a recreate fails with `RecreateRefused`
    pub fn recreatable(mut self, resource: ResourceRef) -> Self {
        self.recreatable.insert(resource);
        self
    }

    /// why the apply must not start on the diff: `Duplicate` for a duplicate; for a recreate,
    /// `RecreateRefused` when the resource is not recreatable, and as a recreate destroys first,
    /// `NoOwner` without owner labels and `NotOwned` for a resource without them
    async fn refuse(&self, resource: &dyn AnyResource, diff: &ResourceDiff) -> Result<()> {
        if diff.status == DiffStatus::Duplicate {
            return Err(duplicate(diff));
        }
        if !diff.needs_recreate() {
            return Ok(());
        }
        if !self.recreatable.contains(&diff.resource) {
            return Err(Error::RecreateRefused {
                resource: diff.resource.log_text.clone(),
                changes: diff
                    .changes
                    .iter()
                    .filter(|change| change.triggers_recreate())
                    .map(|change| change.log_text())
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        let owner = self.owner()?;
        self.provisioner_of(resource)?
            .check_owned(resource, &self.context, Some(owner))
            .await
    }

    /// the owner labels, or why nothing may be destroyed
    fn owner(&self) -> Result<&Labels> {
        self.owner
            .as_ref()
            .filter(|owner| !owner.is_empty())
            .ok_or(Error::NoOwner)
    }

    /// the lookup providers of the run, for lookups outside a diff or apply
    pub fn context(&self) -> &LookupProviders {
        &self.context
    }

    pub fn add<R: Resource>(&mut self, resource: R) -> Result<()> {
        resource.check()?;
        let reference = resource.resource_ref();
        if self
            .resources
            .iter()
            .any(|declared| declared.resource_ref() == reference)
        {
            return Err(Error::DeclaredTwice(reference.to_string()));
        }
        if !self.provisioners.contains_key(&TypeId::of::<R>()) {
            return Err(Error::NoProvisioner(reference.to_string()));
        }
        self.resources.push(Box::new(resource));
        Ok(())
    }

    pub fn with<R: Resource>(mut self, resource: R) -> Result<Self> {
        self.add(resource)?;
        Ok(self)
    }

    /// the diff of every resource, dependencies first. A resource with a missing dependency is
    /// `ParentMissing`. A resource sees each dependency as pending whose change alters what it
    /// reads, not one that changes only its labels. The plan is the gate of the apply: a
    /// duplicate, a recreate the registry may not do and a resource of someone else fail here,
    /// before anything changes
    pub async fn diff_all(&self) -> Result<Vec<ResourceDiff>> {
        Ok(self
            .plan(Gate::Apply)
            .await?
            .into_iter()
            .map(|(_, diff)| diff)
            .collect())
    }

    /// the diff of every resource as `diff_all` has it, without its gates: a duplicate and a
    /// recreate show as their status and changes. For what applies nothing of it, a state that is
    /// only shown or the plan of a destroy; an apply plans with its gates again first
    pub async fn compare_all(&self) -> Result<Vec<ResourceDiff>> {
        Ok(self
            .plan(Gate::None)
            .await?
            .into_iter()
            .map(|(_, diff)| diff)
            .collect())
    }

    /// `diff_all` with the index of each resource; with `Gate::Apply` it stops at what the apply
    /// must not do
    async fn plan(&self, gate: Gate) -> Result<Vec<(usize, ResourceDiff)>> {
        let mut run = DiffRun::new(&self.context);
        let mut diffs: Vec<(usize, ResourceDiff)> = Vec::new();
        for index in self.order()? {
            let resource = self.resources[index].as_ref();
            let reference = resource.resource_ref();
            // a parent is missing too when it is missing its own parent, or is a duplicate: there
            // is nothing of it to diff against
            let parent_missing = resource.depends_on().iter().any(|dependency| {
                diffs.iter().any(|(_, diff)| {
                    diff.resource == *dependency
                        && matches!(
                            diff.status,
                            DiffStatus::Missing | DiffStatus::ParentMissing | DiffStatus::Duplicate
                        )
                })
            });
            let diff = if parent_missing {
                // not diffed, but a resource of its name that belongs to someone else stops the
                // plan here, before anything is created
                self.provisioner_of(resource)?
                    .check_owned(resource, &self.context, None)
                    .await?;
                ResourceDiff {
                    resource: reference.clone(),
                    status: DiffStatus::ParentMissing,
                    changes: Vec::new(),
                    duplicate_message: None,
                }
            } else {
                self.provisioner_of(resource)?.diff(resource, &run).await?
            };
            if gate == Gate::Apply {
                self.refuse(resource, &diff).await?;
            }
            if diff.changes_what_dependents_read() {
                run.mark_pending(reference);
            }
            diffs.push((index, diff));
        }
        Ok(diffs)
    }

    /// applies every resource, dependencies first: creates it when missing, updates it when
    /// changed, leaves it when up to date. When its changes need a recreate, a recreatable
    /// resource is destroyed and created again; any other fails. A duplicate fails
    pub async fn apply_all(&self) -> Result<Vec<ApplyResult>> {
        self.apply_all_with(&mut |_| {}).await
    }

    /// `apply_all` that tells `on_event` when each resource starts and is done
    pub async fn apply_all_with(
        &self,
        on_event: &mut (dyn FnMut(ApplyEvent) + Send),
    ) -> Result<Vec<ApplyResult>> {
        // the whole plan first: a refused recreate, a duplicate or a resource of someone else
        // stops the apply before anything is created, not half way
        let plan = self.plan(Gate::Apply).await?;
        self.apply_plan(plan, on_event).await
    }

    /// `apply_all_with` on a plan made already: the diffs `diff_all` gave for the same resources,
    /// of this registry or of one declared alike. Nothing is diffed again but what depends on a
    /// change, as in `apply_all`. The gates hold: a duplicate or a recreate that is refused stops
    /// it before anything changes. A plan of other resources fails
    pub async fn apply_planned_with(
        &self,
        plan: Vec<ResourceDiff>,
        on_event: &mut (dyn FnMut(ApplyEvent) + Send),
    ) -> Result<Vec<ApplyResult>> {
        let order = self.order()?;
        let matches = plan.len() == order.len()
            && plan
                .iter()
                .zip(&order)
                .all(|(diff, &index)| diff.resource == self.resources[index].resource_ref());
        if !matches {
            return Err(Error::message(
                "the plan is not one of the resources of the registry",
            ));
        }
        for (diff, &index) in plan.iter().zip(&order) {
            self.refuse(self.resources[index].as_ref(), diff).await?;
        }
        self.apply_plan(order.into_iter().zip(plan).collect(), on_event)
            .await
    }

    /// applies `plan`, the diff of each resource with its index in the order of the dependencies
    async fn apply_plan(
        &self,
        plan: Vec<(usize, ResourceDiff)>,
        on_event: &mut (dyn FnMut(ApplyEvent) + Send),
    ) -> Result<Vec<ApplyResult>> {
        let mut run = DiffRun::new(&self.context);
        // what the plan found not up to date and what the apply changed: the plan's diff of a
        // resource that depends on one is stale, it is diffed again once that is applied
        let mut changed: HashSet<ResourceRef> = plan
            .iter()
            .filter(|(_, diff)| diff.status != DiffStatus::UpToDate)
            .map(|(_, diff)| diff.resource.clone())
            .collect();
        let mut results = Vec::new();
        for (index, planned) in plan {
            let resource = self.resources[index].as_ref();
            let reference = resource.resource_ref();
            on_event(ApplyEvent::Started(reference.clone()));
            let provisioner = self.provisioner_of(resource)?;
            let diff = if resource
                .depends_on()
                .iter()
                .any(|dependency| changed.contains(dependency))
            {
                let diff = provisioner.diff(resource, &run).await?;
                self.refuse(resource, &diff).await?;
                diff
            } else {
                planned
            };
            let applied = match diff.status {
                DiffStatus::UpToDate => Applied::Unchanged,
                DiffStatus::Missing | DiffStatus::ParentMissing => {
                    info!("creating {reference}");
                    provisioner.apply(resource, &run).await?;
                    Applied::Created
                }
                DiffStatus::Duplicate => return Err(duplicate(&diff)),
                DiffStatus::HasChanges if diff.needs_recreate() => {
                    info!("recreating {reference}: {diff}");
                    provisioner
                        .destroy(resource, &self.context, self.owner()?)
                        .await?;
                    provisioner.apply(resource, &run).await?;
                    Applied::Recreated
                }
                DiffStatus::HasChanges => {
                    info!("updating {reference}: {diff}");
                    provisioner.apply(resource, &run).await?;
                    Applied::Updated
                }
            };
            if applied != Applied::Unchanged {
                changed.insert(reference.clone());
                // what depends on it and is diffed again sees it, unless only its labels changed
                if diff.changes_what_dependents_read() {
                    run.mark_applied(reference.clone());
                }
            }
            let result = ApplyResult {
                resource: reference,
                applied,
            };
            on_event(ApplyEvent::Applied(result.clone()));
            results.push(result);
        }
        Ok(results)
    }

    /// destroys every resource, dependents first; returns the refs of the destroyed resources
    pub async fn destroy_all(&self) -> Result<Vec<ResourceRef>> {
        self.destroy_all_with(&mut |_| {}).await
    }

    /// `destroy_all` that tells `on_event` when each resource starts and is gone
    pub async fn destroy_all_with(
        &self,
        on_event: &mut (dyn FnMut(ApplyEvent) + Send),
    ) -> Result<Vec<ResourceRef>> {
        let owner = self.owner()?.clone();
        let order = self.order()?;
        // every resource first, in the order of the destroy: one of someone else stops it before
        // anything is gone, not with its dependents gone already
        for &index in order.iter().rev() {
            let resource = self.resources[index].as_ref();
            self.provisioner_of(resource)?
                .check_owned(resource, &self.context, Some(&owner))
                .await?;
        }
        let mut destroyed = Vec::new();
        for index in order.into_iter().rev() {
            let resource = self.resources[index].as_ref();
            let reference = resource.resource_ref();
            info!("destroying {reference}");
            on_event(ApplyEvent::Started(reference.clone()));
            let gone = self
                .provisioner_of(resource)?
                .destroy(resource, &self.context, &owner)
                .await?;
            on_event(ApplyEvent::Destroyed(reference.clone(), gone));
            if gone {
                destroyed.push(reference);
            }
        }
        Ok(destroyed)
    }

    fn provisioner_of(&self, resource: &dyn AnyResource) -> Result<&dyn ErasedProvisioner> {
        self.provisioners
            .get(&resource.as_any().type_id())
            .map(Box::as_ref)
            .ok_or_else(|| Error::NoProvisioner(resource.resource_ref().to_string()))
    }

    /// the resources with every dependency before its dependents, else in declared order. A
    /// dependency that is not declared here is taken as existing
    fn order(&self) -> Result<Vec<usize>> {
        let declared: HashMap<ResourceRef, usize> = self
            .resources
            .iter()
            .enumerate()
            .map(|(index, resource)| (resource.resource_ref(), index))
            .collect();
        let mut order = Vec::with_capacity(self.resources.len());
        let mut done = HashSet::new();
        let mut visiting = HashSet::new();
        for index in 0..self.resources.len() {
            self.visit(index, &declared, &mut done, &mut visiting, &mut order)?;
        }
        Ok(order)
    }

    fn visit(
        &self,
        index: usize,
        declared: &HashMap<ResourceRef, usize>,
        done: &mut HashSet<usize>,
        visiting: &mut HashSet<usize>,
        order: &mut Vec<usize>,
    ) -> Result<()> {
        if done.contains(&index) {
            return Ok(());
        }
        if !visiting.insert(index) {
            return Err(Error::Cycle(
                self.resources[index].resource_ref().to_string(),
            ));
        }
        for dependency in self.resources[index].depends_on() {
            if let Some(&dependency) = declared.get(&dependency) {
                self.visit(dependency, declared, done, visiting, order)?;
            }
        }
        visiting.remove(&index);
        done.insert(index);
        order.push(index);
        Ok(())
    }
}

/// the error of a duplicate, with the message that names it
fn duplicate(diff: &ResourceDiff) -> Error {
    Error::Duplicate {
        resource: diff.resource.to_string(),
        message: diff
            .duplicate_message
            .clone()
            .unwrap_or_else(|| "is duplicated".to_string()),
    }
}

#[cfg(test)]
mod tests;
