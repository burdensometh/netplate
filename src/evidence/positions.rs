use crate::adjacency::{Observation, Position};
use crate::encoding::{Block, Entry, Fingerprint};
use crate::reader::Archive;
use crate::{NetError, Result};
use std::io::{Read, Seek};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RowWitness {
    pub position: Position,
    pub value: Observation,
    pub frame: BlockWitness,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockWitness {
    pub entry: Entry,
    pub archive_serial: u64,
    pub directory_sum: u64,
}

impl BlockWitness {
    pub fn of<R: Read + Seek>(archive: &Archive<R>, index: u32) -> Result<Self> {
        let entry = archive.directory().get(index).ok_or_else(|| NetError::Missing(format!("block {index}")))?;
        Ok(Self {
            entry,
            archive_serial: archive.header().serial,
            directory_sum: archive.footer().directory_sum,
        })
    }
}

pub fn locate_witness<R: Read + Seek>(archive: &mut Archive<R>, position: Position) -> Result<RowWitness> {
    let frame = BlockWitness::of(archive, position.block)?;
    let Block::Observations(page) = archive.read(frame.entry)? else {
        return Err(NetError::invalid("position does not refer to an observation frame"));
    };
    let row = page.rows.into_iter().nth(position.slot as usize)
        .ok_or_else(|| NetError::Missing(format!("slot {}", position.slot)))?;
    if row.position != position {
        return Err(NetError::invalid(format!("coordinate disagrees with row position {}", row.position)));
    }
    Ok(RowWitness { position, value: row.value, frame })
}

pub fn fingerprint_evidence(rows: impl IntoIterator<Item = RowWitness>) -> u64 {
    let mut sum = Fingerprint::default();
    for row in rows {
        let value = row.value;
        for part in [
            row.frame.archive_serial,
            row.frame.directory_sum,
            u64::from(row.position.block),
            row.position.offset,
            u64::from(row.position.slot),
            u64::from(value.from.node.epoch),
            u64::from(value.from.node.symbol),
            u64::from(value.from.port),
            u64::from(value.to.node.symbol),
            u64::from(value.to.port),
            u64::from(value.reporter),
            value.sequence,
            u64::from(value.capacity),
            u64::from(value.cost.is_some()),
            value.cost.unwrap_or(0),
        ] {
            sum.update(&part.to_le_bytes());
        }
    }
    sum.finish()
}

