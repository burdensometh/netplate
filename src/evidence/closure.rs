use crate::adjacency::{Gap, Graph, LinkKey, Neighborhood, Position};
use crate::dictionary::NodeKey;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, VecDeque};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClosureStatus {
    Complete,
    Indeterminate,
}

impl ClosureStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Indeterminate => "indeterminate",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Closure {
    pub root: NodeKey,
    pub status: ClosureStatus,
    pub reachable: Vec<NodeKey>,
    pub open: Vec<NodeKey>,
    pub discovery: BTreeMap<NodeKey, Position>,
}

impl Closure {
    pub fn from_graph(graph: &Graph, root: NodeKey, gaps: &[Gap]) -> Self {
        let mut reachable = BTreeSet::from([root]);
        let mut discovery = BTreeMap::new();
        let mut queue = VecDeque::from([root]);
        while let Some(node) = queue.pop_front() {
            for link in graph.neighborhood(node, Neighborhood::Outgoing) {
                let target = link.key.to.node;
                if reachable.insert(target) {
                    discovery.insert(target, link.representative().position);
                    queue.push_back(target);
                }
            }
        }
        let open: BTreeSet<_> = gaps.iter().map(|gap| gap.owner).collect();
        let status = if open.is_empty() {
            ClosureStatus::Complete
        } else {
            ClosureStatus::Indeterminate
        };
        Self {
            root, status, reachable: reachable.into_iter().collect(),
            open: open.into_iter().collect(), discovery,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RouteHop {
    pub link: LinkKey,
    pub position: Position,
    pub cost: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    pub start: NodeKey,
    pub end: NodeKey,
    pub total: u64,
    pub hops: Vec<RouteHop>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct Rank {
    total: u64,
    hops: usize,
}

impl Route {
    pub fn cheapest(graph: &Graph, start: NodeKey, end: NodeKey) -> Option<Self> {
        if start.epoch != end.epoch {
            return None;
        }
        let initial = Rank { total: 0, hops: 0 };
        let mut pending = BinaryHeap::from([Reverse((initial, start))]);
        let mut ranks = BTreeMap::from([(start, initial)]);
        let mut parents = BTreeMap::<NodeKey, RouteHop>::new();
        while let Some(Reverse((rank, node))) = pending.pop() {
            if ranks.get(&node) != Some(&rank) {
                continue;
            }
            if node == end {
                return Some(Self::trace(start, end, rank, &parents));
            }
            for link in graph.neighborhood(node, Neighborhood::Outgoing) {
                let evidence = link.representative();
                let target = link.key.to.node;
                let next = Rank {
                    total: rank.total.saturating_add(evidence.value.cost.unwrap_or(0)),
                    hops: rank.hops + 1,
                };
                if ranks.get(&target).is_some_and(|old| *old <= next) {
                    continue;
                }
                ranks.insert(target, next);
                parents.insert(target, RouteHop { link: link.key, position: evidence.position, cost: evidence.value.cost });
                pending.push(Reverse((next, target)));
            }
        }
        None
    }

    fn trace(start: NodeKey, end: NodeKey, rank: Rank, parents: &BTreeMap<NodeKey, RouteHop>) -> Self {
        let mut hops = Vec::with_capacity(rank.hops);
        let mut next = end;
        while let Some(hop) = parents.get(&next) {
            hops.push(*hop);
            next = hop.link.from.node;
        }
        hops.reverse();
        Self { start, end, total: rank.total, hops }
    }
}

