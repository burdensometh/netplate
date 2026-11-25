use super::history::{Node, Symbol};
use crate::{check_label, NetError, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NameQuery {
    Bare(String),
    Qualified { realm: String, name: String },
}

impl FromStr for NameQuery {
    type Err = NetError;

    fn from_str(text: &str) -> Result<Self> {
        match text.split_once('/') {
            Some((realm, name)) => {
                check_label(realm, "realm")?;
                check_label(name, "node")?;
                if name.contains('/') {
                    return Err(NetError::invalid("expecting realm/name"));
                }
                Ok(Self::Qualified { realm: realm.into(), name: name.into() })
            }
            None => {
                check_label(text, "node")?;
                Ok(Self::Bare(text.into()))
            }
        }
    }
}

impl fmt::Display for NameQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bare(name) => f.write_str(name),
            Self::Qualified { realm, name } => write!(f, "{realm}/{name}"),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NameMatch {
    None,
    Unique(Symbol),
    Several(Vec<Symbol>),
}

impl NameMatch {
    pub fn require(self, query: &NameQuery) -> Result<Symbol> {
        match self {
            Self::Unique(symbol) => Ok(symbol),
            Self::None => Err(NetError::Missing(format!("name {query}"))),
            Self::Several(symbols) => Err(NetError::Ambiguous(
                format!("name {query} matches {} symbols", symbols.len())
            )),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct NameIndex {
    by_realm: BTreeMap<String, BTreeMap<String, Symbol>>,
    bare: BTreeMap<String, BTreeSet<Symbol>>,
}

impl NameIndex {
    pub(super) fn insert(&mut self, node: &Node) -> Result<()> {
        let realm = self.by_realm.entry(node.realm.clone()).or_default();
        if realm.contains_key(&node.name) {
            return Err(NetError::invalid(format!("duplicate name {}", node.qualified())));
        }
        realm.insert(node.name.clone(), node.symbol);
        self.bare.entry(node.name.clone()).or_default().insert(node.symbol);
        Ok(())
    }

    pub(super) fn lookup(&self, query: &NameQuery) -> NameMatch {
        match query {
            NameQuery::Qualified { realm, name } => self.by_realm.get(realm)
                .and_then(|entries| entries.get(name))
                .map_or(NameMatch::None, |symbol| NameMatch::Unique(*symbol)),
            NameQuery::Bare(name) => match self.bare.get(name) {
                Some(symbols) if symbols.len() == 1 => NameMatch::Unique(*symbols.first().unwrap()),
                Some(symbols) => NameMatch::Several(symbols.iter().copied().collect()),
                None => NameMatch::None,
            },
        }
    }
}

