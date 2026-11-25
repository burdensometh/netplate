use super::{Graph, LinkKey, Position, Reporters};
use crate::dictionary::{Dictionary, NodeKey};
use crate::{NetError, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReporterStats {
    pub rows: u64,
    pub known: u64,
    pub missing: u64,
    pub zero: u64,
    pub slots: BTreeSet<(NodeKey, u16)>,
    pub realms: BTreeSet<String>,
    pub min_seen: Option<u64>,
    pub max_seen: Option<u64>,
    pub first: Option<Position>,
    pub last: Option<Position>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceDisagreement {
    pub link: LinkKey,
    pub min: u64,
    pub max: u64,
    pub low: Position,
    pub high: Position,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReporterBreakdown {
    pub reporters: BTreeMap<u32, ReporterStats>,
    pub disagreements: Vec<SourceDisagreement>,
}

impl ReporterBreakdown {
    pub fn measure(dictionary: &Dictionary, graph: &Graph, reporters: &Reporters) -> Result<Self> {
        let mut result = Self::default();
        for link in graph.links() {
            if link.key.from.node.epoch != dictionary.epoch() || link.key.to.node.epoch != dictionary.epoch() {
                return Err(NetError::invalid("graph epoch differs in reporter breakdown"));
            }
            let from = dictionary.require(link.key.from.node.symbol)?;
            let to = dictionary.require(link.key.to.node.symbol)?;
            let mut values = BTreeMap::<u32, Vec<(u64, Position)>>::new();
            for row in link.observations {
                reporters.require(row.value.reporter)?;
                let entry = result.reporters.entry(row.value.reporter).or_default();
                entry.rows += 1;
                entry.slots.insert((row.value.from.node, row.value.from.port));
                entry.realms.insert(from.realm.clone());
                entry.realms.insert(to.realm.clone());
                entry.first = Some(entry.first.map_or(row.position, |old| old.min(row.position)));
                entry.last = Some(entry.last.map_or(row.position, |old| old.max(row.position)));
                if let Some(cost) = row.value.cost {
                    entry.known += 1;
                    entry.zero += u64::from(cost == 0);
                    entry.min_seen = Some(entry.min_seen.map_or(cost, |old| old.min(cost)));
                    entry.max_seen = Some(entry.max_seen.map_or(cost, |old| old.max(cost)));
                    values.entry(row.value.reporter).or_default().push((cost, row.position));
                } else {
                    entry.missing += 1;
                }
            }
            if let Some(disagreement) = disagreement(link.key, &values) {
                result.disagreements.push(disagreement);
            }
        }
        Ok(result)
    }

    pub fn active_reporters<'a>(&'a self, realm: &'a str) -> impl Iterator<Item = (u32, &'a ReporterStats)> + 'a {
        self.reporters.iter().filter(move |(_, facts)| facts.realms.contains(realm)).map(|(id, facts)| (*id, facts))
    }
}

fn disagreement(link: LinkKey, values: &BTreeMap<u32, Vec<(u64, Position)>>) -> Option<SourceDisagreement> {
    if values.len() < 2 {
        return None;
    }
    let lowest = values.iter().filter_map(|(reporter, rows)| {
        rows.iter().min().map(|(cost, pos)| (*cost, *pos, *reporter))
    }).min()?;
    let highest = values.iter().filter(|(reporter, _)| **reporter != lowest.2)
        .flat_map(|(_, rows)| rows.iter().copied()).max()?;
    let reciprocal_low = values.iter().flat_map(|(reporter, rows)| {
        rows.iter().map(|(cost, pos)| (*cost, *pos, *reporter))
    }).max()?;
    let reciprocal_high = values.iter().filter(|(reporter, _)| **reporter != reciprocal_low.2)
        .flat_map(|(_, rows)| rows.iter().copied()).min()?;
    let first = (lowest.0, highest.0, lowest.1, highest.1);
    let second = (reciprocal_high.0, reciprocal_low.0, reciprocal_high.1, reciprocal_low.1);
    let (min, max, low, high) = if first.1 - first.0 >= second.1 - second.0 { first } else { second };
    (min < max).then_some(SourceDisagreement { link, min, max, low, high })
}

