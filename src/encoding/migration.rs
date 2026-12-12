use super::wire::{Pack, Unpack};
use crate::adjacency::{Located, Observation, Position};
use crate::{NetError, Result};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PAIRS: usize = 500_000;

/// The serial and terminal directory fingerprint that identify one published
/// archive. Two archives with the same identity share a physical layout, so a
/// coordinate from one is meaningful in the other.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveIdentity {
    pub serial: u64,
    pub directory: u64,
}

impl ArchiveIdentity {
    pub fn new(serial: u64, directory: u64) -> Self {
        Self { serial, directory }
    }
}

/// One directed observation traced from its coordinate in the source archive to
/// its coordinate in the migrated archive.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PositionPair {
    pub source: Position,
    pub target: Position,
}

/// Everything that makes two re-sent observations equal except their
/// coordinate. Keying on the whole `Observation` keeps a missing measurement
/// (`None`) distinct from a measured zero (`Some(0)`).
fn group(rows: &[Located<Observation>]) -> BTreeMap<Observation, Vec<Position>> {
    let mut grouped = BTreeMap::<Observation, Vec<Position>>::new();
    for row in rows {
        grouped.entry(row.value.clone()).or_default().push(row.position);
    }
    for positions in grouped.values_mut() {
        positions.sort_unstable();
    }
    grouped
}

fn describe(value: &Observation) -> String {
    let cost = value.cost.map_or_else(|| "missing".to_string(), |cost| cost.to_string());
    format!("{} -> {} reporter {} sequence {} capacity {} cost {cost}",
        value.from, value.to, value.reporter, value.sequence, value.capacity)
}

/// The row-by-row correspondence between two physical layouts of the same
/// logical inventory.
///
/// Rows are paired by occurrence, not by value. Two observations may carry
/// identical values (re-sent records, or the same signal from several
/// reporters) and still occupy different coordinates; every source coordinate
/// is paired with exactly one distinct target coordinate and vice versa.
/// Matching duplicates in position order is what lets re-sent records be
/// resolved one by one instead of collapsing into a set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationTable {
    /// Identity of the archive whose coordinates appear as `PositionPair::source`.
    pub source: ArchiveIdentity,
    /// Serial of the archive that carries this table. The directory fingerprint
    /// cannot be stored here because the table itself contributes to it.
    pub target_serial: u64,
    pub pairs: Vec<PositionPair>,
}

impl MigrationTable {
    /// Pair every source row with one target row. Identity covers the whole
    /// observation, including the optional cost, so a missing measurement
    /// (`None`) and a measured zero (`Some(0)`) never collapse into each other.
    pub fn build(
        source: ArchiveIdentity,
        target_serial: u64,
        before: &[Located<Observation>],
        after: &[Located<Observation>],
    ) -> Result<Self> {
        if source.serial == 0 || target_serial == 0 {
            return Err(NetError::invalid("migration needs nonzero source and target serials"));
        }
        if before.len() != after.len() {
            return Err(NetError::invalid(format!(
                "migration source has {} observations but target has {}",
                before.len(), after.len()
            )));
        }
        let old = group(before);
        let new = group(after);
        if old.len() != new.len() {
            return Err(NetError::invalid(format!(
                "migration source has {} distinct observations but target has {}",
                old.len(), new.len()
            )));
        }
        let mut pairs = Vec::with_capacity(before.len());
        for (value, olds) in &old {
            let news = new.get(value).ok_or_else(|| NetError::invalid(
                "migration source and target do not carry the same observation values",
            ))?;
            if olds.len() != news.len() {
                return Err(NetError::invalid(format!(
                    "migration has {} copies of {} but target has {}",
                    olds.len(), describe(value), news.len()
                )));
            }
            for (from, to) in olds.iter().zip(news) {
                pairs.push(PositionPair { source: *from, target: *to });
            }
        }
        pairs.sort_unstable();
        Ok(Self { source, target_serial, pairs })
    }

    pub fn target_of(&self, source: Position) -> Option<Position> {
        self.pairs.binary_search_by_key(&source, |pair| pair.source).ok().map(|index| self.pairs[index].target)
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut output = Pack::default();
        write_table(&mut output, self);
        output.take()
    }

    pub fn decode(bytes: &[u8], origin: u64) -> Result<Self> {
        let mut input = Unpack::new(bytes, origin);
        let table = read_table(&mut input)?;
        input.finish()?;
        Ok(table)
    }
}

pub(super) fn write_table(output: &mut Pack, table: &MigrationTable) {
    output.u64(table.source.serial);
    output.u64(table.source.directory);
    output.u64(table.target_serial);
    output.var(table.pairs.len() as u64);
    for pair in &table.pairs {
        output.var(u64::from(pair.source.block));
        output.var(pair.source.offset);
        output.var(u64::from(pair.source.slot));
        output.var(u64::from(pair.target.block));
        output.var(pair.target.offset);
        output.var(u64::from(pair.target.slot));
    }
}

pub(super) fn read_table(input: &mut Unpack<'_>) -> Result<MigrationTable> {
    let origin = input.position();
    let serial = input.u64()?;
    let directory = input.u64()?;
    let target_serial = input.u64()?;
    if serial == 0 || target_serial == 0 {
        return Err(NetError::format(origin, "migration table has a zero archive serial"));
    }
    let count = input.limited_count(MAX_PAIRS, 6)?;
    let mut pairs = Vec::with_capacity(count);
    let mut sources = BTreeSet::new();
    let mut targets = BTreeSet::new();
    for _ in 0..count {
        let source = Position { block: input.v32()?, offset: input.var()?, slot: input.v32()? };
        let target = Position { block: input.v32()?, offset: input.var()?, slot: input.v32()? };
        if !sources.insert(source) {
            return Err(input.error(format!("migration repeats source coordinate {source}")));
        }
        if !targets.insert(target) {
            return Err(input.error(format!("migration repeats target coordinate {target}")));
        }
        pairs.push(PositionPair { source, target });
    }
    let mut ordered = pairs.clone();
    ordered.sort_unstable();
    if ordered != pairs {
        return Err(NetError::format(origin, "migration pairs are not ordered by source coordinate"));
    }
    Ok(MigrationTable { source: ArchiveIdentity::new(serial, directory), target_serial, pairs })
}
