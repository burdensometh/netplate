use super::{Archive, IoReport, Registry};
use super::declarations::RelationFault;
use crate::adjacency::{Gap, Located, Observation, Position};
use crate::dictionary::NodeKey;
use crate::encoding::{Kind, Lookup};
use crate::portspan::PortDirection;
use crate::portspan::PortRange;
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
    /// Rows matched by the window but excluded from `rows` because a port
    /// declaration at one of their terminals is not usable. Each fault names
    /// the offending side and port and keeps the row's physical coordinate.
    pub excluded: Vec<RelationFault>,
    pub metrics: IoReport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ObservedWindow {
    pub registry: Registry,
    pub page: QueryPage,
    pub gaps: Vec<Gap>,
}

impl<R: Read + Seek> Archive<R> {
    /// The ordinary relation window: only rows whose two terminals both have a
    /// usable port declaration are returned. Rows rejected for a declaration
    /// reason are reported separately as evidence.
    pub fn window(&mut self, query: WindowQuery) -> Result<ObservedWindow> {
        self.observed_window(query, true)
    }

    /// The diagnostic window: rows are returned regardless of their port
    /// declarations. Used by coverage and metric views, which need to see
    /// undeclared and reserved use themselves.
    pub fn window_all(&mut self, query: WindowQuery) -> Result<ObservedWindow> {
        self.observed_window(query, false)
    }

    fn observed_window(&mut self, query: WindowQuery, filter: bool) -> Result<ObservedWindow> {
        let registry = self.registries()?;
        registry.dictionaries.node(query.owner)?;
        let page = self.scan(&registry, query, filter)?;
        let gaps = match query.direction {
            PortDirection::Outgoing => self.gaps(Lookup::nodes(Kind::Gaps, query.owner, query.ports))?,
            PortDirection::Incoming => Vec::new(),
        };
        Ok(ObservedWindow { registry, page, gaps })
    }

    /// The ordinary relation query over one owner and direction. Declared,
    /// usable terminals only.
    pub fn edges(&mut self, query: WindowQuery) -> Result<QueryPage> {
        let registry = self.registries()?;
        self.scan(&registry, query, true)
    }

    fn scan(&mut self, registry: &Registry, query: WindowQuery, filter: bool) -> Result<QueryPage> {
        let serial = self.header().serial;
        if query.cursor.is_some_and(|cursor| cursor.serial != serial) {
            return Err(NetError::invalid("cursor belongs to another archive"));
        }
        if query.cursor.is_some() && query.mode == QueryMode::Recent {
            return Err(NetError::invalid("recent order does not provide a physical cursor"));
        }
        let lookup = match query.direction {
            PortDirection::Outgoing => Lookup::nodes(Kind::Observations, query.owner, query.ports),
            PortDirection::Incoming => Lookup { epoch: Some(query.owner.epoch), ..Lookup::default() },
        };
        let mut rows = Vec::with_capacity(query.size.get().min(4096));
        let mut excluded = Vec::new();
        let mut next = None;
        let mut last_scanned: Option<Position> = None;
        let lookup = Lookup { kind: Some(Kind::Observations), ..lookup };
        'frames: for entry in self.directory().select(lookup) {
            if query.cursor.is_some_and(|cursor| entry.index < cursor.block) {
                continue;
            }
            let crate::encoding::Block::Observations(frame) = self.read(entry)? else {
                unreachable!("lookup selects observations");
            };
            for row in frame.rows {
                if !allowed_position(row.position, query.cursor) || !matches_query(&row.value, query) {
                    continue;
                }
                let status = if filter { super::declarations::faults(registry, &row) } else { Vec::new() };
                let position = row.position;
                if status.is_empty() {
                    // Only a valid row can extend the page. Once the page is
                    // full the cursor points at the last row already examined,
                    // so no evidence is repeated and no valid row is skipped.
                    if query.mode == QueryMode::Physical && rows.len() == query.size.get() {
                        let last = last_scanned.expect("full page has a scanned row");
                        next = Some(ArchiveCursor { serial, block: last.block, slot: last.slot });
                        break 'frames;
                    }
                    rows.push(row);
                } else {
                    excluded.extend(status);
                }
                last_scanned = Some(position);
            }
        }
        if query.mode == QueryMode::Recent {
            rows.sort_unstable_by(|a, b| b.value.sequence.cmp(&a.value.sequence).then_with(|| a.position.cmp(&b.position)));
            rows.truncate(query.size.get());
        }
        Ok(QueryPage { rows, next, excluded, metrics: self.report() })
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

