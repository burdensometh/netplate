use crate::{check_label, NetError, Result};
use std::collections::BTreeMap;

pub type ReporterId = u32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reporter {
    pub id: ReporterId,
    pub realm: String,
    pub label: String,
    pub grade: u8,
}

impl Reporter {
    pub fn new(id: ReporterId, realm: impl Into<String>, label: impl Into<String>, grade: u8) -> Result<Self> {
        let entry = Self { id, realm: realm.into(), label: label.into(), grade };
        if entry.id == 0 || entry.grade > 10 {
            return Err(NetError::invalid("reporter needs nonzero ID and grade in 0..=10"));
        }
        check_label(&entry.realm, "reporter realm")?;
        check_label(&entry.label, "reporter label")?;
        Ok(entry)
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Reporters {
    entries: BTreeMap<ReporterId, Reporter>,
}

impl Reporters {
    pub fn new(reporters: impl IntoIterator<Item = Reporter>) -> Result<Self> {
        let mut entries = BTreeMap::new();
        for reporter in reporters {
            let id = reporter.id;
            if entries.insert(id, reporter).is_some() {
                return Err(NetError::invalid(format!("duplicate reporter {id}")));
            }
        }
        Ok(Self { entries })
    }

    pub fn get(&self, id: ReporterId) -> Option<&Reporter> {
        self.entries.get(&id)
    }

    pub fn require(&self, id: ReporterId) -> Result<&Reporter> {
        self.get(id).ok_or_else(|| NetError::Missing(format!("reporter {id}")))
    }

    pub fn entries(&self) -> impl Iterator<Item = &Reporter> {
        self.entries.values()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

