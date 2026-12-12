mod analysis;
mod audit;
mod lookup;
mod output;
mod publish;

use netplate::{NetError, Result};
use std::io::Write;

const USAGE: &str = "Netplate offline inventory archive
publish INPUT ARCHIVE VERSION SERIAL ROWS
repack ARCHIVE TARGET VERSION SERIAL ROWS
migrate ARCHIVE TARGET VERSION SERIAL ROWS [EVIDENCE]
resolve ARCHIVE EVIDENCE [SOURCE_BLOCK SOURCE_OFFSET SOURCE_SLOT]
evidence ARCHIVE [TARGET]
export ARCHIVE
manifest ARCHIVE [EPOCH]
inspect ARCHIVE [EPOCH]
verify ARCHIVE EPOCH
block ARCHIVE INDEX
witness ARCHIVE BLOCK OFFSET SLOT
nodes ARCHIVE EPOCH [REALM] [AFTER]
names ARCHIVE EPOCH NAME
translate ARCHIVE EPOCH SYMBOL TARGET_EPOCH
edges ARCHIVE EPOCH SYMBOL out|in RANGE LIMIT [CURSOR|recent]
nameedges ARCHIVE EPOCH|latest NAME out|in RANGE LIMIT
coverage ARCHIVE EPOCH SYMBOL out|in RANGE LIMIT
metrics ARCHIVE EPOCH SYMBOL out|in RANGE LIMIT
closure ARCHIVE EPOCH ROOT
route ARCHIVE EPOCH START END
pair ARCHIVE EPOCH A B
storage ARCHIVE
census ARCHIVE EPOCH
physical ARCHIVE [verify]
degree ARCHIVE EPOCH NODE
partition ARCHIVE EPOCH MIN_CAPACITY MAX_COST|-
corridor ARCHIVE EPOCH START END
compare ARCHIVE FROM_EPOCH TO_EPOCH
occupancy ARCHIVE EPOCH NODE out|in RANGE
port-changes ARCHIVE BEFORE AFTER ASSET out|in RANGE
reporters ARCHIVE EPOCH
claim ARCHIVE BLOCK OFFSET SLOT
review ARCHIVE CLAIMS
declarations ARCHIVE EPOCH NODE RANGE";

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    let Some((command, args)) = args.split_first() else {
        writeln!(out, "{USAGE}")?;
        return Ok(());
    };
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match (command.as_str(), args.as_slice()) {
        ("help" | "--help" | "-h", []) => writeln!(out, "{USAGE}").map_err(Into::into),
        ("publish", [input, path, version, serial, rows]) => publish::pack(out, input, path, version, serial, rows),
        ("repack", [input, path, version, serial, rows]) => publish::migrate(out, input, path, version, serial, rows, None),
        ("migrate", [input, path, version, serial, rows]) => publish::migrate(out, input, path, version, serial, rows, None),
        ("migrate", [input, path, version, serial, rows, evidence]) => {
            publish::migrate(out, input, path, version, serial, rows, Some(evidence))
        }
        ("resolve", [path, evidence, rest @ ..]) if rest.len() == 0 || rest.len() == 3 => {
            publish::resolve(out, path, evidence, rest)
        }
        ("evidence", [path]) => publish::evidence(out, path, None),
        ("evidence", [path, target @ ..]) if target.len() <= 1 => {
            publish::evidence(out, path, target.first().copied())
        }
        ("export", [path]) => publish::export(out, path),
        ("manifest", [path]) => audit::manifest(out, path, None),
        ("manifest", [path, epoch]) => audit::manifest(out, path, Some(epoch)),
        ("inspect", [path]) => audit::inspect(out, path, None),
        ("inspect", [path, epoch]) => audit::inspect(out, path, Some(epoch)),
        ("verify", [path, epoch]) => audit::verify(out, path, epoch),
        ("block", [path, index]) => audit::block(out, path, index),
        ("witness", [path, block, offset, slot]) => audit::witness(out, path, block, offset, slot),
        ("nodes", [path, epoch]) => lookup::nodes(out, path, epoch, None, None),
        ("nodes", [path, epoch, realm]) => lookup::nodes(out, path, epoch, Some(realm), None),
        ("nodes", [path, epoch, realm, after]) => lookup::nodes(out, path, epoch, Some(realm), Some(after)),
        ("names", [path, epoch, name]) => lookup::names(out, path, epoch, name),
        ("translate", [path, epoch, symbol, to]) => lookup::translate(out, path, epoch, symbol, to),
        ("edges", [path, epoch, node, direction, range, limit, rest @ ..]) if rest.len() <= 1 => {
            lookup::window(out, path, [epoch, node, direction, range, limit], rest.first().copied(), lookup::WindowView::Edges)
        }
        ("nameedges", [path, epoch, node, direction, range, limit]) => {
            lookup::named(out, path, [epoch, node, direction, range, limit])
        }
        ("coverage", [path, epoch, node, direction, range, limit]) => {
            lookup::window(out, path, [epoch, node, direction, range, limit], None, lookup::WindowView::Coverage)
        }
        ("metrics", [path, epoch, node, direction, range, limit]) => {
            lookup::window(out, path, [epoch, node, direction, range, limit], None, lookup::WindowView::Metrics)
        }
        ("closure", [path, epoch, root]) => audit::closure(out, path, epoch, root),
        ("route", [path, epoch, start, end]) => audit::route(out, path, epoch, start, end),
        ("pair", [path, epoch, start, end]) => audit::pair(out, path, epoch, start, end),
        ("storage", [path]) => analysis::storage(out, path),
        ("census", [path, epoch]) => analysis::census(out, path, epoch),
        ("physical", [path]) => analysis::physical(out, path, false),
        ("physical", [path, "verify"]) => analysis::physical(out, path, true),
        ("degree", [path, epoch, node]) => analysis::degree(out, path, epoch, node),
        ("partition", [path, epoch, capacity, cost]) => analysis::partition(out, path, epoch, capacity, cost),
        ("corridor", [path, epoch, start, end]) => analysis::corridor(out, path, epoch, start, end),
        ("compare", [path, left, right]) => analysis::compare(out, path, left, right),
        ("occupancy", [path, epoch, node, side, range]) => analysis::occupancies(out, path, epoch, node, side, range),
        ("port-changes", [path, old, new, asset, side, range]) => analysis::port_changes(out, path, [old, new, asset, side, range]),
        ("reporters", [path, epoch]) => analysis::reporters(out, path, epoch),
        ("claim", [path, index, offset, slot]) => analysis::claim(out, path, [index, offset, slot]),
        ("review", [path, claims]) => analysis::review(out, path, claims),
        ("declarations", [path, epoch, node, range]) => analysis::declarations(out, path, epoch, node, range),
        _ => Err(NetError::invalid(format!("unknown invocation for {command}. Run 'netplate help'."))),
    }
}

