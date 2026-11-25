use crate::adjacency::{LinkKey, Position, Terminal};
use crate::dictionary::NodeKey;
use crate::evidence::RowClaim;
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

