use crate::parse;
use netplate::reader::{publish, read_inventory_text, repack, write_inventory_text, Archive, ArchivePlan, PublishOptions, PublishReceipt};
use netplate::Result;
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

pub fn migrate(out: &mut dyn Write, source: &str, path: &str, version: &str, serial: &str, rows: &str) -> Result<()> {
    show(out, repack(source, path, options(version, serial, rows)?)?)
}

pub fn export(out: &mut dyn Write, path: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let plan = ArchivePlan::from_archive(&mut archive)?;
    write_inventory_text(&mut *out, &plan)?;
    Ok(())
}

