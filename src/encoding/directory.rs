use super::frame::{Kind, FRAME_HEADER_LEN, HEADER_LEN, MAX_PAYLOAD};
use super::wire::{Pack, Unpack};
use crate::dictionary::NodeKey;
use crate::portspan::PortRange;
use crate::{NetError, Result};
use std::collections::BTreeMap;

const ENTRY_LIMIT: usize = 400_000;
const ENTRY_SIZE: usize = 38;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub index: u32,
    pub kind: Kind,
    pub epoch: u32,
    pub owner: u32,
    pub offset: u64,
    pub length: u32,
    pub count: u32,
    pub ports: Option<PortRange>,
    pub sum: u64,
}

impl Entry {
    pub fn node(self) -> NodeKey {
        NodeKey::new(self.epoch, self.owner)
    }

    pub fn end(self) -> Option<u64> {
        self.offset.checked_add(u64::from(self.length))
    }

    pub fn intersects(self, range: PortRange) -> bool {
        self.ports.is_none_or(|ports| ports.intersection(range).is_some())
    }

    fn encode(self, out: &mut Pack) {
        out.u8(self.kind.code());
        out.u8(u8::from(self.ports.is_some()));
        out.u32(self.epoch);
        out.u32(self.owner);
        out.u64(self.offset);
        out.u32(self.length);
        out.u32(self.count);
        let ports = self.ports.unwrap_or(PortRange::singleton(0));
        out.u16(ports.first());
        out.u16(ports.last());
        out.u64(self.sum);
    }

    fn decode(index: u32, input: &mut Unpack<'_>) -> Result<Self> {
        let kind = Kind::decode(input.u8()?, input.position() - 1)?;
        let range_flag = input.u8()?;
        let epoch = input.u32()?;
        let owner = input.u32()?;
        let offset = input.u64()?;
        let length = input.u32()?;
        let count = input.u32()?;
        let first = input.u16()?;
        let last = input.u16()?;
        let sum = input.u64()?;
        let ports = match range_flag {
            0 if first == 0 && last == 0 => None,
            1 => Some(PortRange::new(first, last)?),
            _ => return Err(input.error("invalid directory port marker")),
        };
        Ok(Self { index, kind, epoch, owner, offset, length, count, ports, sum })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Lookup {
    pub kind: Option<Kind>,
    pub epoch: Option<u32>,
    pub owner: Option<u32>,
    pub window: Option<PortRange>,
}

impl Lookup {
    pub fn nodes(kind: Kind, owner: NodeKey, window: PortRange) -> Self {
        Self { kind: Some(kind), epoch: Some(owner.epoch), owner: Some(owner.symbol), window: Some(window) }
    }

    pub fn matches(self, entry: Entry) -> bool {
        self.kind.is_none_or(|kind| kind == entry.kind)
            && self.epoch.is_none_or(|epoch| epoch == entry.epoch)
            && self.owner.is_none_or(|owner| owner == entry.owner)
            && self.window.is_none_or(|window| entry.intersects(window))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Directory {
    entries: Vec<Entry>,
    owners: BTreeMap<(Kind, u32, u32), Vec<usize>>,
}

impl Directory {
    pub fn new(entries: Vec<Entry>, stop: u64) -> Result<Self> {
        let mut owners = BTreeMap::<_, Vec<_>>::new();
        let mut offset = HEADER_LEN as u64;
        if entries.len() > ENTRY_LIMIT {
            return Err(NetError::Limit("too many archive frames".into()));
        }
        for (index, entry) in entries.iter().enumerate() {
            if entry.index as usize != index || entry.offset != offset {
                return Err(NetError::format(entry.offset, "noncontiguous or unordered directory entry"));
            }
            if (entry.length as usize) < FRAME_HEADER_LEN || entry.length as usize > FRAME_HEADER_LEN + MAX_PAYLOAD {
                return Err(NetError::format(offset, "invalid directory entry length"));
            }
            let valid = match entry.kind {
                Kind::Directory => false,
                Kind::Reporters => entry.epoch == 0 && entry.owner == 0 && entry.ports.is_none(),
                Kind::Dictionary => entry.epoch > 0 && entry.owner == 0 && entry.ports.is_none() && entry.count > 0,
                Kind::ReverseIndex => entry.epoch > 0 && entry.owner == 0 && entry.ports.is_none() && entry.count > 0,
                _ => entry.epoch > 0 && entry.owner > 0 && entry.ports.is_some() && entry.count > 0,
            };
            if !valid {
                return Err(NetError::format(offset, "directory key disagrees with frame kind"));
            }
            offset = entry.end().ok_or_else(|| NetError::format(offset, "overflowing frame extent"))?;
            owners.entry((entry.kind, entry.epoch, entry.owner)).or_default().push(index);
        }
        if offset != stop {
            return Err(NetError::format(offset, "directory does not cover published frames"));
        }
        for ((kind, _, _), indexes) in &owners {
            if matches!(kind, Kind::Dictionary | Kind::Reporters) && indexes.len() > 1 {
                return Err(NetError::format(stop, "duplicate archive registry frame"));
            }
            if *kind == Kind::ReverseIndex && indexes.len() > 1 {
                return Err(NetError::format(stop, "duplicate reverse index frame for epoch"));
            }
        }
        Ok(Self { entries, owners })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, index: u32) -> Option<Entry> {
        self.entries.get(index as usize).copied()
    }

    pub fn at_offset(&self, offset: u64) -> Option<Entry> {
        let index = self.entries.partition_point(|entry| entry.offset <= offset).checked_sub(1)?;
        let entry = self.entries[index];
        (offset < entry.end()?).then_some(entry)
    }

    pub fn select(&self, lookup: Lookup) -> Vec<Entry> {
        if let (Some(kind), Some(epoch), Some(owner)) = (lookup.kind, lookup.epoch, lookup.owner) {
            return self.owners.get(&(kind, epoch, owner)).into_iter().flatten()
                .map(|index| self.entries[*index]).filter(|entry| lookup.matches(*entry)).collect();
        }
        self.entries.iter().copied().filter(|entry| lookup.matches(*entry)).collect()
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut output = Pack::default();
        output.var(self.entries.len() as u64);
        for entry in &self.entries {
            entry.encode(&mut output);
        }
        output.take()
    }

    pub fn decode(bytes: &[u8], offset: u64, directory_offset: u64) -> Result<Self> {
        let mut input = Unpack::new(bytes, offset);
        let count = input.limited_count(ENTRY_LIMIT, ENTRY_SIZE)?;
        let mut entries = Vec::with_capacity(count);
        for index in 0..count {
            entries.push(Entry::decode(index as u32, &mut input)?);
        }
        input.finish()?;
        Self::new(entries, directory_offset)
    }
}

