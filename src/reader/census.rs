use super::{Archive, Registry};
use crate::adjacency::Observation;
use crate::dictionary::NodeKey;
use crate::encoding::{Block, Entry, Kind, Lookup};
use crate::portspan::{PortClass, PortDirection};
use crate::{NetError, Result};
use std::collections::BTreeMap;
use std::io::{Read, Seek};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PhysicalTotals {
    pub frames: u64,
    pub bytes: u64,
    pub records: u64,
}

impl PhysicalTotals {
    pub fn add_entry(&mut self, entry: Entry) {
        self.frames += 1;
        self.bytes += u64::from(entry.length);
        self.records += u64::from(entry.count);
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StorageCensus {
    pub serial: u64,
    pub len: u64,
    pub frame_totals: BTreeMap<Kind, PhysicalTotals>,
    pub epoch_totals: BTreeMap<u32, PhysicalTotals>,
    pub biggest_observation: Option<Entry>,
    pub metadata_bytes: u64,
}

impl StorageCensus {
    pub fn from_archive<R: Read + Seek>(archive: &Archive<R>) -> Result<Self> {
        let mut frame_totals = BTreeMap::<Kind, PhysicalTotals>::new();
        let mut epoch_totals = BTreeMap::<u32, PhysicalTotals>::new();
        let mut biggest_observation: Option<Entry> = None;
        let mut physical_bytes = 0_u64;
        for entry in archive.directory().entries() {
            frame_totals.entry(entry.kind).or_default().add_entry(*entry);
            epoch_totals.entry(entry.epoch).or_default().add_entry(*entry);
            physical_bytes += u64::from(entry.length);
            if entry.kind == Kind::Observations && biggest_observation.is_none_or(|old| entry.length > old.length) {
                biggest_observation = Some(*entry);
            }
        }
        let len = archive.length();
        let metadata_bytes = len.checked_sub(physical_bytes)
            .ok_or_else(|| NetError::invalid("physical extent exceeds archive length"))?;
        Ok(Self { serial: archive.header().serial, len, frame_totals, epoch_totals, biggest_observation, metadata_bytes })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PortTotals {
    pub shared: u64,
    pub exclusive: u64,
    pub reserved: u64,
}

impl PortTotals {
    pub fn width(self) -> u64 {
        self.shared + self.exclusive + self.reserved
    }

    fn add(&mut self, class: PortClass, width: u32) {
        let target = match class {
            PortClass::Shared => &mut self.shared,
            PortClass::Exclusive => &mut self.exclusive,
            PortClass::Reserved => &mut self.reserved,
        };
        *target += u64::from(width);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RealmTotals {
    pub nodes: u64,
    pub from: u64,
    pub incoming: u64,
    pub external: u64,
    pub known_cost: u64,
    pub unknown_cost: u64,
    pub min_cost: Option<u64>,
    pub max_cost: Option<u64>,
    pub capacity_sum: u128,
    pub declared_incoming: PortTotals,
    pub declared_outgoing: PortTotals,
}

impl RealmTotals {
    fn add_source(&mut self, edge: &Observation, same_realm: bool) {
        self.from += 1;
        if !same_realm {
            self.external += 1;
        }
        if let Some(cost) = edge.cost {
            self.known_cost += 1;
            self.min_cost = Some(self.min_cost.map_or(cost, |previous| previous.min(cost)));
            self.max_cost = Some(self.max_cost.map_or(cost, |previous| previous.max(cost)));
        } else {
            self.unknown_cost += 1;
        }
        self.capacity_sum += u128::from(edge.capacity);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpochCensus {
    pub epoch: u32,
    pub realms: BTreeMap<String, RealmTotals>,
    pub unobserved_slots: u64,
    pub observations: u64,
}

impl EpochCensus {
    pub fn from_archive<R: Read + Seek>(archive: &mut Archive<R>, epoch: u32) -> Result<Self> {
        let registry = archive.registries()?;
        let dictionary = registry.dictionaries.require(epoch)?;
        let mut totals = Self {
            epoch, realms: BTreeMap::new(), unobserved_slots: 0, observations: 0,
        };
        for node in dictionary.nodes() {
            totals.realms.entry(node.realm.clone()).or_default().nodes += 1;
        }
        for (owner, direction, inventory) in registry.inventory.entries().filter(|(owner, _, _)| owner.epoch == epoch) {
            let node = dictionary.require(owner.symbol)?;
            let realm = totals.realms.get_mut(&node.realm).expect("initialized realm");
            let counted = match direction {
                PortDirection::Outgoing => &mut realm.declared_outgoing,
                PortDirection::Incoming => &mut realm.declared_incoming,
            };
            for entry in inventory.entries() {
                counted.add(entry.class, entry.range.width());
            }
        }
        for frame in archive.directory().select(Lookup { epoch: Some(epoch), ..Lookup::default() }) {
            match frame.kind {
                Kind::Observations => totals.observe(archive.read(frame)?, &registry)?,
                Kind::Gaps => {
                    if let Block::Gaps { rows, .. } = archive.read(frame)? {
                        totals.unobserved_slots += rows.iter().map(|row| u64::from(row.ports.width())).sum::<u64>();
                    }
                }
                _ => {}
            }
        }
        Ok(totals)
    }

    fn observe(&mut self, block: Block, registry: &Registry) -> Result<()> {
        let Block::Observations(page) = block else {
            return Err(NetError::invalid("census needs an observation frame"));
        };
        let dictionary = registry.dictionaries.require(page.owner.epoch)?;
        let source = dictionary.require(page.owner.symbol)?;
        for row in page.rows {
            let target = dictionary.require(row.value.to.node.symbol)?;
            self.realms.get_mut(&source.realm).expect("initialized realm")
                .add_source(&row.value, source.realm == target.realm);
            self.realms.get_mut(&target.realm).expect("initialized realm").incoming += 1;
            self.observations += 1;
        }
        Ok(())
    }

    pub fn for_pair(&self, from: &str, to: &str) -> Result<(&RealmTotals, &RealmTotals)> {
        let lookup = |realm: &str| self.realms.get(realm)
            .ok_or_else(|| NetError::Missing(format!("realm {realm} in epoch {}", self.epoch)));
        Ok((lookup(from)?, lookup(to)?))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DegreeInventory {
    pub outgoing_rows: u64,
    pub incoming_rows: u64,
    pub observed_sources: usize,
    pub observed_targets: usize,
}

impl DegreeInventory {
    pub fn load<R: Read + Seek>(archive: &mut Archive<R>, owner: NodeKey) -> Result<Self> {
        let mut result = Self::default();
        let mut sources = std::collections::BTreeSet::new();
        let mut targets = std::collections::BTreeSet::new();
        let entries = archive.directory().select(Lookup {
            kind: Some(Kind::Observations), epoch: Some(owner.epoch), ..Lookup::default()
        });
        for entry in entries {
            let Block::Observations(page) = archive.read(entry)? else {
                unreachable!("frame selected by observation kind");
            };
            for row in page.rows {
                if row.value.from.node == owner {
                    targets.insert(row.value.to.node);
                    result.outgoing_rows += 1;
                }
                if row.value.to.node == owner {
                    sources.insert(row.value.from.node);
                    result.incoming_rows += 1;
                }
            }
        }
        result.observed_sources = sources.len();
        result.observed_targets = targets.len();
        Ok(result)
    }
}

