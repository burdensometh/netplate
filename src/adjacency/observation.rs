use super::ReporterId;
use crate::dictionary::NodeKey;
use crate::portspan::{Port, PortRange};
use crate::{NetError, Result};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Terminal {
    pub node: NodeKey,
    pub port: Port,
}

impl Terminal {
    pub fn new(node: NodeKey, port: Port) -> Self {
        Self { node, port }
    }
}

impl fmt::Display for Terminal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.node, self.port)
    }
}

/// One directed observation. `cost` distinguishes a missing measurement
/// (`None`) from a measured zero (`Some(0)`); they are different values and
/// must stay distinct through migration and reporting.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Observation {
    pub from: Terminal,
    pub to: Terminal,
    pub reporter: ReporterId,
    pub sequence: u64,
    pub cost: Option<u64>,
    pub capacity: u32,
}

impl Observation {
    pub fn validate(&self) -> Result<()> {
        if self.from.node.epoch == 0 || self.from.node.epoch != self.to.node.epoch {
            return Err(NetError::invalid("observation endpoints must use the same nonzero epoch"));
        }
        if self.from.node.symbol == 0 || self.to.node.symbol == 0 {
            return Err(NetError::invalid("observation contains zero symbol"));
        }
        if self.reporter == 0 || self.sequence == 0 {
            return Err(NetError::invalid("observation requires reporter and nonzero sequence"));
        }
        Ok(())
    }

    pub fn order(&self) -> (Terminal, Terminal, ReporterId, u64) {
        (self.from, self.to, self.reporter, self.sequence)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Position {
    pub block: u32,
    pub offset: u64,
    pub slot: u32,
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}:{}", self.block, self.offset, self.slot)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Located<T> {
    pub value: T,
    pub position: Position,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GapReason {
    Unobserved,
    Omitted,
    Deferred,
}

impl GapReason {
    pub fn code(self) -> u8 {
        match self {
            Self::Unobserved => 0,
            Self::Omitted => 1,
            Self::Deferred => 2,
        }
    }

    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(Self::Unobserved),
            1 => Ok(Self::Omitted),
            2 => Ok(Self::Deferred),
            _ => Err(NetError::invalid(format!("unknown gap reason {code}"))),
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "unobserved" => Ok(Self::Unobserved),
            "omitted" => Ok(Self::Omitted),
            "deferred" => Ok(Self::Deferred),
            _ => Err(NetError::invalid(format!("unknown gap reason {text}"))),
        }
    }
}

impl fmt::Display for GapReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unobserved => "unobserved",
            Self::Omitted => "omitted",
            Self::Deferred => "deferred",
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Gap {
    pub owner: NodeKey,
    pub ports: PortRange,
    pub reason: GapReason,
}

