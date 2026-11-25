use super::names::{NameIndex, NameMatch, NameQuery};
use crate::{check_label, NetError, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type Epoch = u32;
pub type Symbol = u32;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NodeKey {
    pub epoch: Epoch,
    pub symbol: Symbol,
}

impl NodeKey {
    pub fn new(epoch: Epoch, symbol: Symbol) -> Self {
        Self { epoch, symbol }
    }
}

impl fmt::Display for NodeKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.epoch, self.symbol)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum NodeRole {
    Endpoint,
    Junction,
    Boundary,
    Spare,
}

impl NodeRole {
    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::Endpoint),
            1 => Ok(Self::Junction),
            2 => Ok(Self::Boundary),
            3 => Ok(Self::Spare),
            _ => Err(NetError::invalid(format!("unknown node role {code}"))),
        }
    }

    pub fn code(self) -> u8 {
        match self {
            Self::Endpoint => 0,
            Self::Junction => 1,
            Self::Boundary => 2,
            Self::Spare => 3,
        }
    }

    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "endpoint" => Ok(Self::Endpoint),
            "junction" => Ok(Self::Junction),
            "boundary" => Ok(Self::Boundary),
            "spare" => Ok(Self::Spare),
            _ => Err(NetError::invalid(format!("unknown node role {name}"))),
        }
    }
}

impl fmt::Display for NodeRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Endpoint => "endpoint",
            Self::Junction => "junction",
            Self::Boundary => "boundary",
            Self::Spare => "spare",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Node {
    pub symbol: Symbol,
    pub asset: u64,
    pub realm: String,
    pub name: String,
    pub role: NodeRole,
}

impl Node {
    pub fn new(
        symbol: Symbol,
        asset: u64,
        realm: impl Into<String>,
        name: impl Into<String>,
        role: NodeRole,
    ) -> Result<Self> {
        let node = Self {
            symbol,
            asset,
            realm: realm.into(),
            name: name.into(),
            role,
        };
        node.validate()?;
        Ok(node)
    }

    pub fn validate(&self) -> Result<()> {
        if self.symbol == 0 || self.asset == 0 {
            return Err(NetError::invalid("symbol and asset must be nonzero"));
        }
        check_label(&self.realm, "realm")?;
        check_label(&self.name, "node")?;
        if self.realm.contains('/') || self.name.contains('/') {
            return Err(NetError::invalid("node and realm labels cannot contain '/'"));
        }
        Ok(())
    }

    pub fn qualified(&self) -> String {
        format!("{}/{}", self.realm, self.name)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Dictionary {
    epoch: Epoch,
    nodes: BTreeMap<Symbol, Node>,
    assets: BTreeMap<u64, Symbol>,
    names: NameIndex,
}

impl Dictionary {
    pub fn new(epoch: Epoch, entries: impl IntoIterator<Item = Node>) -> Result<Self> {
        if epoch == 0 {
            return Err(NetError::invalid("dictionary epoch must be nonzero"));
        }
        let mut nodes = BTreeMap::new();
        let mut assets = BTreeMap::new();
        let mut names = NameIndex::default();
        for node in entries {
            node.validate()?;
            if nodes.contains_key(&node.symbol) {
                return Err(NetError::invalid(format!("duplicate symbol {}/{}", epoch, node.symbol)));
            }
            if assets.insert(node.asset, node.symbol).is_some() {
                return Err(NetError::invalid(format!("duplicate asset {} in epoch {epoch}", node.asset)));
            }
            names.insert(&node)?;
            nodes.insert(node.symbol, node);
        }
        if nodes.is_empty() {
            return Err(NetError::invalid(format!("empty dictionary epoch {epoch}")));
        }
        Ok(Self { epoch, nodes, assets, names })
    }

    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn nodes(&self) -> impl DoubleEndedIterator<Item = &Node> {
        self.nodes.values()
    }

    pub fn get(&self, symbol: Symbol) -> Option<&Node> {
        self.nodes.get(&symbol)
    }

    pub fn require(&self, symbol: Symbol) -> Result<&Node> {
        self.get(symbol).ok_or_else(|| NetError::Missing(format!("node {}/{symbol}", self.epoch)))
    }

    pub fn by_asset(&self, asset: u64) -> Option<&Node> {
        self.assets.get(&asset).and_then(|symbol| self.get(*symbol))
    }

    pub fn resolve(&self, query: &NameQuery) -> NameMatch {
        self.names.lookup(query)
    }

    pub fn require_name(&self, query: &NameQuery) -> Result<&Node> {
        self.require(self.resolve(query).require(query)?)
    }

    pub fn realms(&self) -> BTreeSet<&str> {
        self.nodes().map(|node| node.realm.as_str()).collect()
    }

    pub fn compare(&self, newer: &Self) -> DictionaryDelta {
        let ids: BTreeSet<_> = self.assets.keys().chain(newer.assets.keys()).copied().collect();
        let mut changes = Vec::new();
        for asset in ids {
            let old = self.by_asset(asset);
            let new = newer.by_asset(asset);
            match (old, new) {
                (None, Some(node)) => changes.push(NodeChange::Added { asset, symbol: node.symbol }),
                (Some(node), None) => changes.push(NodeChange::Removed { asset, symbol: node.symbol }),
                (Some(before), Some(after)) if before != after => changes.push(NodeChange::Changed {
                    asset,
                    before: before.symbol,
                    after: after.symbol,
                    renamed: before.name != after.name || before.realm != after.realm,
                    role_changed: before.role != after.role,
                }),
                _ => {}
            }
        }
        DictionaryDelta { from: self.epoch, to: newer.epoch, changes }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NodeChange {
    Added { asset: u64, symbol: Symbol },
    Removed { asset: u64, symbol: Symbol },
    Changed {
        asset: u64,
        before: Symbol,
        after: Symbol,
        renamed: bool,
        role_changed: bool,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DictionaryDelta {
    pub from: Epoch,
    pub to: Epoch,
    pub changes: Vec<NodeChange>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct History {
    snapshots: BTreeMap<Epoch, Dictionary>,
}

impl History {
    pub fn publish(&mut self, dictionary: Dictionary) -> Result<()> {
        let epoch = dictionary.epoch();
        if self.snapshots.contains_key(&epoch) {
            return Err(NetError::invalid(format!("dictionary epoch {epoch} already exists")));
        }
        self.snapshots.insert(epoch, dictionary);
        Ok(())
    }

    pub fn oldest(&self) -> Result<&Dictionary> {
        self.snapshots.first_key_value().map(|(_, value)| value)
            .ok_or_else(|| NetError::Missing("dictionary history".into()))
    }

    pub fn latest(&self) -> Result<&Dictionary> {
        self.snapshots.last_key_value().map(|(_, value)| value)
            .ok_or_else(|| NetError::Missing("dictionary history".into()))
    }

    pub fn epochs(&self) -> impl DoubleEndedIterator<Item = Epoch> + '_ {
        self.snapshots.keys().copied()
    }

    pub fn require(&self, epoch: Epoch) -> Result<&Dictionary> {
        self.snapshots.get(&epoch)
            .ok_or_else(|| NetError::Missing(format!("dictionary epoch {epoch}")))
    }

    pub fn node(&self, key: NodeKey) -> Result<&Node> {
        self.require(key.epoch)?.require(key.symbol)
    }

    pub fn translate(&self, key: NodeKey, destination: Epoch) -> Result<Option<NodeKey>> {
        let asset = self.node(key)?.asset;
        Ok(self.require(destination)?.by_asset(asset)
            .map(|entry| NodeKey::new(destination, entry.symbol)))
    }

    pub fn lifetime(&self, asset: u64) -> Vec<NodeKey> {
        self.snapshots.iter().filter_map(|(epoch, snapshot)| {
            snapshot.by_asset(asset).map(|entry| NodeKey::new(*epoch, entry.symbol))
        }).collect()
    }
}

