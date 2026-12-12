use super::{Archive, Registry};
use crate::adjacency::{Gap, Located, Observation, Position};
use crate::dictionary::NodeKey;
use crate::encoding::{
    ArchiveIdentity, Block, Directory, Entry, Footer, Frame, Header, Kind, MigrationTable,
    ObservationPage, Version, HEADER_LEN,
};
use crate::evidence::MigrationEvidence;
use crate::{NetError, Result};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ArchivePlan {
    pub registry: Registry,
    pub observations: Vec<Observation>,
    pub gaps: Vec<Gap>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublishOptions {
    pub serial: u64,
    pub version: Version,
    pub rows_per_frame: NonZeroUsize,
}

impl Default for PublishOptions {
    fn default() -> Self {
        Self {
            serial: 1,
            version: Version::V2,
            rows_per_frame: NonZeroUsize::new(4096).unwrap(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublishReceipt {
    pub header: Header,
    pub footer: Footer,
    pub bytes: u64,
}

/// The result of a migration: the published archive plus the standalone
/// correspondence that names both versions.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MigrationReceipt {
    pub publication: PublishReceipt,
    /// Direct input-to-output correspondence for this migration. The same
    /// correspondence is embedded in the published archive.
    pub evidence: MigrationEvidence,
}

impl MigrationReceipt {
    pub fn is_empty(&self) -> bool {
        self.evidence.rows.is_empty()
    }
}

impl ArchivePlan {
    pub fn validate(&self) -> Result<()> {
        self.registry.dictionaries.latest()?;
        for (owner, _, _) in self.registry.inventory.entries() {
            self.registry.dictionaries.node(owner)?;
        }
        for row in &self.observations {
            row.validate()?;
            self.registry.dictionaries.node(row.from.node)?;
            self.registry.dictionaries.node(row.to.node)?;
            self.registry.reporter(row.reporter)?;
        }
        for gap in &self.gaps {
            self.registry.dictionaries.node(gap.owner)?;
        }
        Ok(())
    }

    pub fn from_archive<R: std::io::Read + std::io::Seek>(archive: &mut Archive<R>) -> Result<Self> {
        let registry = archive.registries()?;
        let mut observations = Vec::new();
        for row in archive.observations(Default::default())? {
            observations.push(row.value);
        }
        let gaps = archive.gaps(Default::default())?;
        let result = Self { registry, observations, gaps };
        result.validate()?;
        Ok(result)
    }
}

struct PublishGuard {
    temp: PathBuf,
    committed: bool,
}

impl Drop for PublishGuard {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

pub struct Prepared {
    guard: PublishGuard,
    target: PathBuf,
    receipt: PublishReceipt,
}

impl Prepared {
    pub fn staged_path(&self) -> &Path {
        &self.guard.temp
    }

    pub fn receipt(&self) -> PublishReceipt {
        self.receipt
    }

    pub fn commit(mut self) -> Result<PublishReceipt> {
        fs::rename(&self.guard.temp, &self.target)?;
        self.guard.committed = true;
        sync_parent(parent(&self.target))?;
        Ok(self.receipt)
    }
}

fn parent(path: &Path) -> &Path {
    path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}

#[cfg(not(unix))]
fn sync_parent(_: &Path) -> Result<()> {
    Ok(())
}

fn scratch(path: &Path) -> Result<(PublishGuard, File)> {
    let name = path.file_name().and_then(|part| part.to_str())
        .ok_or_else(|| NetError::invalid("publication target needs a file name"))?;
    for _ in 0..64 {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let temp = parent(path).join(format!(".{name}.{}.{id}.pending", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => return Ok((PublishGuard { temp, committed: false }, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(NetError::Limit("could not allocate publication path".into()))
}

pub fn prepare(path: impl AsRef<Path>, plan: &ArchivePlan, options: PublishOptions) -> Result<Prepared> {
    prepare_with(path, plan, options, None)
}

fn prepare_with(
    path: impl AsRef<Path>, plan: &ArchivePlan, options: PublishOptions,
    migration: Option<&MigrationTable>,
) -> Result<Prepared> {
    let path = path.as_ref();
    plan.validate()?;
    if options.serial == 0 || options.rows_per_frame.get() > 128_000 {
        return Err(NetError::invalid("invalid publication serial or frame row limit"));
    }
    let (guard, file) = scratch(path)?;
    let receipt = write_archive(file, plan, options, migration)?;
    Ok(Prepared { guard, target: path.to_owned(), receipt })
}

fn write_archive(
    file: File, plan: &ArchivePlan, options: PublishOptions, migration: Option<&MigrationTable>,
) -> Result<PublishReceipt> {
    let writer = BufWriter::new(file);
    let writer = ArchiveWriter::begin(writer, options)?;
    let (mut output, receipt) = writer.record(plan)?.record_migration(migration)?.complete()?;
    output.flush()?;
    output.get_ref().sync_all()?;
    Ok(receipt)
}

pub fn publish(path: impl AsRef<Path>, plan: &ArchivePlan, options: PublishOptions) -> Result<PublishReceipt> {
    prepare(path, plan, options)?.commit()
}

/// Publish the logical inventory in another layout, carrying a position
/// correspondence from the input archive to the new file.
///
/// The correspondence is embedded in the target archive as a single migration
/// frame, so the archive and its evidence can never be separated: a truncated
/// or interrupted copy either lacks the frame entirely or exposes a complete,
/// self-consistent map. The embedded map covers exactly this input-to-output
/// migration; an earlier correspondence carried by the input is not composed
/// into it, so different versions are never mixed in one map.
pub fn migrate(
    input: impl AsRef<Path>, target: impl AsRef<Path>, options: PublishOptions,
) -> Result<MigrationReceipt> {
    if options.serial == 0 || options.rows_per_frame.get() > 128_000 {
        return Err(NetError::invalid("invalid publication serial or frame row limit"));
    }
    let target = target.as_ref();
    let mut archive = Archive::open_file(input.as_ref())?;
    let source_identity = ArchiveIdentity::new(archive.header().serial, archive.footer().directory_sum);
    let source_rows = archive.observations(Default::default())?;
    let plan = ArchivePlan::from_archive(&mut archive)?;
    drop(archive);

    // First pass: write the target without a correspondence to learn the
    // physical coordinates it assigns. The probe is removed on drop.
    let (probe, probe_file) = scratch(target)?;
    write_archive(probe_file, &plan, options, None)?;
    let map = {
        let mut staged = Archive::open_file(probe.temp.as_path())?;
        let target_rows = staged.observations(Default::default())?;
        MigrationTable::build(source_identity, options.serial, &source_rows, &target_rows)?
    };
    drop(probe);

    // Second pass: write the final target with the correspondence embedded.
    let prepared = prepare_with(target, &plan, options, Some(&map))?;
    let evidence = {
        let mut staged = Archive::open_file(prepared.staged_path())?;
        MigrationEvidence::build(&mut staged, &map)?
    };
    let publication = prepared.commit()?;
    Ok(MigrationReceipt { publication, evidence })
}

/// Republish the logical inventory without exporting the correspondence.
/// The target still carries the embedded map from [`migrate`].
pub fn repack(input: impl AsRef<Path>, target: impl AsRef<Path>, options: PublishOptions) -> Result<PublishReceipt> {
    migrate(input, target, options).map(|receipt| receipt.publication)
}

/// Write a delivered correspondence to `path` as text. The write is staged to
/// a sibling `*.pending` file, synced and renamed into place, so an interrupted
/// delivery never leaves a half-written evidence file behind. The evidence
/// names the target archive by serial and directory fingerprint, so a stale
/// evidence file from an earlier migration is rejected rather than paired with
/// the new archive.
pub fn write_evidence(path: impl AsRef<Path>, evidence: &MigrationEvidence) -> Result<()> {
    let path = path.as_ref();
    let (guard, file) = scratch(path)?;
    let mut writer = BufWriter::new(file);
    crate::reader::write_migration(&mut writer, evidence)?;
    writer.flush()?;
    writer.get_ref().sync_all()?;
    drop(writer);
    let mut guard = guard;
    fs::rename(&guard.temp, path)?;
    guard.committed = true;
    sync_parent(parent(path))?;
    Ok(())
}

struct ArchiveWriter<W> {
    output: W,
    options: PublishOptions,
    entries: Vec<Entry>,
    offset: u64,
}

impl<W: Write> ArchiveWriter<W> {
    fn begin(mut output: W, options: PublishOptions) -> Result<Self> {
        let header = Header { version: options.version, serial: options.serial };
        output.write_all(&header.encode())?;
        Ok(Self { output, options, entries: Vec::new(), offset: HEADER_LEN as u64 })
    }

    fn frame(&mut self, kind: Kind, payload: &[u8]) -> Result<(u64, Frame)> {
        let index = u32::try_from(self.entries.len()).map_err(|_| NetError::Limit("too many frames".into()))?;
        let frame = Frame::new(kind, self.options.version, index, payload)?;
        let start = self.offset;
        let end = start.checked_add(frame.full_len()).ok_or_else(|| NetError::Limit("archive length overflow".into()))?;
        self.output.write_all(&frame.encode())?;
        self.output.write_all(payload)?;
        self.offset = end;
        Ok((start, frame))
    }

    fn block(&mut self, block: Block) -> Result<()> {
        let description = block.describe()?;
        let (offset, frame) = self.frame(description.kind, &block.encode(self.options.version)?)?;
        self.entries.push(Entry {
            index: frame.index, kind: frame.kind, epoch: description.key.epoch, owner: description.key.symbol,
            offset, length: frame.full_len() as u32, count: description.count, ports: description.ports, sum: frame.sum,
        });
        Ok(())
    }

    fn record(mut self, plan: &ArchivePlan) -> Result<Self> {
        self.block(Block::Reporters(plan.registry.reporters.clone()))?;
        let mut observations = BTreeMap::<NodeKey, Vec<&Observation>>::new();
        for row in &plan.observations {
            observations.entry(row.from.node).or_default().push(row);
        }
        let mut gaps = BTreeMap::<NodeKey, Vec<&Gap>>::new();
        for gap in &plan.gaps {
            gaps.entry(gap.owner).or_default().push(gap);
        }
        for epoch in plan.registry.dictionaries.epochs() {
            let dictionary = plan.registry.dictionaries.require(epoch)?;
            self.block(Block::Dictionary(dictionary.clone()))?;
            for node in dictionary.nodes() {
                let owner = NodeKey::new(epoch, node.symbol);
                self.record_owner(owner, plan, observations.remove(&owner), gaps.remove(&owner))?;
            }
        }
        Ok(self)
    }

    fn record_owner(
        &mut self, owner: NodeKey, plan: &ArchivePlan,
        observations: Option<Vec<&Observation>>, gaps: Option<Vec<&Gap>>,
    ) -> Result<()> {
        for direction in [crate::portspan::PortDirection::Outgoing, crate::portspan::PortDirection::Incoming] {
            if let Some(inventory) = plan.registry.inventory.get(owner, direction) {
                if !inventory.entries().is_empty() {
                    self.block(Block::Inventory { owner, direction, inventory: inventory.clone() })?;
                }
            }
        }
        let mut observations = observations.unwrap_or_default();
        observations.sort_by_key(|row| row.order());
        for batch in observations.chunks(self.options.rows_per_frame.get()) {
            let rows = batch.iter().map(|row| Located {
                value: (**row).clone(),
                position: Position { block: 0, offset: 0, slot: 0 },
            }).collect();
            self.block(Block::Observations(ObservationPage { owner, rows }))?;
        }
        let mut gaps = gaps.unwrap_or_default();
        gaps.sort_by_key(|gap| gap.ports);
        for batch in gaps.chunks(self.options.rows_per_frame.get()) {
            let rows = batch.iter().map(|gap| (**gap).clone()).collect();
            self.block(Block::Gaps { owner, rows })?;
        }
        Ok(())
    }

    fn record_migration(mut self, migration: Option<&MigrationTable>) -> Result<Self> {
        if let Some(table) = migration {
            if !table.is_empty() {
                self.block(Block::Migration(table.clone()))?;
            }
        }
        Ok(self)
    }

    fn complete(mut self) -> Result<(W, PublishReceipt)> {
        let directory = Directory::new(self.entries.clone(), self.offset)?;
        let payload = directory.encode();
        let (directory_offset, frame) = self.frame(Kind::Directory, &payload)?;
        let tail_len = frame.full_len() as u32;
        let footer = Footer { directory_offset, directory_len: tail_len, frame_count: frame.index, directory_sum: frame.sum };
        let terminal = footer.encode();
        self.output.write_all(&terminal)?;
        let header = Header { serial: self.options.serial, version: self.options.version };
        Ok((self.output, PublishReceipt { header, footer, bytes: self.offset + terminal.len() as u64 }))
    }
}

