use super::output;
use crate::parse;
use netplate::adjacency::Position;
use netplate::evidence::{locate_witness, MigrationEvidence};
use netplate::reader::{
    migrate as migrate_archive, publish, read_migration, read_inventory_text, write_inventory_text,
    write_migration, Archive, ArchivePlan, PublishOptions, PublishReceipt,
};
use netplate::{NetError, Result};
use std::fs::File;
use std::io::{BufReader, Write};

fn options(version: &str, serial: &str, rows: &str) -> Result<PublishOptions> {
    Ok(PublishOptions {
        serial: parse(serial, "archive serial")?,
        version: parse(version, "encoding version")?,
        rows_per_frame: parse(rows, "frame row count")?,
    })
}

fn show(out: &mut dyn Write, receipt: PublishReceipt) -> Result<()> {
    writeln!(out, "published\t{}\t{}\t{}\t{}\t{}\t{:016x}",
        receipt.header.serial, receipt.header.version, receipt.bytes, receipt.footer.frame_count,
        receipt.footer.directory_offset, receipt.footer.directory_sum)?;
    Ok(())
}

pub fn pack(out: &mut dyn Write, input: &str, path: &str, version: &str, serial: &str, rows: &str) -> Result<()> {
    let plan = read_inventory_text(BufReader::new(File::open(input)?))?;
    show(out, publish(path, &plan, options(version, serial, rows)?)?)
}

/// Republish an archive into another layout and deliver the position
/// correspondence. The evidence is written to a sibling file when a path is
/// given; the archive and its evidence are committed by the same call.
pub fn migrate(
    out: &mut dyn Write, source: &str, path: &str, version: &str, serial: &str, rows: &str,
    evidence_path: Option<&str>,
) -> Result<()> {
    let receipt = migrate_archive(source, path, options(version, serial, rows)?)?;
    if let Some(evidence_path) = evidence_path {
        netplate::reader::write_evidence(evidence_path, &receipt.evidence)?;
    }
    writeln!(out, "migration\t{}\t{}\t{}\t{:016x}\t{}\t{:016x}",
        receipt.publication.header.serial, receipt.publication.header.version,
        receipt.publication.bytes, receipt.publication.footer.directory_sum,
        receipt.evidence.source.serial, receipt.evidence.source.directory)?;
    writeln!(out, "pairs\t{}", receipt.evidence.rows.len())?;
    show(out, receipt.publication)
}

fn coords(tokens: &[&str]) -> Result<Position> {
    let [block, offset, slot] = tokens else {
        return Err(NetError::invalid("expected BLOCK OFFSET SLOT"));
    };
    Ok(Position { block: parse(block, "block")?, offset: parse(offset, "offset")?, slot: parse(slot, "slot")? })
}

/// Resolve old coordinates through a delivered correspondence. With no
/// coordinates, every pair is printed; with coordinates, the target
/// observation at that old coordinate is printed and checked against the
/// archive. Passing `-` as the evidence path falls back to the correspondence
/// embedded in the archive, which is what remains usable if the delivery was
/// interrupted after the archive was committed but before the evidence file was
/// written.
pub fn resolve(out: &mut dyn Write, path: &str, evidence_path: &str, position: &[&str]) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let evidence = if evidence_path == "-" {
        let map = archive.migration_map()?
            .ok_or_else(|| NetError::Missing("archive carries no migration correspondence".into()))?;
        MigrationEvidence::build(&mut archive, &map)?
    } else {
        let evidence = read_migration(BufReader::new(File::open(evidence_path)?))?;
        let identity = netplate::encoding::ArchiveIdentity::new(
            archive.header().serial, archive.footer().directory_sum,
        );
        if evidence.target != identity {
            return Err(NetError::invalid("migration evidence belongs to a different target archive version"));
        }
        evidence
    };
    if position.is_empty() {
        for row in &evidence.rows {
            let value = &row.value;
            writeln!(out, "pair\t{}\t{}\t{}\t{}\t{}", row.pair.source, row.pair.target,
                value.from, value.to,
                value.cost.map_or_else(|| "-".to_string(), |cost| cost.to_string()))?;
        }
        return Ok(());
    }
    let source = coords(position)?;
    let row = evidence.rows.iter().find(|row| row.pair.source == source)
        .ok_or_else(|| NetError::Missing(format!("source coordinate {source} in migration evidence")))?;
    let witness = locate_witness(&mut archive, row.pair.target)?;
    if witness.value != row.value {
        return Err(NetError::invalid(format!(
            "migration evidence disagrees with the target archive at {}", row.pair.target
        )));
    }
    writeln!(out, "resolved\t{source}\t{}\t{}\t{}\t{}", row.pair.target,
        witness.value.from, witness.value.to,
        witness.value.cost.map_or_else(|| "-".to_string(), |cost| cost.to_string()))?;
    output::row(out, &netplate::adjacency::Located { value: witness.value, position: row.pair.target })?;
    Ok(())
}

/// Print the correspondence embedded in an archive. When a source archive is
/// named as well, the evidence is verified against both files first.
pub fn evidence(out: &mut dyn Write, path: &str, source: Option<&str>) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let map = archive.migration_map()?
        .ok_or_else(|| NetError::Missing("archive carries no migration correspondence".into()))?;
    let evidence = MigrationEvidence::build(&mut archive, &map)?;
    if let Some(source) = source {
        let mut source_archive = Archive::open_file(source)?;
        evidence.verify(&mut source_archive, &mut archive)?;
        writeln!(out, "verified\t{}\t{:016x}\t{}", evidence.source.serial, evidence.source.directory, evidence.rows.len())?;
    }
    write_migration(&mut *out, &evidence)?;
    Ok(())
}

pub fn export(out: &mut dyn Write, path: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let plan = ArchivePlan::from_archive(&mut archive)?;
    write_inventory_text(&mut *out, &plan)?;
    Ok(())
}
