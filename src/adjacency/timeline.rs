use super::{Graph, LinkKey, Located, Observation, Position};
use crate::dictionary::Dictionary;
use crate::portspan::Port;
use crate::{NetError, Result};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct AssetLink {
    pub source: u64,
    pub source_port: Port,
    pub target: u64,
    pub target_port: Port,
}

impl AssetLink {
    fn of(dictionary: &Dictionary, key: LinkKey) -> Result<Self> {
        if key.from.node.epoch != dictionary.epoch() || key.to.node.epoch != dictionary.epoch() {
            return Err(NetError::invalid("cannot resolve an observation in the wrong epoch"));
        }
        Ok(Self {
            source: dictionary.require(key.from.node.symbol)?.asset,
            source_port: key.from.port,
            target: dictionary.require(key.to.node.symbol)?.asset,
            target_port: key.to.port,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Signal {
    pub reporter: u32,
    pub cost: Option<u64>,
    pub capacity: u32,
}

impl From<&Observation> for Signal {
    fn from(value: &Observation) -> Self {
        Self { reporter: value.reporter, cost: value.cost, capacity: value.capacity }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChangeKind {
    Addition,
    Removal,
    SourceSet,
    MetricSet,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Addition => "added",
            Self::Removal => "removed",
            Self::SourceSet => "source-set",
            Self::MetricSet => "metric-set",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkSnapshot {
    pub key: LinkKey,
    pub signals: BTreeMap<Signal, Vec<Position>>,
}

impl LinkSnapshot {
    fn of(key: LinkKey, rows: &[Located<Observation>]) -> Self {
        let mut signals = BTreeMap::<_, Vec<_>>::new();
        for row in rows {
            signals.entry(Signal::from(&row.value)).or_default().push(row.position);
        }
        Self { key, signals }
    }

    pub fn reporters(&self) -> BTreeSet<u32> {
        self.signals.keys().map(|signal| signal.reporter).collect()
    }

    pub fn witnesses(&self) -> impl Iterator<Item = Position> + '_ {
        self.signals.values().flatten().copied()
    }

    pub fn raw_count(&self) -> usize {
        self.signals.values().map(Vec::len).sum()
    }

    fn equivalent_signals(&self, other: &Self) -> bool {
        self.signals.keys().eq(other.signals.keys())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LinkChange {
    pub link: AssetLink,
    pub before: Option<LinkSnapshot>,
    pub after: Option<LinkSnapshot>,
    pub kind: ChangeKind,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TimelineTotals {
    pub stable_links: usize,
    pub new_links: usize,
    pub retired_links: usize,
    pub source_changes: usize,
    pub metric_changes: usize,
}

impl TimelineTotals {
    pub fn changed_count(self) -> usize {
        self.new_links + self.retired_links + self.source_changes + self.metric_changes
    }

    fn record(&mut self, kind: ChangeKind) {
        match kind {
            ChangeKind::Addition => self.new_links += 1,
            ChangeKind::Removal => self.retired_links += 1,
            ChangeKind::SourceSet => self.source_changes += 1,
            ChangeKind::MetricSet => self.metric_changes += 1,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Timeline {
    pub from: u32,
    pub to: u32,
    pub changes: Vec<LinkChange>,
    pub totals: TimelineTotals,
}

fn snapshots(graph: &Graph, dictionary: &Dictionary) -> Result<BTreeMap<AssetLink, LinkSnapshot>> {
    let mut result = BTreeMap::new();
    for view in graph.links() {
        let key = AssetLink::of(dictionary, view.key)?;
        if result.insert(key, LinkSnapshot::of(view.key, view.observations)).is_some() {
            return Err(NetError::invalid("stable assets are not unique in directed relation"));
        }
    }
    Ok(result)
}

fn change(before: Option<&LinkSnapshot>, after: Option<&LinkSnapshot>) -> Option<ChangeKind> {
    match (before, after) {
        (None, Some(_)) => Some(ChangeKind::Addition),
        (Some(_), None) => Some(ChangeKind::Removal),
        (Some(a), Some(b)) if a.reporters() != b.reporters() => Some(ChangeKind::SourceSet),
        (Some(a), Some(b)) if !a.equivalent_signals(b) => Some(ChangeKind::MetricSet),
        _ => None,
    }
}

impl Timeline {
    pub fn compare(a: &Dictionary, before: &Graph, b: &Dictionary, after: &Graph) -> Result<Self> {
        let mut before = snapshots(before, a)?;
        let mut after = snapshots(after, b)?;
        let keys: BTreeSet<_> = before.keys().chain(after.keys()).copied().collect();
        let mut totals = TimelineTotals::default();
        let mut changes = Vec::new();
        for link in keys {
            let before = before.remove(&link);
            let after = after.remove(&link);
            if let Some(kind) = change(before.as_ref(), after.as_ref()) {
                totals.record(kind);
                changes.push(LinkChange { link, kind, before, after });
            } else {
                totals.stable_links += 1;
            }
        }
        Ok(Self { from: a.epoch(), to: b.epoch(), totals, changes })
    }

    pub fn asset(&self, asset: u64) -> impl Iterator<Item = &LinkChange> {
        self.changes.iter().filter(move |change| change.link.source == asset || change.link.target == asset)
    }
}

