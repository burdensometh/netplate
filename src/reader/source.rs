use super::{ArchivePlan, Registry};
use crate::adjacency::{Gap, GapReason, Observation, Reporter, Reporters, Terminal};
use crate::dictionary::{Dictionary, History, Node, NodeKey, NodeRole};
use crate::portspan::{Inventory, InventoryBook, PortClass, PortDeclaration, PortDirection};
use crate::{NetError, Result};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::str::FromStr;

type Inventories = BTreeMap<(NodeKey, PortDirection), Vec<PortDeclaration>>;

#[derive(Default)]
struct SourceRows {
    nodes: BTreeMap<u32, Vec<Node>>,
    reporters: Vec<Reporter>,
    inventories: Inventories,
    observations: Vec<Observation>,
    gaps: Vec<Gap>,
}

struct Fields<'a> {
    input: std::str::Split<'a, char>,
    line: usize,
}

impl<'a> Fields<'a> {
    fn new(line: usize, input: &'a str) -> Self {
        Self { input: input.split('\t'), line }
    }

    fn invalid(&self, message: &str) -> NetError {
        NetError::invalid(format!("line {}: {message}", self.line))
    }

    fn take(&mut self, label: &str) -> Result<&'a str> {
        self.input.next().filter(|value| !value.is_empty())
            .ok_or_else(|| self.invalid(&format!("missing {label}")))
    }

    fn read<T: FromStr>(&mut self, label: &str) -> Result<T> {
        let raw = self.take(label)?;
        raw.parse().map_err(|_| self.invalid(&format!("invalid {label}: {raw}")))
    }

    fn finish(&mut self) -> Result<()> {
        if self.input.next().is_some() {
            return Err(self.invalid("unexpected trailing field"));
        }
        Ok(())
    }
}

impl SourceRows {
    fn push(&mut self, line: usize, input: &str) -> Result<()> {
        let mut fields = Fields::new(line, input);
        match fields.take("row kind")? {
            "node" => self.read_node(&mut fields)?,
            "reporter" => self.read_reporter(&mut fields)?,
            "port" => self.read_port(&mut fields)?,
            "edge" => self.read_edge(&mut fields)?,
            "gap" => self.read_gap(&mut fields)?,
            other => return Err(fields.invalid(&format!("unknown row kind {other}"))),
        }
        fields.finish()
    }

    fn read_node(&mut self, fields: &mut Fields<'_>) -> Result<()> {
        let epoch = fields.read("epoch")?;
        let node = Node::new(
            fields.read("symbol")?,
            fields.read("asset")?,
            fields.take("realm")?,
            fields.take("name")?,
            NodeRole::parse(fields.take("role")?)?,
        )?;
        self.nodes.entry(epoch).or_default().push(node);
        Ok(())
    }

    fn read_reporter(&mut self, fields: &mut Fields<'_>) -> Result<()> {
        let entry = Reporter::new(
            fields.read("reporter")?,
            fields.take("realm")?,
            fields.take("label")?,
            fields.read("grade")?,
        )?;
        self.reporters.push(entry);
        Ok(())
    }

    fn read_port(&mut self, fields: &mut Fields<'_>) -> Result<()> {
        let key = NodeKey::new(fields.read("epoch")?, fields.read("owner")?);
        let direction = fields.read("direction")?;
        let range = fields.read("range")?;
        let class: PortClass = fields.read("class")?;
        self.inventories.entry((key, direction)).or_default().push(PortDeclaration { range, class });
        Ok(())
    }

    fn read_edge(&mut self, fields: &mut Fields<'_>) -> Result<()> {
        let epoch = fields.read("epoch")?;
        let from = Terminal::new(NodeKey::new(epoch, fields.read("source")?), fields.read("source port")?);
        let to = Terminal::new(NodeKey::new(epoch, fields.read("target")?), fields.read("target port")?);
        let reporter = fields.read("reporter")?;
        let sequence = fields.read("sequence")?;
        let capacity = fields.read("capacity")?;
        let cost = match fields.take("cost")? {
            "-" => None,
            amount => Some(amount.parse().map_err(|_| fields.invalid("cost must be '-' or an unsigned integer"))?),
        };
        self.observations.push(Observation { from, to, reporter, sequence, cost, capacity });
        Ok(())
    }

    fn read_gap(&mut self, fields: &mut Fields<'_>) -> Result<()> {
        let owner = NodeKey::new(fields.read("epoch")?, fields.read("owner")?);
        let ports = fields.read("range")?;
        let reason = GapReason::parse(fields.take("reason")?)?;
        self.gaps.push(Gap { owner, ports, reason });
        Ok(())
    }

    fn finish(self) -> Result<ArchivePlan> {
        let mut dictionaries = History::default();
        for (epoch, nodes) in self.nodes {
            dictionaries.publish(Dictionary::new(epoch, nodes)?)?;
        }
        let reporters = Reporters::new(self.reporters)?;
        let mut inventory = InventoryBook::default();
        for ((owner, side), entries) in self.inventories {
            inventory.insert(owner, side, Inventory::new(entries)?)?;
        }
        let registry = Registry { dictionaries, reporters, inventory };
        let plan = ArchivePlan { registry, observations: self.observations, gaps: self.gaps };
        plan.validate()?;
        Ok(plan)
    }
}

pub fn read_inventory_text(input: impl BufRead) -> Result<ArchivePlan> {
    let mut records = SourceRows::default();
    for (index, line) in input.lines().enumerate() {
        let line = line?;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        records.push(index + 1, &line)?;
    }
    records.finish()
}

pub fn write_inventory_text(mut out: impl Write, plan: &ArchivePlan) -> Result<()> {
    for report in plan.registry.reporters.entries() {
        writeln!(out, "reporter\t{}\t{}\t{}\t{}", report.id, report.realm, report.label, report.grade)?;
    }
    for epoch in plan.registry.dictionaries.epochs() {
        for node in plan.registry.dictionaries.require(epoch)?.nodes() {
            writeln!(out, "node\t{epoch}\t{}\t{}\t{}\t{}\t{}",
                node.symbol, node.asset, node.realm, node.name, node.role)?;
        }
    }
    for (owner, direction, inventory) in plan.registry.inventory.entries() {
        for entry in inventory.entries() {
            writeln!(out, "port\t{}\t{}\t{direction}\t{}\t{}", owner.epoch, owner.symbol, entry.range, entry.class)?;
        }
    }
    for row in &plan.observations {
        let cost = row.cost.map_or_else(|| "-".to_string(), |cost| cost.to_string());
        writeln!(out, "edge\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{cost}", row.from.node.epoch,
            row.from.node.symbol, row.from.port, row.to.node.symbol, row.to.port, row.reporter, row.sequence, row.capacity)?;
    }
    for gap in &plan.gaps {
        writeln!(out, "gap\t{}\t{}\t{}\t{}", gap.owner.epoch, gap.owner.symbol, gap.ports, gap.reason)?;
    }
    Ok(())
}

