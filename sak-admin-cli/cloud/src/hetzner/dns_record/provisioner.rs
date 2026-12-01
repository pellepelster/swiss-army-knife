use crate::api::identity;
use crate::api::{
    ApplyContext, DestroyContext, DiffContext, DiffItem, Error, Lookup, LookupContext,
    LookupContextExt, LookupProvider, Provisioner, Resource, ResourceDiff, Result,
};
use crate::hetzner::api::HetznerApi;
use crate::hetzner::api::primary_ips::PrimaryIpType;
use crate::hetzner::api::zones::{RRSetCreate, RRSetUpdate, Record};
use crate::hetzner::change::{Change, items, of_existing};
use crate::hetzner::dns_record::{
    HetznerDnsRecord, HetznerDnsRecordLookup, HetznerDnsRecordRuntime, RecordValue,
};
use crate::hetzner::{ManagedLabels, hetzner_label_diff, write_labels};
use async_trait::async_trait;
use std::collections::HashSet;
use std::sync::Arc;
use tracing::info;

pub struct HetznerDnsRecordProvisioner {
    api: Arc<HetznerApi>,
    managed: ManagedLabels,
}

impl HetznerDnsRecordProvisioner {
    pub fn new(api: Arc<HetznerApi>, managed: ManagedLabels) -> Self {
        HetznerDnsRecordProvisioner { api, managed }
    }

    /// the record set of the lookup; `NotOwned` when it lacks an identity label of the lookup
    async fn find(
        &self,
        lookup: &HetznerDnsRecordLookup,
    ) -> Result<Option<HetznerDnsRecordRuntime>> {
        let found = self
            .api
            .zones()
            .rrsets(&lookup.zone.name)
            .get(&lookup.record, lookup.rr_type)
            .await?
            .map(|rrset| HetznerDnsRecordRuntime::from_rrset(rrset, &lookup.zone.name));
        identity::check_lookup(found, lookup)
    }

    /// the declared values of the records, resolved through the context
    async fn values(
        &self,
        resource: &HetznerDnsRecord,
        context: &dyn LookupContext,
    ) -> Result<Vec<String>> {
        let mut values = Vec::new();
        for value in &resource.values {
            values.push(match value {
                RecordValue::Literal(value) => value.clone(),
                RecordValue::ServerIpv4(server) => context
                    .lookup(server)
                    .await?
                    .ok_or_else(|| Error::NotFound(server.log_text()))?
                    .public_ipv4
                    .ok_or_else(|| {
                        Error::message(format!("{} has no public ipv4", server.log_text()))
                    })?,
                RecordValue::PrimaryIp(ip) => {
                    let ip = context
                        .lookup(ip)
                        .await?
                        .ok_or_else(|| Error::NotFound(ip.log_text()))?;
                    match ip.ip_type {
                        PrimaryIpType::Ipv4 => ip.ip,
                        PrimaryIpType::Ipv6 => first_address(&ip.ip),
                    }
                }
            });
        }
        Ok(values)
    }
}

/// `2001:db8::/64` -> `2001:db8::1`: the address that hetzner gives a server in its ipv6
/// network. The AAAA records point to it and the backend gets it
pub fn first_address(network: &str) -> String {
    let prefix = network.split('/').next().unwrap_or(network);
    match prefix.strip_suffix("::") {
        Some(head) => format!("{head}::1"),
        None => prefix.to_string(),
    }
}

fn same_values(a: &[String], b: &[String]) -> bool {
    a.iter().collect::<HashSet<_>>() == b.iter().collect::<HashSet<_>>()
}

fn records(values: &[String]) -> Vec<Record> {
    values.iter().map(|value| Record::new(value)).collect()
}

/// what is changed of a record in place
enum RecordChange {
    Ttl(u64),
    Values(Vec<String>),
}

/// what differs besides the labels. `values` are the declared ones; without them, while what they
/// come from has a pending change, there is nothing to write yet
fn changes(
    resource: &HetznerDnsRecord,
    runtime: &HetznerDnsRecordRuntime,
    values: Option<Vec<String>>,
) -> Vec<Change<RecordChange>> {
    let mut changes = Vec::new();
    if let Some(ttl) = resource.ttl
        && Some(ttl) != runtime.ttl
    {
        let item = DiffItem::changed("ttl", ttl, "").with_actual(runtime.ttl);
        changes.push(Change::in_place(item, RecordChange::Ttl(ttl)));
    }
    if let Some(values) = values
        && !same_values(&values, &runtime.values)
    {
        let item = DiffItem::changed("value", values.join(", "), runtime.values.join(", "));
        changes.push(Change::in_place(item, RecordChange::Values(values)));
    }
    changes
}

#[async_trait]
impl LookupProvider<HetznerDnsRecordLookup> for HetznerDnsRecordProvisioner {
    async fn lookup(
        &self,
        lookup: &HetznerDnsRecordLookup,
        _: &dyn LookupContext,
    ) -> Result<Option<HetznerDnsRecordRuntime>> {
        self.find(lookup).await
    }
}

#[async_trait]
impl Provisioner<HetznerDnsRecord> for HetznerDnsRecordProvisioner {
    async fn diff(
        &self,
        resource: &HetznerDnsRecord,
        context: &dyn DiffContext,
    ) -> Result<ResourceDiff> {
        if context.lookup(&resource.zone).await?.is_none() {
            return Ok(ResourceDiff::parent_missing(resource));
        }
        let Some(runtime) = self.find(&resource.as_lookup()).await? else {
            return Ok(ResourceDiff::missing(resource));
        };

        let pending = resource
            .values
            .iter()
            .filter_map(|value| match value {
                RecordValue::Literal(_) => None,
                RecordValue::ServerIpv4(server) => Some(server.resource_ref()),
                RecordValue::PrimaryIp(ip) => Some(ip.resource_ref()),
            })
            .any(|dependency| context.has_pending_change(&dependency));
        let values = match pending {
            true => None,
            false => Some(self.values(resource, context).await?),
        };
        let mut changes = items(changes(resource, &runtime, values));
        if pending {
            let actual = runtime.values.join(", ");
            changes.push(DiffItem::changed("value", "<known after apply>", actual));
        }
        changes.extend(hetzner_label_diff(resource, &runtime, &self.managed));

        Ok(ResourceDiff::from_changes(resource, changes))
    }

    async fn apply(
        &self,
        resource: &HetznerDnsRecord,
        context: &dyn ApplyContext,
    ) -> Result<HetznerDnsRecordRuntime> {
        context
            .lookup(&resource.zone)
            .await?
            .ok_or_else(|| Error::NotFound(resource.zone.log_text()))?;
        let values = self.values(resource, context).await?;
        let rrsets = self.api.zones().rrsets(&resource.zone.name);
        let lookup = resource.as_lookup();

        match self.find(&lookup).await? {
            Some(runtime) => {
                let changes = changes(resource, &runtime, Some(values));
                for change in of_existing(resource, changes)? {
                    let action = match change {
                        RecordChange::Ttl(ttl) => {
                            rrsets
                                .change_ttl(&resource.name, resource.rr_type, ttl)
                                .await?
                        }
                        RecordChange::Values(values) => {
                            info!("setting {} to {}", resource.log_text(), values.join(", "));
                            rrsets
                                .set_records(&resource.name, resource.rr_type, &records(&values))
                                .await?
                        }
                    };
                    rrsets.wait_for_action(&action).await?;
                }
                if write_labels(resource, &runtime) {
                    let request = RRSetUpdate {
                        labels: Some(resource.labels.clone()),
                    };
                    rrsets
                        .update(&resource.name, resource.rr_type, &request)
                        .await?;
                }
            }
            None => {
                info!(
                    "{} not found, creating with {}",
                    resource.log_text(),
                    values.join(", ")
                );
                let request = RRSetCreate {
                    name: resource.name.clone(),
                    rr_type: resource.rr_type,
                    ttl: resource.ttl,
                    records: records(&values),
                    labels: Some(resource.labels.clone()),
                };
                let created = rrsets.create(&request).await?;
                if let Some(action) = &created.action {
                    rrsets.wait_for_action(action).await?;
                }
            }
        }

        self.find(&lookup)
            .await?
            .ok_or_else(|| Error::message(format!("{} is gone after apply", resource.log_text())))
    }

    async fn destroy(
        &self,
        runtime: &HetznerDnsRecordRuntime,
        _: &dyn DestroyContext,
    ) -> Result<()> {
        let rrsets = self.api.zones().rrsets(&runtime.zone);
        if let Some(action) = rrsets.delete(&runtime.name, runtime.rr_type).await? {
            rrsets.wait_for_action(&action).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{DiffStatus, LookupProviders};
    use crate::hetzner::api::Backoff;
    use crate::hetzner::dns_zone::{HetznerDnsZoneLookup, HetznerDnsZoneProvisioner};
    use crate::hetzner::test_support::MANAGED;
    use crate::hetzner::test_support::{answer_writes, labels, writes};
    use serde_json::{Value, json};
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const NAME_LABEL: &str = "example.com/name";

    fn rrset(values: &[&str], ttl: Option<u64>) -> Value {
        let records: Vec<Value> = values
            .iter()
            .map(|value| json!({ "value": value, "comment": "" }))
            .collect();
        json!({ "id": "www/A", "name": "www", "type": "A", "ttl": ttl, "labels": { "app": "sak" }, "protection": { "change": false }, "records": records, "zone": 1 })
    }

    /// a zone `example.de` with the rrset `www/A`, when given
    async fn mock(rrset: Option<Value>) -> (MockServer, Arc<HetznerApi>) {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/zones/example.de"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "zone": {
                "id": 1, "name": "example.de", "mode": "primary", "ttl": 3600, "protection": { "delete": false }, "status": "ok", "labels": {}
            } })))
            .mount(&server)
            .await;
        let response = match rrset {
            Some(rrset) => ResponseTemplate::new(200).set_body_json(json!({ "rrset": rrset })),
            None => ResponseTemplate::new(404)
                .set_body_json(json!({ "error": { "code": "not_found", "message": "no" } })),
        };
        Mock::given(method("GET"))
            .and(path("/zones/example.de/rrsets/www/A"))
            .respond_with(response)
            .mount(&server)
            .await;
        let api = HetznerApi::with_base_url("token", &server.uri()).with_retry(Backoff::new(
            1,
            Duration::ZERO,
            Duration::ZERO,
        ));
        (server, Arc::new(api))
    }

    fn context(api: &Arc<HetznerApi>) -> LookupProviders {
        LookupProviders::new().with::<HetznerDnsZoneLookup, _>(Arc::new(
            HetznerDnsZoneProvisioner::new(api.clone(), MANAGED),
        ))
    }

    fn resource(values: &[&str]) -> HetznerDnsRecord {
        let values = values
            .iter()
            .map(|value| RecordValue::literal(value))
            .collect();
        HetznerDnsRecord::a("www", HetznerDnsZoneLookup::new("example.de"), values)
            .with_labels(labels(&[("app", "sak")]))
    }

    #[tokio::test]
    async fn diff_of_a_missing_record_and_of_a_missing_zone() {
        let (_server, api) = mock(None).await;
        let provisioner = HetznerDnsRecordProvisioner::new(api.clone(), MANAGED);

        let diff = provisioner
            .diff(&resource(&["203.0.113.1"]), &context(&api))
            .await
            .unwrap();
        assert_eq!(diff.status, DiffStatus::Missing);

        let other_zone = HetznerDnsRecord {
            zone: HetznerDnsZoneLookup::new("other.de"),
            ..resource(&[])
        };
        let diff = provisioner.diff(&other_zone, &context(&api)).await.unwrap();
        assert_eq!(diff.status, DiffStatus::ParentMissing);
    }

    #[tokio::test]
    async fn a_record_of_the_user_or_another_owner_is_never_taken_over() {
        // the rrset of the mock has no name label: it belongs to the user
        let (_server, api) = mock(Some(rrset(&["203.0.113.1"], None))).await;
        let provisioner = HetznerDnsRecordProvisioner::new(api.clone(), MANAGED);
        let ours = resource(&["203.0.113.9"]).with_identity(labels(&[(NAME_LABEL, "alpha")]));

        // the lookup, the diff and the apply all refuse it; the mock has no route for a
        // change, so nothing was written
        for error in [
            provisioner
                .lookup(&ours.as_lookup(), &context(&api))
                .await
                .err(),
            provisioner.diff(&ours, &context(&api)).await.err(),
            provisioner.apply(&ours, &context(&api)).await.err(),
        ] {
            assert!(
                matches!(&error, Some(Error::NotOwned { resource, reason })
                    if resource == "dns record 'www.example.de/A'" && reason == "it has no label 'example.com/name'"),
                "{error:?}"
            );
        }

        let mut theirs = rrset(&["203.0.113.1"], None);
        theirs["labels"] = json!({ NAME_LABEL: "beta" });
        let (_server, api) = mock(Some(theirs)).await;
        let provisioner = HetznerDnsRecordProvisioner::new(api.clone(), MANAGED);
        assert!(matches!(
            provisioner.apply(&ours, &context(&api)).await,
            Err(Error::NotOwned { .. })
        ));
        // without an identity, the lookup finds any record of the name
        assert!(
            provisioner
                .lookup(&resource(&[]).as_lookup(), &context(&api))
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn values_compare_as_sets_and_the_ttl_only_when_declared() {
        let (_server, api) = mock(Some(rrset(&["203.0.113.1", "203.0.113.2"], Some(300)))).await;
        let provisioner = HetznerDnsRecordProvisioner::new(api.clone(), MANAGED);

        let diff = provisioner
            .diff(&resource(&["203.0.113.2", "203.0.113.1"]), &context(&api))
            .await
            .unwrap();
        assert_eq!(diff.status, DiffStatus::UpToDate, "{:?}", diff.changes);

        let changed = resource(&["203.0.113.3"]).with_ttl(60);
        let diff = provisioner.diff(&changed, &context(&api)).await.unwrap();
        assert_eq!(
            diff.changes,
            vec![
                DiffItem::changed("ttl", "60", "300"),
                DiffItem::changed("value", "203.0.113.3", "203.0.113.1, 203.0.113.2"),
            ]
        );
    }

    #[tokio::test]
    async fn an_apply_writes_what_the_diff_shows() {
        let records = "POST /zones/example.de/rrsets/www/A/actions/set_records";
        let ttl = "POST /zones/example.de/rrsets/www/A/actions/change_ttl";
        let same = || resource(&["203.0.113.1"]);
        for (declared, shown, written) in [
            (same(), vec![], vec![]),
            (same().with_ttl(60), vec!["ttl"], vec![ttl]),
            (resource(&["203.0.113.9"]), vec!["value"], vec![records]),
            (
                resource(&["203.0.113.9"]).with_ttl(60),
                vec!["ttl", "value"],
                vec![ttl, records],
            ),
            (
                same().with_labels(labels(&[("app", "other")])),
                vec!["label 'app'"],
                vec!["PUT /zones/example.de/rrsets/www/A"],
            ),
        ] {
            let live = rrset(&["203.0.113.1"], Some(300));
            let (server, api) = mock(Some(live.clone())).await;
            answer_writes(&server, json!({ "rrset": live })).await;
            let provisioner = HetznerDnsRecordProvisioner::new(api.clone(), MANAGED);

            let diff = provisioner.diff(&declared, &context(&api)).await.unwrap();
            provisioner.apply(&declared, &context(&api)).await.unwrap();

            let names: Vec<&str> = diff.changes.iter().map(|each| each.name.as_str()).collect();
            assert_eq!(names, shown);
            assert_eq!(writes(&server).await, written);
        }
    }

    #[test]
    fn a_value_that_is_not_known_yet_is_never_written() {
        let live = serde_json::from_value(rrset(&["203.0.113.1"], Some(300))).unwrap();
        let runtime = HetznerDnsRecordRuntime::from_rrset(live, "example.de");
        assert!(changes(&resource(&["203.0.113.9"]), &runtime, None).is_empty());
    }

    #[test]
    fn the_first_address_of_an_ipv6_network() {
        assert_eq!(first_address("2001:db8:1234::/64"), "2001:db8:1234::1");
        assert_eq!(first_address("2001:db8::5"), "2001:db8::5");
    }

    #[test]
    fn the_lookup_name_carries_zone_and_type() {
        let record = resource(&[]);
        assert_eq!(record.as_lookup().name(), "www.example.de/A");
        assert_eq!(record.log_text(), "dns record 'www.example.de/A'");
        assert_eq!(record.depends_on().len(), 1);
    }
}
