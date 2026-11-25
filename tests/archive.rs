use netplate::adjacency::{LinkKey, Timeline};
use netplate::dictionary::NodeKey;
use netplate::encoding::{Kind, Lookup, PhysicalScan, ScanEnd, Version};
use netplate::evidence::{locate_witness, PartitionPolicy, PartitionReport, Review, RowClaim};
use netplate::portspan::{PortDirection, PortRange, PortSet};
use netplate::reader::{
    prepare, publish, read_inventory_text, repack, Archive, ArchivePlan, EpochCensus,
    PublishOptions, QueryMode, StorageCensus, WindowQuery,
};
use std::fs;
use std::io::Cursor;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);
const WORKSHOP: &[u8] = include_bytes!("../samples/workshop.tsv");

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("netplate-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn options(version: Version, serial: u64, chunk: usize) -> PublishOptions {
    PublishOptions { version, serial, rows_per_frame: NonZeroUsize::new(chunk).unwrap() }
}

#[test]
fn inventory_round_trips_both_published_formats() {
    let scratch = Scratch::new();
    let original = scratch.0.join("first.np");
    let newer = scratch.0.join("second.np");
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    publish(&original, &source, options(Version::V1, 1, 3)).unwrap();
    repack(&original, &newer, options(Version::V2, 2, 4)).unwrap();
    let mut old = Archive::open_file(original).unwrap();
    let mut new = Archive::open_file(newer).unwrap();
    assert!(old.inspect(Lookup::default()).faults.is_empty());
    assert!(new.inspect(Lookup::default()).faults.is_empty());
    let old_plan = ArchivePlan::from_archive(&mut old).unwrap();
    let new_plan = ArchivePlan::from_archive(&mut new).unwrap();
    assert_eq!(old_plan, new_plan);
    assert_eq!(source.registry, new_plan.registry);
    assert_eq!(source.observations.len(), new_plan.observations.len());
    let registry = new.registries().unwrap();
    for epoch in registry.dictionaries.epochs() {
        new.verify_relations(&registry, epoch).unwrap();
    }
}

#[test]
fn stage_remains_separate_and_a_reader_keeps_its_open_view() {
    let scratch = Scratch::new();
    let name = scratch.0.join("current.np");
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    publish(&name, &source, options(Version::V1, 3, 3)).unwrap();
    let existing = Archive::open_file(&name).unwrap();
    let staged = prepare(&name, &source, options(Version::V2, 4, 1)).unwrap();
    assert_eq!(Archive::open_file(&name).unwrap().header().serial, 3);
    let temp = staged.staged_path().to_owned();
    assert_eq!(Archive::open_file(&temp).unwrap().header().serial, 4);
    staged.commit().unwrap();
    assert!(!temp.exists());
    assert_eq!(existing.header().serial, 3);
    assert_eq!(Archive::open_file(name).unwrap().header().serial, 4);
}

#[test]
fn forward_pages_and_independent_coordinate_replay_agree() {
    let scratch = Scratch::new();
    let name = scratch.0.join("coordinates.np");
    let plan = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    publish(&name, &plan, options(Version::V2, 5, 2)).unwrap();
    let mut file = Archive::open_file(name).unwrap();
    let lookup = Lookup::nodes(Kind::Observations, NodeKey::new(1, 1), "10-12".parse().unwrap());
    let expected: Vec<_> = file.observations(lookup).unwrap().into_iter()
        .filter(|row| row.value.from.port <= 12).collect();
    let mut query = WindowQuery {
        owner: NodeKey::new(1, 1), ports: "10-12".parse().unwrap(), direction: PortDirection::Outgoing,
        size: NonZeroUsize::new(1).unwrap(), mode: QueryMode::Physical, cursor: None,
    };
    let mut found = Vec::new();
    loop {
        let page = file.window(query).unwrap().page;
        for row in page.rows {
            let proof = locate_witness(&mut file, row.position).unwrap();
            assert_eq!(row.value, proof.value);
            found.push(row);
        }
        let Some(cursor) = page.next else { break };
        query.cursor = Some(cursor);
    }
    assert_eq!(found, expected);
    let row = &found[0];
    let claim = RowClaim {
        serial: file.header().serial,
        directory: file.footer().directory_sum,
        position: row.position,
        link: LinkKey::from(&row.value),
        reporter: Some(row.value.reporter),
        cost: Some(row.value.cost),
    };
    let reviewed = Review::verify(&mut file, [claim, claim]);
    assert!(reviewed.results[0].valid());
    assert!(!reviewed.results[1].valid());
}

#[test]
fn independent_inspection_locates_a_truncated_copy() {
    let scratch = Scratch::new();
    let name = scratch.0.join("original.np");
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    let receipt = publish(&name, &source, options(Version::V2, 6, 3)).unwrap();
    let original = fs::read(&name).unwrap();
    let good = PhysicalScan::walk(Cursor::new(&original), true).unwrap();
    assert_eq!(good.ending, ScanEnd::Directory { offset: receipt.footer.directory_offset, footer: Some(receipt.footer), trailing: 0 });
    let prefix = &original[..receipt.footer.directory_offset as usize];
    let short = PhysicalScan::walk(Cursor::new(prefix), true).unwrap();
    assert!(matches!(short.ending, ScanEnd::Partial { remaining: 0, .. }));
    assert!(Archive::open(Cursor::new(prefix)).is_err());
}

#[test]
fn inclusive_port_boundaries_preserve_the_full_domain() {
    let all = PortSet::new([PortRange::all()]);
    let cut = PortSet::new([PortRange::singleton(0), PortRange::singleton(u16::MAX)]);
    assert_eq!(all.width(), 65_536);
    assert_eq!(all.difference(&cut).ranges(), &["1-65534".parse::<PortRange>().unwrap()]);
    assert_eq!(all.intersection(&cut), cut);
}

#[test]
fn storage_and_topology_reports_derive_from_published_records() {
    let scratch = Scratch::new();
    let name = scratch.0.join("counts.np");
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    let receipt = publish(&name, &source, options(Version::V2, 7, 3)).unwrap();
    let mut archive = Archive::open_file(name).unwrap();
    let physical = StorageCensus::from_archive(&archive).unwrap();
    assert_eq!(physical.frame_totals.values().map(|entry| entry.bytes).sum::<u64>() + physical.metadata_bytes, receipt.bytes);
    let census = EpochCensus::from_archive(&mut archive, 1).unwrap();
    assert_eq!(census.observations, 19);
    assert_eq!(census.unobserved_slots, 4);
    let history = archive.registries().unwrap();
    let older = history.dictionaries.require(1).unwrap();
    let later = history.dictionaries.require(2).unwrap();
    let first = archive.graph(1).unwrap();
    let second = archive.graph(2).unwrap();
    let partitions = PartitionReport::analyze(older, &first, &PartitionPolicy::default()).unwrap();
    let area = partitions.belongs_to(NodeKey::new(1, 1)).unwrap();
    assert!(area.nodes.contains(&NodeKey::new(1, 2)));
    assert!(!area.nodes.contains(&NodeKey::new(1, 7)));
    assert!(partitions.belongs_to(NodeKey::new(1, 6)).is_none());
    let compared = Timeline::compare(older, &first, later, &second).unwrap();
    assert!(compared.totals.new_links > 0);
    assert!(compared.totals.retired_links > 0);
}

