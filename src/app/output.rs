use netplate::adjacency::{Located, Observation};
use netplate::encoding::Entry;
use netplate::reader::{IoReport, QueryPage};
use netplate::Result;
use std::fmt::Display;
use std::io::Write;

pub fn absent<T: Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".into(), |item| item.to_string())
}

pub fn entry(out: &mut dyn Write, frame: Entry) -> Result<()> {
    writeln!(out, "block\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:016x}",
        frame.index, frame.kind.label(), frame.node(), frame.offset, frame.length,
        frame.count, absent(frame.ports), frame.sum)?;
    Ok(())
}

pub fn row(out: &mut dyn Write, row: &Located<Observation>) -> Result<()> {
    let edge = &row.value;
    let position = row.position;
    writeln!(out, "observation\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        edge.from, edge.to, edge.reporter, edge.sequence, edge.capacity, absent(edge.cost),
        position.block, position.offset, position.slot)?;
    Ok(())
}

pub fn io(out: &mut dyn Write, report: IoReport) -> Result<()> {
    writeln!(out, "io\t{}\t{}\t{}\t{}\t{}\t{}\t{}", report.opens, report.metadata_bytes,
        report.dictionary_bytes, report.decoded_nodes, report.body_bytes, report.body_frames, report.observation_rows)?;
    Ok(())
}

pub fn next(out: &mut dyn Write, page: &QueryPage) -> Result<()> {
    if let Some(cursor) = page.next {
        writeln!(out, "next\t{}/{}/{}", cursor.serial, cursor.block, cursor.slot)?;
    }
    Ok(())
}

