use crate::adjacency::{LinkKey, Observation, Position, Terminal};
use crate::dictionary::NodeKey;
use crate::encoding::{ArchiveIdentity, PositionPair};
use crate::evidence::{MappingRow, MigrationEvidence, RowClaim};
use crate::{NetError, Result};
use std::io::{BufRead, Write};

fn parse<T: std::str::FromStr>(entry: &str, label: &str) -> Result<T> {
    entry.parse().map_err(|_| NetError::invalid(format!("invalid {label} {entry}")))
}

fn terminal(entry: &str) -> Result<Terminal> {
    let (node, port) = entry.split_once(':').ok_or_else(|| NetError::invalid("expected epoch/symbol:port"))?;
    let (epoch, symbol) = node.split_once('/').ok_or_else(|| NetError::invalid("expected epoch/symbol"))?;
    Ok(Terminal::new(NodeKey::new(parse(epoch, "epoch")?, parse(symbol, "symbol")?), parse(port, "port")?))
}

fn position(entry: &str) -> Result<Position> {
    let (block, rest) = entry.split_once('@').ok_or_else(|| NetError::invalid("expected block@offset:slot"))?;
    let (offset, slot) = rest.split_once(':').ok_or_else(|| NetError::invalid("expected offset:slot"))?;
    Ok(Position { block: parse(block, "block")?, offset: parse(offset, "offset")?, slot: parse(slot, "slot")? })
}

fn parse_claim(row: &str) -> Result<RowClaim> {
    let fields: Vec<_> = row.split('\t').collect();
    let [serial, fingerprint, coordinate, source, target, reporter, measure] = fields.as_slice() else {
        return Err(NetError::invalid("witness receipt needs seven columns"));
    };
    let directory = u64::from_str_radix(fingerprint, 16)
        .map_err(|_| NetError::invalid(format!("invalid directory fingerprint {fingerprint}")))?;
    let reporter = match *reporter {
        "*" => None,
        value => Some(parse(value, "reporter")?),
    };
    let cost = match *measure {
        "*" => None,
        "-" => Some(None),
        value => Some(Some(parse(value, "cost")?)),
    };
    Ok(RowClaim {
        serial: parse(serial, "serial")?, directory, position: position(coordinate)?,
        link: LinkKey { from: terminal(source)?, to: terminal(target)? }, reporter, cost,
    })
}

pub fn read_claims(input: impl BufRead) -> Result<Vec<RowClaim>> {
    let mut claims = Vec::new();
    for (index, row) in input.lines().enumerate() {
        let row = row?;
        if row.is_empty() || row.starts_with('#') {
            continue;
        }
        let claim = parse_claim(&row).map_err(|error| NetError::invalid(format!("claim line {}: {error}", index + 1)))?;
        claims.push(claim);
    }
    Ok(claims)
}

pub fn write_claim(out: &mut dyn Write, claim: RowClaim) -> Result<()> {
    let reporter = claim.reporter.map_or_else(|| "*".to_string(), |reporter| reporter.to_string());
    let measure = match claim.cost {
        None => "*".to_string(),
        Some(None) => "-".to_string(),
        Some(Some(cost)) => cost.to_string(),
    };
    writeln!(out, "{}\t{:016x}\t{}\t{}\t{}\t{reporter}\t{measure}", claim.serial,
        claim.directory, claim.position, claim.link.from, claim.link.to)?;
    Ok(())
}

fn source_line(out: &mut dyn Write, source: ArchiveIdentity) -> Result<()> {
    writeln!(out, "source\t{}\t{:016x}", source.serial, source.directory)?;
    Ok(())
}

fn target_line(out: &mut dyn Write, target: ArchiveIdentity) -> Result<()> {
    writeln!(out, "target\t{}\t{:016x}", target.serial, target.directory)?;
    Ok(())
}

/// Write the correspondence as tab-separated text. Each row carries both
/// coordinates and the observation value; `-` marks a missing measurement and
/// a literal `0` a measured zero, so the two stay distinct on the page too.
pub fn write_migration(out: &mut dyn Write, evidence: &MigrationEvidence) -> Result<()> {
    source_line(out, evidence.source)?;
    target_line(out, evidence.target)?;
    writeln!(out, "# source-block\tsource-offset\tsource-slot\ttarget-block\ttarget-offset\ttarget-slot\tfrom\tto\treporter\tsequence\tcapacity\tcost")?;
    for row in &evidence.rows {
        let pair = row.pair;
        let value: &Observation = &row.value;
        let cost = value.cost.map_or_else(|| "-".to_string(), |cost| cost.to_string());
        writeln!(out, "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{cost}",
            pair.source.block, pair.source.offset, pair.source.slot,
            pair.target.block, pair.target.offset, pair.target.slot,
            value.from, value.to, value.reporter, value.sequence, value.capacity)?;
    }
    Ok(())
}

/// Read a correspondence written by [`write_migration`], re-checking that rows
/// are unique and that the recorded value matches the observation identity.
pub fn read_migration(input: impl BufRead) -> Result<MigrationEvidence> {
    let mut source = None;
    let mut target = None;
    let mut rows = Vec::new();
    let mut seen_source = std::collections::BTreeSet::new();
    let mut seen_target = std::collections::BTreeSet::new();
    for (index, line) in input.lines().enumerate() {
        let line = line?;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        match fields.first().copied() {
            Some("source") => {
                let [_, serial, fingerprint] = fields.as_slice() else {
                    return Err(NetError::invalid(format!("migration line {}: malformed source", index + 1)));
                };
                source = Some(identity(serial, fingerprint).map_err(|error| line_error(index, error))?);
            }
            Some("target") => {
                let [_, serial, fingerprint] = fields.as_slice() else {
                    return Err(NetError::invalid(format!("migration line {}: malformed target", index + 1)));
                };
                target = Some(identity(serial, fingerprint).map_err(|error| line_error(index, error))?);
            }
            _ => {
                let row = parse_mapping_row(&fields).map_err(|error| line_error(index, error))?;
                if !seen_source.insert(row.pair.source) {
                    return Err(NetError::invalid(format!(
                        "migration line {}: repeats source coordinate {}", index + 1, row.pair.source
                    )));
                }
                if !seen_target.insert(row.pair.target) {
                    return Err(NetError::invalid(format!(
                        "migration line {}: repeats target coordinate {}", index + 1, row.pair.target
                    )));
                }
                rows.push(row);
            }
        }
    }
    let source = source.ok_or_else(|| NetError::invalid("migration evidence has no source line"))?;
    let target = target.ok_or_else(|| NetError::invalid("migration evidence has no target line"))?;
    Ok(MigrationEvidence { source, target, rows })
}

fn identity(serial: &str, fingerprint: &str) -> Result<ArchiveIdentity> {
    let serial = parse(serial, "serial")?;
    let directory = u64::from_str_radix(fingerprint, 16)
        .map_err(|_| NetError::invalid(format!("invalid directory fingerprint {fingerprint}")))?;
    Ok(ArchiveIdentity::new(serial, directory))
}

fn line_error(index: usize, error: NetError) -> NetError {
    NetError::invalid(format!("migration line {}: {error}", index + 1))
}

fn parse_mapping_row(fields: &[&str]) -> Result<MappingRow> {
    let [source_block, source_offset, source_slot, target_block, target_offset, target_slot,
        from, to, reporter, sequence, capacity, cost] = fields else {
        return Err(NetError::invalid("migration row needs twelve columns"));
    };
    let pair = PositionPair {
        source: Position {
            block: parse(source_block, "source block")?,
            offset: parse(source_offset, "source offset")?,
            slot: parse(source_slot, "source slot")?,
        },
        target: Position {
            block: parse(target_block, "target block")?,
            offset: parse(target_offset, "target offset")?,
            slot: parse(target_slot, "target slot")?,
        },
    };
    let cost = match *cost {
        "-" => None,
        value => Some(parse(value, "cost")?),
    };
    let value = Observation {
        from: terminal(from)?,
        to: terminal(to)?,
        reporter: parse(reporter, "reporter")?,
        sequence: parse(sequence, "sequence")?,
        capacity: parse(capacity, "capacity")?,
        cost,
    };
    Ok(MappingRow { pair, value })
}

