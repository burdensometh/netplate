use super::history::{Dictionary, Node, NodeRole, Symbol};
use crate::{NetError, Result};
use std::num::NonZeroUsize;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct NodeSelection {
    pub realm: Option<String>,
    pub role: Option<NodeRole>,
    pub name_prefix: Option<String>,
    pub min_asset: Option<u64>,
}

impl NodeSelection {
    pub fn contains(&self, node: &Node) -> bool {
        self.realm.as_ref().is_none_or(|realm| node.realm == *realm)
            && self.role.is_none_or(|role| node.role == role)
            && self.name_prefix.as_ref().is_none_or(|prefix| node.name.starts_with(prefix))
            && self.min_asset.is_none_or(|asset| node.asset >= asset)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NodeCursor {
    pub epoch: u32,
    pub after: Symbol,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NodePage<'a> {
    pub entries: Vec<&'a Node>,
    pub next: Option<NodeCursor>,
    pub visited: usize,
}

pub struct DictionaryPages<'a> {
    dictionary: &'a Dictionary,
    page_size: NonZeroUsize,
}

impl<'a> DictionaryPages<'a> {
    pub fn new(dictionary: &'a Dictionary, page_size: NonZeroUsize) -> Self {
        Self { dictionary, page_size }
    }

    pub fn page(&self, selection: &NodeSelection, cursor: Option<NodeCursor>) -> Result<NodePage<'a>> {
        if cursor.is_some_and(|cursor| cursor.epoch != self.dictionary.epoch()) {
            return Err(NetError::invalid("node cursor belongs to another dictionary epoch"));
        }
        let start = cursor.map_or(0, |cursor| cursor.after);
        let mut entries = Vec::new();
        let mut visited = 0;
        let mut next = None;
        for node in self.dictionary.nodes().filter(|node| node.symbol > start) {
            visited += 1;
            if !selection.contains(node) {
                continue;
            }
            if entries.len() == self.page_size.get() {
                let last: &&Node = entries.last().expect("nonzero page size");
                next = Some(NodeCursor { epoch: self.dictionary.epoch(), after: last.symbol });
                break;
            }
            entries.push(node);
        }
        Ok(NodePage { entries, next, visited })
    }
}

