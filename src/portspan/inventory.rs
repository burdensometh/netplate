use super::{Port, PortRange, PortSet};
use crate::dictionary::NodeKey;
use crate::{NetError, Result};
use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PortDirection {
    Outgoing,
    Incoming,
}

impl PortDirection {
    pub fn code(self) -> u8 {
        match self {
            Self::Outgoing => 0,
            Self::Incoming => 1,
        }
    }

    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::Outgoing),
            1 => Ok(Self::Incoming),
            _ => Err(NetError::invalid(format!("unknown port direction {code}"))),
        }
    }
}

impl fmt::Display for PortDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Outgoing => "out",
            Self::Incoming => "in",
        })
    }
}

impl FromStr for PortDirection {
    type Err = NetError;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "out" => Ok(Self::Outgoing),
            "in" => Ok(Self::Incoming),
            _ => Err(NetError::invalid(format!("unknown port direction {text}"))),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PortClass {
    Shared,
    Exclusive,
    Reserved,
}

impl PortClass {
    pub fn code(self) -> u8 {
        match self {
            Self::Shared => 0,
            Self::Exclusive => 1,
            Self::Reserved => 2,
        }
    }

    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::Shared),
            1 => Ok(Self::Exclusive),
            2 => Ok(Self::Reserved),
            _ => Err(NetError::invalid(format!("unknown port class {code}"))),
        }
    }
}

impl fmt::Display for PortClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Shared => "shared",
            Self::Exclusive => "exclusive",
            Self::Reserved => "reserved",
        })
    }
}

impl FromStr for PortClass {
    type Err = NetError;

    fn from_str(text: &str) -> Result<Self> {
        match text {
            "shared" => Ok(Self::Shared),
            "exclusive" => Ok(Self::Exclusive),
            "reserved" => Ok(Self::Reserved),
            _ => Err(NetError::invalid(format!("unknown port class {text}"))),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortDeclaration {
    pub range: PortRange,
    pub class: PortClass,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Inventory {
    entries: Vec<PortDeclaration>,
}

impl Inventory {
    pub fn new(mut entries: Vec<PortDeclaration>) -> Result<Self> {
        entries.sort_unstable_by_key(|entry| entry.range);
        for two in entries.windows(2) {
            if two[0].range.intersection(two[1].range).is_some() {
                return Err(NetError::invalid(format!(
                    "overlapping declared ports {} and {}", two[0].range, two[1].range
                )));
            }
        }
        Ok(Self { entries })
    }

    pub fn entries(&self) -> &[PortDeclaration] {
        &self.entries
    }

    pub fn classify(&self, port: Port) -> Option<PortClass> {
        let pos = self.entries.partition_point(|entry| entry.range.last() < port);
        self.entries.get(pos).filter(|entry| entry.range.contains(port)).map(|entry| entry.class)
    }

    pub fn window(&self, range: PortRange) -> impl Iterator<Item = PortDeclaration> + '_ {
        let pos = self.entries.partition_point(|entry| entry.range.last() < range.first());
        self.entries[pos..].iter()
            .take_while(move |entry| entry.range.first() <= range.last())
            .filter_map(move |entry| entry.range.intersection(range).map(|range| PortDeclaration {
                range,
                class: entry.class,
            }))
    }

    pub fn declared(&self, range: PortRange) -> PortSet {
        PortSet::new(self.window(range).map(|entry| entry.range))
    }

    pub fn usable(&self, range: PortRange) -> PortSet {
        PortSet::new(self.window(range)
            .filter(|entry| entry.class != PortClass::Reserved)
            .map(|entry| entry.range))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InventoryBook {
    entries: BTreeMap<(NodeKey, PortDirection), Inventory>,
}

impl InventoryBook {
    pub fn insert(&mut self, owner: NodeKey, direction: PortDirection, inventory: Inventory) -> Result<()> {
        let key = (owner, direction);
        if self.entries.contains_key(&key) {
            return Err(NetError::invalid(format!("duplicate inventory window {owner} {direction}")));
        }
        self.entries.insert(key, inventory);
        Ok(())
    }

    pub fn get(&self, owner: NodeKey, direction: PortDirection) -> Option<&Inventory> {
        self.entries.get(&(owner, direction))
    }

    pub fn entries(&self) -> impl Iterator<Item = (NodeKey, PortDirection, &Inventory)> {
        self.entries.iter().map(|((key, direction), inventory)| (*key, *direction, inventory))
    }
}

