//! Persistent per-epoch reverse index for incoming observation queries.
//!
//! Observation frames are stored once, grouped and ordered by their source
//! terminal (the frame owner). The directory's port extent therefore describes
//! the *source* side and cannot prune a query on a node's ingress port. This
//! frame records, for every observation row in an epoch and in physical
//! order, the incoming coordinate `(target symbol, target port)` together with
//! the row's original witness coordinates `(block, absolute offset, slot)`
//! and the absolute source port needed to decode a V2 row out of delta order.
use super::wire::{Pack, Unpack};
use crate::Result;

const MAX_RECORDS: usize = 500_000;

/// One reverse-index entry. Entries are stored in the same physical order as
/// the observation rows they describe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReverseRecord {
    pub target_symbol: u32,
    pub target_port: u16,
    pub source_port: u16,
    pub block: u32,
    pub offset: u64,
    pub slot: u32,
}

/// The reverse index for one epoch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReverseIndexPage {
    pub epoch: u32,
    pub records: Vec<ReverseRecord>,
}

impl ReverseIndexPage {
    pub fn encode(&self) -> Vec<u8> {
        let mut output = Pack::default();
        output.var(u64::from(self.epoch));
        output.var(self.records.len() as u64);
        for record in &self.records {
            output.var(u64::from(record.target_symbol));
            output.u16(record.target_port);
            output.u16(record.source_port);
            output.var(u64::from(record.block));
            output.var(record.offset);
            output.var(u64::from(record.slot));
        }
        output.take()
    }

    pub fn decode(bytes: &[u8], origin: u64) -> Result<Self> {
        let mut input = Unpack::new(bytes, origin);
        let page = Self::read(&mut input)?;
        input.finish()?;
        Ok(page)
    }

    pub(super) fn read(input: &mut Unpack<'_>) -> Result<Self> {
        let epoch = input.v32()?;
        // Every record needs at least one varint and four fixed bytes.
        let count = input.limited_count(MAX_RECORDS, 7)?;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            let target_symbol = input.v32()?;
            let target_port = input.u16()?;
            let source_port = input.u16()?;
            let block = input.v32()?;
            let offset = input.var()?;
            let slot = input.v32()?;
            if target_symbol == 0 {
                return Err(input.error("reverse index contains a zero target symbol"));
            }
            records.push(ReverseRecord {
                target_symbol,
                target_port,
                source_port,
                block,
                offset,
                slot,
            });
        }
        Ok(Self { epoch, records })
    }
}
