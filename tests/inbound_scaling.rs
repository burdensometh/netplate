//! Regression for bounded incoming-port reads.
//!
//! A query for one node's ingress port must not decode observations owned by
//! other nodes. The fixture adds 10,000 unrelated rows (including a single
//! 10,000-row frame that physically precedes the matches) plus wrong-port
//! decoys. Two physical pages of 32 qualifying rows must decode at most 64
//! observation rows in total, while order, cursors and witness coordinates
//! stay exact.

use netplate::adjacency::Located;
use netplate::dictionary::NodeKey;
use netplate::encoding::{Kind, Lookup, Version};
use netplate::evidence::locate_witness;
use netplate::reader::{
    publish, read_inventory_text, Archive, PublishOptions, QueryMode, WindowQuery,
};
use std::fs;
use std::io::Cursor;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "netplate-inbound-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const NOISE: usize = 10_000;
const MATCHES: usize = 70;
const DECOYS: usize = 8;
const PAGE: usize = 32;

fn fixture_tsv() -> String {
    let mut lines = vec![
        "# Inbound scaling regression fixture.".to_string(),
        "reporter\t1\tlocal\talpha\t7".into(),
        "reporter\t2\tlocal\tbeta\t9".into(),
        "reporter\t3\tlocal\tgamma\t4".into(),
        "reporter\t4\tlocal\tdelta\t6".into(),
        // The queried node (epoch 1, symbol 1) and the noisy source node 2.
        "node\t1\t1\t100\tred\ttarget\tjunction".into(),
        "node\t1\t2\t200\tblue\tnoise\tendpoint".into(),
        // Qualifying sources 10..=79, each with one row into 1/9000.
    ];
    for i in 0..MATCHES {
        let sym = 10 + i;
        let asset = 300 + sym;
        lines.push(format!("node\t1\t{sym}\t{asset}\tred\tsrc{sym}\tendpoint"));
    }
    // Wrong-port decoys target the same node but ports 9001..=9008.
    for i in 0..DECOYS {
        let sym = 80 + i;
        let asset = 900 + sym;
        lines.push(format!("node\t1\t{sym}\t{asset}\tred\tdecoy{sym}\tendpoint"));
    }
    lines.push("port\t1\t1\tin\t9000-9008\tshared".into());
    // Ten thousand unrelated observations, all originating at node 2.
    for i in 0..NOISE {
        let source_port = 1000 + i;
        let target_port = 1 + (i % 5000);
        let reporter = 1 + (i % 4);
        let cost = if i % 7 == 0 { "-".to_string() } else { format!("{}", 1 + (i % 9000)) };
        let seq = 100_000 + i as u64;
        let cap = 10 + (i % 90);
        lines.push(format!(
            "edge\t1\t2\t{source_port}\t2\t{target_port}\t{reporter}\t{seq}\t{cap}\t{cost}"
        ));
    }
    // The qualifying rows: physical order follows source symbol ascending.
    for i in 0..MATCHES {
        let src_sym = 10 + i;
        let src_port = 5000 + i;
        let reporter = 1 + (i % 4);
        let cost = if i % 5 == 0 { "-".to_string() } else { format!("{}", 50 + i) };
        let seq = 1 + i as u64;
        let cap = 40 + (i % 40);
        lines.push(format!(
            "edge\t1\t{src_sym}\t{src_port}\t1\t9000\t{reporter}\t{seq}\t{cap}\t{cost}"
        ));
    }
    // Decoys: same target node, adjacent ingress ports that must be excluded.
    for i in 0..DECOYS {
        let src_sym = 80 + i;
        let port = 9001 + i;
        let src_port = 6000 + i;
        lines.push(format!(
            "edge\t1\t{src_sym}\t{src_port}\t1\t{port}\t{}\t{}\t{}\t7",
            1 + (i % 4),
            200 + i as u64,
            30 + i,
        ));
    }
    lines.join("\n") + "\n"
}

fn options(version: Version, rows_per_frame: usize) -> PublishOptions {
    PublishOptions { version, serial: 11, rows_per_frame: NonZeroUsize::new(rows_per_frame).unwrap() }
}

fn query(size: usize, cursor: Option<netplate::reader::ArchiveCursor>) -> WindowQuery {
    WindowQuery {
        owner: NodeKey::new(1, 1),
        ports: "9000".parse().unwrap(),
        direction: netplate::portspan::PortDirection::Incoming,
        size: NonZeroUsize::new(size).unwrap(),
        mode: QueryMode::Physical,
        cursor,
    }
}

/// Brute-force expected physical sequence from an independent archive handle.
fn expected_matches(path: &PathBuf) -> Vec<Located<netplate::adjacency::Observation>> {
    let mut archive = Archive::open_file(path).unwrap();
    let all = archive
        .observations(Lookup { kind: Some(Kind::Observations), epoch: Some(1), ..Lookup::default() })
        .unwrap();
    all.into_iter()
        .filter(|row| {
            row.value.to.node == NodeKey::new(1, 1) && row.value.to.port == 9000
        })
        .collect()
}

fn run_scenario(version: Version, rows_per_frame: usize, label: &str) {
    let scratch = Scratch::new();
    let tsv = scratch.0.join("fixture.tsv");
    let archive_path = scratch.0.join("inbound.np");
    fs::write(&tsv, fixture_tsv()).unwrap();
    let plan = read_inventory_text(Cursor::new(fs::read(&tsv).unwrap())).unwrap();
    publish(&archive_path, &plan, options(version, rows_per_frame)).unwrap();

    let expected = expected_matches(&archive_path);
    assert_eq!(expected.len(), MATCHES, "{label}: fixture should yield 70 matches");

    let mut archive = Archive::open_file(&archive_path).unwrap();

    // First cold page: 32 rows.
    let page1 = archive.window(query(PAGE, None)).unwrap().page;
    assert_eq!(page1.rows.len(), PAGE, "{label}: first page size");
    let cursor1 = page1.next.expect("{label}: page 1 must have a continuation");
    assert_eq!(
        cursor1,
        netplate::reader::ArchiveCursor {
            serial: 11,
            block: expected[PAGE - 1].position.block,
            slot: expected[PAGE - 1].position.slot,
        },
        "{label}: page 1 cursor points at last returned row"
    );
    assert_eq!(&page1.rows[..], &expected[..PAGE], "{label}: page 1 order/values");

    // Second cold-continuation page: another 32 rows. The cumulative decoded
    // observation-row counter must not exceed the two-page budget of 64.
    let page2 = archive.window(query(PAGE, Some(cursor1))).unwrap().page;
    assert_eq!(page2.rows.len(), PAGE, "{label}: second page size");
    let cursor2 = page2.next.expect("{label}: page 2 must have a continuation");
    assert_eq!(
        cursor2,
        netplate::reader::ArchiveCursor {
            serial: 11,
            block: expected[2 * PAGE - 1].position.block,
            slot: expected[2 * PAGE - 1].position.slot,
        },
        "{label}: page 2 cursor"
    );
    assert_eq!(&page2.rows[..], &expected[PAGE..2 * PAGE], "{label}: page 2 order/values");
    let decoded_after_two_pages = archive.report().observation_rows;
    assert!(
        decoded_after_two_pages <= 64,
        "{label}: two pages decoded {decoded_after_two_pages} observation rows, limit 64"
    );
    // The indexed path decodes exactly the 64 returned rows.
    assert_eq!(decoded_after_two_pages, 64, "{label}: expected exact row-level accounting");

    // Drain the remaining pages through the same cursor protocol.
    let mut found = page1.rows;
    found.extend(page2.rows);
    let mut cursor = Some(cursor2);
    while let Some(current) = cursor {
        let page = archive.window(query(PAGE, Some(current))).unwrap().page;
        found.extend(page.rows);
        cursor = page.next;
    }
    assert_eq!(found.len(), MATCHES, "{label}: drained all matches");
    assert_eq!(found, expected, "{label}: full physical sequence matches brute force");

    // Every returned observation must replay through its original witness
    // coordinate on an independent reader.
    let mut witness_archive = Archive::open_file(&archive_path).unwrap();
    for row in &found {
        let proof = locate_witness(&mut witness_archive, row.position).unwrap();
        assert_eq!(proof.value, row.value, "{label}: witness value at {:?}", row.position);
    }

    // A wider range includes the adjacent-port decoys as well.
    let wide = WindowQuery {
        owner: NodeKey::new(1, 1),
        ports: "9000-9008".parse().unwrap(),
        direction: netplate::portspan::PortDirection::Incoming,
        size: NonZeroUsize::new(256).unwrap(),
        mode: QueryMode::Physical,
        cursor: None,
    };
    let wide_page = witness_archive.window(wide).unwrap().page;
    assert_eq!(wide_page.rows.len(), MATCHES + DECOYS, "{label}: range includes decoys");
    assert!(wide_page.next.is_none(), "{label}: wide range fits one page");

    // Recent order is the sequence-descending override over the same set.
    let recent = WindowQuery {
        owner: NodeKey::new(1, 1),
        ports: "9000".parse().unwrap(),
        direction: netplate::portspan::PortDirection::Incoming,
        size: NonZeroUsize::new(10).unwrap(),
        mode: QueryMode::Recent,
        cursor: None,
    };
    let recent_page = archive.window(recent).unwrap().page;
    let sequences: Vec<u64> = recent_page.rows.iter().map(|r| r.value.sequence).collect();
    let expected_recent: Vec<u64> = (MATCHES - 9..=MATCHES).rev().map(|value| value as u64).collect();
    assert_eq!(sequences, expected_recent, "{label}: recent order");
}

#[test]
fn inbound_two_pages_are_bounded_for_v2_large_frames() {
    run_scenario(Version::V2, 128_000, "v2-bigframe");
}

#[test]
fn inbound_two_pages_are_bounded_for_v1_small_frames() {
    run_scenario(Version::V1, 8, "v1-chunk8");
}

/// Several matching rows live in one source frame at consecutive slots (and
/// after unrelated rows); the indexed row decoder must still recover each
/// row and its exact witness coordinate in both encodings.
#[test]
fn inbound_matches_sharing_a_frame_replay_exactly() {
    let tsv = "\
reporter\t1\tlocal\talpha\t7
reporter\t2\tlocal\tbeta\t9
node\t1\t1\t100\tred\ttarget\tjunction
node\t1\t2\t200\tblue\tsource\tendpoint
edge\t1\t2\t100\t1\t9000\t1\t1\t40\t7
edge\t1\t2\t101\t1\t9000\t1\t2\t41\t-
edge\t1\t2\t102\t1\t9000\t2\t3\t42\t9
edge\t1\t2\t103\t1\t9000\t1\t4\t43\t10
edge\t1\t2\t104\t1\t9000\t2\t5\t44\t11
edge\t1\t2\t105\t1\t9000\t1\t6\t45\t12
edge\t1\t2\t200\t2\t500\t1\t10\t9\t1
edge\t1\t2\t201\t2\t501\t1\t11\t9\t2
edge\t1\t2\t202\t2\t502\t1\t12\t9\t3
";
    for version in [Version::V2, Version::V1] {
        let scratch = Scratch::new();
        let tsv_path = scratch.0.join("small.tsv");
        let arch_path = scratch.0.join("small.np");
        fs::write(&tsv_path, tsv).unwrap();
        let plan = read_inventory_text(Cursor::new(tsv.as_bytes())).unwrap();
        publish(&arch_path, &plan, options(version, 128_000)).unwrap();

        let mut expected_archive = Archive::open_file(&arch_path).unwrap();
        let expected: Vec<_> = expected_archive
            .observations(Lookup { kind: Some(Kind::Observations), epoch: Some(1), ..Lookup::default() })
            .unwrap()
            .into_iter()
            .filter(|row| row.value.to.node == NodeKey::new(1, 1) && row.value.to.port == 9000)
            .collect();
        assert_eq!(expected.len(), 6, "{version:?}");

        let mut archive = Archive::open_file(&arch_path).unwrap();
        let mut found = Vec::new();
        let mut cursor = None;
        for _ in 0..3 {
            let page = archive
                .window(WindowQuery {
                    owner: NodeKey::new(1, 1),
                    ports: "9000".parse().unwrap(),
                    direction: netplate::portspan::PortDirection::Incoming,
                    size: NonZeroUsize::new(2).unwrap(),
                    mode: QueryMode::Physical,
                    cursor,
                })
                .unwrap()
                .page;
            found.extend(page.rows);
            cursor = page.next;
        }
        assert_eq!(found, expected, "{version:?}: shared-frame sequence");
        for row in &found {
            let proof = locate_witness(&mut expected_archive, row.position).unwrap();
            assert_eq!(proof.value, row.value, "{version:?}: witness {row:?}");
        }
        // Six rows decoded across three pages of two; no whole-frame over-read.
        assert_eq!(archive.report().observation_rows, 6, "{version:?}");
    }
}

#[test]
fn cli_two_cold_processes_sum_within_budget_and_replay_witness() {
    let scratch = Scratch::new();
    let tsv = scratch.0.join("fixture.tsv");
    let archive_path = scratch.0.join("cli.np");
    fs::write(&tsv, fixture_tsv()).unwrap();
    let bin = env!("CARGO_BIN_EXE_netplate");
    let output = std::process::Command::new(bin)
        .args(["publish", tsv.to_str().unwrap(), archive_path.to_str().unwrap(), "v2", "11", "128000"])
        .output()
        .unwrap();
    assert!(output.status.success(), "publish failed: {}", String::from_utf8_lossy(&output.stderr));

    let run_edges = |cursor: Option<&str>| {
        let mut args = vec![
            "edges", archive_path.to_str().unwrap(), "1", "1", "in", "9000", "32",
        ];
        if let Some(cursor) = cursor {
            args.push(cursor);
        }
        let output = std::process::Command::new(bin).args(&args).output().unwrap();
        assert!(output.status.success(), "edges failed: {}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap()
    };

    let parse = |out: &str| -> (usize, Option<String>, u64, Vec<String>) {
        let mut count = 0;
        let mut cursor = None;
        let mut decoded = 0;
        let mut first_row = None;
        for line in out.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[0] {
                "observation" => {
                    count += 1;
                    if first_row.is_none() {
                        first_row = Some(line.to_string());
                    }
                }
                "next" => cursor = Some(fields[1].to_string()),
                "io" => decoded = fields[7].parse().unwrap(),
                _ => {}
            }
        }
        (count, cursor, decoded, first_row.into_iter().collect())
    };

    let page1 = run_edges(None);
    let (n1, cursor1, d1, first1) = parse(&page1);
    assert_eq!(n1, PAGE);
    assert_eq!(d1 as usize, PAGE);
    let cursor1 = cursor1.expect("page 1 cursor");

    let page2 = run_edges(Some(&cursor1));
    let (n2, _cursor2, d2, first2) = parse(&page2);
    assert_eq!(n2, PAGE);
    assert_eq!(d2 as usize, PAGE);
    assert!(d1 + d2 <= 64, "cold CLI pages decoded {} rows", d1 + d2);

    // The first row of each page replays through the witness command.
    for row_line in [first1.into_iter().next().unwrap(), first2.into_iter().next().unwrap()] {
        let fields: Vec<&str> = row_line.split('\t').collect();
        let witness = std::process::Command::new(bin)
            .args(["witness", archive_path.to_str().unwrap(), fields[7], fields[8], fields[9]])
            .output()
            .unwrap();
        assert!(witness.status.success(), "witness failed: {}", String::from_utf8_lossy(&witness.stderr));
        let stdout = String::from_utf8(witness.stdout).unwrap();
        assert!(stdout.lines().any(|line| line == row_line), "witness did not reproduce row:\n{row_line}\n{stdout}");
    }
}
