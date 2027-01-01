//! Logical devices and their backend-local transport endpoints. Names alone are not identity.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Ble,
    Classic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub id: String,
    pub name: Option<String>,
    pub transport: Transport,
    pub connected: bool,
    pub supported: bool,
    pub driver: Option<String>,
    pub rssi: Option<i16>,
}

impl Endpoint {
    pub fn key(&self) -> String {
        endpoint_key(self.transport, &self.id)
    }
}

pub fn endpoint_key(transport: Transport, id: &str) -> String {
    format!(
        "{}:{id}",
        match transport {
            Transport::Ble => "ble",
            Transport::Classic => "classic",
        }
    )
}

/// A locally remembered set of endpoint keys; names and product IDs are never storage keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Association {
    pub id: String,
    pub endpoint_keys: Vec<String>,
    pub preferred_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceGroup {
    pub id: String,
    pub name: Option<String>,
    pub entries: Vec<Endpoint>,
    pub primary_key: String,
    pub connected: bool,
}

impl DeviceGroup {
    pub fn contains(&self, endpoint: &Endpoint) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.transport == endpoint.transport && entry.id == endpoint.id)
    }

    /// The endpoint to open.
    pub fn primary(&self) -> Option<&Endpoint> {
        self.entries
            .iter()
            .find(|entry| entry.key() == self.primary_key)
    }
}

fn root(parents: &[usize], mut index: usize) -> usize {
    while parents[index] != index {
        index = parents[index];
    }
    index
}

/// Applies remembered endpoint links, then unambiguous profile alias hints. Performs no I/O.
pub fn group(entries: &[Endpoint], associations: &[Association]) -> Vec<DeviceGroup> {
    let mut unique = BTreeMap::new();
    for entry in entries.iter().filter(|entry| entry.supported) {
        unique.entry(entry.key()).or_insert_with(|| entry.clone());
    }
    let entries: Vec<_> = unique.into_values().collect();
    let mut parents: Vec<_> = (0..entries.len()).collect();
    // Reject conflicting saved links rather than arbitrarily joining physical devices.
    let mut owners: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for association in associations {
        for key in &association.endpoint_keys {
            owners.entry(key).or_default().insert(&association.id);
        }
    }
    let saved: Vec<_> = associations
        .iter()
        .filter(|association| {
            association.endpoint_keys.contains(&association.id)
                && association
                    .endpoint_keys
                    .iter()
                    .all(|key| owners[key.as_str()].len() == 1)
                && associations
                    .iter()
                    .filter(|other| other.id == association.id)
                    .count()
                    == 1
        })
        .collect();
    let mut anchors: BTreeMap<usize, &Association> = BTreeMap::new();
    for association in &saved {
        let members: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| association.endpoint_keys.contains(&entry.key()))
            .map(|(i, _)| i)
            .collect();
        if let Some(&first) = members.first() {
            for &member in &members {
                parents[member] = first;
            }
            anchors.insert(first, association);
        }
    }
    for (i, entry) in entries.iter().enumerate() {
        let matches: Vec<_> = entries
            .iter()
            .enumerate()
            .filter(|(_, classic)| super::profiles::is_alias(entry, classic))
            .map(|(j, _)| j)
            .collect();
        if let [j] = matches.as_slice() {
            // Two nearby pairs of the same model must not be mistaken for one device.
            if entries
                .iter()
                .filter(|ble| super::profiles::is_alias(ble, &entries[*j]))
                .count()
                != 1
            {
                continue;
            }
            let (a, b) = (root(&parents, i), root(&parents, *j));
            if a == b {
                continue;
            }
            if anchors.contains_key(&a) && anchors.contains_key(&b) {
                continue;
            }
            // Keep a remembered group's anchor; otherwise anchor aliases on Classic.
            let (keep, join) = if anchors.contains_key(&a) {
                (a, b)
            } else {
                (b, a)
            };
            parents[join] = keep;
        }
    }
    let mut groups: BTreeMap<usize, Vec<Endpoint>> = BTreeMap::new();
    for (i, entry) in entries.into_iter().enumerate() {
        groups.entry(root(&parents, i)).or_default().push(entry);
    }
    let mut result: Vec<_> = groups
        .into_iter()
        .map(|(index, entries)| {
            let saved = anchors.get(&index);
            let preferred = saved
                .and_then(|s| s.preferred_key.as_ref())
                .and_then(|key| entries.iter().find(|entry| entry.key() == *key));
            let primary = super::profiles::preferred_endpoint(&entries)
                .or_else(|| {
                    preferred.filter(|entry| {
                        entry.connected || !entries.iter().any(|candidate| candidate.connected)
                    })
                })
                .unwrap_or_else(|| {
                    entries
                        .iter()
                        .min_by_key(|entry| {
                            (
                                !entry.connected,
                                entry.transport != Transport::Ble,
                                entry.key(),
                            )
                        })
                        .expect("groups are nonempty")
                });
            let id = saved.map_or_else(
                || {
                    entries
                        .iter()
                        .find(|entry| entry.transport == Transport::Classic)
                        .unwrap_or(primary)
                        .key()
                },
                |s| s.id.clone(),
            );
            DeviceGroup {
                id,
                name: primary.name.clone(),
                primary_key: primary.key(),
                connected: entries.iter().any(|entry| entry.connected),
                entries,
            }
        })
        .collect();
    result.sort_by_key(|group| {
        (
            !group.connected,
            group.name.clone().unwrap_or_else(|| "~".to_owned()),
            group.id.clone(),
        )
    });
    result
}

impl super::discovery::Listing {
    pub fn endpoints(&self) -> Vec<Endpoint> {
        self.ble
            .iter()
            .map(|ad| Endpoint {
                id: ad.id.0.clone(),
                name: ad.name.clone(),
                transport: Transport::Ble,
                connected: ad.system_connected,
                supported: true,
                driver: None,
                rssi: ad.rssi,
            })
            .chain(self.classic.iter().map(|entry| Endpoint {
                id: entry.device.address.clone(),
                name: entry.device.name.clone(),
                transport: Transport::Classic,
                connected: entry.device.connected,
                supported: entry.driver.is_some(),
                driver: entry.driver.map(str::to_owned),
                rssi: None,
            }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn endpoint(
        id: &str,
        name: Option<&str>,
        transport: Transport,
        driver: Option<&str>,
    ) -> Endpoint {
        Endpoint {
            id: id.into(),
            name: name.map(str::to_owned),
            transport,
            driver: driver.map(str::to_owned),
            connected: true,
            supported: true,
            rssi: None,
        }
    }
    fn sony() -> (Endpoint, Endpoint) {
        (
            endpoint(
                "sony-classic",
                Some("WH-1000XM5"),
                Transport::Classic,
                Some("sony"),
            ),
            endpoint("sony-ble", Some("LE_WH-1000XM5"), Transport::Ble, None),
        )
    }
    #[test]
    fn duplicate_names_never_merge_without_a_profile_or_saved_link() {
        let entries = vec![
            endpoint("one", Some("Earbuds"), Transport::Ble, None),
            endpoint("two", Some("Earbuds"), Transport::Ble, None),
            endpoint("three", Some("Earbuds"), Transport::Classic, Some("other")),
        ];
        assert_eq!(group(&entries, &[]).len(), 3);
    }
    #[test]
    fn sony_alias_keeps_both_endpoints_and_uses_the_control_transport() {
        let (classic, ble) = sony();
        for entries in [
            vec![classic.clone(), ble.clone()],
            vec![ble.clone(), classic.clone()],
        ] {
            let groups = group(&entries, &[]);
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].id, classic.key());
            assert_eq!(groups[0].name, classic.name);
            assert_eq!(groups[0].primary_key, classic.key());
            assert_eq!(groups[0].entries.len(), 2);
        }
    }
    #[test]
    fn sony_neckband_and_linkbuds_aliases_require_exact_names_and_service() {
        for name in [
            "WI-1000XM2",
            "LinkBuds",
            "LinkBuds S",
            "LinkBuds Open",
            "LinkBuds Fit",
        ] {
            let classic = endpoint("classic", Some(name), Transport::Classic, Some("sony"));
            let ble = endpoint("ble", Some(&format!("LE_{name}")), Transport::Ble, None);
            assert_eq!(group(&[classic.clone(), ble.clone()], &[]).len(), 1);
            let mut generic = classic;
            generic.driver = Some("headset".into());
            assert_eq!(group(&[generic, ble], &[]).len(), 2);
        }
    }
    #[test]
    fn alias_hints_require_driver_evidence_and_unambiguous_endpoints() {
        let (classic, ble) = sony();
        let mut other = classic.clone();
        other.id = "another-classic".into();
        assert_eq!(group(&[classic.clone(), other, ble.clone()], &[]).len(), 3);
        let mut other = ble.clone();
        other.id = "another-ble".into();
        assert_eq!(group(&[classic.clone(), ble.clone(), other], &[]).len(), 3);
        let mut unknown = classic;
        unknown.driver = None;
        assert_eq!(group(&[unknown, ble], &[]).len(), 2);
    }
    #[test]
    fn saved_associations_survive_renames_and_keep_their_anchor_when_an_endpoint_is_absent() {
        let (classic, mut ble) = sony();
        let saved = Association {
            id: classic.key(),
            endpoint_keys: vec![classic.key(), ble.key()],
            preferred_key: Some(classic.key()),
        };
        ble.name = Some("renamed".into());
        let groups = group(&[classic, ble.clone()], std::slice::from_ref(&saved));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, saved.id);
        let groups = group(&[ble], std::slice::from_ref(&saved));
        assert_eq!(groups[0].id, saved.id);
    }
    #[test]
    fn conflicting_associations_are_ignored_and_distinct_saved_devices_stay_separate() {
        let a = endpoint("a", Some("Earbuds"), Transport::Ble, None);
        let b = endpoint("b", Some("Earbuds"), Transport::Ble, None);
        let c = endpoint("c", Some("Earbuds"), Transport::Ble, None);
        let associations = [
            Association {
                id: a.key(),
                endpoint_keys: vec![a.key(), b.key()],
                preferred_key: None,
            },
            Association {
                id: c.key(),
                endpoint_keys: vec![c.key(), b.key()],
                preferred_key: None,
            },
        ];
        assert_eq!(group(&[a, b, c], &associations).len(), 3);
        let (classic, ble) = sony();
        let saved: Vec<_> = [&classic, &ble]
            .into_iter()
            .map(|entry| Association {
                id: entry.key(),
                endpoint_keys: vec![entry.key()],
                preferred_key: None,
            })
            .collect();
        assert_eq!(group(&[classic, ble], &saved).len(), 2);
    }
    #[test]
    fn known_opo_aliases_use_profile_transport_preferences() {
        for (name, preferred) in [
            ("OPPO Enco Air4", Transport::Classic),
            ("OnePlus Nord Buds 4", Transport::Ble),
            ("OnePlus Buds Pro 2", Transport::Ble),
            ("OPPO Enco Air4 Pro", Transport::Ble),
        ] {
            let entries = [
                endpoint("ble", Some(name), Transport::Ble, None),
                endpoint("classic", Some(name), Transport::Classic, Some("opo")),
            ];
            let groups = group(&entries, &[]);
            assert_eq!(groups.len(), 1);
            assert_eq!(
                groups[0].primary_key,
                entries
                    .iter()
                    .find(|e| e.transport == preferred)
                    .unwrap()
                    .key()
            );
        }
    }
    #[test]
    fn remembered_control_preference_is_used_when_available() {
        let mut a = endpoint("a", Some("Renamed"), Transport::Ble, None);
        let mut b = endpoint("b", Some("Renamed"), Transport::Ble, None);
        let saved = Association {
            id: a.key(),
            endpoint_keys: vec![a.key(), b.key()],
            preferred_key: Some(b.key()),
        };
        let groups = group(&[a.clone(), b.clone()], std::slice::from_ref(&saved));
        assert_eq!(groups[0].primary_key, b.key());
        b.connected = false;
        let groups = group(&[a.clone(), b.clone()], std::slice::from_ref(&saved));
        assert_eq!(groups[0].primary_key, a.key());
        a.connected = false;
        let groups = group(&[a, b.clone()], &[saved]);
        assert_eq!(groups[0].primary_key, b.key());
    }

    #[test]
    fn transport_scopes_endpoint_keys_and_unnamed_devices_remain_distinct() {
        let entries = [
            endpoint("same", None, Transport::Ble, None),
            endpoint("same", None, Transport::Classic, Some("sony")),
        ];
        let groups = group(&entries, &[]);
        assert_eq!(groups.len(), 2);
        assert_ne!(groups[0].id, groups[1].id);
    }
}
