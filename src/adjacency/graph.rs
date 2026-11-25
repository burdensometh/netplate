use super::{Located, Observation, Position, Terminal};
use crate::dictionary::NodeKey;
use crate::portspan::PortRange;
use crate::{NetError, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LinkKey {
    pub from: Terminal,
    pub to: Terminal,
}

impl LinkKey {
    pub fn reverse(self) -> Self {
        Self { from: self.to, to: self.from }
    }
}

impl From<&Observation> for LinkKey {
    fn from(value: &Observation) -> Self {
        Self { from: value.from, to: value.to }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Degree {
    pub outgoing_links: usize,
    pub incoming_links: usize,
    pub outgoing_nodes: usize,
    pub incoming_nodes: usize,
}

#[derive(Debug)]
pub struct LinkView<'a> {
    pub key: LinkKey,
    pub observations: &'a [Located<Observation>],
}

impl LinkView<'_> {
    pub fn representative(&self) -> &Located<Observation> {
        self.observations.iter().min_by_key(|row| (row.value.cost.unwrap_or(0), row.position))
            .expect("links always have observations")
    }

    pub fn capacity(&self) -> u32 {
        self.observations.iter().map(|row| row.value.capacity).max().unwrap_or(0)
    }

    pub fn witness_positions(&self) -> impl Iterator<Item = Position> + '_ {
        self.observations.iter().map(|row| row.position)
    }
}

#[derive(Debug, Default)]
pub struct Graph {
    links: BTreeMap<LinkKey, Vec<Located<Observation>>>,
    outgoing: BTreeMap<NodeKey, BTreeSet<LinkKey>>,
    incoming: BTreeMap<NodeKey, BTreeSet<LinkKey>>,
}

pub struct RelationIter<'a> {
    graph: &'a Graph,
    keys: std::iter::Flatten<std::option::IntoIter<std::collections::btree_set::Iter<'a, LinkKey>>>,
}

impl<'a> Iterator for RelationIter<'a> {
    type Item = LinkView<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        self.keys.next().and_then(|key| self.graph.link(*key))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Neighborhood {
    Incoming,
    Outgoing,
}

impl Graph {
    pub fn new(rows: impl IntoIterator<Item = Located<Observation>>) -> Result<Self> {
        let mut graph = Self::default();
        let mut positions = BTreeSet::new();
        for row in rows {
            row.value.validate()?;
            if !positions.insert(row.position) {
                return Err(NetError::invalid(format!("duplicate physical row {}", row.position)));
            }
            let key = LinkKey::from(&row.value);
            graph.outgoing.entry(key.from.node).or_default().insert(key);
            graph.incoming.entry(key.to.node).or_default().insert(key);
            graph.links.entry(key).or_default().push(row);
        }
        for observations in graph.links.values_mut() {
            observations.sort_unstable_by_key(|row| row.position);
        }
        Ok(graph)
    }

    pub fn link(&self, key: LinkKey) -> Option<LinkView<'_>> {
        self.links.get(&key).map(|rows| LinkView { key, observations: rows })
    }

    pub fn links(&self) -> impl Iterator<Item = LinkView<'_>> {
        self.links.iter().map(|(key, rows)| LinkView { key: *key, observations: rows })
    }

    pub fn neighborhood(&self, node: NodeKey, direction: Neighborhood) -> RelationIter<'_> {
        let index = match direction {
            Neighborhood::Incoming => &self.incoming,
            Neighborhood::Outgoing => &self.outgoing,
        };
        RelationIter { graph: self, keys: index.get(&node).map(BTreeSet::iter).into_iter().flatten() }
    }

    pub fn degree(&self, node: NodeKey) -> Degree {
        let incoming: Vec<_> = self.neighborhood(node, Neighborhood::Incoming).collect();
        let outgoing: Vec<_> = self.neighborhood(node, Neighborhood::Outgoing).collect();
        Degree {
            outgoing_links: outgoing.len(),
            incoming_links: incoming.len(),
            outgoing_nodes: outgoing.iter().map(|link| link.key.to.node).collect::<BTreeSet<_>>().len(),
            incoming_nodes: incoming.iter().map(|link| link.key.from.node).collect::<BTreeSet<_>>().len(),
        }
    }

    pub fn in_window(&self, node: NodeKey, direction: Neighborhood, ports: PortRange) -> Vec<LinkView<'_>> {
        self.neighborhood(node, direction).filter(|view| {
            let terminal = match direction {
                Neighborhood::Incoming => view.key.to,
                Neighborhood::Outgoing => view.key.from,
            };
            ports.contains(terminal.port)
        }).collect()
    }

    pub fn rows(&self) -> usize {
        self.links.values().map(Vec::len).sum()
    }
}

