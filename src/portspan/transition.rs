use super::{Inventory, InventoryBook, PortClass, PortDirection, PortRange, PortSet};
use crate::dictionary::{Dictionary, NodeKey};
use crate::Result;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortTransition {
    pub range: PortRange,
    pub previous: Option<PortClass>,
    pub current: Option<PortClass>,
}

impl PortTransition {
    pub fn label(self) -> &'static str {
        match (self.previous, self.current) {
            (None, Some(_)) => "introduced",
            (Some(_), None) => "retired",
            (Some(_), Some(_)) => "reclassified",
            _ => "unchanged",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChangeWindow {
    pub range: PortRange,
    pub stable: PortSet,
    pub transitions: Vec<PortTransition>,
    pub outside: PortSet,
}

fn boundaries(inventory: &Inventory, range: PortRange, into: &mut Vec<u32>) {
    for entry in inventory.window(range) {
        into.push(u32::from(entry.range.first()));
        into.push(u32::from(entry.range.last()) + 1);
    }
}

#[derive(Clone, Copy)]
struct BoundedChange {
    start: u32,
    end: u32,
    before: Option<PortClass>,
    after: Option<PortClass>,
}

impl BoundedChange {
    fn range(self) -> PortRange {
        PortRange::new(self.start as u16, (self.end - 1) as u16).expect("valid half-open port bounds")
    }
}

fn merge_segments(entries: impl IntoIterator<Item = BoundedChange>) -> Vec<BoundedChange> {
    let mut consolidated: Vec<BoundedChange> = Vec::new();
    for entry in entries {
        let join = consolidated.last_mut().filter(|prior| {
            prior.end == entry.start && prior.before == entry.before && prior.after == entry.after
        });
        if let Some(prior) = join {
            prior.end = entry.end;
        } else {
            consolidated.push(entry);
        }
    }
    consolidated
}

impl ChangeWindow {
    pub fn compare(before: &Inventory, after: &Inventory, range: PortRange) -> Self {
        let mut cuts = vec![u32::from(range.first()), u32::from(range.last()) + 1];
        boundaries(before, range, &mut cuts);
        boundaries(after, range, &mut cuts);
        cuts.sort_unstable();
        cuts.dedup();
        let segments = cuts.windows(2).map(|positions| BoundedChange {
            start: positions[0],
            end: positions[1],
            before: before.classify(positions[0] as u16),
            after: after.classify(positions[0] as u16),
        });
        let mut stable = Vec::new();
        let mut outside = Vec::new();
        let mut transitions = Vec::new();
        for entry in merge_segments(segments) {
            if entry.before.is_none() && entry.after.is_none() {
                outside.push(entry.range());
            } else if entry.before == entry.after {
                stable.push(entry.range());
            } else {
                transitions.push(PortTransition {
                    range: entry.range(),
                    previous: entry.before,
                    current: entry.after,
                });
            }
        }
        Self { range, stable: PortSet::new(stable), transitions, outside: PortSet::new(outside) }
    }

    pub fn changed_ports(&self) -> u32 {
        self.transitions.iter().map(|entry| entry.range.width()).sum()
    }

    pub fn lost_usable_ports(&self) -> PortSet {
        PortSet::new(self.transitions.iter().filter(|entry| {
            let before = entry.previous.is_some_and(|class| class != PortClass::Reserved);
            let after = entry.current.is_some_and(|class| class != PortClass::Reserved);
            before && !after
        }).map(|entry| entry.range))
    }

    pub fn gained_usable_ports(&self) -> PortSet {
        PortSet::new(self.transitions.iter().filter(|entry| {
            let before = entry.previous.is_some_and(|class| class != PortClass::Reserved);
            let after = entry.current.is_some_and(|class| class != PortClass::Reserved);
            !before && after
        }).map(|entry| entry.range))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerTransition {
    pub asset: u64,
    pub prior: Option<NodeKey>,
    pub current: Option<NodeKey>,
    pub side: PortDirection,
    pub coverage: ChangeWindow,
}

impl OwnerTransition {
    pub fn compare(
        before: &Dictionary,
        after: &Dictionary,
        asset: u64,
        inventory: &InventoryBook,
        side: PortDirection,
        range: PortRange,
    ) -> Result<Self> {
        let prior = before.by_asset(asset).map(|node| NodeKey::new(before.epoch(), node.symbol));
        let current = after.by_asset(asset).map(|node| NodeKey::new(after.epoch(), node.symbol));
        if prior.is_none() && current.is_none() {
            return Err(crate::NetError::Missing(format!("asset {asset} in either epoch")));
        }
        let empty = Inventory::default();
        let old = prior.and_then(|key| inventory.get(key, side)).unwrap_or(&empty);
        let new = current.and_then(|key| inventory.get(key, side)).unwrap_or(&empty);
        Ok(Self {
            asset, prior, current, side, coverage: ChangeWindow::compare(old, new, range),
        })
    }
}

