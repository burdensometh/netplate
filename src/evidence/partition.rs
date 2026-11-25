use crate::adjacency::{Graph, LinkKey, Neighborhood, Position};
use crate::dictionary::{Dictionary, NodeKey, NodeRole};
use crate::{NetError, Result};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PartitionPolicy {
    pub minimum_capacity: u32,
    pub maximum_cost: Option<u64>,
    pub include_spares: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundaryReason {
    Capacity,
    Unmeasured,
    Cost,
    OmittedMember,
}

impl BoundaryReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::Unmeasured => "unmeasured",
            Self::Cost => "cost",
            Self::OmittedMember => "omitted-member",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PartitionBoundary {
    pub link: LinkKey,
    pub witness: Position,
    pub from: Option<NodeKey>,
    pub to: Option<NodeKey>,
    pub reason: Option<BoundaryReason>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Partition {
    pub root: NodeKey,
    pub nodes: Vec<NodeKey>,
    pub internal_witnesses: Vec<Position>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PartitionReport {
    pub epoch: u32,
    pub partitions: Vec<Partition>,
    pub boundaries: Vec<PartitionBoundary>,
}

#[derive(Clone, Copy)]
struct QualifiedLink {
    link: LinkKey,
    witness: Position,
    reason: Option<BoundaryReason>,
}

fn qualify(
    graph: &Graph,
    eligible: &BTreeSet<NodeKey>,
    policy: &PartitionPolicy,
) -> Vec<QualifiedLink> {
    graph.links().filter_map(|view| {
        let link = view.key;
        let from = eligible.contains(&link.from.node);
        let to = eligible.contains(&link.to.node);
        if !from && !to {
            return None;
        }
        let anchor = view.representative().position;
        if !from || !to {
            return Some(QualifiedLink { link, witness: anchor, reason: Some(BoundaryReason::OmittedMember) });
        }
        let enough = |capacity| capacity >= policy.minimum_capacity;
        let mut potential = None;
        let mut measured = None;
        let mut selected = None;
        for row in view.observations {
            if !enough(row.value.capacity) {
                continue;
            }
            potential.get_or_insert(row.position);
            if let Some(cost) = row.value.cost {
                measured.get_or_insert(row.position);
                if policy.maximum_cost.is_none_or(|max| cost <= max) {
                    selected.get_or_insert(row.position);
                }
            } else if policy.maximum_cost.is_none() {
                selected.get_or_insert(row.position);
            }
        }
        let (witness, reason) = if let Some(witness) = selected {
            (witness, None)
        } else if let Some(witness) = measured {
            (witness, Some(BoundaryReason::Cost))
        } else if let Some(witness) = potential {
            (witness, Some(BoundaryReason::Unmeasured))
        } else {
            (anchor, Some(BoundaryReason::Capacity))
        };
        Some(QualifiedLink { link, witness, reason })
    }).collect()
}

struct FilteredGraph {
    outgoing: BTreeMap<NodeKey, BTreeSet<NodeKey>>,
    incoming: BTreeMap<NodeKey, BTreeSet<NodeKey>>,
}

impl FilteredGraph {
    fn new(eligible: &BTreeSet<NodeKey>, links: &[QualifiedLink]) -> Self {
        let mut outgoing: BTreeMap<_, BTreeSet<_>> = eligible.iter().map(|key| (*key, BTreeSet::new())).collect();
        let mut incoming = outgoing.clone();
        for row in links.iter().filter(|row| row.reason.is_none()) {
            outgoing.entry(row.link.from.node).or_default().insert(row.link.to.node);
            incoming.entry(row.link.to.node).or_default().insert(row.link.from.node);
        }
        Self { outgoing, incoming }
    }

    fn finish_order(&self) -> Vec<NodeKey> {
        let mut visited = BTreeSet::new();
        let mut finished = Vec::with_capacity(self.outgoing.len());
        for root in self.outgoing.keys().copied() {
            if !visited.insert(root) {
                continue;
            }
            let mut stack = Vec::from([(root, self.outgoing[&root].iter())]);
            while let Some((node, neighbors)) = stack.last_mut() {
                match neighbors.next() {
                    Some(next) if visited.insert(*next) => stack.push((*next, self.outgoing[next].iter())),
                    Some(_) => {}
                    None => {
                        finished.push(*node);
                        stack.pop();
                    }
                }
            }
        }
        finished
    }

    fn components(&self) -> Vec<Vec<NodeKey>> {
        let mut visited = BTreeSet::new();
        let mut groups = Vec::new();
        for node in self.finish_order().into_iter().rev() {
            if !visited.insert(node) {
                continue;
            }
            let mut queue = VecDeque::from([node]);
            let mut group = Vec::new();
            while let Some(member) = queue.pop_front() {
                group.push(member);
                for predecessor in &self.incoming[&member] {
                    if visited.insert(*predecessor) {
                        queue.push_back(*predecessor);
                    }
                }
            }
            group.sort_unstable();
            groups.push(group);
        }
        groups.sort_unstable();
        groups
    }
}

impl PartitionReport {
    pub fn analyze(dictionary: &Dictionary, graph: &Graph, policy: &PartitionPolicy) -> Result<Self> {
        let epoch = dictionary.epoch();
        let eligible: BTreeSet<_> = dictionary.nodes()
            .filter(|node| policy.include_spares || node.role != NodeRole::Spare)
            .map(|node| NodeKey::new(epoch, node.symbol)).collect();
        for edge in graph.links() {
            if edge.key.from.node.epoch != epoch || edge.key.to.node.epoch != epoch {
                return Err(NetError::invalid("partition graph combines observations from incompatible epochs"));
            }
            dictionary.require(edge.key.from.node.symbol)?;
            dictionary.require(edge.key.to.node.symbol)?;
        }
        let links = qualify(graph, &eligible, policy);
        let components = FilteredGraph::new(&eligible, &links).components();
        let mut member_to_group = BTreeMap::new();
        let mut partitions = Vec::with_capacity(components.len());
        for (index, nodes) in components.into_iter().enumerate() {
            for node in &nodes {
                member_to_group.insert(*node, index);
            }
            partitions.push(Partition {
                root: nodes[0],
                nodes,
                internal_witnesses: Vec::new(),
            });
        }
        let mut boundaries = Vec::new();
        for row in links {
            let a = member_to_group.get(&row.link.from.node).copied();
            let b = member_to_group.get(&row.link.to.node).copied();
            if let Some(index) = a.filter(|_| a == b && row.reason.is_none()) {
                partitions[index].internal_witnesses.push(row.witness);
            } else {
                boundaries.push(PartitionBoundary {
                    link: row.link,
                    witness: row.witness,
                    from: a.map(|index| partitions[index].root),
                    to: b.map(|index| partitions[index].root),
                    reason: row.reason,
                });
            }
        }
        Ok(Self { epoch, partitions, boundaries })
    }

    pub fn belongs_to(&self, node: NodeKey) -> Option<&Partition> {
        self.partitions.iter().find(|partition| partition.nodes.binary_search(&node).is_ok())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CorridorHop {
    pub witness: Position,
    pub link: LinkKey,
    pub capacity: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Corridor {
    pub floor: Option<u32>,
    pub hops: Vec<CorridorHop>,
}

impl Corridor {
    pub fn widest(graph: &Graph, source: NodeKey, target: NodeKey) -> Option<Self> {
        if source.epoch != target.epoch {
            return None;
        }
        if source == target {
            return Some(Self { floor: None, hops: Vec::new() });
        }
        let mut previous = BTreeMap::new();
        let mut best = BTreeMap::from([(source, u32::MAX)]);
        let mut work = std::collections::BinaryHeap::from([(u32::MAX, std::cmp::Reverse(source))]);
        while let Some((bound, std::cmp::Reverse(node))) = work.pop() {
            if best.get(&node) != Some(&bound) {
                continue;
            }
            if node == target {
                let mut node = target;
                let mut hops = Vec::new();
                while let Some(hop) = previous.get(&node).cloned() {
                    let hop: CorridorHop = hop;
                    node = hop.link.from.node;
                    hops.push(hop);
                }
                hops.reverse();
                return Some(Self { floor: Some(bound), hops });
            }
            for view in graph.neighborhood(node, Neighborhood::Outgoing) {
                let strongest = view.observations.iter().max_by_key(|entry| {
                    (entry.value.capacity, std::cmp::Reverse(entry.position))
                })?;
                let capacity = strongest.value.capacity;
                let next_bound = bound.min(capacity);
                let neighbor = view.key.to.node;
                if best.get(&neighbor).is_some_and(|known| *known >= next_bound) {
                    continue;
                }
                best.insert(neighbor, next_bound);
                previous.insert(neighbor, CorridorHop { witness: strongest.position, link: view.key, capacity });
                work.push((next_bound, std::cmp::Reverse(neighbor)));
            }
        }
        None
    }
}

