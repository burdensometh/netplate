use crate::{NetError, Result};
use std::fmt;
use std::str::FromStr;

pub type Port = u16;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PortRange {
    first: Port,
    last: Port,
}

impl PortRange {
    pub fn new(first: Port, last: Port) -> Result<Self> {
        if first > last {
            return Err(NetError::invalid(format!("port range {first}..{last} is reversed")));
        }
        Ok(Self { first, last })
    }

    pub fn singleton(port: Port) -> Self {
        Self { first: port, last: port }
    }

    pub fn all() -> Self {
        Self { first: Port::MIN, last: Port::MAX }
    }

    pub fn first(self) -> Port {
        self.first
    }

    pub fn last(self) -> Port {
        self.last
    }

    pub fn width(self) -> u32 {
        u32::from(self.last) - u32::from(self.first) + 1
    }

    pub fn contains(self, port: Port) -> bool {
        self.first <= port && port <= self.last
    }

    pub fn contains_range(self, range: Self) -> bool {
        self.first <= range.first && range.last <= self.last
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        Self::new(self.first.max(other.first), self.last.min(other.last)).ok()
    }

    pub fn iter(self) -> impl DoubleEndedIterator<Item = Port> {
        self.first..=self.last
    }

    pub fn subtract(self, other: Self) -> impl Iterator<Item = Self> {
        let (left, right) = match self.intersection(other) {
            Some(cut) => (
                (self.first < cut.first).then(|| Self { first: self.first, last: cut.first - 1 }),
                (cut.last < self.last).then(|| Self { first: cut.last + 1, last: self.last }),
            ),
            None => (Some(self), None),
        };
        [left, right].into_iter().flatten()
    }
}

impl fmt::Display for PortRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.first, self.last)
    }
}

impl FromStr for PortRange {
    type Err = NetError;

    fn from_str(input: &str) -> Result<Self> {
        let parse = |value: &str| value.parse::<Port>()
            .map_err(|_| NetError::invalid(format!("invalid port {value}")));
        if let Some((first, last)) = input.split_once('-') {
            Self::new(parse(first)?, parse(last)?)
        } else {
            Ok(Self::singleton(parse(input)?))
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PortSet {
    runs: Vec<PortRange>,
}

impl PortSet {
    pub fn new(runs: impl IntoIterator<Item = PortRange>) -> Self {
        let mut input: Vec<_> = runs.into_iter().collect();
        input.sort_unstable();
        let mut runs: Vec<PortRange> = Vec::with_capacity(input.len());
        for current in input {
            if let Some(last) = runs.last_mut() {
                if u32::from(current.first) <= u32::from(last.last) + 1 {
                    last.last = last.last.max(current.last);
                    continue;
                }
            }
            runs.push(current);
        }
        Self { runs }
    }

    pub fn of_ports(ports: impl IntoIterator<Item = Port>) -> Self {
        Self::new(ports.into_iter().map(PortRange::singleton))
    }

    pub fn ranges(&self) -> &[PortRange] {
        &self.runs
    }

    pub fn contains(&self, port: Port) -> bool {
        let index = self.runs.partition_point(|range| range.last < port);
        self.runs.get(index).is_some_and(|range| range.contains(port))
    }

    pub fn width(&self) -> u32 {
        self.runs.iter().map(|range| range.width()).sum()
    }

    pub fn union(&self, other: &Self) -> Self {
        Self::new(self.runs.iter().chain(other.runs.iter()).copied())
    }

    pub fn intersection(&self, other: &Self) -> Self {
        let mut output = Vec::new();
        let (mut left, mut right) = (0, 0);
        while let (Some(a), Some(b)) = (self.runs.get(left), other.runs.get(right)) {
            if let Some(overlap) = a.intersection(*b) {
                output.push(overlap);
            }
            if a.last <= b.last {
                left += 1;
            } else {
                right += 1;
            }
        }
        Self { runs: output }
    }

    pub fn difference(&self, other: &Self) -> Self {
        let mut output = Vec::new();
        let mut outside = 0;
        for range in &self.runs {
            let end = u32::from(range.last);
            let mut start = u32::from(range.first);
            while let Some(cut) = other.runs.get(outside) {
                if u32::from(cut.first) > end {
                    break;
                }
                if u32::from(cut.last) < start {
                    outside += 1;
                    continue;
                }
                if u32::from(cut.first) > start {
                    output.push(PortRange { first: start as Port, last: cut.first - 1 });
                }
                start = u32::from(cut.last) + 1;
                if start > end {
                    break;
                }
                outside += 1;
            }
            if start <= end {
                output.push(PortRange { first: start as Port, last: range.last });
            }
        }
        Self { runs: output }
    }
}

