use super::output;
use crate::parse;
use netplate::dictionary::{DictionaryPages, NameMatch, NodeCursor, NodeKey, NodeSelection};
use netplate::evidence::{assess_window, SignalSummary};
use netplate::reader::{Archive, ArchiveCursor, ObservedWindow, QueryMode, WindowQuery};
use netplate::{NetError, Result};
use std::fs::File;
use std::io::Write;
use std::num::NonZeroUsize;

const NODE_LIMIT: NonZeroUsize = NonZeroUsize::new(100).unwrap();

pub fn nodes(out: &mut dyn Write, path: &str, epoch: &str, realm: Option<&str>, after: Option<&str>) -> Result<()> {
    let epoch = parse(epoch, "epoch")?;
    let mut archive = Archive::open_file(path)?;
    let registry = archive.registries()?;
    let selection = NodeSelection { realm: realm.map(str::to_owned), ..NodeSelection::default() };
    let cursor = after.map(|after| parse(after, "node cursor").map(|after| NodeCursor { epoch, after })).transpose()?;
    let page = DictionaryPages::new(registry.dictionaries.require(epoch)?, NODE_LIMIT).page(&selection, cursor)?;
    for node in page.entries {
        writeln!(out, "node\t{epoch}/{}\t{}\t{}\t{}", node.symbol, node.asset, node.qualified(), node.role)?;
    }
    if let Some(next) = page.next {
        writeln!(out, "next-node\t{}", next.after)?;
    }
    output::io(out, archive.report())
}

pub fn names(out: &mut dyn Write, path: &str, epoch: &str, name: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let registry = archive.registries()?;
    let dictionary = registry.dictionaries.require(parse(epoch, "epoch")?)?;
    let matches = match dictionary.resolve(&parse(name, "name query")?) {
        NameMatch::Unique(symbol) => vec![symbol],
        NameMatch::Several(symbols) => symbols,
        NameMatch::None => Vec::new(),
    };
    for symbol in matches {
        let node = dictionary.require(symbol)?;
        writeln!(out, "name\t{}/{}\t{}\t{}", dictionary.epoch(), symbol, node.asset, node.qualified())?;
    }
    Ok(())
}

pub fn translate(out: &mut dyn Write, path: &str, epoch: &str, symbol: &str, to: &str) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let registry = archive.registries()?;
    let key = NodeKey::new(parse(epoch, "epoch")?, parse(symbol, "symbol")?);
    let asset = registry.dictionaries.node(key)?.asset;
    let destination = registry.dictionaries.translate(key, parse(to, "destination epoch")?)?;
    writeln!(out, "translation\t{key}\t{asset}\t{}", output::absent(destination))?;
    Ok(())
}

fn cursor(input: &str) -> Result<ArchiveCursor> {
    let tokens: Vec<_> = input.split('/').collect();
    let [serial, block, slot] = tokens.as_slice() else {
        return Err(NetError::invalid("expected serial/block/slot"));
    };
    Ok(ArchiveCursor { serial: parse(serial, "serial")?, block: parse(block, "block")?, slot: parse(slot, "slot")? })
}

fn query(owner: NodeKey, direction: &str, range: &str, limit: &str, continuation: Option<&str>) -> Result<WindowQuery> {
    let (mode, cursor) = match continuation {
        None => (QueryMode::Physical, None),
        Some("recent") => (QueryMode::Recent, None),
        Some(point) => (QueryMode::Physical, Some(cursor(point)?)),
    };
    Ok(WindowQuery {
        owner, direction: parse(direction, "direction")?, ports: parse(range, "port range")?,
        size: parse(limit, "page limit")?, mode, cursor,
    })
}

pub enum WindowView {
    Edges,
    Coverage,
    Metrics,
}

pub fn window(
    out: &mut dyn Write, path: &str, [epoch, node, direction, range, limit]: [&str; 5],
    continuation: Option<&str>, view: WindowView,
) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let owner = NodeKey::new(parse(epoch, "epoch")?, parse(node, "symbol")?);
    let request = query(owner, direction, range, limit, continuation)?;
    show_window(out, &mut archive, request, view)
}

pub fn named(out: &mut dyn Write, path: &str, [epoch, name, direction, range, limit]: [&str; 5]) -> Result<()> {
    let mut archive = Archive::open_file(path)?;
    let registry = archive.registries()?;
    let dictionary = if epoch == "latest" {
        registry.dictionaries.latest()?
    } else {
        registry.dictionaries.require(parse(epoch, "epoch")?)?
    };
    let entry = dictionary.require_name(&parse(name, "name query")?)?;
    let request = query(NodeKey::new(dictionary.epoch(), entry.symbol), direction, range, limit, None)?;
    writeln!(out, "selected\t{}\t{}\t{}", request.owner, entry.asset, entry.qualified())?;
    show_window(out, &mut archive, request, WindowView::Edges)
}

fn coverage(out: &mut dyn Write, result: &ObservedWindow, request: WindowQuery) -> Result<()> {
    let evidence = assess_window(result, request);
    for run in evidence.coverage.runs {
        writeln!(out, "coverage\t{}\t{}", run.kind.label(), run.range)?;
    }
    for witness in evidence.witnesses {
        writeln!(out, "support\t{witness}")?;
    }
    Ok(())
}

fn show_window(out: &mut dyn Write, archive: &mut Archive<File>, request: WindowQuery, view: WindowView) -> Result<()> {
    let result = match view {
        WindowView::Edges => archive.window(request)?,
        WindowView::Coverage | WindowView::Metrics => archive.window_all(request)?,
    };
    match view {
        WindowView::Edges => {
            for row in &result.page.rows {
                output::row(out, row)?;
            }
            for fault in &result.page.excluded {
                writeln!(out, "declaration-fault\t{}\t{}\t{}\t{}\t{}",
                    fault.side, fault.origin, fault.port, fault.state.label(), fault.position)?;
            }
            for gap in result.gaps {
                writeln!(out, "gap\t{}\t{}\t{}", gap.owner, gap.ports, gap.reason)?;
            }
        }
        WindowView::Coverage => coverage(out, &result, request)?,
        WindowView::Metrics => {
            let summary = SignalSummary::from_rows(&result.page.rows);
            writeln!(out, "metrics\t{}\t{}\t{}\t{}\t{}\t{}\t{}", summary.count,
                summary.distinct_measures, summary.reported_costs, output::absent(summary.minimum),
                output::absent(summary.maximum), output::absent(summary.capacity_minimum),
                output::absent(summary.capacity_maximum))?;
        }
    }
    output::next(out, &result.page)?;
    output::io(out, archive.report())
}

