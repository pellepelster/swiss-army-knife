use super::*;
use crate::api::context::{ApplyContext, DestroyContext, DiffContext, LookupContext};
use crate::api::diff::DiffItem;
use crate::api::lookup::Lookup;
use crate::api::provisioner::LookupProvider;
use crate::api::resource::Runtime;
use std::sync::Mutex;

/// an in-memory provider: the names that exist, with a version; a resource is up to
/// date when the versions match, a version change needs a recreate when `strict`
#[derive(Default)]
struct Cloud {
    /// the version and the labels of each thing that exists
    existing: Mutex<HashMap<String, (u32, Labels)>>,
    /// names whose lookup fails with `NotOwned`, as a lookup with an identity does
    foreign: Mutex<HashSet<String>>,
    /// missing names that another thing duplicates, as an ssh key of the same fingerprint
    duplicated: Mutex<HashSet<String>>,
    log: Mutex<Vec<String>>,
}

impl Cloud {
    /// a thing of the name that someone else created: without the owner label
    fn plant(&self, name: &str, version: u32) {
        self.existing
            .lock()
            .unwrap()
            .insert(name.to_string(), (version, Labels::new()));
    }
}

/// what every thing this registry creates carries, and what it destroys by
fn owner() -> Labels {
    Labels::from([("owner".to_string(), "me".to_string())])
}

#[derive(Clone)]
struct ThingLookup(String);

struct ThingRuntime {
    name: String,
    version: u32,
    labels: Labels,
}

impl Runtime for ThingRuntime {}

impl crate::api::resource::Labeled for ThingRuntime {
    fn labels(&self) -> &Labels {
        &self.labels
    }
}

impl Lookup for ThingLookup {
    type Runtime = ThingRuntime;

    fn name(&self) -> &str {
        &self.0
    }

    fn log_text(&self) -> String {
        format!("thing '{}'", self.0)
    }
}

struct Thing {
    name: String,
    version: u32,
    strict: bool,
    /// its version is a label: a change of it changes nothing a dependent reads
    labeled: bool,
    depends_on: Vec<ThingLookup>,
}

fn thing(name: &str, version: u32, depends_on: &[&str]) -> Thing {
    Thing {
        name: name.to_string(),
        version,
        strict: false,
        labeled: false,
        depends_on: depends_on
            .iter()
            .map(|name| ThingLookup(name.to_string()))
            .collect(),
    }
}

impl Resource for Thing {
    type Runtime = ThingRuntime;
    type Lookup = ThingLookup;

    fn name(&self) -> &str {
        &self.name
    }

    fn as_lookup(&self) -> ThingLookup {
        ThingLookup(self.name.clone())
    }

    fn depends_on(&self) -> Vec<ResourceRef> {
        self.depends_on.iter().map(Lookup::resource_ref).collect()
    }
}

#[async_trait]
impl LookupProvider<ThingLookup> for Cloud {
    async fn lookup(
        &self,
        lookup: &ThingLookup,
        _: &dyn LookupContext,
    ) -> Result<Option<ThingRuntime>> {
        if self.foreign.lock().unwrap().contains(&lookup.0) {
            return Err(Error::NotOwned {
                resource: lookup.log_text(),
                reason: "it has no label 'owner'".to_string(),
            });
        }
        Ok(self
            .existing
            .lock()
            .unwrap()
            .get(&lookup.0)
            .map(|(version, labels)| ThingRuntime {
                name: lookup.0.clone(),
                version: *version,
                labels: labels.clone(),
            }))
    }
}

#[async_trait]
impl Provisioner<Thing> for Cloud {
    async fn diff(&self, resource: &Thing, context: &dyn DiffContext) -> Result<ResourceDiff> {
        let pending: Vec<String> = resource
            .depends_on
            .iter()
            .filter(|dependency| context.has_pending_change(&dependency.resource_ref()))
            .map(|dependency| dependency.0.clone())
            .collect();
        let applied: Vec<String> = resource
            .depends_on
            .iter()
            .filter(|dependency| context.applied_with_change(&dependency.resource_ref()))
            .map(|dependency| dependency.0.clone())
            .collect();
        let applied = if applied.is_empty() {
            String::new()
        } else {
            format!(" applied {applied:?}")
        };
        self.log.lock().unwrap().push(format!(
            "diff {} pending {pending:?}{applied}",
            resource.name
        ));
        let Some(runtime) = self.lookup(&resource.as_lookup(), context).await? else {
            if self.duplicated.lock().unwrap().contains(&resource.name) {
                return Ok(ResourceDiff::duplicate(
                    resource,
                    "another thing is the same",
                ));
            }
            return Ok(ResourceDiff::missing(resource));
        };
        let mut changes = Vec::new();
        if runtime.version != resource.version {
            changes.push(if resource.strict {
                DiffItem::recreate("version", resource.version, runtime.version)
            } else if resource.labeled {
                DiffItem::changed("label 'version'", resource.version, runtime.version).of_label()
            } else {
                DiffItem::changed("version", resource.version, runtime.version)
            });
        }
        Ok(ResourceDiff::from_changes(resource, changes))
    }

    async fn apply(&self, resource: &Thing, _: &dyn ApplyContext) -> Result<ThingRuntime> {
        self.log
            .lock()
            .unwrap()
            .push(format!("apply {}", resource.name));
        self.existing
            .lock()
            .unwrap()
            .insert(resource.name.clone(), (resource.version, owner()));
        Ok(ThingRuntime {
            name: resource.name.clone(),
            version: resource.version,
            labels: owner(),
        })
    }

    async fn destroy(&self, runtime: &ThingRuntime, _: &dyn DestroyContext) -> Result<()> {
        self.log
            .lock()
            .unwrap()
            .push(format!("destroy {}", runtime.name));
        self.existing.lock().unwrap().remove(&runtime.name);
        Ok(())
    }
}

fn registry(cloud: &Arc<Cloud>) -> Registry {
    let mut registry = Registry::new().owned_by(owner());
    registry.register::<Thing, Cloud>(cloud.clone());
    registry
}

fn log(cloud: &Cloud) -> Vec<String> {
    cloud.log.lock().unwrap().drain(..).collect()
}

#[tokio::test]
async fn applies_in_dependency_order_and_destroys_in_reverse() {
    let cloud = Arc::new(Cloud::default());
    let registry = registry(&cloud)
        .with(thing("server", 1, &["key", "volume"]))
        .unwrap()
        .with(thing("volume", 1, &[]))
        .unwrap()
        .with(thing("key", 1, &[]))
        .unwrap();

    let results = registry.apply_all().await.unwrap();

    let order: Vec<&str> = results
        .iter()
        .map(|result| result.resource.name.as_str())
        .collect();
    assert_eq!(order, vec!["key", "volume", "server"]);
    assert!(
        results
            .iter()
            .all(|result| result.applied == Applied::Created)
    );
    // the plan first (the server not diffed, its parents are missing), then the apply; only
    // the server is diffed again, once its parents are there, and sees them applied
    assert_eq!(
        log(&cloud),
        vec![
            "diff key pending []",
            "diff volume pending []",
            "apply key",
            "apply volume",
            "diff server pending [] applied [\"key\", \"volume\"]",
            "apply server"
        ]
    );

    let results = registry.apply_all().await.unwrap();
    assert!(
        results
            .iter()
            .all(|result| result.applied == Applied::Unchanged)
    );
    // all up to date: the plan's diffs, nothing diffed twice
    assert_eq!(
        log(&cloud),
        vec![
            "diff key pending []",
            "diff volume pending []",
            "diff server pending []"
        ]
    );

    let destroyed = registry.destroy_all().await.unwrap();
    let order: Vec<&str> = destroyed
        .iter()
        .map(|reference| reference.name.as_str())
        .collect();
    assert_eq!(order, vec!["server", "volume", "key"]);
}

#[tokio::test]
async fn diff_all_marks_changed_dependencies_pending_and_missing_parents() {
    let cloud = Arc::new(Cloud::default());
    cloud
        .existing
        .lock()
        .unwrap()
        .insert("key".to_string(), (1, owner()));
    let registry = registry(&cloud)
        .with(thing("key", 2, &[]))
        .unwrap()
        .with(thing("server", 1, &["key"]))
        .unwrap()
        .with(thing("other", 1, &["volume"]))
        .unwrap()
        .with(thing("volume", 1, &[]))
        .unwrap();

    let diffs = registry.diff_all().await.unwrap();

    let statuses: Vec<(&str, DiffStatus)> = diffs
        .iter()
        .map(|diff| (diff.resource.name.as_str(), diff.status))
        .collect();
    assert_eq!(
        statuses,
        vec![
            ("key", DiffStatus::HasChanges),
            ("server", DiffStatus::Missing),
            ("volume", DiffStatus::Missing),
            ("other", DiffStatus::ParentMissing),
        ]
    );
    assert!(log(&cloud).contains(&"diff server pending [\"key\"]".to_string()));
}

#[tokio::test]
async fn a_dependency_that_changes_only_its_labels_is_neither_pending_nor_applied() {
    let cloud = Arc::new(Cloud::default());
    for name in ["key", "server"] {
        cloud
            .existing
            .lock()
            .unwrap()
            .insert(name.to_string(), (1, owner()));
    }
    let key = Thing {
        labeled: true,
        ..thing("key", 2, &[])
    };
    let registry = registry(&cloud)
        .with(key)
        .unwrap()
        .with(thing("server", 1, &["key"]))
        .unwrap();

    let diffs = registry.diff_all().await.unwrap();
    assert_eq!(diffs[1].status, DiffStatus::UpToDate);
    assert!(log(&cloud).contains(&"diff server pending []".to_string()));

    let results = registry.apply_all().await.unwrap();
    let applied: Vec<Applied> = results.iter().map(|result| result.applied).collect();
    assert_eq!(applied, vec![Applied::Updated, Applied::Unchanged]);
    assert_eq!(
        log(&cloud),
        vec![
            "diff key pending []",
            "diff server pending []",
            "apply key",
            "diff server pending []"
        ]
    );
}

#[tokio::test]
async fn a_recreate_is_refused_unless_allowed() {
    let cloud = Arc::new(Cloud::default());
    cloud
        .existing
        .lock()
        .unwrap()
        .insert("key".to_string(), (1, owner()));
    let strict = Thing {
        strict: true,
        ..thing("key", 2, &[])
    };
    let registry = registry(&cloud).with(strict).unwrap();

    // not recreatable: neither the plan nor the apply recreate it
    let error = registry.diff_all().await.unwrap_err();
    assert!(
        matches!(&error, Error::RecreateRefused { resource, changes }
                if resource == "thing 'key'" && changes == "version should be '2' but was '1'"),
        "{error}"
    );
    assert!(matches!(
        registry.apply_all().await,
        Err(Error::RecreateRefused { .. })
    ));
    assert!(!log(&cloud).iter().any(|line| line.starts_with("destroy")));

    let registry = registry.recreatable(Resource::resource_ref(&thing("key", 2, &[])));
    let results = registry.apply_all().await.unwrap();
    assert_eq!(results[0].applied, Applied::Recreated);
    assert_eq!(
        log(&cloud),
        vec!["diff key pending []", "destroy key", "apply key"]
    );
}

#[tokio::test]
async fn a_recreate_without_owner_labels_stops_the_plan() {
    let cloud = Arc::new(Cloud::default());
    cloud
        .existing
        .lock()
        .unwrap()
        .insert("server".to_string(), (1, owner()));
    let strict = Thing {
        strict: true,
        ..thing("server", 2, &[])
    };
    let mut registry = Registry::new();
    registry.register::<Thing, Cloud>(cloud.clone());
    let registry = registry
        .with(thing("key", 1, &[]))
        .unwrap()
        .with(strict)
        .unwrap()
        .recreatable(Resource::resource_ref(&thing("server", 2, &[])));

    assert!(matches!(registry.diff_all().await, Err(Error::NoOwner)));
    assert!(matches!(registry.apply_all().await, Err(Error::NoOwner)));
    // the key before the server is not created either
    assert!(!log(&cloud).iter().any(|line| line.starts_with("apply")));
}

#[tokio::test]
async fn a_parent_that_misses_its_own_parent_or_is_a_duplicate_is_missing_for_its_dependents() {
    let cloud = Arc::new(Cloud::default());
    // c is missing, b depends on c, a depends on b
    let chain = registry(&cloud)
        .with(thing("c", 1, &[]))
        .unwrap()
        .with(thing("b", 1, &["c"]))
        .unwrap()
        .with(thing("a", 1, &["b"]))
        .unwrap();
    let status = |diffs: &[ResourceDiff], name: &str| {
        diffs
            .iter()
            .find(|diff| diff.resource.name == name)
            .unwrap()
            .status
    };
    let diffs = chain.compare_all().await.unwrap();
    assert_eq!(status(&diffs, "c"), DiffStatus::Missing);
    assert_eq!(status(&diffs, "b"), DiffStatus::ParentMissing);
    assert_eq!(status(&diffs, "a"), DiffStatus::ParentMissing);

    // a duplicate parent: its dependent is not diffed against it
    cloud.duplicated.lock().unwrap().insert("key".to_string());
    let duplicated = registry(&cloud)
        .with(thing("key", 1, &[]))
        .unwrap()
        .with(thing("server", 1, &["key"]))
        .unwrap();
    let diffs = duplicated.compare_all().await.unwrap();
    assert_eq!(status(&diffs, "key"), DiffStatus::Duplicate);
    assert_eq!(status(&diffs, "server"), DiffStatus::ParentMissing);
}

#[tokio::test]
async fn a_duplicate_stops_the_plan_before_anything_is_applied() {
    let cloud = Arc::new(Cloud::default());
    cloud.duplicated.lock().unwrap().insert("key".to_string());
    let registry = registry(&cloud)
        .with(thing("volume", 1, &[]))
        .unwrap()
        .with(thing("key", 1, &[]))
        .unwrap();

    let error = registry.apply_all().await.unwrap_err();

    assert!(
        matches!(&error, Error::Duplicate { resource, message }
                if resource == "thing 'key'" && message == "another thing is the same"),
        "{error}"
    );
    assert!(!log(&cloud).iter().any(|line| line.starts_with("apply")));

    // the plan of an apply fails on it; a comparison, for a list or a destroy, shows it
    assert!(matches!(
        registry.diff_all().await,
        Err(Error::Duplicate { .. })
    ));
    let diffs = registry.compare_all().await.unwrap();
    assert!(
        diffs
            .iter()
            .any(|diff| diff.resource.name == "key" && diff.status == DiffStatus::Duplicate)
    );

    // a comparison handed to the apply keeps the gate
    assert!(matches!(
        registry.apply_planned_with(diffs, &mut |_| {}).await,
        Err(Error::Duplicate { .. })
    ));
    assert!(!log(&cloud).iter().any(|line| line.starts_with("apply")));
}

#[tokio::test]
async fn a_plan_made_already_is_applied_without_diffing_it_again() {
    let cloud = Arc::new(Cloud::default());
    cloud
        .existing
        .lock()
        .unwrap()
        .insert("volume".to_string(), (1, owner()));
    let declare = || {
        registry(&cloud)
            .with(thing("server", 1, &["key", "volume"]))
            .unwrap()
            .with(thing("volume", 1, &[]))
            .unwrap()
            .with(thing("key", 1, &[]))
            .unwrap()
    };
    let plan = declare().diff_all().await.unwrap();
    log(&cloud);

    // another registry declared alike applies it: only the server, whose key is created, is
    // diffed again and sees the key applied with a change
    let results = declare()
        .apply_planned_with(plan, &mut |_| {})
        .await
        .unwrap();
    let applied: Vec<(&str, Applied)> = results
        .iter()
        .map(|result| (result.resource.name.as_str(), result.applied))
        .collect();
    assert_eq!(
        applied,
        vec![
            ("key", Applied::Created),
            ("volume", Applied::Unchanged),
            ("server", Applied::Created)
        ]
    );
    assert_eq!(
        log(&cloud),
        vec![
            "apply key",
            "diff server pending [] applied [\"key\"]",
            "apply server"
        ]
    );

    // a plan of other resources is refused before anything is applied
    let plan = registry(&cloud)
        .with(thing("key", 1, &[]))
        .unwrap()
        .diff_all()
        .await
        .unwrap();
    assert!(
        declare()
            .apply_planned_with(plan, &mut |_| {})
            .await
            .is_err()
    );
    assert!(!log(&cloud).iter().any(|line| line.starts_with("apply")));
}

#[tokio::test]
async fn a_recreate_refused_stops_a_plan_made_already() {
    let cloud = Arc::new(Cloud::default());
    cloud
        .existing
        .lock()
        .unwrap()
        .insert("key".to_string(), (1, owner()));
    let strict = || Thing {
        strict: true,
        ..thing("key", 2, &[])
    };
    // planned where the key may be recreated, applied where it may not
    let plan = registry(&cloud)
        .recreatable(Resource::resource_ref(&strict()))
        .with(strict())
        .unwrap()
        .diff_all()
        .await
        .unwrap();
    let error = registry(&cloud)
        .with(strict())
        .unwrap()
        .apply_planned_with(plan, &mut |_| {})
        .await
        .unwrap_err();
    assert!(matches!(error, Error::RecreateRefused { .. }), "{error}");
    assert!(!log(&cloud).iter().any(|line| line.starts_with("destroy")));
}

#[tokio::test]
async fn a_thing_of_someone_else_stops_the_destroy_before_anything_is_gone() {
    let cloud = Arc::new(Cloud::default());
    let registry = registry(&cloud)
        .with(thing("key", 1, &[]))
        .unwrap()
        .with(thing("server", 1, &["key"]))
        .unwrap();
    registry.apply_all().await.unwrap();
    log(&cloud);
    // the key, destroyed after the server, lost its owner label
    cloud.plant("key", 1);

    let error = registry.destroy_all().await.unwrap_err();

    assert!(
        matches!(&error, Error::NotOwned { resource, .. } if resource == "thing 'key'"),
        "{error}"
    );
    assert!(log(&cloud).is_empty());
    assert!(cloud.existing.lock().unwrap().contains_key("server"));
    // one whose lookup refuses it
    cloud
        .existing
        .lock()
        .unwrap()
        .insert("key".to_string(), (1, owner()));
    cloud.foreign.lock().unwrap().insert("key".to_string());
    assert!(matches!(
        registry.destroy_all().await,
        Err(Error::NotOwned { .. })
    ));
    assert!(cloud.existing.lock().unwrap().contains_key("server"));
}

#[tokio::test]
async fn nothing_is_destroyed_without_owner_labels() {
    let cloud = Arc::new(Cloud::default());
    let mut registry = Registry::new();
    registry.register::<Thing, Cloud>(cloud.clone());
    let registry = registry.with(thing("key", 1, &[])).unwrap();
    registry.apply_all().await.unwrap();
    log(&cloud);

    let error = registry.destroy_all().await.unwrap_err();

    assert!(matches!(error, Error::NoOwner), "{error}");
    assert!(log(&cloud).is_empty());
    // empty owner labels count as none
    let mut empty = Registry::new().owned_by(Labels::new());
    empty.register::<Thing, Cloud>(cloud.clone());
    assert!(
        empty
            .with(thing("key", 1, &[]))
            .unwrap()
            .destroy_all()
            .await
            .is_err()
    );
    assert!(cloud.existing.lock().unwrap().contains_key("key"));
}

#[tokio::test]
async fn a_thing_without_the_owner_labels_is_neither_destroyed_nor_recreated() {
    let cloud = Arc::new(Cloud::default());
    cloud.plant("key", 1);
    let destroying = registry(&cloud).with(thing("key", 1, &[])).unwrap();

    let error = destroying.destroy_all().await.unwrap_err();

    assert!(
        matches!(&error, Error::NotOwned { resource, .. } if resource == "thing 'key'"),
        "{error}"
    );
    assert!(!log(&cloud).iter().any(|line| line.starts_with("destroy")));

    let mut strict = thing("key", 2, &[]);
    strict.strict = true;
    let changed = registry(&cloud)
        .with(strict)
        .unwrap()
        .recreatable(Resource::resource_ref(&thing("key", 2, &[])));
    assert!(matches!(
        changed.apply_all().await,
        Err(Error::NotOwned { .. })
    ));
    assert!(!log(&cloud).iter().any(|line| line.starts_with("destroy")));
    assert_eq!(cloud.existing.lock().unwrap()["key"].0, 1);
    // nothing of the name: nothing to destroy, no error
    cloud.existing.lock().unwrap().clear();
    assert!(destroying.destroy_all().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_thing_of_someone_else_stops_the_plan_also_when_its_parent_is_missing() {
    let cloud = Arc::new(Cloud::default());
    cloud.foreign.lock().unwrap().insert("server".to_string());
    let registry = registry(&cloud)
        .with(thing("key", 1, &[]))
        .unwrap()
        .with(thing("server", 1, &["key"]))
        .unwrap();

    // the key is missing, so the server is not diffed; its lookup still runs
    let error = registry.diff_all().await.unwrap_err();

    assert!(
        matches!(&error, Error::NotOwned { resource, .. } if resource == "thing 'server'"),
        "{error}"
    );
}

#[tokio::test]
async fn refuses_duplicates_cycles_and_unknown_types() {
    let cloud = Arc::new(Cloud::default());
    let mut registry = registry(&cloud).with(thing("a", 1, &["b"])).unwrap();

    assert!(matches!(
        registry.add(thing("a", 1, &[])),
        Err(Error::DeclaredTwice(_))
    ));

    registry.add(thing("b", 1, &["a"])).unwrap();
    // a → b → a: a cycle through another resource, not only of one with itself
    assert!(matches!(registry.diff_all().await, Err(Error::Cycle(_))));

    let mut empty = Registry::new();
    assert!(matches!(
        empty.add(thing("a", 1, &[])),
        Err(Error::NoProvisioner(_))
    ));
}
