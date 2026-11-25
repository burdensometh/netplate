use super::{locate_witness, BlockWitness, RowWitness};
use crate::adjacency::{LinkKey, Position};
use crate::dictionary::NodeKey;
use crate::reader::{Archive, Registry};
use crate::{NetError, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WitnessFault {
    WrongArchive,
    WrongSource,
    WrongTarget,
    ReporterMismatch,
    MetricMismatch,
    MissingCoordinate,
    RepeatedCoordinate,
}

impl WitnessFault {
    pub fn label(self) -> &'static str {
        match self {
            Self::WrongArchive => "wrong-archive",
            Self::WrongSource => "wrong-source",
            Self::WrongTarget => "wrong-target",
            Self::ReporterMismatch => "reporter-mismatch",
            Self::MetricMismatch => "metric-mismatch",
            Self::MissingCoordinate => "missing-coordinate",
            Self::RepeatedCoordinate => "repeated-coordinate",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RowClaim {
    pub serial: u64,
    pub directory: u64,
    pub position: Position,
    pub link: LinkKey,
    pub reporter: Option<u32>,
    pub cost: Option<Option<u64>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WitnessAudit {
    pub claim: RowClaim,
    pub row: Option<RowWitness>,
    pub defects: Vec<WitnessFault>,
}

impl WitnessAudit {
    pub fn valid(&self) -> bool {
        self.defects.is_empty() && self.row.is_some()
    }

    fn verify<R: Read + Seek>(archive: &mut Archive<R>, claim: RowClaim, duplicate: bool) -> Self {
        let mut audit = Self { claim, row: None, defects: Vec::new() };
        if duplicate {
            audit.defects.push(WitnessFault::RepeatedCoordinate);
        }
        if archive.header().serial != claim.serial || archive.footer().directory_sum != claim.directory {
            audit.defects.push(WitnessFault::WrongArchive);
            return audit;
        }
        let Ok(row) = locate_witness(archive, claim.position) else {
            audit.defects.push(WitnessFault::MissingCoordinate);
            return audit;
        };
        if row.value.from != claim.link.from {
            audit.defects.push(WitnessFault::WrongSource);
        }
        if row.value.to != claim.link.to {
            audit.defects.push(WitnessFault::WrongTarget);
        }
        if claim.reporter.is_some_and(|want| want != row.value.reporter) {
            audit.defects.push(WitnessFault::ReporterMismatch);
        }
        if claim.cost.is_some_and(|want| want != row.value.cost) {
            audit.defects.push(WitnessFault::MetricMismatch);
        }
        audit.row = Some(row);
        audit
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Review {
    pub results: Vec<WitnessAudit>,
    pub frames: BTreeMap<u32, BlockWitness>,
}

impl Review {
    pub fn verify<R: Read + Seek>(archive: &mut Archive<R>, claims: impl IntoIterator<Item = RowClaim>) -> Self {
        let mut seen = BTreeSet::new();
        let mut frames = BTreeMap::new();
        let mut results = Vec::new();
        for claim in claims {
            let duplicate = !seen.insert((claim.serial, claim.directory, claim.position));
            let audit = WitnessAudit::verify(archive, claim, duplicate);
            if let Some(record) = &audit.row {
                frames.insert(record.position.block, record.frame);
            }
            results.push(audit);
        }
        Self { results, frames }
    }

    pub fn invalid_count(&self) -> usize {
        self.results.iter().filter(|result| !result.valid()).count()
    }

    pub fn contiguous_path(&self, start: NodeKey, finish: NodeKey) -> Result<Option<u128>> {
        let mut total = Some(0_u128);
        let mut current = start;
        for row in &self.results {
            if !row.valid() {
                return Err(NetError::invalid(format!("unconfirmed witness at {}", row.claim.position)));
            }
            let row = row.row.as_ref().expect("verified evidence has row");
            if row.value.from.node != current {
                return Err(NetError::invalid(format!("path leaves wrong node at {}", row.position)));
            }
            current = row.value.to.node;
            total = total.zip(row.value.cost).map(|(sum, cost)| sum + u128::from(cost));
        }
        if current != finish {
            return Err(NetError::invalid(format!("path ends at {current}, expected {finish}")));
        }
        Ok(total)
    }

    pub fn assets(&self, registry: &Registry) -> Result<BTreeSet<u64>> {
        let mut assets = BTreeSet::new();
        for row in self.results.iter().filter(|result| result.valid()).filter_map(|result| result.row.as_ref()) {
            assets.insert(registry.dictionaries.node(row.value.from.node)?.asset);
            assets.insert(registry.dictionaries.node(row.value.to.node)?.asset);
        }
        Ok(assets)
    }
}

