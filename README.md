# Netplate

Netplate is a Rust storage engine for offline, directed topology inventory. A published file contains versioned symbol dictionaries, reporter records, port declarations, compressed observation frames, explicit omissions and a seek directory. All data in the bundled example is synthetic and entirely local. The library and its command-line entrypoint use the same reader, archive writer and evidence code. No external service is required.

## Develop and run

Run with Rust 1.85 or newer. Dependencies are provided by the standard library.

```sh
cargo build --locked --offline
cargo test --locked --offline --all-targets
mkdir -p out
target/debug/netplate publish samples/workshop.tsv out/workshop.np v2 17 3
target/debug/netplate manifest out/workshop.np
target/debug/netplate edges out/workshop.np 1 1 out 10-15 2
```

The observation records report both terminals, reporter, sequence, capacity, optional cost, block index, absolute byte offset and slot in that block. Pass `next` to the end of the same `edges` invocation to continue a physical page. `recent` is an unpaged order override. Query a specific coordinate using `witness ARCHIVE BLOCK OFFSET SLOT`, or pass the block index to `block ARCHIVE INDEX` for context. The last `io` row reports opens, metadata bytes, dictionary bytes, decoded nodes, body bytes, body frames and decoded observation rows in that order. Read counters include only work done by the current process.

`coverage ARCHIVE EPOCH SYMBOL out|in RANGE LIMIT` combines a window page with its declarations and known gaps. `metrics` uses the same inputs for the summary of a window page. `nameedges` takes a literal epoch or `latest` plus a name, and `names` can enumerate candidates first. `translate` follows a single asset mapping from one generation to another.

`closure ARCHIVE EPOCH ROOT` emits discovered directed relationships and the available omission context. `route ARCHIVE EPOCH START END` shows a cost estimate with one witness per hop. `pair ARCHIVE EPOCH A B` reports the directions observed between two nodes. `inspect` independently checks physical frame integrity and `verify` resolves an epoch's observations against its dictionary and reporter registry. Commands return tab-separated records and use nonzero exit status for failed operations.

Use `physical ARCHIVE verify` to inspect frame boundaries in order and identify how far a copied file reached. `storage` counts persisted bytes by generation and frame kind. `census`, `degree` and `reporters` describe relationships from the same physical data. `partition` groups mutually reachable nodes under a capacity floor and optional cost ceiling, and `corridor` returns a directed capacity path. `occupancy` and `declarations` show observed port use against inventory. `compare` and `port-changes` compare generations using stable asset identities. `claim` writes a single coordinate receipt that `review` can validate against the referenced archive.

## Text input

Columns are tab-separated. Text is UTF-8 and labels are case-sensitive. Blank lines and lines beginning with `#` are ignored. Records can be interleaved in the input.

| First column | Remaining columns |
| --- | --- |
| node | epoch, symbol, stable asset, realm, name, role (endpoint, junction, boundary, spare) |
| reporter | ID, realm, label, grade (0 to 10) |
| port | epoch, symbol, direction (out, in), inclusive range, class (shared, exclusive, reserved) |
| edge | epoch, source symbol, source port, target symbol, target port, reporter ID, sequence, capacity, cost |
| gap | epoch, source symbol, inclusive range, reason (unobserved, omitted, deferred) |

An epoch has its own symbol space. A stable asset can occupy a different symbol or be absent in a later epoch. `realm/name` selects one node in a generation. A solitary port number is shorthand for a singleton inclusive range. Ports are unsigned 16-bit ordinals and cost is an unsigned 64-bit optional measure. The `-` cost marker represents a missing measurement and survives format round trips. An observation can exist without a corresponding declaration, preserving the original inventory input.

## Encodings and publication

The `publish` command chooses version, positive publication serial and maximum observations per frame. V1 uses fixed width observation columns. V2 uses unsigned variable width values and ascending source port deltas local to each observation frame. Both use the same registry and seek directory contracts. `repack ARCHIVE TARGET VERSION SERIAL ROWS` publishes the logical inventory in another layout, and `migrate` does the same while delivering a position correspondence. `export` writes canonical inventory text. Published files are durable after a sibling staged write, file sync, rename and parent sync on Unix. Archive framing and per-frame fingerprints detect incomplete or inconsistent ordinary storage reads. See [binary format](FORMAT.md) for framing details.

## Migrating positions

`migrate ARCHIVE TARGET VERSION SERIAL ROWS [EVIDENCE]` republishes an archive in another layout and writes one row per directed observation that maps its old coordinate to its new one. Rows are paired by occurrence, so two re-sent observations with identical values still get distinct pairs, and a missing measurement (`-`) never matches a measured zero. The correspondence is embedded in the target archive as a migration frame, so a published archive always carries a self-consistent map even if the delivery of `EVIDENCE` was interrupted. `repack` embeds the same map and discards the standalone file.

Use `evidence ARCHIVE [SOURCE]` to print the embedded correspondence (and verify it against `SOURCE` when given). `resolve ARCHIVE EVIDENCE [BLOCK OFFSET SLOT]` looks an old coordinate up in a delivered file; pass `-` as `EVIDENCE` to fall back to the map embedded in the archive, and omit the coordinate to list every pair. Evidence names both the source and target archive by serial and directory fingerprint, so a correspondence from one migration is rejected rather than paired with a different version. Each migration delivers only its own input-to-output correspondence; migrating again produces a new map from the new input, so evidence from one version is never mixed into another.

