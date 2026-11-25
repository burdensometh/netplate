use super::{Archive, Registry};
use crate::adjacency::{Located, Observation, Position};
use crate::encoding::{Block, Kind, Lookup};
use crate::portspan::{PortClass, PortDirection, PortRange};
use crate::dictionary::NodeKey;
use crate::Result;
use std::io::{Read, Seek};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeclarationStatus {
    Usable,
    Reserved,
    Outside,
    Missing,
}

impl DeclarationStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Usable => "usable",
            Self::Reserved => "reserved",
            Self::Outside => "outside",
            Self::Missing => "missing",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeclarationWitness {
    pub origin: NodeKey,
    pub port: u16,
    pub state: DeclarationStatus,
    pub position: Position,
}

fn classify(registry: &Registry, point: crate::adjacency::Terminal, direction: PortDirection) -> DeclarationStatus {
    match registry.inventory.get(point.node, direction) {
        None => DeclarationStatus::Missing,
        Some(inventory) => match inventory.classify(point.port) {
            None => DeclarationStatus::Outside,
            Some(PortClass::Reserved) => DeclarationStatus::Reserved,
            Some(_) => DeclarationStatus::Usable,
        },
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeclarationReport {
    pub verified: u64,
    pub inspected: u64,
    pub source_faults: Vec<DeclarationWitness>,
    pub target_faults: Vec<DeclarationWitness>,
}

impl DeclarationReport {
    pub fn inspect<R: Read + Seek>(archive: &mut Archive<R>, key: NodeKey, window: PortRange) -> Result<Self> {
        let registry = archive.registries()?;
        registry.dictionaries.node(key)?;
        let mut report = Self { verified: 0, inspected: 0, source_faults: Vec::new(), target_faults: Vec::new() };
        for entry in archive.directory().select(Lookup::nodes(Kind::Observations, key, window)) {
            let Block::Observations(page) = archive.read(entry)? else {
                unreachable!("selected observation frames");
            };
            for row in page.rows.iter().filter(|row| window.contains(row.value.from.port)) {
                report.inspect_row(&registry, row);
            }
        }
        Ok(report)
    }

    fn inspect_row(&mut self, registry: &Registry, row: &Located<Observation>) {
        self.inspected += 1;
        let source = classify(registry, row.value.from, PortDirection::Outgoing);
        if source != DeclarationStatus::Usable {
            self.source_faults.push(DeclarationWitness {
                origin: row.value.from.node, port: row.value.from.port, state: source, position: row.position,
            });
        }
        let target = classify(registry, row.value.to, PortDirection::Incoming);
        if target != DeclarationStatus::Usable {
            self.target_faults.push(DeclarationWitness {
                origin: row.value.to.node, port: row.value.to.port, state: target, position: row.position,
            });
        }
        if source == DeclarationStatus::Usable && target == DeclarationStatus::Usable {
            self.verified += 1;
        }
    }
}

