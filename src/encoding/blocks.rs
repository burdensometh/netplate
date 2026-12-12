use super::frame::{Kind, Version};
use super::migration::{read_table, write_table, MigrationTable};
use super::wire::{Pack, Unpack};
use crate::adjacency::{Gap, GapReason, Located, Observation, Position, Reporter, Reporters, Terminal};
use crate::dictionary::{Dictionary, Node, NodeKey, NodeRole};
use crate::portspan::{Inventory, PortClass, PortDeclaration, PortDirection, PortRange};
use crate::{NetError, Result};

const MAX_ROWS: usize = 500_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservationPage {
    pub owner: NodeKey,
    pub rows: Vec<Located<Observation>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockDescription {
    pub kind: Kind,
    pub key: NodeKey,
    pub count: u32,
    pub ports: Option<PortRange>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Block {
    Dictionary(Dictionary),
    Reporters(Reporters),
    Inventory { owner: NodeKey, direction: PortDirection, inventory: Inventory },
    Observations(ObservationPage),
    Gaps { owner: NodeKey, rows: Vec<Gap> },
    Migration(MigrationTable),
}

fn key(input: &mut Unpack<'_>) -> Result<NodeKey> {
    Ok(NodeKey::new(input.v32()?, input.v32()?))
}

fn write_key(output: &mut Pack, value: NodeKey) {
    output.var(u64::from(value.epoch));
    output.var(u64::from(value.symbol));
}

fn range(input: &mut Unpack<'_>) -> Result<PortRange> {
    PortRange::new(input.u16()?, input.u16()?)
}

fn write_range(output: &mut Pack, value: PortRange) {
    output.u16(value.first());
    output.u16(value.last());
}

fn extent(values: impl IntoIterator<Item = PortRange>) -> Option<PortRange> {
    let mut iter = values.into_iter();
    let initial = iter.next()?;
    let (first, last) = iter.fold((initial.first(), initial.last()), |(first, last), item| {
        (first.min(item.first()), last.max(item.last()))
    });
    PortRange::new(first, last).ok()
}

fn count(len: usize) -> Result<u32> {
    if len > MAX_ROWS {
        return Err(NetError::Limit("frame row count exceeds maximum".into()));
    }
    Ok(len as u32)
}

impl Block {
    pub fn describe(&self) -> Result<BlockDescription> {
        let (kind, key, len, ports) = match self {
            Self::Dictionary(dictionary) => {
                (Kind::Dictionary, NodeKey::new(dictionary.epoch(), 0), dictionary.len(), None)
            }
            Self::Reporters(reporters) => (Kind::Reporters, NodeKey::new(0, 0), reporters.len(), None),
            Self::Inventory { owner, inventory, .. } => (
                Kind::Inventory, *owner, inventory.entries().len(),
                extent(inventory.entries().iter().map(|entry| entry.range)),
            ),
            Self::Observations(page) => (
                Kind::Observations, page.owner, page.rows.len(),
                extent(page.rows.iter().map(|row| PortRange::singleton(row.value.from.port))),
            ),
            Self::Gaps { owner, rows } => (
                Kind::Gaps, *owner, rows.len(), extent(rows.iter().map(|gap| gap.ports)),
            ),
            Self::Migration(table) => (
                Kind::Migration, NodeKey::new(0, 0), table.pairs.len(), None,
            ),
        };
        if kind != Kind::Reporters && kind != Kind::Migration && len == 0 {
            return Err(NetError::invalid(format!("empty {}", kind.label())));
        }
        Ok(BlockDescription { kind, key, count: count(len)?, ports })
    }

    pub fn encode(&self, version: Version) -> Result<Vec<u8>> {
        self.describe()?;
        let mut output = Pack::default();
        match self {
            Self::Dictionary(dictionary) => write_dictionary(&mut output, dictionary),
            Self::Reporters(reporters) => write_reporters(&mut output, reporters),
            Self::Inventory { owner, direction, inventory } => {
                write_inventory(&mut output, *owner, *direction, inventory, version)
            }
            Self::Observations(page) => write_observations(&mut output, page, version)?,
            Self::Gaps { owner, rows } => {
                write_key(&mut output, *owner);
                output.var(rows.len() as u64);
                for gap in rows {
                    if gap.owner != *owner {
                        return Err(NetError::invalid("gap owner mismatch"));
                    }
                    write_range(&mut output, gap.ports);
                    output.u8(gap.reason.code());
                }
            }
            Self::Migration(table) => write_table(&mut output, table),
        }
        Ok(output.take())
    }

    pub fn decode(kind: Kind, version: Version, index: u32, bytes: &[u8], origin: u64) -> Result<Self> {
        let mut input = Unpack::new(bytes, origin);
        let block = match kind {
            Kind::Dictionary => Self::Dictionary(read_dictionary(&mut input)?),
            Kind::Reporters => Self::Reporters(read_reporters(&mut input)?),
            Kind::Inventory => read_inventory(&mut input, version)?,
            Kind::Observations => Self::Observations(read_observations(&mut input, version, index)?),
            Kind::Gaps => {
                let owner = key(&mut input)?;
                let count = input.limited_count(MAX_ROWS, 5)?;
                let mut rows = Vec::with_capacity(count);
                for _ in 0..count {
                    rows.push(Gap { owner, ports: range(&mut input)?, reason: GapReason::from_code(input.u8()?)? });
                }
                Self::Gaps { owner, rows }
            }
            Kind::Migration => Self::Migration(read_table(&mut input)?),
            Kind::Directory => return Err(NetError::format(origin, "expected ordinary frame")),
        };
        input.finish()?;
        block.describe()?;
        Ok(block)
    }
}

fn write_dictionary(output: &mut Pack, dictionary: &Dictionary) {
    output.var(u64::from(dictionary.epoch()));
    output.var(dictionary.len() as u64);
    for node in dictionary.nodes() {
        output.var(u64::from(node.symbol));
        output.var(node.asset);
        output.text(&node.realm);
        output.text(&node.name);
        output.u8(node.role.code());
    }
}

fn read_dictionary(input: &mut Unpack<'_>) -> Result<Dictionary> {
    let epoch = input.v32()?;
    let count = input.limited_count(MAX_ROWS, 5)?;
    let mut nodes = Vec::with_capacity(count);
    for _ in 0..count {
        nodes.push(Node::new(
            input.v32()?, input.var()?, input.string()?, input.string()?, NodeRole::from_code(input.u8()?)?
        )?);
    }
    Dictionary::new(epoch, nodes)
}

fn write_reporters(output: &mut Pack, reporters: &Reporters) {
    output.var(reporters.len() as u64);
    for entry in reporters.entries() {
        output.var(u64::from(entry.id));
        output.text(&entry.realm);
        output.text(&entry.label);
        output.u8(entry.grade);
    }
}

fn read_reporters(input: &mut Unpack<'_>) -> Result<Reporters> {
    let count = input.limited_count(MAX_ROWS, 4)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(Reporter::new(input.v32()?, input.string()?, input.string()?, input.u8()?)?);
    }
    Reporters::new(entries)
}

fn write_inventory(output: &mut Pack, owner: NodeKey, direction: PortDirection, book: &Inventory, version: Version) {
    write_key(output, owner);
    output.u8(direction.code());
    output.var(book.entries().len() as u64);
    for declaration in book.entries() {
        match version {
            Version::V1 => write_range(output, declaration.range),
            Version::V2 => {
                output.var(u64::from(declaration.range.first()));
                output.var(u64::from(declaration.range.width() - 1));
            }
        }
        output.u8(declaration.class.code());
    }
}

fn read_inventory(input: &mut Unpack<'_>, version: Version) -> Result<Block> {
    let owner = key(input)?;
    let direction = PortDirection::from_code(input.u8()?)?;
    let count = input.limited_count(MAX_ROWS, 3)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let range = match version {
            Version::V1 => range(input)?,
            Version::V2 => {
                let first = input.v16()?;
                let width_minus_one = input.v16()?;
                let last = first.checked_add(width_minus_one)
                    .ok_or_else(|| input.error("inventory range exceeds maximum port"))?;
                PortRange::new(first, last)?
            }
        };
        entries.push(PortDeclaration { range, class: PortClass::from_code(input.u8()?)? });
    }
    Ok(Block::Inventory { owner, direction, inventory: Inventory::new(entries)? })
}

fn write_observations(output: &mut Pack, page: &ObservationPage, version: Version) -> Result<()> {
    write_key(output, page.owner);
    output.var(page.rows.len() as u64);
    let mut last_out = 0;
    for located in &page.rows {
        let row = &located.value;
        row.validate()?;
        if row.from.node != page.owner {
            return Err(NetError::invalid("observation owner mismatch"));
        }
        match version {
            Version::V1 => {
                output.u16(row.from.port);
                output.u32(row.to.node.symbol);
                output.u16(row.to.port);
                output.u32(row.reporter);
                output.u64(row.sequence);
                output.u32(row.capacity);
            }
            Version::V2 => {
                let delta = row.from.port.checked_sub(last_out)
                    .ok_or_else(|| NetError::invalid("observation ports must ascend within frame"))?;
                output.var(u64::from(delta));
                output.var(u64::from(row.to.node.symbol));
                output.var(u64::from(row.to.port));
                output.var(u64::from(row.reporter));
                output.var(row.sequence);
                output.var(u64::from(row.capacity));
            }
        }
        output.u8(u8::from(row.cost.is_some()));
        if let Some(cost) = row.cost {
            match version {
                Version::V1 => output.u64(cost),
                Version::V2 => output.var(cost),
            }
        }
        last_out = row.from.port;
    }
    Ok(())
}

fn read_observations(input: &mut Unpack<'_>, version: Version, index: u32) -> Result<ObservationPage> {
    let owner = key(input)?;
    let count = input.limited_count(MAX_ROWS, 7)?;
    let mut rows = Vec::with_capacity(count);
    let mut last_out = 0_u16;
    for slot in 0..count {
        let offset = input.position();
        let (out, node, port, reporter, sequence, capacity) = match version {
            Version::V1 => (input.u16()?, input.u32()?, input.u16()?, input.u32()?, input.u64()?, input.u32()?),
            Version::V2 => {
                let out = last_out.checked_add(input.v16()?)
                    .ok_or_else(|| input.error("port delta exceeds 16 bits"))?;
                (out, input.v32()?, input.v16()?, input.v32()?, input.var()?, input.v32()?)
            }
        };
        let cost = match input.u8()? {
            0 => None,
            1 => Some(match version {
                Version::V1 => input.u64()?,
                Version::V2 => input.var()?,
            }),
            _ => return Err(input.error("invalid metric marker")),
        };
        let value = Observation {
            from: Terminal::new(owner, out),
            to: Terminal::new(NodeKey::new(owner.epoch, node), port),
            reporter, sequence, cost, capacity,
        };
        value.validate()?;
        if out < last_out {
            return Err(NetError::format(offset, "ports are not ordered within observation frame"));
        }
        last_out = out;
        rows.push(Located { value, position: Position { block: index, offset, slot: slot as u32 } });
    }
    Ok(ObservationPage { owner, rows })
}

