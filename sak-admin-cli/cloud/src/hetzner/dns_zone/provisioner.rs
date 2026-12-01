use crate::api::{DiffItem, Resource, Result};
use crate::hetzner::ManagedLabels;
use crate::hetzner::api::zones::{RRSet, ZoneCreate, ZoneMode, ZoneUpdate};
use crate::hetzner::api::{HetznerApi, ListQuery};
use crate::hetzner::change::Change;
use crate::hetzner::dns_zone::{HetznerDnsZone, HetznerDnsZoneRuntime};
use crate::hetzner::kind::HetznerKind;
use async_trait::async_trait;
use std::sync::Arc;
use tracing::info;

pub struct HetznerDnsZoneProvisioner {
    api: Arc<HetznerApi>,
    managed: ManagedLabels,
}

/// a zone with its rrsets
#[derive(Clone, Debug)]
pub struct HetznerDnsZoneListing {
    pub zone: HetznerDnsZoneRuntime,
    /// also the rrsets without labels
    pub rrsets: Vec<RRSet>,
}

impl HetznerDnsZoneProvisioner {
    pub fn new(api: Arc<HetznerApi>, managed: ManagedLabels) -> Self {
        HetznerDnsZoneProvisioner { api, managed }
    }

    /// every zone of the project with its rrsets, sorted by the name of the zone
    pub async fn list_all(&self) -> Result<Vec<HetznerDnsZoneListing>> {
        let mut listings = self.list_in_order().await?;
        listings.sort_by(|a, b| a.zone.name.cmp(&b.zone.name));
        Ok(listings)
    }

    /// every zone of the project with its rrsets, in the order of the api
    pub async fn list_in_order(&self) -> Result<Vec<HetznerDnsZoneListing>> {
        let zones = self.api.zones();
        let mut listings = Vec::new();
        for zone in zones.list(&ListQuery::new()).await? {
            let rrsets = zones.rrsets(&zone.name).list(&ListQuery::new()).await?;
            listings.push(HetznerDnsZoneListing {
                zone: zone.into(),
                rrsets,
            });
        }
        Ok(listings)
    }
}

/// the declared ttl of a zone
pub struct ZoneTtl(u64);

/// a zone lookup has no identity labels, so any zone of the name is the zone
#[async_trait]
impl HetznerKind for HetznerDnsZoneProvisioner {
    type Resource = HetznerDnsZone;
    type Runtime = HetznerDnsZoneRuntime;
    type Change = ZoneTtl;

    fn managed_labels(&self) -> &ManagedLabels {
        &self.managed
    }

    async fn fetch(&self, name: &str) -> Result<Option<HetznerDnsZoneRuntime>> {
        Ok(self.api.zones().get(name).await?.map(Into::into))
    }

    fn changes(
        &self,
        resource: &HetznerDnsZone,
        runtime: &HetznerDnsZoneRuntime,
    ) -> Result<Vec<Change<Self::Change>>> {
        let mut changes = Vec::new();
        if let Some(ttl) = resource.ttl
            && ttl != runtime.ttl
        {
            let item = DiffItem::changed("ttl", ttl, runtime.ttl);
            changes.push(Change::in_place(item, ZoneTtl(ttl)));
        }
        Ok(changes)
    }

    async fn create(&self, resource: &HetznerDnsZone) -> Result<HetznerDnsZoneRuntime> {
        info!("{} not found, creating", resource.log_text());
        let zones = self.api.zones();
        let request = ZoneCreate {
            name: resource.name.clone(),
            mode: ZoneMode::Primary,
            ttl: resource.ttl,
            labels: Some(resource.labels.clone()),
        };
        let created = zones.create(&request).await?;
        if let Some(action) = &created.action {
            zones.wait_for_action(action).await?;
        }
        Ok(created.zone.into())
    }

    /// the default ttl
    async fn change(
        &self,
        resource: &HetznerDnsZone,
        _: &HetznerDnsZoneRuntime,
        change: Self::Change,
    ) -> Result<()> {
        let zones = self.api.zones();
        let action = zones.change_ttl(&resource.name, change.0).await?;
        zones.wait_for_action(&action).await?;
        Ok(())
    }

    /// a zone has no other name: only the labels
    async fn update_labels(
        &self,
        resource: &HetznerDnsZone,
        _: &HetznerDnsZoneRuntime,
    ) -> Result<()> {
        let request = ZoneUpdate {
            labels: Some(resource.labels.clone()),
        };
        self.api.zones().update(&resource.name, &request).await?;
        Ok(())
    }

    /// removes the delete protection
    async fn prepare_destroy(&self, runtime: &HetznerDnsZoneRuntime) -> Result<()> {
        if runtime.delete_protected {
            let zones = self.api.zones();
            let action = zones.change_protection(&runtime.name, false).await?;
            zones.wait_for_action(&action).await?;
        }
        Ok(())
    }

    /// deletes the zone with every rrset in it
    async fn delete(&self, runtime: &HetznerDnsZoneRuntime) -> Result<()> {
        let zones = self.api.zones();
        if let Some(action) = zones.delete(&runtime.name).await? {
            zones.wait_for_action(&action).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hetzner::test_support::{MANAGED, mock_zones, rrset, zone};
    use serde_json::json;

    #[tokio::test]
    async fn list_all_answers_every_zone_with_the_labels_of_its_rrsets() {
        let (_server, api) = mock_zones(&[
            (
                zone(2, "pelle.io", json!({})),
                vec![
                    rrset(2, "@", json!({})),
                    rrset(2, "alpha", json!({ "example.com/name": "alpha" })),
                ],
            ),
            (zone(1, "example.com", json!({ "env": "test" })), vec![]),
        ])
        .await;

        let listings = HetznerDnsZoneProvisioner::new(api, MANAGED)
            .list_all()
            .await
            .unwrap();

        let names: Vec<&str> = listings
            .iter()
            .map(|listing| listing.zone.name.as_str())
            .collect();
        assert_eq!(names, vec!["example.com", "pelle.io"]);
        assert_eq!(listings[0].zone.labels["env"], "test");
        assert!(listings[0].rrsets.is_empty());
        assert_eq!(listings[1].rrsets.len(), 2);
        assert_eq!(listings[1].rrsets[1].name, "alpha");
        assert_eq!(listings[1].rrsets[1].labels["example.com/name"], "alpha");
    }
}
