use super::{Inventory, PortClass, PortDirection, PortRange, PortSet};
use crate::adjacency::{Graph, LinkKey, Neighborhood, Position};
use crate::dictionary::NodeKey;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortUse {
    pub port: u16,
    pub class: Option<PortClass>,
    pub distinct_links: usize,
    pub observations: usize,
    pub first: Position,
    pub first_by_peer: Vec<(LinkKey, Position)>,
}

impl PortUse {
    pub fn occupancy(&self) -> Occupancy {
        match self.class {
            None => Occupancy::Unregistered,
            Some(PortClass::Reserved) => Occupancy::ReservedUse,
            Some(PortClass::Exclusive) if self.distinct_links > 1 => Occupancy::Competing,
            _ => Occupancy::Expected,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Occupancy {
    Expected,
    Unregistered,
    ReservedUse,
    Competing,
}

impl Occupancy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Expected => "expected",
            Self::Unregistered => "unregistered",
            Self::ReservedUse => "reserved-use",
            Self::Competing => "competing",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortAudit {
    pub node: NodeKey,
    pub side: PortDirection,
    pub window: PortRange,
    pub uses: Vec<PortUse>,
    pub unused: PortSet,
}

#[derive(Default)]
struct RawUse {
    peers: BTreeMap<LinkKey, Position>,
    count: usize,
}

impl RawUse {
    fn observe(&mut self, link: LinkKey, position: Position, rows: usize) {
        self.peers.entry(link).and_modify(|old| *old = (*old).min(position)).or_insert(position);
        self.count += rows;
    }

    fn finish(self, port: u16, class: Option<PortClass>) -> Option<PortUse> {
        let first = self.peers.values().copied().min()?;
        Some(PortUse {
            port, class,
            distinct_links: self.peers.len(),
            observations: self.count,
            first,
            first_by_peer: self.peers.into_iter().collect(),
        })
    }
}

impl PortAudit {
    pub fn analyze(graph: &Graph, node: NodeKey, side: PortDirection, window: PortRange, inventory: &Inventory) -> Self {
        let direction = match side {
            PortDirection::Outgoing => Neighborhood::Outgoing,
            PortDirection::Incoming => Neighborhood::Incoming,
        };
        let mut entries = BTreeMap::<_, RawUse>::new();
        for edge in graph.in_window(node, direction, window) {
            let port = match side {
                PortDirection::Outgoing => edge.key.from.port,
                PortDirection::Incoming => edge.key.to.port,
            };
            if let Some(position) = edge.witness_positions().min() {
                entries.entry(port).or_default().observe(edge.key, position, edge.observations.len());
            }
        }
        let observed = PortSet::of_ports(entries.keys().copied());
        let uses = entries.into_iter()
            .filter_map(|(port, facts)| facts.finish(port, inventory.classify(port)))
            .collect();
        let unused = inventory.usable(window).difference(&observed);
        Self { node, side, window, uses, unused }
    }

    pub fn affected_peers(&self) -> BTreeSet<NodeKey> {
        self.uses.iter().filter(|evidence| evidence.occupancy() != Occupancy::Expected)
            .flat_map(|evidence| evidence.first_by_peer.iter())
            .map(|(link, _)| match self.side {
                PortDirection::Outgoing => link.to.node,
                PortDirection::Incoming => link.from.node,
            })
            .collect()
    }
}

