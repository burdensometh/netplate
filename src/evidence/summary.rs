use crate::adjacency::{Graph, Located, Neighborhood, Observation, Position};
use crate::dictionary::NodeKey;
use crate::portspan::{Coverage, CoverageSnapshot, Inventory, PortDirection, PortSet};
use crate::reader::{ObservedWindow, WindowQuery};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WindowEvidence {
    pub coverage: CoverageSnapshot,
    pub witnesses: Vec<Position>,
    pub observation_count: usize,
}

pub fn assess_window(result: &ObservedWindow, query: WindowQuery) -> WindowEvidence {
    let empty = Inventory::default();
    let inventory = result.registry.inventory.get(query.owner, query.direction).unwrap_or(&empty);
    let observed = PortSet::of_ports(result.page.rows.iter().map(|row| match query.direction {
        PortDirection::Outgoing => row.value.from.port,
        PortDirection::Incoming => row.value.to.port,
    }));
    let unavailable = PortSet::new(result.gaps.iter().map(|gap| gap.ports));
    let coverage = Coverage { window: query.ports, inventory, observed: &observed, unavailable: &unavailable }.summarize();
    let witnesses = result.page.rows.iter().map(|row| row.position).collect();
    WindowEvidence { coverage, witnesses, observation_count: result.page.rows.len() }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SignalSummary {
    pub count: usize,
    pub distinct_measures: usize,
    pub reported_costs: usize,
    pub minimum: Option<u64>,
    pub maximum: Option<u64>,
    pub capacity_minimum: Option<u32>,
    pub capacity_maximum: Option<u32>,
}

impl SignalSummary {
    pub fn from_rows(rows: &[Located<Observation>]) -> Self {
        let mut summary = Self::default();
        let mut measures = BTreeSet::new();
        for row in rows {
            summary.count += 1;
            measures.insert((row.value.cost, row.value.capacity));
            if let Some(cost) = row.value.cost {
                summary.reported_costs += 1;
                summary.minimum = Some(summary.minimum.map_or(cost, |old| old.min(cost)));
                summary.maximum = Some(summary.maximum.map_or(cost, |old| old.max(cost)));
            }
            let capacity = row.value.capacity;
            summary.capacity_minimum = Some(summary.capacity_minimum.map_or(capacity, |old| old.min(capacity)));
            summary.capacity_maximum = Some(summary.capacity_maximum.map_or(capacity, |old| old.max(capacity)));
        }
        summary.distinct_measures = measures.len();
        summary
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PairStatus {
    Absent,
    ForwardOnly,
    ReverseOnly,
    Both,
}

impl PairStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::ForwardOnly => "forward-only",
            Self::ReverseOnly => "reverse-only",
            Self::Both => "both",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PairEvidence {
    pub status: PairStatus,
    pub forward: Vec<Position>,
    pub reverse: Vec<Position>,
}

pub fn compare_links(graph: &Graph, a: NodeKey, b: NodeKey) -> PairEvidence {
    let between = |source, target| graph.neighborhood(source, Neighborhood::Outgoing)
        .filter(|link| link.key.to.node == target)
        .flat_map(|link| link.observations.iter().map(|row| row.position))
        .collect::<Vec<_>>();
    let forward = between(a, b);
    let reverse = between(b, a);
    let status = match (forward.is_empty(), reverse.is_empty()) {
        (true, true) => PairStatus::Absent,
        (false, true) => PairStatus::ForwardOnly,
        (true, false) => PairStatus::ReverseOnly,
        (false, false) => PairStatus::Both,
    };
    PairEvidence { status, forward, reverse }
}

