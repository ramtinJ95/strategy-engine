//! XING v1: length-prefixed index, then concatenated owner pages. The
//! caller pins the import receipt, not a revision read back from disk.
//! It commits to the source bytes, exact topology and every page hash.
use super::{Entrance, Index, Page};
use crate::{
    Command, Session, Site, Span, SpanOrientation, World,
    fingerprint::Section,
    network::Inputs,
    regions::{Key, SIDE, check_point, owner, storage::Result},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAGIC: &[u8; 8] = b"SE-XING1";
const EXTENT: i32 = SIDE * 8;
const INDEX_BYTES: usize = 64 << 10;
const PAGE_RECORD: usize = 16 << 10;
const SITES: usize = 64;
const PACKAGE_BYTES: usize = MAGIC.len() + 4 + INDEX_BYTES + SITES * PAGE_RECORD;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    source: String,
    plan: String,
    span: (String, Span),
    /// Graph roads: pavement minus the ground under closed leaves, the same
    /// inputs a resident route reads. The package has no live gate edits.
    roads: Vec<crate::Road>,
    paths: BTreeMap<String, Entrance>,
    pages: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub key: Key,
    pub bounds: [glam::DVec3; 2],
    length: usize,
    digest: String,
    #[serde(skip)]
    offset: u64,
}

fn span_check(id: &str, span: Span) -> Result<()> {
    crate::validate_id(id)?;
    if span.orientation != SpanOrientation::EastWest {
        return Err("turned spans are not supported".into());
    }
    if span.west_bank.is_some()
        || span.east_bank.is_some()
        || span.north_bank.is_some()
        || span.south_bank.is_some()
    {
        return Err("span banks are not supported".into());
    }
    if span.north_terrace_x.is_some() {
        return Err("terrace links are not supported".into());
    }
    check_point(EXTENT, span.center.into())?;
    Ok(())
}

fn site_check(site: &Site) -> Result<()> {
    if site.level.is_some() {
        return Err("explicitly levelled props and buildings are not supported".into());
    }
    check_point(EXTENT, site.center)?;
    if site.size.max_element() > 8. {
        return Err("crossing sites must fit within 8 m".into());
    }
    Ok(())
}

fn validate(source: &[u8]) -> Result<World> {
    let mut lines = std::str::from_utf8(source)?.lines();
    let Command::Map { plan } = serde_json::from_str(lines.next().ok_or("missing map")?)? else {
        return Err("expected an authored map".into());
    };
    // The pinned plan section cannot change as the trial advances.
    if plan.environment.has_progression() {
        return Err("environment progression is not supported".into());
    }
    if plan.hydrology.is_some() {
        return Err("water (hydrology) is not supported".into());
    }
    if plan.relief.is_some() {
        return Err("relief is not supported".into());
    }
    if plan.terrace.is_some() {
        return Err("terraces are not supported".into());
    }
    if plan.spans.len() != 1 {
        return Err("expected exactly one dry crossing".into());
    }
    for (id, &span) in &plan.spans {
        span_check(id, span)?;
    }
    if plan.sites.len() > SITES {
        return Err("too many crossing sites".into());
    }
    for site in plan.sites.values() {
        site_check(site)?;
    }
    let mut session = Session::default();
    session.execute(Command::Map { plan })?;
    for line in lines {
        let road @ Command::Road { .. } = serde_json::from_str(line)? else {
            return Err("only road commands may follow the map".into());
        };
        session.execute(road)?;
    }
    Ok(session.world)
}

impl Header {
    fn check(&self) -> Result<()> {
        let (id, span) = &self.span;
        span_check(id, *span)?;
        // Same conservative 2 KiB per ordered pair as Highlands. Include
        // both span axes and the flight. Paths aren't graph segments.
        let paths = self.paths.values().filter_map(|p| p.road.as_ref());
        if self.pages.len() > SITES
            || self.paths.len() > SITES
            || self.roads.iter().map(|r| r.len()).sum::<usize>() + 6 > 32
            || paths.clone().map(|r| r.len()).sum::<usize>() > 32
        {
            return Err("crossing navigation exceeds 4 MiB budget".into());
        }
        let mut previous = None;
        for page in &self.pages {
            let [min, max] = page.bounds;
            if previous.is_some_and(|key| key >= page.key)
                || page.key.iter().any(|k| !(0..EXTENT / SIDE).contains(k))
                || !min.cmple(max).all()
            {
                return Err("invalid crossing page directory".into());
            }
            previous = Some(page.key);
        }
        for r in self.roads.iter().chain(paths) {
            if r.len() < 2 || (r.level() != crate::terrain::GROUND && r.level() != id) {
                return Err("invalid crossing road or level".into());
            }
            for &point in r.iter() {
                check_point(EXTENT, point)?;
            }
        }
        Ok(())
    }
}

fn digest(bytes: &[u8]) -> String {
    let mut hash = Section::new("crossing/blob");
    hash.blob(bytes);
    hash.finish()
}

fn receipt(index: &[u8]) -> String {
    let mut hash = Section::new("crossing/revision");
    hash.blob(MAGIC);
    hash.blob(index);
    hash.finish()
}

// All validation, including a round trip through the actual page decoder,
// precedes creation. Never truncate a previously accepted package.
pub(super) fn write(source: &Path, path: &Path) -> Result<String> {
    if !source.symlink_metadata()?.is_file() {
        return Err("expected regular crossing source".into());
    }
    let mut bytes = vec![];
    File::open(source)?
        .take(INDEX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > INDEX_BYTES {
        return Err("crossing source exceeds 64 KiB".into());
    }
    let world = validate(&bytes)?;
    let snapshot = world.snapshot();
    let mut header = Header {
        source: digest(&bytes),
        plan: Section::plan(&world).finish(),
        span: world
            .spans
            .iter()
            .map(|(id, &span)| (id.clone(), span))
            .next()
            .unwrap(),
        roads: crate::network::Inputs::from(&snapshot).roads,
        paths: snapshot
            .paths
            .into_iter()
            .map(|(id, road)| {
                let site = &world.sites[id];
                (
                    id.into(),
                    Entrance {
                        key: owner(EXTENT, site.center),
                        disconnected: site.disconnected,
                        road,
                    },
                )
            })
            .collect(),
        pages: vec![],
    };
    header.check()?;
    let layers = header.layers()?;
    let mut groups = BTreeMap::new();
    for (id, site) in &world.sites {
        groups
            .entry(owner(EXTENT, site.center))
            .or_insert_with(Vec::new)
            .push((id, &site.plan));
    }
    let mut data = vec![];
    for (key, plans) in groups {
        let raw = serde_json::to_vec(&plans)?;
        let page = Page::decode(&layers, key, &raw)?;
        header.pages.push(Record {
            key,
            bounds: page.bounds(),
            length: raw.len(),
            digest: digest(&raw),
            offset: 0,
        });
        data.extend(raw);
    }
    let index = serde_json::to_vec(&header)?;
    if index.len() > INDEX_BYTES {
        return Err("crossing index exceeds 64 KiB".into());
    }
    publish(path, |file| {
        file.write_all(MAGIC)?;
        file.write_all(&(index.len() as u32).to_le_bytes())?;
        file.write_all(&index)?;
        file.write_all(&data)
    })?;
    Ok(receipt(&index))
}

// Reserve a sibling exclusively. Never reclaim a concurrent or abandoned
// import's staging file. Unlike rename, hard_link cannot replace a winner.
fn publish(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let staging = path.with_added_extension("staging");
    let mut file = File::create_new(&staging)?;
    let result = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&staging, path));
    drop(file);
    // Always try to remove our name, preserving any earlier error.
    result.and(fs::remove_file(staging))
}

impl Header {
    fn layers(&self) -> Result<World> {
        Ok(World {
            spans: crate::terrain::Spans::new(BTreeMap::from([self.span.clone()]), None)?,
            ..World::default()
        })
    }
}

fn read(file: &mut File, bytes: &mut [u8]) -> Result<()> {
    match file.read_exact(bytes) {
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err("truncated crossing package".into())
        }
        result => Ok(result?),
    }
}

pub(super) fn open(path: &Path, expected: &str) -> Result<(File, Index)> {
    // Check before open: a FIFO can block even before the first read.
    let info = path.symlink_metadata()?;
    if !info.is_file() || info.len() > PACKAGE_BYTES as u64 {
        return Err(
            format!("expected regular crossing package up to {PACKAGE_BYTES} bytes").into(),
        );
    }
    let mut file = File::open(path)?;
    let mut magic = [0; 8];
    read(&mut file, &mut magic)?;
    if &magic != MAGIC {
        return Err("not a crossing package".into());
    }
    let mut size = [0; 4];
    read(&mut file, &mut size)?;
    let n = u32::from_le_bytes(size) as usize;
    if n > INDEX_BYTES {
        return Err("crossing index exceeds 64 KiB".into());
    }
    let mut bytes = vec![0; n];
    read(&mut file, &mut bytes)?;
    if receipt(&bytes) != expected {
        return Err("crossing source or package revision mismatch".into());
    }
    let mut header: Header = serde_json::from_slice(&bytes)?;
    header.check()?;
    let mut offset = file.stream_position()?;
    for page in &mut header.pages {
        if page.length > PAGE_RECORD {
            return Err("crossing page record exceeds 16 KiB".into());
        }
        page.offset = offset;
        offset += page.length as u64;
    }
    if offset != file.metadata()?.len() {
        return Err("wrong crossing package length".into());
    }
    let layers = header.layers()?;
    let mut inputs = Inputs::from(&layers.snapshot());
    inputs.roads = header.roads;
    Ok((
        file,
        Index {
            layers,
            inputs,
            paths: header.paths,
            pages: header.pages,
            plan: header.plan,
        },
    ))
}

impl Record {
    pub fn load(&self, file: &mut File, layers: &World) -> Result<Page> {
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; self.length];
        read(file, &mut bytes)?;
        if digest(&bytes) != self.digest {
            return Err("crossing page revision mismatch".into());
        }
        Page::decode(layers, self.key, &bytes)
    }
}

impl Page {
    fn decode(layers: &World, key: Key, bytes: &[u8]) -> Result<Self> {
        if bytes.len() > PAGE_RECORD {
            return Err("crossing page record exceeds 16 KiB".into());
        }
        let plans: Vec<(String, Site)> = serde_json::from_slice(bytes)?;
        if plans.is_empty() || plans.len() > SITES {
            return Err("invalid crossing page count".into());
        }
        let mut sites = Vec::with_capacity(plans.len());
        let mut charge = size_of::<Self>() + plans.len() * size_of::<(String, crate::PlacedSite)>();
        for (id, site) in plans {
            site_check(&site)?;
            if owner(EXTENT, site.center) != key {
                return Err("wrong crossing page owner".into());
            }
            let placed = layers.prepare_site(&id, site)?;
            charge += id.capacity() + placed.model.retained_bytes();
            if let Some(s) = &placed.support {
                charge +=
                    size_of::<crate::SiteSupport>() + 2 * size_of::<usize>() + s.level.capacity();
            }
            if charge > super::super::PAGE_BYTES {
                return Err("physical region exceeds 1 MiB".into());
            }
            sites.push((id, placed));
        }
        Ok(Page { key, sites })
    }
}

#[test]
fn failed_write_never_publishes_or_masks_the_original_error() {
    let dir = super::common::TempDir::new("crossing-write");
    let path = dir.0.join("package");
    for lose_staging in [false, true] {
        let error = publish(&path, |file| {
            file.write_all(MAGIC)?;
            assert!(!path.try_exists()?);
            // Also force a cleanup error without leaving a file behind.
            if lose_staging {
                fs::remove_file(dir.0.join("package.staging"))?;
            }
            Err(io::Error::other("write failed"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "write failed");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn failed_sync_never_publishes() {
    use std::os::fd::OwnedFd;

    let dir = super::common::TempDir::new("crossing-sync");
    let path = dir.0.join("package");
    // Pipes reject fsync. Leave the staging name intact: publishing it
    // before sync would succeed, even though the sync itself fails.
    let (_reader, writer) = io::pipe().unwrap();
    let pipe = File::from(OwnedFd::from(writer));
    let expected = pipe.sync_all().unwrap_err();
    let error = publish(&path, |file| {
        file.write_all(MAGIC)?;
        *file = pipe;
        Ok(())
    })
    .unwrap_err();
    assert_eq!(error.raw_os_error(), expected.raw_os_error());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn non_eof_read_errors_are_preserved() {
    let dir = super::common::TempDir::new("crossing-read");
    let mut write_only = File::create(dir.0.join("package")).unwrap();
    let expected = write_only.read_exact(&mut [0]).unwrap_err();
    assert_ne!(expected.kind(), io::ErrorKind::UnexpectedEof);
    let error = read(&mut write_only, &mut [0]).unwrap_err();
    assert_eq!(error.to_string(), expected.to_string());
}

// Supply a matching revision for each malformed directory so rejection
// tests the directory itself, not the integrity check.
#[test]
fn malformed_page_directories_are_rejected_at_open() {
    let dir = super::common::TempDir::new("crossing-directory");
    let source = dir.0.join("source");
    let file = dir.0.join("package");
    std::fs::write(&source, super::tests::ridge()).unwrap();
    write(&source, &file).unwrap();
    let data = std::fs::read(&file).unwrap();
    let end = 12 + u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    for (field, invalid) in [
        ("/pages/1/key", serde_json::json!([3, 3])),
        ("/pages/1/key", serde_json::json!([2, 4])),
        ("/pages/0/key", serde_json::json!([-1, 3])),
        ("/pages/3/key", serde_json::json!([8, 4])),
        ("/pages/0/bounds/0/1", serde_json::json!(500)),
    ] {
        let mut header: serde_json::Value = serde_json::from_slice(&data[12..end]).unwrap();
        *header.pointer_mut(field).unwrap() = invalid;
        let bytes = serde_json::to_vec(&header).unwrap();
        let len = (bytes.len() as u32).to_le_bytes();
        std::fs::write(
            &file,
            [MAGIC.as_slice(), &len, &bytes, &data[end..]].concat(),
        )
        .unwrap();
        assert_eq!(
            open(&file, &receipt(&bytes)).err().unwrap().to_string(),
            "invalid crossing page directory"
        );
    }
}
