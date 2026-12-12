use super::{locate_witness, RowWitness};
use crate::adjacency::Observation;
use crate::encoding::{ArchiveIdentity, MigrationTable, PositionPair};
use crate::reader::Archive;
use crate::{NetError, Result};
use std::collections::BTreeSet;
use std::io::{Read, Seek};

/// One delivered row of the correspondence: both coordinates and the value,
/// so a reviewer can read the mapping without opening either archive.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MappingRow {
    pub pair: PositionPair,
    pub value: Observation,
}

/// The standalone, shipped form of the migration correspondence.
///
/// It names both archive versions by serial and terminal directory fingerprint,
/// so a correspondence from one migration can never be paired with a different
/// version of the migrated file.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationEvidence {
    pub source: ArchiveIdentity,
    pub target: ArchiveIdentity,
    pub rows: Vec<MappingRow>,
}

impl MigrationEvidence {
    /// Build evidence covering every observation in `archive`, resolved through
    /// `map`. The map must name every target observation and every target
    /// coordinate it names must resolve to the recorded value; a partial map is
    /// rejected rather than delivered as if it were complete.
    pub fn build<R: Read + Seek>(archive: &mut Archive<R>, map: &MigrationTable) -> Result<Self> {
        let target = ArchiveIdentity::new(archive.header().serial, archive.footer().directory_sum);
        if target.serial != map.target_serial {
            return Err(NetError::invalid(format!(
                "migration map names target serial {} but this archive is {}",
                map.target_serial, target.serial
            )));
        }
        let target_rows = archive.observations(Default::default())?;
        if map.pairs.len() != target_rows.len() {
            return Err(NetError::invalid(format!(
                "migration map has {} rows for {} target observations",
                map.pairs.len(), target_rows.len()
            )));
        }
        let mut rows = Vec::with_capacity(map.pairs.len());
        for pair in &map.pairs {
            let witness = locate_witness(archive, pair.target)?;
            rows.push(MappingRow { pair: *pair, value: witness.value });
        }
        Ok(Self { source: map.source, target, rows })
    }

    pub fn pairs(&self) -> impl Iterator<Item = PositionPair> + '_ {
        self.rows.iter().map(|row| row.pair)
    }

    /// Check this evidence against a concrete source/target pair: the source
    /// must be the archive the map was built from, the target must be the
    /// archive on hand, every source row must resolve to its recorded target,
    /// and both sides must carry the same observation at each coordinate.
    pub fn verify<S: Read + Seek, T: Read + Seek>(
        &self,
        source: &mut Archive<S>,
        target: &mut Archive<T>,
    ) -> Result<()> {
        if self.source != ArchiveIdentity::new(source.header().serial, source.footer().directory_sum) {
            return Err(NetError::invalid("migration evidence belongs to a different source archive version"));
        }
        if self.target != ArchiveIdentity::new(target.header().serial, target.footer().directory_sum) {
            return Err(NetError::invalid("migration evidence belongs to a different target archive version"));
        }
        let source_rows = source.observations(Default::default())?;
        let target_rows = target.observations(Default::default())?;
        if self.rows.len() != source_rows.len() || source_rows.len() != target_rows.len() {
            return Err(NetError::invalid(format!(
                "migration evidence has {} rows for {} source and {} target observations",
                self.rows.len(), source_rows.len(), target_rows.len()
            )));
        }
        let source_positions: BTreeSet<_> = source_rows.iter().map(|row| row.position).collect();
        let target_positions: BTreeSet<_> = target_rows.iter().map(|row| row.position).collect();
        let mut seen_source = BTreeSet::new();
        let mut seen_target = BTreeSet::new();
        for row in &self.rows {
            if !seen_source.insert(row.pair.source) {
                return Err(NetError::invalid(format!("migration evidence repeats source {}", row.pair.source)));
            }
            if !seen_target.insert(row.pair.target) {
                return Err(NetError::invalid(format!("migration evidence repeats target {}", row.pair.target)));
            }
            let old: RowWitness = locate_witness(source, row.pair.source)?;
            let new: RowWitness = locate_witness(target, row.pair.target)?;
            if old.value != row.value || new.value != row.value {
                return Err(NetError::invalid(format!(
                    "migration evidence at {} / {} disagrees with the archives",
                    row.pair.source, row.pair.target
                )));
            }
        }
        if let Some(missing) = source_positions.difference(&seen_source).next() {
            return Err(NetError::invalid(format!("migration evidence leaves source {missing} unmapped")));
        }
        if let Some(missing) = target_positions.difference(&seen_target).next() {
            return Err(NetError::invalid(format!("migration evidence leaves target {missing} unmapped")));
        }
        Ok(())
    }
}
