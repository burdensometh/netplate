use super::output;
use crate::parse;
use netplate::adjacency::{LinkKey, LinkSnapshot, Position, ReporterBreakdown, Timeline};
use netplate::dictionary::NodeKey;
use netplate::encoding::{PhysicalScan, ScanEnd};
use netplate::evidence::{locate_witness, Corridor, PartitionPolicy, PartitionReport, Review, RowClaim};
use netplate::portspan::{Inventory, OwnerTransition, PortAudit};
use netplate::reader::{read_claims, write_claim, Archive, DeclarationReport, DegreeInventory, EpochCensus, StorageCensus};
use netplate::{NetError, Result};
use std::fs::File;
use std::io::{BufReader, Write};

pub fn storage(out: &mut dyn Write, path: &str) -> Result<()> {
    let archive = Archive::open_file(path)?;
    let totals = StorageCensus::from_archive(&archive)?;
    writeln!(out, "storage\t{}\t{}\t{}", totals.serial, totals.len, totals.metadata_bytes)?;
    for (kind, count) in totals.frame_totals {
        writeln!(out, "kind-bytes\t{}\t{}\t{}\t{}", kind.label(), count.frames, count.bytes, count.records)?;
    }
    for (epoch, count) in totals.epoch_totals {
        writeln!(out, "epoch-bytes\t{epoch}\t{}\t{}\t{}", count.frames, count.bytes, count.records)?;
    }
    if let Some(biggest) = totals.biggest_observation {
        output::entry(out, biggest)?;
    }
    Ok(())
}

pub fn census(out: &mut dyn Write, path: &str, epoch: &str) -> Result<()> {
    let epoch = parse(epoch, "epoch")?;
    let mut archive = Archive::open_file(path)?;
    let result = EpochCensus::from_archive(&mut archive, epoch)?;
    writeln!(out, "census\t{}\t{}\t{}", result.epoch, result.observations, result.unobserved_slots)?;
    for (realm, totals) in result.realms {
        writeln!(out, "realm\t{realm}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            totals.nodes, totals.from, totals.incoming, totals.external, totals.known_cost,
            totals.unknown_cost, output::absent(totals.min_cost), output::absent(totals.max_cost),
            totals.capacity_sum, totals.declared_outgoing.width())?;
        for (label, port) in [("in", totals.declared_incoming), ("out", totals.declared_outgoing)] {
            writeln!(out, "realm-ports\t{realm}\t{label}\t{}\t{}\t{}", port.shared, port.exclusive, port.reserved)?;
        }
    }
    output::io(out, archive.report())
}

pub fn physical(out: &mut dyn Write, path: &str, verify: bool) -> Result<()> {
    let result = PhysicalScan::walk(File::open(path)?, verify)?;
    if let Some(header) = result.header {
        writeln!(out, "physical\t{}\t{}\t{}\t{}", header.version, header.serial, result.len, result.bytes_in_frames())?;
    }
    for row in result.records {
        writeln!(out, "frame\t{}\t{}\t{}\t{}\t{:016x}", row.frame.index, row.frame.kind.label(),
            row.offset, row.frame.full_len(), row.frame.sum)?;
    }
    match result.ending {
        ScanEnd::Empty => writeln!(out, "scan\tempty")?,
        ScanEnd::Partial { offset, remaining } => writeln!(out, "scan\tpartial\t{offset}\t{remaining}")?,
        ScanEnd::Foreign { offset } => writeln!(out, "scan\tforeign\t{offset}")?,
        ScanEnd::Directory { offset, footer, trailing } => {
            writeln!(out, "scan\tdirectory\t{offset}\t{}\t{trailing}", footer.is_some())?;
        }
        ScanEnd::Damaged { offset, detail } => writeln!(out, "scan\tdamaged\t{offset}\t{detail}")?,
    }
    Ok(())
}

pub fn partition(out: &mut dyn Write, path: &str, epoch: &str, capacity: &str, cost: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let registry = archive.registries()?;
    let dictionary = registry.dictionaries.require(epoch)?;
    let graph = archive.graph(epoch)?;
    let policy = PartitionPolicy {
        minimum_capacity: parse(capacity, "minimum capacity")?,
        maximum_cost: if cost == "-" { None } else { Some(parse(cost, "maximum cost")?) },
        include_spares: false,
    };
    let report = PartitionReport::analyze(dictionary, &graph, &policy)?;
    for region in report.partitions {
        for member in region.nodes {
            writeln!(out, "member\t{}\t{member}", region.root)?;
        }
        for witness in region.internal_witnesses {
            writeln!(out, "retained\t{}\t{witness}", region.root)?;
        }
    }
    for boundary in report.boundaries {
        writeln!(out, "boundary\t{}\t{}\t{}\t{}\t{}\t{}", boundary.link.from, boundary.link.to,
            output::absent(boundary.from), output::absent(boundary.to),
            boundary.reason.map_or("one-way", |reason| reason.label()), boundary.witness)?;
    }
    Ok(())
}

pub fn corridor(out: &mut dyn Write, path: &str, epoch: &str, start: &str, end: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let start = NodeKey::new(epoch, parse(start, "source node")?);
    let end = NodeKey::new(epoch, parse(end, "target node")?);
    let registry = archive.registries()?;
    registry.dictionaries.node(start)?;
    registry.dictionaries.node(end)?;
    let graph = archive.graph(epoch)?;
    if let Some(answer) = Corridor::widest(&graph, start, end) {
        writeln!(out, "corridor\t{start}\t{end}\t{}", output::absent(answer.floor))?;
        for hop in answer.hops {
            writeln!(out, "bottleneck-hop\t{}\t{}\t{}\t{}", hop.link.from, hop.link.to, hop.capacity, hop.witness)?;
        }
    } else {
        writeln!(out, "corridor\t{start}\t{end}\tunreachable")?;
    }
    Ok(())
}

pub fn degree(out: &mut dyn Write, path: &str, epoch: &str, node: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let key = NodeKey::new(parse(epoch, "epoch")?, parse(node, "symbol")?);
    let registry = archive.registries()?;
    registry.dictionaries.node(key)?;
    let counts = DegreeInventory::load(&mut archive, key)?;
    writeln!(out, "degree\t{key}\t{}\t{}\t{}\t{}", counts.outgoing_rows, counts.incoming_rows,
        counts.observed_sources, counts.observed_targets)?;
    output::io(out, archive.report())
}

fn delta_witness(out: &mut dyn Write, label: &str, row: Option<LinkSnapshot>) -> Result<()> {
    if let Some(row) = row {
        for (signal, positions) in row.signals {
            for witness in positions {
                writeln!(out, "{label}\t{}\t{}\t{}\t{witness}", signal.reporter,
                    output::absent(signal.cost), signal.capacity)?;
            }
        }
    }
    Ok(())
}

pub fn compare(out: &mut dyn Write, path: &str, left: &str, right: &str) -> Result<()> {
    let left = parse(left, "previous epoch")?;
    let right = parse(right, "current epoch")?;
    let mut archive = Archive::open_file(path)?;
    let registry = archive.registries()?;
    let before = registry.dictionaries.require(left)?;
    let after = registry.dictionaries.require(right)?;
    let timeline = Timeline::compare(before, &archive.graph(left)?, after, &archive.graph(right)?)?;
    writeln!(out, "timeline\t{left}\t{right}\t{}\t{}", timeline.totals.stable_links, timeline.totals.changed_count())?;
    for row in timeline.changes {
        let link = row.link;
        writeln!(out, "change\t{}\t{}:{}\t{}:{}", row.kind.label(), link.source,
            link.source_port, link.target, link.target_port)?;
        delta_witness(out, "old-witness", row.before)?;
        delta_witness(out, "new-witness", row.after)?;
    }
    Ok(())
}

pub fn occupancies(out: &mut dyn Write, path: &str, epoch: &str, node: &str, side: &str, range: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let node = NodeKey::new(epoch, parse(node, "symbol")?);
    let side = parse(side, "direction")?;
    let range = parse(range, "port range")?;
    let registry = archive.registries()?;
    registry.dictionaries.node(node)?;
    let inventory = Inventory::default();
    let declarations = registry.inventory.get(node, side).unwrap_or(&inventory);
    let graph = archive.graph(epoch)?;
    let report = PortAudit::analyze(&graph, node, side, range, declarations);
    for peer in report.affected_peers() {
        writeln!(out, "affected\t{peer}")?;
    }
    for used in report.uses {
        writeln!(out, "usage\t{}\t{}\t{}\t{}\t{}\t{}", used.port, used.occupancy().label(),
            output::absent(used.class), used.distinct_links, used.observations, used.first)?;
        for (peer, witness) in used.first_by_peer {
            writeln!(out, "used-by\t{}\t{}\t{witness}", peer.from, peer.to)?;
        }
    }
    for range in report.unused.ranges() {
        writeln!(out, "unused\t{range}")?;
    }
    Ok(())
}

pub fn port_changes(out: &mut dyn Write, path: &str, [old, new, asset, side, range]: [&str; 5]) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let registry = archive.registries()?;
    let before = registry.dictionaries.require(parse(old, "old epoch")?)?;
    let after = registry.dictionaries.require(parse(new, "new epoch")?)?;
    let changes = OwnerTransition::compare(
        before, after, parse(asset, "asset")?, &registry.inventory,
        parse(side, "direction")?, parse(range, "port range")?,
    )?;
    writeln!(out, "inventory-change\t{}\t{}\t{}\t{}\t{}",
        changes.asset, output::absent(changes.prior), output::absent(changes.current),
        changes.side, changes.coverage.changed_ports())?;
    for entry in changes.coverage.transitions {
        writeln!(out, "range-change\t{}\t{}\t{}\t{}",
            entry.label(), entry.range, output::absent(entry.previous), output::absent(entry.current))?;
    }
    for range in changes.coverage.stable.ranges() {
        writeln!(out, "stable-range\t{range}")?;
    }
    for range in changes.coverage.outside.ranges() {
        writeln!(out, "outside-range\t{range}")?;
    }
    Ok(())
}

pub fn reporters(out: &mut dyn Write, path: &str, epoch: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let epoch = parse(epoch, "epoch")?;
    let registry = archive.registries()?;
    let dictionary = registry.dictionaries.require(epoch)?;
    let graph = archive.graph(epoch)?;
    let breakdown = ReporterBreakdown::measure(dictionary, &graph, &registry.reporters)?;
    for (id, stats) in breakdown.reporters {
        let reporter = registry.reporter(id)?;
        writeln!(out, "source\t{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            reporter.label, reporter.grade, stats.rows, stats.known, stats.missing, stats.zero,
            stats.slots.len(), output::absent(stats.min_seen), output::absent(stats.max_seen),
            output::absent(stats.first), output::absent(stats.last))?;
        for realm in stats.realms {
            writeln!(out, "source-realm\t{id}\t{realm}")?;
        }
    }
    for dispute in breakdown.disagreements {
        writeln!(out, "measurement-spread\t{}\t{}\t{}\t{}\t{}\t{}", dispute.link.from,
            dispute.link.to, dispute.min, dispute.max, dispute.low, dispute.high)?;
    }
    Ok(())
}

pub fn claim(out: &mut dyn Write, path: &str, [block, offset, slot]: [&str; 3]) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let position = Position { block: parse(block, "block")?, offset: parse(offset, "offset")?, slot: parse(slot, "slot")? };
    let witness = locate_witness(&mut archive, position)?;
    let claim = RowClaim {
        serial: archive.header().serial, directory: archive.footer().directory_sum, position,
        link: LinkKey::from(&witness.value), reporter: Some(witness.value.reporter), cost: Some(witness.value.cost),
    };
    write_claim(out, claim)
}

pub fn review(out: &mut dyn Write, path: &str, claims: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let claims = read_claims(BufReader::new(File::open(claims)?))?;
    let report = Review::verify(&mut archive, claims);
    for row in &report.results {
        if row.valid() {
            writeln!(out, "claim-ok\t{}", row.claim.position)?;
        }
        for defect in &row.defects {
            writeln!(out, "claim-fault\t{}\t{}", row.claim.position, defect.label())?;
        }
    }
    for frame in report.frames.values() {
        output::entry(out, frame.entry)?;
    }
    let invalid = report.invalid_count();
    if invalid != 0 {
        return Err(NetError::invalid(format!("{invalid} unconfirmed claims")));
    }
    Ok(())
}

pub fn declarations(out: &mut dyn Write, path: &str, epoch: &str, node: &str, window: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let owner = NodeKey::new(parse(epoch, "epoch")?, parse(node, "symbol")?);
    let report = DeclarationReport::inspect(&mut archive, owner, parse(window, "port range")?)?;
    writeln!(out, "declarations\t{owner}\t{}\t{}", report.inspected, report.verified)?;
    for (label, rows) in [("out", report.source_faults), ("in", report.target_faults)] {
        for row in rows {
            writeln!(out, "declaration-fault\t{label}\t{}\t{}\t{}\t{}",
                row.origin, row.port, row.state.label(), row.position)?;
        }
    }
    Ok(())
}

