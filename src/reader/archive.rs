use crate::adjacency::{Gap, Graph, Located, Observation, Reporter, Reporters};
use crate::dictionary::{History, NodeKey};
use crate::encoding::{
    decode_observation_row_at, read_at, Block, Directory, Entry, Footer, Frame, Header, Kind,
    Lookup, ReverseIndexPage, ReverseRecord, FOOTER_LEN, FRAME_HEADER_LEN, HEADER_LEN,
};
use crate::portspan::InventoryBook;
use crate::{NetError, Result};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IoReport {
    pub opens: u64,
    pub metadata_bytes: u64,
    pub dictionary_bytes: u64,
    pub decoded_nodes: u64,
    pub body_bytes: u64,
    pub body_frames: u64,
    pub observation_rows: u64,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Registry {
    pub dictionaries: History,
    pub reporters: Reporters,
    pub inventory: InventoryBook,
}

impl Registry {
    pub fn reporter(&self, id: u32) -> Result<&Reporter> {
        self.reporters.require(id)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Integrity {
    pub verified: Vec<Entry>,
    pub faults: Vec<(Entry, String)>,
}

pub struct Archive<R> {
    input: R,
    len: u64,
    header: Header,
    footer: Footer,
    directory: Directory,
    report: IoReport,
}

impl Archive<File> {
    pub fn open_file(path: impl AsRef<Path>) -> Result<Self> {
        Self::open(File::open(path)?)
    }
}

impl<R: Read + Seek> Archive<R> {
    pub fn open(mut input: R) -> Result<Self> {
        let len = input.seek(SeekFrom::End(0))?;
        if len < (HEADER_LEN + FRAME_HEADER_LEN + FOOTER_LEN) as u64 {
            return Err(NetError::Incomplete(format!("only {len} archive bytes")));
        }
        let header = Header::decode(&read_at(&mut input, 0, HEADER_LEN)?)?;
        let ending = len - FOOTER_LEN as u64;
        let footer = Footer::decode(&read_at(&mut input, ending, FOOTER_LEN)?, ending)
            .map_err(|e| NetError::Incomplete(format!("no usable terminal directory: {e}")))?;
        let raw = read_at(&mut input, footer.directory_offset, footer.directory_len as usize)?;
        let (prefix, data) = raw.split_at(FRAME_HEADER_LEN);
        let frame = Frame::decode(prefix, footer.directory_offset)?;
        if frame.kind != Kind::Directory || frame.version != header.version
            || frame.index != footer.frame_count || frame.sum != footer.directory_sum
        {
            return Err(NetError::format(footer.directory_offset, "terminal frame disagrees with footer"));
        }
        frame.verify(data, footer.directory_offset)?;
        let body_offset = footer.directory_offset + FRAME_HEADER_LEN as u64;
        let directory = Directory::decode(data, body_offset, footer.directory_offset)?;
        if directory.entries().len() != footer.frame_count as usize {
            return Err(NetError::format(body_offset, "directory count disagrees with footer"));
        }
        Ok(Self {
            input, len, header, footer, directory,
            report: IoReport {
                opens: 1,
                metadata_bytes: (HEADER_LEN + FOOTER_LEN) as u64 + u64::from(footer.directory_len),
                ..IoReport::default()
            },
        })
    }

    pub fn header(&self) -> Header {
        self.header
    }

    pub fn footer(&self) -> Footer {
        self.footer
    }

    pub fn length(&self) -> u64 {
        self.len
    }

    pub fn directory(&self) -> &Directory {
        &self.directory
    }

    pub fn report(&self) -> IoReport {
        self.report
    }

    pub fn read(&mut self, entry: Entry) -> Result<Block> {
        if self.directory.get(entry.index) != Some(entry) {
            return Err(NetError::invalid("entry does not belong to this archive"));
        }
        let raw = read_at(&mut self.input, entry.offset, entry.length as usize)?;
        if entry.kind == Kind::Dictionary {
            self.report.dictionary_bytes += u64::from(entry.length);
        } else {
            self.report.body_bytes += u64::from(entry.length);
            self.report.body_frames += 1;
        }
        let (prefix, data) = raw.split_at(FRAME_HEADER_LEN);
        let frame = Frame::decode(prefix, entry.offset)?;
        if frame.kind != entry.kind || frame.index != entry.index
            || frame.version != self.header.version || frame.sum != entry.sum
        {
            return Err(NetError::format(entry.offset, "frame disagrees with directory"));
        }
        frame.verify(data, entry.offset)?;
        let block = Block::decode(frame.kind, frame.version, frame.index, data, entry.offset + FRAME_HEADER_LEN as u64)?;
        let report = block.describe()?;
        if report.key != entry.node() || report.count != entry.count || report.ports != entry.ports {
            return Err(NetError::format(entry.offset, "decoded rows disagree with directory"));
        }
        if entry.kind == Kind::Dictionary {
            self.report.decoded_nodes += u64::from(entry.count);
        }
        if entry.kind == Kind::Observations {
            self.report.observation_rows += u64::from(entry.count);
        }
        Ok(block)
    }

    pub fn read_index(&mut self, index: u32) -> Result<Block> {
        let entry = self.directory.get(index).ok_or_else(|| NetError::Missing(format!("block {index}")))?;
        self.read(entry)
    }

    pub fn read_position(&mut self, offset: u64) -> Result<Block> {
        let entry = self.directory.at_offset(offset)
            .ok_or_else(|| NetError::Missing(format!("frame covering offset {offset}")))?;
        self.read(entry)
    }

    /// Load the persistent reverse index for an epoch. Archives published
    /// before the index existed return `None`; callers fall back to a full
    /// observation scan in that case.
    pub fn reverse_index(&mut self, epoch: u32) -> Result<Option<ReverseIndexPage>> {
        let entry = self
            .directory()
            .select(Lookup { kind: Some(Kind::ReverseIndex), epoch: Some(epoch), ..Lookup::default() })
            .into_iter()
            .next();
        let Some(entry) = entry else { return Ok(None) };
        match self.read(entry)? {
            Block::ReverseIndex(index) => Ok(Some(index)),
            _ => Err(NetError::invalid("reverse index frame decoded as another block kind")),
        }
    }

    /// Decode exactly the rows named by reverse-index records, in the order
    /// given. Each referenced observation frame is read and fingerprint
    /// verified once per call and then only the requested rows are decoded,
    /// so unrelated rows never contribute to the decoded-row counter.
    pub fn read_indexed_rows(&mut self, records: &[ReverseRecord]) -> Result<Vec<Located<Observation>>> {
        let mut frames: BTreeMap<u32, (Entry, Vec<u8>, u64)> = BTreeMap::new();
        let mut rows = Vec::with_capacity(records.len());
        for record in records {
            if let Some((entry, payload, origin)) = frames.get(&record.block) {
                let row = decode_observation_row_at(
                    self.header.version, entry.node(), payload, *origin, record,
                )?;
                self.report.observation_rows += 1;
                rows.push(row);
                continue;
            }
            let entry = self.directory.get(record.block).ok_or_else(|| {
                NetError::Missing(format!("reverse record references block {}", record.block))
            })?;
            if entry.kind != Kind::Observations {
                return Err(NetError::invalid("reverse record does not reference an observation frame"));
            }
            let raw = read_at(&mut self.input, entry.offset, entry.length as usize)?;
            self.report.body_bytes += u64::from(entry.length);
            self.report.body_frames += 1;
            let (prefix, data) = raw.split_at(FRAME_HEADER_LEN);
            let frame = Frame::decode(prefix, entry.offset)?;
            if frame.kind != entry.kind || frame.index != entry.index
                || frame.version != self.header.version || frame.sum != entry.sum
            {
                return Err(NetError::format(entry.offset, "frame disagrees with directory"));
            }
            frame.verify(data, entry.offset)?;
            let origin = entry.offset + FRAME_HEADER_LEN as u64;
            let payload = data.to_vec();
            let row = decode_observation_row_at(
                self.header.version, entry.node(), &payload, origin, record,
            )?;
            self.report.observation_rows += 1;
            frames.insert(record.block, (entry, payload, origin));
            rows.push(row);
        }
        Ok(rows)
    }

    pub fn registries(&mut self) -> Result<Registry> {
        let entries: Vec<_> = self.directory.entries().iter().filter(|entry| {
            matches!(entry.kind, Kind::Dictionary | Kind::Inventory | Kind::Reporters)
        }).copied().collect();
        let mut out = Registry::default();
        for entry in entries {
            match self.read(entry)? {
                Block::Dictionary(dictionary) => out.dictionaries.publish(dictionary)?,
                Block::Reporters(reporters) => out.reporters = reporters,
                Block::Inventory { owner, direction, inventory } => {
                    out.inventory.insert(owner, direction, inventory)?;
                }
                _ => unreachable!("entry kinds filtered"),
            }
        }
        Ok(out)
    }

    pub fn observations(&mut self, lookup: Lookup) -> Result<Vec<Located<Observation>>> {
        let lookup = Lookup { kind: Some(Kind::Observations), ..lookup };
        let mut rows = Vec::new();
        for entry in self.directory.select(lookup) {
            let Block::Observations(page) = self.read(entry)? else {
                unreachable!("lookup selects observations");
            };
            rows.extend(page.rows);
        }
        Ok(rows)
    }

    pub fn gaps(&mut self, lookup: Lookup) -> Result<Vec<Gap>> {
        let lookup = Lookup { kind: Some(Kind::Gaps), ..lookup };
        let mut rows = Vec::new();
        for entry in self.directory.select(lookup) {
            let Block::Gaps { rows: frame_rows, .. } = self.read(entry)? else {
                unreachable!("lookup selects gaps");
            };
            rows.extend(frame_rows);
        }
        Ok(rows)
    }

    pub fn graph(&mut self, epoch: u32) -> Result<Graph> {
        Graph::new(self.observations(Lookup { epoch: Some(epoch), ..Lookup::default() })?)
    }

    pub fn inspect(&mut self, filter: Lookup) -> Integrity {
        let mut result = Integrity { verified: Vec::new(), faults: Vec::new() };
        for entry in self.directory.select(filter) {
            match self.read(entry) {
                Ok(_) => result.verified.push(entry),
                Err(error) => result.faults.push((entry, error.to_string())),
            }
        }
        result
    }

    pub fn verify_relations(&mut self, registry: &Registry, epoch: u32) -> Result<()> {
        registry.dictionaries.require(epoch)?;
        for (key, _, _) in registry.inventory.entries().filter(|(key, _, _)| key.epoch == epoch) {
            registry.dictionaries.node(key)?;
        }
        for row in self.observations(Lookup { epoch: Some(epoch), ..Lookup::default() })? {
            registry.dictionaries.node(row.value.from.node)?;
            registry.dictionaries.node(row.value.to.node)?;
            registry.reporters.require(row.value.reporter)?;
        }
        for gap in self.gaps(Lookup { epoch: Some(epoch), ..Lookup::default() })? {
            registry.dictionaries.node(gap.owner)?;
        }
        Ok(())
    }

    pub fn dict_epoch(&self, epoch: u32) -> Result<Entry> {
        self.directory.select(Lookup {
            kind: Some(Kind::Dictionary), owner: Some(0), epoch: Some(epoch), window: None,
        }).into_iter().next().ok_or_else(|| NetError::Missing(format!("dictionary epoch {epoch}")))
    }

    pub fn contains_node(&mut self, registry: &Registry, node: NodeKey) -> Result<bool> {
        Ok(registry.dictionaries.require(node.epoch)?.get(node.symbol).is_some())
    }
}

