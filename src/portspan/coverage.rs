use super::{Inventory, PortRange, PortSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoverageKind {
    Observed,
    DeclaredOnly,
    Unavailable,
    OutsideDeclaration,
    UndeclaredObservation,
}

impl CoverageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Observed => "observed",
            Self::DeclaredOnly => "declared-only",
            Self::Unavailable => "unavailable",
            Self::OutsideDeclaration => "outside-declaration",
            Self::UndeclaredObservation => "undeclared-observation",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageRun {
    pub kind: CoverageKind,
    pub range: PortRange,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CoverageTotals {
    pub observed: u32,
    pub declared_only: u32,
    pub unavailable: u32,
    pub outside_declaration: u32,
    pub undeclared_observation: u32,
}

impl CoverageTotals {
    pub fn count(&self) -> u32 {
        self.observed + self.declared_only + self.unavailable
            + self.outside_declaration + self.undeclared_observation
    }

    fn add(&mut self, run: &CoverageRun) {
        let field = match run.kind {
            CoverageKind::Observed => &mut self.observed,
            CoverageKind::DeclaredOnly => &mut self.declared_only,
            CoverageKind::Unavailable => &mut self.unavailable,
            CoverageKind::OutsideDeclaration => &mut self.outside_declaration,
            CoverageKind::UndeclaredObservation => &mut self.undeclared_observation,
        };
        *field += run.range.width();
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageSnapshot {
    pub window: PortRange,
    pub runs: Vec<CoverageRun>,
    pub totals: CoverageTotals,
}

pub struct Coverage<'a> {
    pub window: PortRange,
    pub inventory: &'a Inventory,
    pub observed: &'a PortSet,
    pub unavailable: &'a PortSet,
}

impl Coverage<'_> {
    pub fn summarize(&self) -> CoverageSnapshot {
        let window = PortSet::new([self.window]);
        let declared = self.inventory.declared(self.window);
        let observed = self.observed.intersection(&window);
        let unavailable = self.unavailable.intersection(&declared).difference(&observed);
        let classes = [
            (CoverageKind::Observed, observed.intersection(&declared)),
            (CoverageKind::DeclaredOnly, declared.difference(&observed).difference(&unavailable)),
            (CoverageKind::Unavailable, unavailable),
            (CoverageKind::UndeclaredObservation, observed.difference(&declared)),
            (CoverageKind::OutsideDeclaration, window.difference(&declared).difference(&observed)),
        ];
        let mut runs: Vec<_> = classes.iter().flat_map(|(kind, set)| {
            set.ranges().iter().map(|range| CoverageRun { kind: *kind, range: *range })
        }).collect();
        runs.sort_unstable_by_key(|run| run.range);
        let mut totals = CoverageTotals::default();
        for run in &runs {
            totals.add(run);
        }
        CoverageSnapshot { window: self.window, runs, totals }
    }
}

