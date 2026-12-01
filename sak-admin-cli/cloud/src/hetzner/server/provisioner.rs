use crate::api::identity;
use crate::api::{
    ApplyContext, DestroyContext, DiffContext, DiffItem, Error, Labels, Lookup, LookupContext,
    LookupContextExt, LookupProvider, Provisioner, Resource, ResourceDiff, Result,
};
use crate::hetzner::api::primary_ips::PrimaryIpType;
use crate::hetzner::api::servers::{PublicNetCreate, ServerCreate, ServerStatus, ServerUpdate};
use crate::hetzner::api::volumes::VolumeStatus;
use crate::hetzner::api::{ApiError, ErrorCode, HetznerApi, ListQuery, Location, ServerType};
use crate::hetzner::change::{Change, items, of_created, of_existing};
use crate::hetzner::labels::HetznerLabels;
use crate::hetzner::primary_ip::{HetznerPrimaryIpLookup, HetznerPrimaryIpRuntime};
use crate::hetzner::server::{HetznerServer, HetznerServerLookup, HetznerServerRuntime, UserData};
use crate::hetzner::ssh_key::{HetznerSshKeyLookup, HetznerSshKeyRuntime};
use crate::hetzner::volume::HetznerVolumeRuntime;
use crate::hetzner::{ManagedLabels, hetzner_label_diff};
use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::Arc;
use tracing::{info, warn};

pub struct HetznerServerProvisioner {
    api: Arc<HetznerApi>,
    managed: ManagedLabels,
}

/// the resources a server is created with, resolved through the context
struct Dependencies {
    ssh_keys: Vec<HetznerSshKeyRuntime>,
    volumes: Vec<HetznerVolumeRuntime>,
    ipv4: Option<HetznerPrimaryIpRuntime>,
    ipv6: Option<HetznerPrimaryIpRuntime>,
}

/// what is changed of a server in place
enum ServerChange {
    PrimaryIp(HetznerPrimaryIpRuntime),
    PowerOn,
}

impl Dependencies {
    fn fingerprints(&self) -> String {
        self.ssh_keys
            .iter()
            .map(|key| key.fingerprint.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl HetznerServerProvisioner {
    pub fn new(api: Arc<HetznerApi>, managed: ManagedLabels) -> Self {
        HetznerServerProvisioner { api, managed }
    }

    /// the server of the name as the api has it, one it deletes included; `NotOwned` when it lacks
    /// an identity label of the lookup
    async fn find_any(&self, lookup: &HetznerServerLookup) -> Result<Option<HetznerServerRuntime>> {
        let found = self
            .api
            .servers()
            .get_by_name(&lookup.name)
            .await?
            .map(Into::into);
        identity::check_lookup(found, lookup)
    }

    /// a server Hetzner is deleting counts as gone: a plan creates it again, a destroy has nothing
    /// left to do
    async fn find(&self, lookup: &HetznerServerLookup) -> Result<Option<HetznerServerRuntime>> {
        Ok(self
            .find_any(lookup)
            .await?
            .filter(|server| server.status != ServerStatus::Deleting))
    }

    /// before a create: waits until a server of the name that Hetzner deletes is gone, its name
    /// is taken until then
    async fn wait_for_deleted(&self, lookup: &HetznerServerLookup) -> Result<()> {
        let Some(server) = self.find_any(lookup).await? else {
            return Ok(());
        };
        if server.status != ServerStatus::Deleting {
            return Ok(());
        }
        let (api, id) = (&self.api, server.id);
        api.wait_until("the server to be deleted", || async move {
            Ok(api.servers().get(id).await?.is_none())
        })
        .await?;
        Ok(())
    }

    async fn dependencies(
        &self,
        resource: &HetznerServer,
        context: &dyn LookupContext,
    ) -> Result<Dependencies> {
        let mut ssh_keys = Vec::new();
        for lookup in &resource.ssh_keys {
            match context.lookup(lookup).await? {
                Some(key) => ssh_keys.push(key),
                None => return Err(self.missing_key(lookup).await?),
            }
        }
        let mut volumes = Vec::new();
        for lookup in &resource.volumes {
            volumes.push(
                context
                    .lookup(lookup)
                    .await?
                    .ok_or_else(|| Error::NotFound(lookup.log_text()))?,
            );
        }
        Ok(Dependencies {
            ssh_keys,
            volumes,
            ipv4: self.primary_ip(resource.ipv4.as_ref(), context).await?,
            ipv6: self.primary_ip(resource.ipv6.as_ref(), context).await?,
        })
    }

    /// the error of a declared ssh key that is not found; it names a key of another name with the
    /// identity labels of the lookup, a key renamed in the console
    async fn missing_key(&self, lookup: &HetznerSshKeyLookup) -> Result<Error> {
        if lookup.identity.is_empty() {
            return Ok(Error::NotFound(lookup.log_text()));
        }
        let renamed = self
            .api
            .ssh_keys()
            .list(&ListQuery::new().labels(&lookup.identity))
            .await?
            .into_iter()
            .find(|key| {
                key.name != lookup.name
                    && lookup
                        .identity
                        .iter()
                        .all(|(label, value)| key.labels.get(label) == Some(value))
            });
        Ok(match renamed {
            Some(key) => Error::message(format!(
                "{} not found, the ssh key '{}' has its labels: rename it back to '{}' or remove it",
                lookup.log_text(),
                key.name,
                lookup.name
            )),
            None => Error::NotFound(lookup.log_text()),
        })
    }

    async fn primary_ip(
        &self,
        lookup: Option<&HetznerPrimaryIpLookup>,
        context: &dyn LookupContext,
    ) -> Result<Option<HetznerPrimaryIpRuntime>> {
        match lookup {
            Some(lookup) => Ok(Some(
                context
                    .lookup(lookup)
                    .await?
                    .ok_or_else(|| Error::NotFound(lookup.log_text()))?,
            )),
            None => Ok(None),
        }
    }

    /// the declared labels and the hashes of the ssh keys and the user data it is created with
    fn labels(&self, resource: &HetznerServer, dependencies: &Dependencies) -> Result<Labels> {
        let mut labels = HetznerLabels::new();
        labels.add_hashed(self.managed.ssh_keys, &dependencies.fingerprints())?;
        labels.add(self.managed.user_data, &resource.user_data.hash())?;
        labels.add_all(&resource.labels)?;
        Ok(labels.into_raw())
    }

    /// assigns the primary ips to the server, those it has not already. Hetzner assigns one only
    /// to a stopped server, so the server is stopped once and started again, also when an assign
    /// fails: its error is the one reported
    async fn assign(
        &self,
        ips: &[&HetznerPrimaryIpRuntime],
        server: &HetznerServerRuntime,
    ) -> Result<()> {
        let unassigned: Vec<&HetznerPrimaryIpRuntime> = ips
            .iter()
            .copied()
            .filter(|ip| ip.assignee_id != Some(server.id))
            .collect();
        if unassigned.is_empty() {
            return Ok(());
        }
        let servers = self.api.servers();
        let assigned = async {
            if server.status != ServerStatus::Off {
                self.stop(server).await?;
            }
            self.assign_stopped(&unassigned, server).await
        }
        .await;
        let started = async {
            servers
                .wait_for_action(&servers.power_on(server.id).await?)
                .await
        }
        .await;
        assigned?;
        started?;
        Ok(())
    }

    /// asks the os of the server to shut down and waits until it is off. Only when it is still on
    /// after the limit its power goes off: its data volume is mounted
    async fn stop(&self, server: &HetznerServerRuntime) -> Result<()> {
        let servers = self.api.servers();
        info!("shutting down server '{}'", server.name);
        let asked = async {
            servers
                .wait_for_action(&servers.shutdown(server.id).await?)
                .await
        };
        if let Err(error) = asked.await {
            warn!("server '{}' could not be asked: {error}", server.name);
        }
        let api = &self.api;
        let id = server.id;
        let off = api
            .wait_for_shutdown("the server to shut down", || async move {
                let server = api.servers().get(id).await?;
                Ok(server.is_none_or(|server| server.status == ServerStatus::Off))
            })
            .await;
        match off {
            Err(ApiError::Timeout { .. }) => {
                warn!(
                    "server '{}' does not shut down, turning it off",
                    server.name
                );
                servers
                    .wait_for_action(&servers.power_off(id).await?)
                    .await?;
                Ok(())
            }
            off => Ok(off?),
        }
    }

    /// assigns each ip to the stopped server. A server holds one primary ip of a type: the one it
    /// has of the type now is unassigned first, as is the ip from another server
    async fn assign_stopped(
        &self,
        ips: &[&HetznerPrimaryIpRuntime],
        server: &HetznerServerRuntime,
    ) -> Result<()> {
        let primary_ips = self.api.primary_ips();
        for ip in ips {
            info!(
                "assigning primary ip '{}' to server '{}'",
                ip.name, server.name
            );
            let current = match ip.ip_type {
                PrimaryIpType::Ipv4 => server.ipv4_id,
                PrimaryIpType::Ipv6 => server.ipv6_id,
            };
            if let Some(current) = current
                && current != ip.id
            {
                primary_ips
                    .wait_for_action(&primary_ips.unassign(current).await?)
                    .await?;
            }
            if ip.assignee_id.is_some() {
                primary_ips
                    .wait_for_action(&primary_ips.unassign(ip.id).await?)
                    .await?;
            }
            primary_ips
                .wait_for_action(&primary_ips.assign(ip.id, server.id).await?)
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl LookupProvider<HetznerServerLookup> for HetznerServerProvisioner {
    async fn lookup(
        &self,
        lookup: &HetznerServerLookup,
        _: &dyn LookupContext,
    ) -> Result<Option<HetznerServerRuntime>> {
        self.find(lookup).await
    }
}

#[async_trait]
impl Provisioner<HetznerServer> for HetznerServerProvisioner {
    async fn diff(
        &self,
        resource: &HetznerServer,
        context: &dyn DiffContext,
    ) -> Result<ResourceDiff> {
        let Some(runtime) = self.find(&resource.as_lookup()).await? else {
            return Ok(ResourceDiff::missing(resource));
        };
        let dependencies = self.dependencies(resource, context).await?;
        let keys_pending = resource
            .ssh_keys
            .iter()
            .any(|key| context.has_pending_change(&key.resource_ref()));
        let mut changes = items(self.changes(resource, &dependencies, &runtime, keys_pending));
        changes.extend(hetzner_label_diff(resource, &runtime, &self.managed));

        Ok(ResourceDiff::from_changes(resource, changes))
    }

    async fn apply(
        &self,
        resource: &HetznerServer,
        context: &dyn ApplyContext,
    ) -> Result<HetznerServerRuntime> {
        let dependencies = self.dependencies(resource, context).await?;
        let labels = self.labels(resource, &dependencies)?;
        let servers = self.api.servers();

        let found = self.find(&resource.as_lookup()).await?;
        let (runtime, changes) = match found {
            // refused before anything is written: the labels say what the server was created with
            Some(runtime) => {
                let changes = self.changes(resource, &dependencies, &runtime, false);
                (runtime, of_existing(resource, changes)?)
            }
            None => {
                let runtime = self.create(resource, &dependencies, &labels).await?;
                let changes = self.changes(resource, &dependencies, &runtime, false);
                (runtime, of_created(changes))
            }
        };

        // only when they differ: a created server has them already
        if runtime.labels != labels {
            let request = ServerUpdate {
                name: Some(resource.name.clone()),
                labels: Some(labels),
            };
            servers.update(runtime.id, &request).await?;
        }

        // together: each time the server is stopped and started
        let unassigned: Vec<&HetznerPrimaryIpRuntime> = changes
            .iter()
            .filter_map(|change| match change {
                ServerChange::PrimaryIp(ip) => Some(ip),
                ServerChange::PowerOn => None,
            })
            .collect();
        self.assign(&unassigned, &runtime).await?;

        let runtime = self.find(&resource.as_lookup()).await?.ok_or_else(|| {
            Error::message(format!("{} is gone after apply", resource.log_text()))
        })?;
        // looked at again: an assign starts it too
        let changes = self.changes(resource, &dependencies, &runtime, false);
        if of_created(changes)
            .iter()
            .any(|change| matches!(change, ServerChange::PowerOn))
        {
            info!("starting {}", resource.log_text());
            servers
                .wait_for_action(&servers.power_on(runtime.id).await?)
                .await?;
        }
        if runtime.public_ipv4.is_none() {
            warn!("{} has no public ipv4", resource.log_text());
        }
        Ok(runtime)
    }

    /// the volumes and primary ips of the server stay: they are resources of their own
    async fn destroy(&self, runtime: &HetznerServerRuntime, _: &dyn DestroyContext) -> Result<()> {
        if self.api.servers().delete(runtime.id).await?.is_some() {
            // until the server is gone, not until its action is done: hetzner marks the action of
            // a delete done up to half an hour after the server went when it is busy
            let api = &self.api;
            let id = runtime.id;
            api.wait_until("the server to be deleted", || async move {
                Ok(api.servers().get(id).await?.is_none())
            })
            .await?;
            // hetzner detaches the volumes after the delete; until then it refuses a new
            // server with them
            self.wait_for_detach(&runtime.volumes).await?;
        }
        Ok(())
    }
}

impl HetznerServerProvisioner {
    /// what differs besides the labels. `keys_pending` is whether an ssh key has a pending change: it
    /// can get a new fingerprint on apply, and the server created with the old key must be recreated
    fn changes(
        &self,
        resource: &HetznerServer,
        dependencies: &Dependencies,
        runtime: &HetznerServerRuntime,
        keys_pending: bool,
    ) -> Vec<Change<ServerChange>> {
        let labels = HetznerLabels::from_raw(runtime.labels.clone());
        let mut changes = Vec::new();

        let ssh_keys = labels.hash_matches(self.managed.ssh_keys, &dependencies.fingerprints());
        if keys_pending || !ssh_keys.matches {
            let expected = match keys_pending {
                true => "<known after apply>",
                false => &ssh_keys.expected,
            };
            changes.push(
                Change::recreate("ssh keys", expected, "").with_actual(ssh_keys.actual.as_deref()),
            );
        }
        let user_data = labels.matches_hash(self.managed.user_data, &resource.user_data.hash());
        if !user_data.matches {
            changes.push(
                Change::recreate("user data checksum", &user_data.expected, "")
                    .with_actual(user_data.actual.as_deref()),
            );
        }
        changes.extend(machine_changes(resource, runtime));
        changes.extend(volumes_change(dependencies, runtime));

        for (name, ip, assigned) in [
            ("ipv4", &dependencies.ipv4, runtime.ipv4_id),
            ("ipv6", &dependencies.ipv6, runtime.ipv6_id),
        ] {
            if let Some(ip) = ip
                && assigned != Some(ip.id)
            {
                let item = DiffItem::changed(name, &ip.name, "").with_actual(assigned);
                changes.push(Change::in_place(item, ServerChange::PrimaryIp(ip.clone())));
            }
        }
        if runtime.status == ServerStatus::Off {
            let item = DiffItem::changed("power", "running", "off");
            changes.push(Change::in_place(item, ServerChange::PowerOn));
        }
        changes
    }

    /// creates the server, once nothing of a deleted one is in its way
    async fn create(
        &self,
        resource: &HetznerServer,
        dependencies: &Dependencies,
        labels: &Labels,
    ) -> Result<HetznerServerRuntime> {
        let servers = self.api.servers();
        info!(
            "{} not found, creating ({}) in '{}' from '{}'",
            resource.log_text(),
            resource.server_type,
            resource.location,
            resource.image
        );
        let UserData::Text(user_data) = &resource.user_data else {
            return Err(Error::message(format!(
                "{} cannot be created, its user data is known by its hash only",
                resource.log_text()
            )));
        };
        self.wait_for_deleted(&resource.as_lookup()).await?;
        self.wait_for_volumes(&dependencies.volumes).await?;
        let request = ServerCreate {
            name: resource.name.clone(),
            server_type: resource.server_type,
            image: resource.image.clone(),
            location: Some(resource.location),
            ssh_keys: dependencies.ssh_keys.iter().map(|key| key.id).collect(),
            volumes: dependencies
                .volumes
                .iter()
                .map(|volume| volume.id)
                .collect(),
            firewalls: vec![],
            user_data: Some(user_data.clone()),
            public_net: Some(PublicNetCreate {
                enable_ipv4: true,
                enable_ipv6: true,
                ipv4: dependencies.ipv4.as_ref().map(|ip| ip.id),
                ipv6: dependencies.ipv6.as_ref().map(|ip| ip.id),
            }),
            labels: Some(labels.clone()),
            start_after_create: None,
        };
        let created = match servers.create(&request).await {
            Ok(created) => created,
            Err(error) if error.code() == Some(ErrorCode::ResourceUnavailable) => {
                return Err(Error::message(format!(
                    "server type '{}' is currently not available in '{}'",
                    resource.server_type, resource.location
                )));
            }
            Err(error) => return Err(error.into()),
        };
        servers.wait_for_action(&created.action).await?;
        self.api.wait_for_any_actions(&created.next_actions).await?;
        Ok(created.server.into())
    }

    async fn wait_for_detach(&self, volumes: &[u64]) -> Result<()> {
        if volumes.is_empty() {
            return Ok(());
        }
        let api = &self.api;
        api.wait_until("the volumes of the server to detach", || async move {
            for id in volumes {
                if let Some(volume) = api.volumes().get(*id).await?
                    && volume.server.is_some()
                {
                    return Ok(false);
                }
            }
            Ok(true)
        })
        .await?;
        Ok(())
    }

    /// waits until a volume attached to a deleted server is detached. A volume attached to an
    /// existing server is an error in the declaration
    async fn wait_for_volumes(&self, volumes: &[HetznerVolumeRuntime]) -> Result<()> {
        // a volume still being created, by this run or another, is locked until it is available
        let creating: Vec<u64> = volumes
            .iter()
            .filter(|volume| volume.status != VolumeStatus::Available)
            .map(|volume| volume.id)
            .collect();
        if !creating.is_empty() {
            let api = &self.api;
            let creating = &creating;
            api.wait_until("the volumes to be available", || async move {
                for id in creating {
                    if let Some(volume) = api.volumes().get(*id).await?
                        && volume.status != VolumeStatus::Available
                    {
                        return Ok(false);
                    }
                }
                Ok(true)
            })
            .await?;
        }
        for volume in volumes {
            let Some(other) = volume.server else { continue };
            if let Some(server) = self.api.servers().get(other).await? {
                return Err(Error::message(format!(
                    "volume '{}' is attached to server '{}'",
                    volume.name, server.name
                )));
            }
            self.wait_for_detach(&[volume.id]).await?;
        }
        Ok(())
    }
}

/// a location, type or image this crate does not know is no reason to recreate the server;
/// Hetzner forgets the image of a server once the image is deleted
fn machine_changes(
    resource: &HetznerServer,
    runtime: &HetznerServerRuntime,
) -> Vec<Change<ServerChange>> {
    let mut changes = Vec::new();
    if resource.location != runtime.location && runtime.location != Location::unknown {
        changes.push(Change::recreate(
            "location",
            resource.location,
            runtime.location,
        ));
    }
    if resource.server_type != runtime.server_type && runtime.server_type != ServerType::unknown {
        changes.push(Change::recreate(
            "type",
            resource.server_type,
            runtime.server_type,
        ));
    }
    if let Some(image) = &runtime.image
        && *image != resource.image
    {
        changes.push(Change::recreate("image", &resource.image, image));
    }
    changes
}

/// the volumes of a server are attached when it is created
fn volumes_change(
    dependencies: &Dependencies,
    runtime: &HetznerServerRuntime,
) -> Option<Change<ServerChange>> {
    let declared: HashSet<u64> = dependencies
        .volumes
        .iter()
        .map(|volume| volume.id)
        .collect();
    let attached: HashSet<u64> = runtime.volumes.iter().copied().collect();
    if declared == attached {
        return None;
    }
    let names = |ids: &HashSet<u64>| {
        let mut names: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
        names.sort();
        names.join(", ")
    };
    let expected: Vec<&str> = dependencies
        .volumes
        .iter()
        .map(|volume| volume.name.as_str())
        .collect();
    Some(Change::recreate(
        "volumes",
        expected.join(", "),
        names(&attached),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::context::DiffRun;
    use crate::api::{DiffStatus, LookupProviders};
    use crate::hetzner::api::{Backoff, Location, ServerType};
    use crate::hetzner::labels::label_hash;
    use crate::hetzner::primary_ip::HetznerPrimaryIpProvisioner;
    use crate::hetzner::ssh_key::{HetznerSshKeyLookup, HetznerSshKeyProvisioner};
    use crate::hetzner::test_support::MANAGED;
    use crate::hetzner::test_support::{answer_writes, writes};
    use crate::hetzner::test_support::{labels, page};
    use crate::hetzner::volume::{HetznerVolumeLookup, HetznerVolumeProvisioner};
    use serde_json::{Value, json};
    use std::time::Duration;
    use wiremock::matchers::{method, path, path_regex, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const FINGERPRINT: &str = "99:fc:9b:f4:04:69:2c:9d:30:d5:2c:d9:1e:ca:b2:76";
    const USER_DATA: &str = "#cloud-config\n";

    /// the labels of a server created with the key and the user data of the tests
    fn created_labels(extra: &[(&str, &str)]) -> Value {
        let mut hetzner = HetznerLabels::new();
        hetzner.add_hashed(MANAGED.ssh_keys, FINGERPRINT).unwrap();
        hetzner.add_hashed(MANAGED.user_data, USER_DATA).unwrap();
        hetzner.add_all(&labels(extra)).unwrap();
        serde_json::to_value(hetzner.into_raw()).unwrap()
    }

    fn server(
        name: &str,
        image: &str,
        volumes: Vec<u64>,
        ipv4_id: Option<u64>,
        labels: Value,
    ) -> Value {
        json!({
            "id": 1, "name": name, "status": "running",
            "server_type": { "id": 1, "name": "cx23" }, "image": { "id": 2, "name": image },
            "location": { "id": 3, "name": "nbg1" }, "protection": { "delete": false, "rebuild": false },
            "volumes": volumes,
            "public_net": { "ipv4": { "id": ipv4_id, "ip": "1.2.3.4" }, "ipv6": null }, "private_net": [],
            "labels": labels
        })
    }

    /// an unassigned primary ip
    fn ip(id: u64, name: &str, ip_type: &str) -> Value {
        json!({
            "id": id, "name": name, "ip": "1.2.3.4", "type": ip_type, "assignee_id": null, "assignee_type": "unassigned",
            "auto_delete": false, "protection": { "delete": true }, "location": { "id": 3, "name": "nbg1" }, "labels": {}
        })
    }

    async fn mock(servers: Vec<Value>) -> (MockServer, Arc<HetznerApi>) {
        let server = MockServer::start().await;
        for (key, items) in [
            ("servers", servers),
            (
                "ssh_keys",
                vec![
                    json!({ "id": 7, "name": "admin", "fingerprint": FINGERPRINT, "public_key": "ssh-ed25519 AAAA", "labels": {} }),
                ],
            ),
            (
                "volumes",
                vec![json!({
                    "id": 3, "name": "data", "format": "ext4", "linux_device": "/dev/sdb", "size": 16, "protection": { "delete": true },
                    "server": 1, "status": "available", "location": { "id": 3, "name": "nbg1" }, "labels": {}
                })],
            ),
            (
                "primary_ips",
                vec![ip(21, "ipv4", "ipv4"), ip(22, "ipv6", "ipv6")],
            ),
        ] {
            for item in &items {
                Mock::given(method("GET"))
                    .and(path(format!("/{key}")))
                    .and(query_param("name", item["name"].as_str().unwrap()))
                    .respond_with(
                        ResponseTemplate::new(200).set_body_json(page(key, vec![item.clone()])),
                    )
                    .mount(&server)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path(format!("/{key}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(page(key, vec![])))
                .mount(&server)
                .await;
        }
        let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(Backoff::new(
            1,
            Duration::ZERO,
            Duration::ZERO,
        ));
        (server, Arc::new(api))
    }

    fn context(api: &Arc<HetznerApi>) -> LookupProviders {
        LookupProviders::new()
            .with::<HetznerSshKeyLookup, _>(Arc::new(HetznerSshKeyProvisioner::new(
                api.clone(),
                MANAGED,
            )))
            .with::<HetznerVolumeLookup, _>(Arc::new(HetznerVolumeProvisioner::new(
                api.clone(),
                MANAGED,
            )))
            .with::<HetznerPrimaryIpLookup, _>(Arc::new(HetznerPrimaryIpProvisioner::new(
                api.clone(),
                MANAGED,
            )))
    }

    fn resource() -> HetznerServer {
        HetznerServer::new("backend", Location::nbg1, ServerType::cx23, USER_DATA)
            .with_ssh_keys(vec![HetznerSshKeyLookup::new("admin")])
            .with_volumes(vec![HetznerVolumeLookup::new("data")])
            .with_labels(labels(&[("app", "sak")]))
    }

    #[tokio::test]
    async fn a_server_hetzner_deletes_is_gone_and_a_create_waits_for_its_name() {
        let mut deleting = server("backend", "debian-13", vec![3], None, created_labels(&[]));
        deleting["status"] = json!("deleting");
        let (mock_server, api) = mock(vec![deleting]).await;
        let provisioner = HetznerServerProvisioner::new(api.clone(), MANAGED);

        let diff = provisioner.diff(&resource(), &context(&api)).await.unwrap();
        assert_eq!(diff.status, DiffStatus::Missing);

        // the api answers it no more once it is deleted
        Mock::given(method("GET"))
            .and(path("/servers/1"))
            .respond_with(ResponseTemplate::new(404).set_body_json(
                json!({ "error": { "code": "not_found", "message": "server not found" } }),
            ))
            .mount(&mock_server)
            .await;
        provisioner
            .wait_for_deleted(&resource().as_lookup())
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_server_waits_for_a_volume_that_is_still_being_created() {
        let (mock_server, api) = mock(vec![]).await;
        let mut available = json!({
            "id": 3, "name": "data", "format": "ext4", "linux_device": "/dev/sdb", "size": 16,
            "protection": { "delete": true }, "server": null, "status": "available",
            "location": { "id": 3, "name": "nbg1" }, "labels": {}
        });
        Mock::given(method("GET"))
            .and(path("/volumes/3"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "volume": available.take() })),
            )
            .expect(1..)
            .mount(&mock_server)
            .await;
        let creating = HetznerVolumeRuntime {
            id: 3,
            name: "data".to_string(),
            device: "/dev/sdb".to_string(),
            size_gb: 16,
            location: Location::nbg1,
            server: None,
            delete_protected: true,
            status: VolumeStatus::Creating,
            labels: Default::default(),
        };

        HetznerServerProvisioner::new(api, MANAGED)
            .wait_for_volumes(&[creating])
            .await
            .unwrap();
        // the expectation on the volume is checked when the mock server goes
    }

    #[tokio::test]
    async fn diff_of_a_missing_server() {
        let (_server, api) = mock(vec![]).await;

        let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .diff(&resource(), &context(&api))
            .await
            .unwrap();

        assert_eq!(diff.status, DiffStatus::Missing);
    }

    #[tokio::test]
    async fn diff_of_an_up_to_date_server_ignores_the_hash_labels() {
        let (_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        )])
        .await;

        let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .diff(&resource(), &context(&api))
            .await
            .unwrap();

        assert_eq!(diff.status, DiffStatus::UpToDate, "{:?}", diff.changes);
    }

    #[tokio::test]
    async fn changed_user_data_and_image_recreate() {
        let (_server, api) = mock(vec![server(
            "backend",
            "debian-12",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        )])
        .await;
        let resource = HetznerServer {
            user_data: UserData::text("#cloud-config\nchanged\n"),
            ..resource()
        };

        let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .diff(&resource, &context(&api))
            .await
            .unwrap();

        assert_eq!(diff.status, DiffStatus::HasChanges);
        assert!(diff.needs_recreate());
        assert_eq!(
            diff.changes,
            vec![
                DiffItem::recreate(
                    "user data checksum",
                    label_hash("#cloud-config\nchanged\n"),
                    label_hash(USER_DATA)
                ),
                DiffItem::recreate("image", "debian-13", "debian-12"),
            ]
        );
    }

    #[tokio::test]
    async fn an_image_hetzner_deleted_is_no_recreate() {
        let mut deleted = server(
            "backend",
            "",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        );
        deleted["image"] = Value::Null;
        let (_server, api) = mock(vec![deleted]).await;

        let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .diff(&resource(), &context(&api))
            .await
            .unwrap();

        assert_eq!(diff.status, DiffStatus::UpToDate, "{:?}", diff.changes);
    }

    #[tokio::test]
    async fn a_pending_ssh_key_change_is_known_after_apply() {
        let (_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        )])
        .await;
        let providers = context(&api);
        let mut context = DiffRun::new(&providers);
        context.mark_pending(HetznerSshKeyLookup::new("admin").resource_ref());

        let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .diff(&resource(), &context)
            .await
            .unwrap();

        assert_eq!(diff.changes.len(), 1);
        assert_eq!(diff.changes[0].name, "ssh keys");
        assert!(diff.changes[0].triggers_recreate());
        assert_eq!(
            diff.changes[0].expected.as_deref(),
            Some("<known after apply>")
        );
        assert_eq!(
            diff.changes[0].actual.as_deref(),
            Some(label_hash(FINGERPRINT).as_str())
        );
    }

    #[tokio::test]
    async fn an_ssh_key_whose_labels_change_is_no_recreate_of_the_server() {
        let (_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        )])
        .await;
        // the key of the fingerprint, without the label it is declared with
        let key = crate::hetzner::ssh_key::HetznerSshKey::new(
            "admin",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIE+u0dEVRZDzzp4E1teCqF49r8ig3YEk8eaPqNWfDcPb pelle@fry",
        )
        .with_labels(labels(&[("app", "sak")]));
        let registry = crate::providers::hetzner::HetznerProviderRuntime::from_api(api, MANAGED)
            .registry()
            .with(key)
            .unwrap()
            .with(resource())
            .unwrap();

        let diffs = registry.diff_all().await.unwrap();

        let statuses: Vec<(&str, DiffStatus)> = diffs
            .iter()
            .map(|diff| (diff.resource.name.as_str(), diff.status))
            .collect();
        assert_eq!(
            statuses,
            vec![
                ("admin", DiffStatus::HasChanges),
                ("backend", DiffStatus::UpToDate)
            ]
        );
    }

    /// the hash labels say what the server was created with: written on the old one, every plan after
    /// it would find the old server up to date
    #[tokio::test]
    async fn an_apply_never_writes_the_labels_of_another_server_on_the_one_that_is_there() {
        let live = server("backend", "debian-13", vec![3], None, created_labels(&[]));
        for (declared, why) in [
            (
                HetznerServer {
                    user_data: UserData::Text("#cloud-config\nother: true\n".to_string()),
                    ..resource()
                },
                "user data checksum",
            ),
            (
                HetznerServer {
                    image: "debian-14".to_string(),
                    ..resource()
                },
                "image should be 'debian-14' but was 'debian-13'",
            ),
        ] {
            let (mock_server, api) = mock(vec![live.clone()]).await;
            answer_writes(&mock_server, json!({ "server": live })).await;
            // the label alone would be written
            let declared = declared.with_labels(labels(&[("app", "other")]));
            let applied = HetznerServerProvisioner::new(api.clone(), MANAGED)
                .apply(&declared, &context(&api))
                .await;
            assert!(
                matches!(&applied, Err(Error::RecreateRefused { resource, changes })
                    if resource == "server 'backend'" && changes.contains(why)),
                "{applied:?}"
            );
            assert_eq!(writes(&mock_server).await, Vec::<String>::new());
        }
    }

    #[tokio::test]
    async fn a_missing_dependency_is_an_error() {
        let (_server, api) = mock(vec![]).await;
        let resource = resource().with_ssh_keys(vec![HetznerSshKeyLookup::new("nobody")]);

        let error = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .apply(&resource, &context(&api))
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "ssh key 'nobody' not found");
    }

    #[tokio::test]
    async fn volumes_and_the_primary_ip_are_compared_by_id() {
        let (_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![9],
            Some(20),
            created_labels(&[("app", "sak")]),
        )])
        .await;
        let resource = resource().with_ipv4(HetznerPrimaryIpLookup::new("ipv4"));

        let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .diff(&resource, &context(&api))
            .await
            .unwrap();

        // the volume 9 is not 3, the ip 20 is not 21
        assert_eq!(
            diff.changes,
            vec![
                DiffItem::recreate("volumes", "data", "9"),
                DiffItem::changed("ipv4", "ipv4", "").with_actual(Some(20)),
            ]
        );
    }

    /// every action of the mock server succeeds at once
    async fn mock_actions(mock_server: &MockServer) {
        let done = json!({
            "action": {
                "id": 1, "command": "any", "status": "success", "progress": 100,
                "started": "2026-01-01T00:00:00+00:00", "finished": null, "error": null, "resources": []
            }
        });
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(done.clone()))
            .mount(mock_server)
            .await;
        Mock::given(method("GET"))
            .and(path_regex(r"/actions/\d+$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(done))
            .mount(mock_server)
            .await;
    }

    /// what the server 1 answers when it is asked whether it is off
    async fn mock_server_1(mock_server: &MockServer, answer: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path("/servers/1"))
            .respond_with(answer)
            .mount(mock_server)
            .await;
    }

    fn with_status(status: &str) -> ResponseTemplate {
        let mut server = server("backend", "debian-13", vec![3], None, created_labels(&[]));
        server["status"] = json!(status);
        ResponseTemplate::new(200).set_body_json(json!({ "server": server }))
    }

    /// a running server without addresses; it gets to `answer` once it is asked to shut down
    async fn shutting_down(answer: ResponseTemplate) -> (MockServer, Arc<HetznerApi>) {
        let labels = created_labels(&[("app", "sak")]);
        let running = server("backend", "debian-13", vec![3], None, labels);
        let (mock_server, _) = mock(vec![running]).await;
        mock_actions(&mock_server).await;
        mock_server_1(&mock_server, answer).await;
        let now = |attempts| Backoff::new(attempts, Duration::ZERO, Duration::ZERO);
        let api = HetznerApi::with_base_url("token", &mock_server.uri())
            .with_retry(now(1))
            .with_shutdown(now(3));
        (mock_server, Arc::new(api))
    }

    #[tokio::test]
    async fn the_power_goes_off_only_when_the_server_does_not_shut_down() {
        let (mock_server, api) = shutting_down(with_status("running")).await;

        assign(&api, &["ipv4"]).await.unwrap();

        assert_eq!(
            posts(&mock_server).await,
            vec![
                "/servers/1/actions/shutdown",
                "/servers/1/actions/poweroff",
                "/primary_ips/21/actions/assign",
                "/servers/1/actions/poweron",
            ]
        );
    }

    #[tokio::test]
    async fn the_power_stays_on_when_it_is_not_known_whether_the_server_is_off() {
        let (mock_server, api) = shutting_down(ResponseTemplate::new(500)).await;

        assert!(assign(&api, &["ipv4"]).await.is_err());

        // nothing is assigned; it is started, as it may have shut down
        assert_eq!(
            posts(&mock_server).await,
            vec!["/servers/1/actions/shutdown", "/servers/1/actions/poweron"]
        );
    }

    #[tokio::test]
    async fn a_server_that_is_off_is_a_change_not_a_recreate() {
        let labels = created_labels(&[("app", "sak")]);
        for (status, changes) in [
            ("off", vec![DiffItem::changed("power", "running", "off")]),
            ("running", vec![]),
            // on its way to one of both
            ("starting", vec![]),
            ("stopping", vec![]),
        ] {
            let mut found = server("backend", "debian-13", vec![3], None, labels.clone());
            found["status"] = json!(status);
            let (_server, api) = mock(vec![found]).await;
            let diff = HetznerServerProvisioner::new(api.clone(), MANAGED)
                .diff(&resource(), &context(&api))
                .await
                .unwrap();
            assert_eq!(diff.changes, changes, "{status}");
            assert!(!diff.needs_recreate());
        }
    }

    #[tokio::test]
    async fn a_create_fails_when_an_action_after_it_fails() {
        let (mock_server, api) = mock(vec![]).await;
        let action = |id: u64, command: &str, status: &str, error: Value| {
            json!({
                "id": id, "command": command, "status": status, "progress": 100,
                "started": "2026-01-01T00:00:00+00:00", "finished": null, "error": error, "resources": []
            })
        };
        let failure = json!({ "code": "action_failed", "message": "the volume is locked" });
        let created = json!({
            "server": server("backend", "debian-13", vec![], None, created_labels(&[])),
            "action": action(1, "create_server", "running", Value::Null),
            "next_actions": [action(2, "attach_volume", "running", Value::Null)],
            "root_password": null,
        });
        Mock::given(method("POST"))
            .and(path("/servers"))
            .respond_with(ResponseTemplate::new(201).set_body_json(created))
            .mount(&mock_server)
            .await;
        // the one that follows is of a volume: only /actions has those of all resources
        for (at, answer) in [
            (
                "/servers/actions/1",
                action(1, "create_server", "success", Value::Null),
            ),
            ("/actions/2", action(2, "attach_volume", "error", failure)),
        ] {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "action": answer })))
                .mount(&mock_server)
                .await;
        }
        let resource = HetznerServer::new("backend", Location::nbg1, ServerType::cx23, USER_DATA)
            .with_ssh_keys(vec![HetznerSshKeyLookup::new("admin")]);

        let error = HetznerServerProvisioner::new(api.clone(), MANAGED)
            .apply(&resource, &context(&api))
            .await
            .unwrap_err()
            .to_string();

        assert!(
            error.contains("attach_volume") && error.contains("the volume is locked"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_label_hetzner_refuses_stops_before_the_first_request() {
        let (mock_server, api) = mock(vec![]).await;
        let registry =
            crate::providers::hetzner::HetznerProviderRuntime::from_api(api, MANAGED).registry();
        let resource = resource().with_info(labels(&[("version", "0.1.0+build")]));

        let Err(error) = registry.with(resource) else {
            panic!("taken with a label that is not valid");
        };

        assert!(matches!(error, Error::InvalidLabel(_)), "{error}");
        assert!(mock_server.received_requests().await.unwrap().is_empty());
    }

    /// the paths of the posts the mock server received, in order
    async fn posts(mock_server: &MockServer) -> Vec<String> {
        mock_server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method == wiremock::http::Method::POST)
            .map(|request| request.url.path().to_string())
            .collect()
    }

    /// assigns the primary ips of the `names` to the server `backend` of the mock server
    async fn assign(api: &Arc<HetznerApi>, names: &[&str]) -> Result<()> {
        let provisioner = HetznerServerProvisioner::new(api.clone(), MANAGED);
        let context = context(api);
        let mut runtimes = Vec::new();
        for name in names {
            let lookup = HetznerPrimaryIpLookup::new(name);
            runtimes.push(context.lookup(&lookup).await.unwrap().unwrap());
        }
        let runtime = provisioner
            .find(&resource().as_lookup())
            .await
            .unwrap()
            .unwrap();
        provisioner
            .assign(&runtimes.iter().collect::<Vec<_>>(), &runtime)
            .await
    }

    #[tokio::test]
    async fn both_primary_ips_are_assigned_in_one_power_cycle() {
        let (mock_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        )])
        .await;
        mock_actions(&mock_server).await;
        mock_server_1(&mock_server, with_status("off")).await;

        assign(&api, &["ipv4", "ipv6"]).await.unwrap();

        assert_eq!(
            posts(&mock_server).await,
            vec![
                "/servers/1/actions/shutdown",
                "/primary_ips/21/actions/assign",
                "/primary_ips/22/actions/assign",
                "/servers/1/actions/poweron",
            ]
        );
    }

    #[tokio::test]
    async fn the_primary_ip_the_server_has_of_the_type_is_unassigned_first() {
        // created with the ipv4 20, by hand or without the declared ip
        let (mock_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![3],
            Some(20),
            created_labels(&[("app", "sak")]),
        )])
        .await;
        mock_actions(&mock_server).await;
        mock_server_1(&mock_server, with_status("off")).await;

        assign(&api, &["ipv4"]).await.unwrap();

        assert_eq!(
            posts(&mock_server).await,
            vec![
                "/servers/1/actions/shutdown",
                "/primary_ips/20/actions/unassign",
                "/primary_ips/21/actions/assign",
                "/servers/1/actions/poweron",
            ]
        );
    }

    #[tokio::test]
    async fn a_failed_assign_starts_the_server_again() {
        let (mock_server, api) = mock(vec![server(
            "backend",
            "debian-13",
            vec![3],
            None,
            created_labels(&[("app", "sak")]),
        )])
        .await;
        Mock::given(method("POST"))
            .and(path("/primary_ips/21/actions/assign"))
            .respond_with(ResponseTemplate::new(422).set_body_json(
                json!({ "error": { "code": "server_has_ipv4", "message": "server already has an ipv4" } }),
            ))
            .with_priority(1)
            .mount(&mock_server)
            .await;
        mock_actions(&mock_server).await;
        mock_server_1(&mock_server, with_status("off")).await;

        let error = assign(&api, &["ipv4"]).await.unwrap_err();

        assert!(error.to_string().contains("already has an ipv4"), "{error}");
        assert_eq!(
            posts(&mock_server).await,
            vec![
                "/servers/1/actions/shutdown",
                "/primary_ips/21/actions/assign",
                "/servers/1/actions/poweron",
            ]
        );
    }
}
