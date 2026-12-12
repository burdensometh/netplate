use super::{Archive, IoReport, Registry};
use crate::adjacency::{Gap, Located, Observation, Position};
use crate::dictionary::NodeKey;
use crate::encoding::{Kind, Lookup, ReverseRecord};
use crate::portspan::{PortDirection, PortRange};
use crate::{NetError, Result};
use std::io::{Read, Seek};
use std::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryMode {
    Physical,
    Recent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveCursor {
    pub serial: u64,
    pub block: u32,
    pub slot: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowQuery {
    pub owner: NodeKey,
    pub ports: PortRange,
    pub direction: PortDirection,
    pub size: NonZeroUsize,
    pub mode: QueryMode,
    pub cursor: Option<ArchiveCursor>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryPage {
    pub rows: Vec<Located<Observation>>,
    pub next: Option<ArchiveCursor>,
    pub metrics: IoReport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedWindow {
    pub registry: Registry,
    pub page: QueryPage,
    pub gaps: Vec<Gap>,
}

impl<R: Read + Seek> Archive<R> {
    pub fn window(&mut self, query: WindowQuery) -> Result<ObservedWindow> {
        let registry = self.registries()?;
        registry.dictionaries.node(query.owner)?;
        let page = self.edges(query)?;
        let gaps = match query.direction {
            PortDirection::Outgoing => self.gaps(Lookup::nodes(Kind::Gaps, query.owner, query.ports))?,
            PortDirection::Incoming => Vec::new(),
        };
        Ok(ObservedWindow { registry, page, gaps })
    }

    pub fn edges(&mut self, query: WindowQuery) -> Result<QueryPage> {
        let serial = self.header().serial;
        if query.cursor.is_some_and(|cursor| cursor.serial != serial) {
            return Err(NetError::invalid("cursor belongs to another archive"));
        }
        if query.cursor.is_some() && query.mode == QueryMode::Recent {
            return Err(NetError::invalid("recent order does not provide a physical cursor"));
        }
        if query.direction == PortDirection::Incoming {
            if let Some(index) = self.reverse_index(query.owner.epoch)? {
                return self.edges_from_reverse_index(query, serial, &index.records);
            }
        }
        self.edges_scan(query, serial)
    }

    /// Incoming query served by the persistent reverse index: candidate
    /// coordinates are filtered without touching unrelated observation
    /// frames, and only the rows of the requested page are decoded.
    fn edges_from_reverse_index(
        &mut self, query: WindowQuery, serial: u64, records: &[ReverseRecord],
    ) -> Result<QueryPage> {
        let cursor = query.cursor;
        let candidates: Vec<ReverseRecord> = records
            .iter()
            .copied()
            .filter(|record| {
                record.target_symbol == query.owner.symbol
                    && query.ports.contains(record.target_port)
                    && cursor.is_none_or(|cursor| {
                        (record.block, record.slot) > (cursor.block, cursor.slot)
                    })
            })
            .collect();
        let mut next = None;
        let selected = match query.mode {
            QueryMode::Physical => {
                let limit = query.size.get();
                let page: Vec<ReverseRecord> = candidates.iter().take(limit).copied().collect();
                if candidates.len() > limit {
                    if let Some(last) = page.last() {
                        next = Some(ArchiveCursor { serial, block: last.block, slot: last.slot });
                    }
                }
                page
            }
            QueryMode::Recent => candidates,
        };
        let mut rows = self.read_indexed_rows(&selected)?;
        if query.mode == QueryMode::Recent {
            rows.sort_unstable_by(|a, b| {
                b.value.sequence.cmp(&a.value.sequence).then_with(|| a.position.cmp(&b.position))
            });
            rows.truncate(query.size.get());
        }
        Ok(QueryPage { rows, next, metrics: self.report() })
    }

    /// Directory-driven physical scan used for outgoing queries and as the
    /// fallback for archives without a reverse index.
    fn edges_scan(&mut self, query: WindowQuery, serial: u64) -> Result<QueryPage> {
        let lookup = match query.direction {
            PortDirection::Outgoing => Lookup::nodes(Kind::Observations, query.owner, query.ports),
            PortDirection::Incoming => Lookup { epoch: Some(query.owner.epoch), ..Lookup::default() },
        };
        let mut rows = Vec::with_capacity(query.size.get().min(4096));
        let mut next = None;
        let lookup = Lookup { kind: Some(Kind::Observations), ..lookup };
        'frames: for entry in self.directory().select(lookup) {
            if query.cursor.is_some_and(|cursor| entry.index < cursor.block) {
                continue;
            }
            let crate::encoding::Block::Observations(frame) = self.read(entry)? else {
                unreachable!("lookup selects observations");
            };
            for row in frame.rows {
                if allowed_position(row.position, query.cursor) && matches_query(&row.value, query) {
                    if query.mode == QueryMode::Physical && rows.len() == query.size.get() {
                        let last: &Located<Observation> = rows.last().expect("nonzero page size");
                        next = Some(ArchiveCursor { serial, block: last.position.block, slot: last.position.slot });
                        break 'frames;
                    }
                    rows.push(row);
                }
            }
        }
        if query.mode == QueryMode::Recent {
            rows.sort_unstable_by(|a, b| b.value.sequence.cmp(&a.value.sequence).then_with(|| a.position.cmp(&b.position)));
            rows.truncate(query.size.get());
        }
        Ok(QueryPage { rows, next, metrics: self.report() })
    }
}

fn allowed_position(position: Position, cursor: Option<ArchiveCursor>) -> bool {
    cursor.is_none_or(|cursor| (position.block, position.slot) > (cursor.block, cursor.slot))
}

fn matches_query(observation: &Observation, query: WindowQuery) -> bool {
    let terminal = match query.direction {
        PortDirection::Outgoing => observation.from,
        PortDirection::Incoming => observation.to,
    };
    terminal.node == query.owner && query.ports.contains(terminal.port)
}

