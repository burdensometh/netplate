use super::output;
use crate::parse;
use netplate::adjacency::{Located, Position};
use netplate::dictionary::NodeKey;
use netplate::encoding::{Block, Lookup};
use netplate::evidence::{compare_links, fingerprint_evidence, locate_witness, Closure, Route};
use netplate::reader::Archive;
use netplate::{NetError, Result};
use std::io::Write;

fn filter(epoch: Option<&str>) -> Result<Lookup> {
    Ok(Lookup { epoch: epoch.map(|value| parse(value, "epoch")).transpose()?, ..Lookup::default() })
}

pub fn manifest(out: &mut dyn Write, path: &str, epoch: Option<&str>) -> Result<()> {
    let archive = Archive::open_file(path)?;
    let header = archive.header();
    let footer = archive.footer();
    writeln!(out, "archive\t{}\t{}\t{}\t{}\t{}\t{:016x}", header.version,
        header.serial, archive.length(), footer.frame_count, footer.directory_offset, footer.directory_sum)?;
    for frame in archive.directory().select(filter(epoch)?) {
        output::entry(out, frame)?;
    }
    output::io(out, archive.report())
}

pub fn inspect(out: &mut dyn Write, path: &str, epoch: Option<&str>) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let check = archive.inspect(filter(epoch)?);
    writeln!(out, "integrity\t{}\t{}", check.verified.len(), check.faults.len())?;
    for (frame, reason) in &check.faults {
        writeln!(out, "fault\t{}\t{}\t{}", frame.index, frame.offset, reason)?;
    }
    output::io(out, archive.report())?;
    if !check.faults.is_empty() {
        return Err(NetError::Incomplete("one or more frames could not be verified".into()));
    }
    Ok(())
}

pub fn verify(out: &mut dyn Write, path: &str, epoch: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let registry = archive.registries()?;
    archive.verify_relations(&registry, epoch)?;
    writeln!(out, "verified\t{epoch}")?;
    output::io(out, archive.report())
}

pub fn block(out: &mut dyn Write, path: &str, index: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let index = parse(index, "block index")?;
    match archive.read_index(index)? {
        Block::Observations(page) => {
            for row in &page.rows {
                output::row(out, row)?;
            }
        }
        Block::Gaps { rows, .. } => {
            for gap in rows {
                writeln!(out, "gap\t{}\t{}\t{}", gap.owner, gap.ports, gap.reason)?;
            }
        }
        Block::Inventory { owner, direction, inventory } => {
            for entry in inventory.entries() {
                writeln!(out, "declaration\t{owner}\t{direction}\t{}\t{}", entry.range, entry.class)?;
            }
        }
        Block::Dictionary(dictionary) => {
            for row in dictionary.nodes() {
                writeln!(out, "node\t{}/{}\t{}\t{}\t{}", dictionary.epoch(), row.symbol, row.asset, row.qualified(), row.role)?;
            }
        }
        Block::Reporters(reporters) => {
            for row in reporters.entries() {
                writeln!(out, "reporter\t{}\t{}\t{}\t{}", row.id, row.realm, row.label, row.grade)?;
            }
        }
        Block::Migration(table) => {
            writeln!(out, "migration\t{}\t{:016x}\t{}", table.source.serial, table.source.directory, table.pairs.len())?;
            for pair in &table.pairs {
                writeln!(out, "migration-pair\t{}\t{}\t{}\t{}\t{}\t{}", pair.source.block, pair.source.offset,
                    pair.source.slot, pair.target.block, pair.target.offset, pair.target.slot)?;
            }
        }
    }
    output::io(out, archive.report())
}

pub fn witness(out: &mut dyn Write, path: &str, block: &str, offset: &str, slot: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let position = Position { block: parse(block, "block")?, offset: parse(offset, "offset")?, slot: parse(slot, "slot")? };
    let found = locate_witness(&mut archive, position)?;
    output::row(out, &Located { value: found.value.clone(), position })?;
    let directory_sum = found.frame.directory_sum;
    writeln!(out, "witness\t{:016x}\t{:016x}", directory_sum, fingerprint_evidence([found]))?;
    Ok(())
}

pub fn closure(out: &mut dyn Write, path: &str, epoch: &str, root: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let root = NodeKey::new(epoch, parse(root, "root")?);
    let registry = archive.registries()?;
    registry.dictionaries.node(root)?;
    let graph = archive.graph(epoch)?;
    let gaps = archive.gaps(Lookup { epoch: Some(epoch), ..Lookup::default() })?;
    let assessment = Closure::from_graph(&graph, root, &gaps);
    let count = assessment.reachable.len();
    writeln!(out, "closure\t{root}\t{}\t{}", assessment.status.label(), count)?;
    for node in assessment.reachable {
        writeln!(out, "reached\t{node}\t{}", output::absent(assessment.discovery.get(&node)))?;
    }
    for node in assessment.open {
        writeln!(out, "open\t{node}")?;
    }
    Ok(())
}

fn position_rows(out: &mut dyn Write, label: &str, positions: impl IntoIterator<Item = Position>) -> Result<()> {
    for position in positions {
        writeln!(out, "{label}\t{}\t{}\t{}", position.block, position.offset, position.slot)?;
    }
    Ok(())
}

pub fn route(out: &mut dyn Write, path: &str, epoch: &str, start: &str, end: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let start = NodeKey::new(epoch, parse(start, "start")?);
    let end = NodeKey::new(epoch, parse(end, "end")?);
    let registry = archive.registries()?;
    registry.dictionaries.node(start)?;
    registry.dictionaries.node(end)?;
    let graph = archive.graph(epoch)?;
    if let Some(route) = Route::cheapest(&graph, start, end) {
        writeln!(out, "route\t{start}\t{end}\t{}\t{}", route.total, route.hops.len())?;
        for hop in route.hops {
            writeln!(out, "hop\t{}\t{}\t{}\t{}\t{}\t{}", hop.link.from, hop.link.to,
                output::absent(hop.cost), hop.position.block, hop.position.offset, hop.position.slot)?;
        }
    } else {
        writeln!(out, "route\t{start}\t{end}\tunreachable")?;
    }
    Ok(())
}

pub fn pair(out: &mut dyn Write, path: &str, epoch: &str, start: &str, end: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let a = NodeKey::new(epoch, parse(start, "first node")?);
    let b = NodeKey::new(epoch, parse(end, "second node")?);
    let registry = archive.registries()?;
    registry.dictionaries.node(a)?;
    registry.dictionaries.node(b)?;
    let graph = archive.graph(epoch)?;
    let evidence = compare_links(&graph, a, b);
    writeln!(out, "pair\t{a}\t{b}\t{}", evidence.status.label())?;
    position_rows(out, "forward", evidence.forward)?;
    position_rows(out, "reverse", evidence.reverse)
}

