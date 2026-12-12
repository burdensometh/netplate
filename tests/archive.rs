use netplate::adjacency::{LinkKey, Timeline};
use netplate::dictionary::NodeKey;
use netplate::encoding::{Kind, Lookup, PhysicalScan, ScanEnd, Version};
use netplate::evidence::{
    locate_witness, MigrationEvidence, PartitionPolicy, PartitionReport, Review, RowClaim,
};
use netplate::portspan::{PortDirection, PortRange, PortSet};
use netplate::reader::{
    migrate, prepare, publish, read_inventory_text, read_migration, repack, write_evidence,
    Archive, ArchivePlan, EpochCensus, PublishOptions, QueryMode, StorageCensus, WindowQuery,
};
use std::fs;
use std::io::{BufReader, Cursor};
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


fn migrate_to(scratch: &Scratch, version: Version, serial: u64, chunk: usize) -> (PathBuf, PathBuf) {
    let old = scratch.0.join(format!("old-{}.np", serial));
    let new = scratch.0.join(format!("new-{}.np", serial));
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    publish(&old, &source, options(Version::V1, serial - 1, 3)).unwrap();
    migrate(&old, &new, options(version, serial, chunk)).unwrap();
    (old, new)
}

#[test]
fn migration_pairs_every_observation_including_repeated_values() {
    let scratch = Scratch::new();
    let (old_path, new_path) = migrate_to(&scratch, Version::V2, 20, 4);
    let mut old = Archive::open_file(&old_path).unwrap();
    let mut new = Archive::open_file(&new_path).unwrap();
    let map = new.migration_map().unwrap().expect("migrated archive carries a map");
    assert_eq!(map.source.serial, old.header().serial);
    assert_eq!(map.target_serial, new.header().serial);

    let old_rows = old.observations(Default::default()).unwrap();
    let new_rows = new.observations(Default::default()).unwrap();
    assert_eq!(map.pairs.len(), old_rows.len());
    assert_eq!(map.pairs.len(), new_rows.len());

    // Every source row maps to a distinct target row and both carry the same
    // observation. Re-sent rows (identical values) still map one by one.
    let mut seen_new = std::collections::BTreeSet::new();
    for pair in &map.pairs {
        assert!(seen_new.insert(pair.target), "target {} reused", pair.target);
        let before = locate_witness(&mut old, pair.source).unwrap();
        let after = locate_witness(&mut new, pair.target).unwrap();
        assert_eq!(before.value, after.value);
    }
    assert_eq!(seen_new.len(), new_rows.len());
    // The sample contains two rows with identical values (lines 38 and 39);
    // both must appear as separate pairs.
    let repeated = old_rows.iter().find(|row| row.position.offset == 446).unwrap();
    assert_eq!(map.target_of(repeated.position).is_some(), true);
}

#[test]
fn migration_keeps_missing_measurements_distinct_from_zero() {
    let scratch = Scratch::new();
    let (_old_path, new_path) = migrate_to(&scratch, Version::V2, 21, 3);
    let mut new = Archive::open_file(&new_path).unwrap();
    let map = new.migration_map().unwrap().unwrap();
    let witnesses: Vec<_> = map.pairs.iter().map(|pair| locate_witness(&mut new, pair.target).unwrap()).collect();
    assert!(witnesses.iter().any(|row| row.value.cost == None));
    assert!(witnesses.iter().any(|row| row.value.cost == Some(0)));
    let missing = witnesses.iter().find(|row| row.value.cost.is_none()).unwrap();
    let zero = witnesses.iter().find(|row| row.value.cost == Some(0)).unwrap();
    assert_ne!(missing.value, zero.value);
}

#[test]
fn delivered_evidence_resolves_old_coordinates_and_rejects_other_versions() {
    let scratch = Scratch::new();
    let (old_path, new_path) = migrate_to(&scratch, Version::V2, 22, 4);
    let evidence_file = scratch.0.join("map.tsv");
    let mut old = Archive::open_file(&old_path).unwrap();
    let mut new = Archive::open_file(&new_path).unwrap();
    let map = new.migration_map().unwrap().unwrap();
    let evidence = MigrationEvidence::build(&mut new, &map).unwrap();
    write_evidence(&evidence_file, &evidence).unwrap();
    let reread = read_migration(BufReader::new(fs::File::open(&evidence_file).unwrap())).unwrap();
    assert_eq!(reread, evidence);

    let mut old_again = Archive::open_file(&old_path).unwrap();
    let mut new_again = Archive::open_file(&new_path).unwrap();
    reread.verify(&mut old_again, &mut new_again).unwrap();

    // The same evidence cannot be paired with a different target version.
    let other = scratch.0.join("other.np");
    repack(&new_path, &other, options(Version::V2, 23, 5)).unwrap();
    let mut other = Archive::open_file(other).unwrap();
    let mut newer = Archive::open_file(&new_path).unwrap();
    assert!(reread.verify(&mut other, &mut newer).is_err());

    // Nor can it be paired with a different source.
    let other_source = scratch.0.join("other-source.np");
    publish(&other_source, &ArchivePlan::from_archive(&mut old).unwrap(), options(Version::V1, 24, 3)).unwrap();
    let mut other_source = Archive::open_file(other_source).unwrap();
    let mut target = Archive::open_file(&new_path).unwrap();
    assert!(reread.verify(&mut other_source, &mut target).is_err());
}

#[test]
fn interrupted_migration_never_publishes_a_partial_correspondence() {
    let scratch = Scratch::new();
    let old_path = scratch.0.join("old.np");
    let new_path = scratch.0.join("new.np");
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    publish(&old_path, &source, options(Version::V1, 30, 3)).unwrap();
    // Leave a pre-existing verified archive and evidence in place.
    migrate(&old_path, &new_path, options(Version::V2, 31, 3)).unwrap();
    let before = fs::read(&new_path).unwrap();
    let mut archive = Archive::open_file(&new_path).unwrap();
    let map = archive.migration_map().unwrap().unwrap();
    let pairs = map.pairs.len();

    // A migration that fails validation never touches the published target,
    // and the target still carries its complete correspondence.
    assert!(repack(&new_path, &new_path, options(Version::V2, 0, 3)).is_err());
    assert_eq!(fs::read(&new_path).unwrap(), before);
    let mut archive = Archive::open_file(&new_path).unwrap();
    assert_eq!(archive.migration_map().unwrap().unwrap().pairs.len(), pairs);

    // A truncated copy of the target cannot open at all, so it cannot expose a
    // correspondence that disagrees with the bytes it has.
    let prefix = &before[..before.len() / 2];
    assert!(Archive::open(Cursor::new(prefix)).is_err());
}

#[test]
fn each_migration_delivers_only_its_own_version_pairing() {
    let scratch = Scratch::new();
    let first = scratch.0.join("first.np");
    let second = scratch.0.join("second.np");
    let third = scratch.0.join("third.np");
    let source = read_inventory_text(Cursor::new(WORKSHOP)).unwrap();
    publish(&first, &source, options(Version::V1, 40, 3)).unwrap();
    migrate(&first, &second, options(Version::V2, 41, 4)).unwrap();
    migrate(&second, &third, options(Version::V2, 42, 2)).unwrap();

    // The map embedded in the newest archive covers exactly the second
    // migration (serial 41 -> 42). It never names the first version, so a
    // redo cannot pair coordinates from one version with evidence from another.
    let mut second = Archive::open_file(&second).unwrap();
    let mut third = Archive::open_file(&third).unwrap();
    let map = third.migration_map().unwrap().unwrap();
    assert_eq!(map.source.serial, 41);
    assert_eq!(map.target_serial, 42);
    let second_rows = second.observations(Default::default()).unwrap();
    for row in &second_rows {
        let target = map.target_of(row.position).expect("previous coordinate resolves");
        let before = locate_witness(&mut second, row.position).unwrap();
        let after = locate_witness(&mut third, target).unwrap();
        assert_eq!(before.value, after.value);
    }
    // A coordinate from the oldest archive is not in this map; it is resolved
    // through the correspondence delivered for the first migration instead.
    assert_ne!(map.source.serial, 40);
}

#[test]
fn embedded_map_round_trips_and_guards_uniqueness() {
    use netplate::encoding::{MigrationTable, PositionPair};
    use netplate::adjacency::Position;

    let scratch = Scratch::new();
    let (old_path, new_path) = migrate_to(&scratch, Version::V2, 60, 3);
    let mut new = Archive::open_file(&new_path).unwrap();
    let map = new.migration_map().unwrap().unwrap();

    // The bytes re-decode to the same table.
    let bytes = map.encode();
    let decoded = MigrationTable::decode(&bytes, 0).unwrap();
    assert_eq!(decoded, map);

    // A table with two rows sharing one target coordinate is rejected.
    let first = map.pairs[0];
    let mut broken = map.clone();
    broken.pairs.push(PositionPair { source: Position { block: 99, offset: 0, slot: 0 }, target: first.target });
    broken.pairs.sort_unstable();
    assert!(MigrationTable::decode(&broken.encode(), 0).is_err());

    // The old archive on its own carries no map, so it cannot silently stand
    // in for the migrated one.
    let mut old = Archive::open_file(&old_path).unwrap();
    assert!(old.migration_map().unwrap().is_none());
}
