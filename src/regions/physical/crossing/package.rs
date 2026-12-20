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
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAGIC: &[u8; 8] = b"SE-XING1";
const EXTENT: i32 = SIDE * 8;
const INDEX_BYTES: usize = 64 << 10;
const PAGE_RECORD: usize = 16 << 10;
const SITES: usize = 64;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    source: String,
    plan: String,
    span: (String, Span),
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
    if plan.relief.is_some() {
        return Err("relief is not supported".into());
    }
    if plan.hydrology.is_some() {
        return Err("water (hydrology) is not supported".into());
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
        if self.pages.len() > SITES
            || self.paths.len() > SITES
            || self.roads.iter().map(|r| r.len()).sum::<usize>() + 6 > 32
            || self
                .paths
                .values()
                .filter_map(|p| p.road.as_ref())
                .map(|r| r.len())
                .sum::<usize>()
                > 32
        {
            return Err("crossing navigation exceeds 4 MiB budget".into());
        }
        for r in self
            .roads
            .iter()
            .chain(self.paths.values().filter_map(|p| p.road.as_ref()))
        {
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
// precedes create_new. Never truncate a previously accepted package.
pub(super) fn write(source: &Path, path: &Path) -> Result<String> {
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
        roads: snapshot.roads().cloned().collect(),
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
    let mut file = File::create_new(path)?;
    let result = (|| {
        file.write_all(MAGIC)?;
        file.write_all(&(index.len() as u32).to_le_bytes())?;
        file.write_all(&index)?;
        file.write_all(&data)?;
        file.sync_all()
    })();
    if let Err(e) = result {
        drop(file);
        std::fs::remove_file(path)?;
        return Err(e.into());
    }
    Ok(receipt(&index))
}

impl Header {
    fn layers(&self) -> Result<World> {
        Ok(World {
            spans: crate::terrain::Spans::new(BTreeMap::from([self.span.clone()]), None)?,
            ..World::default()
        })
    }
}

pub(super) fn open(file: &mut File, expected: &str) -> Result<Index> {
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    if &magic != MAGIC {
        return Err("not a crossing package".into());
    }
    let mut size = [0; 4];
    file.read_exact(&mut size)?;
    let n = u32::from_le_bytes(size) as usize;
    if n > INDEX_BYTES {
        return Err("crossing index exceeds 64 KiB".into());
    }
    let mut bytes = vec![0; n];
    file.read_exact(&mut bytes)?;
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
    Ok(Index {
        layers,
        inputs,
        paths: header.paths,
        pages: header.pages,
        plan: header.plan,
    })
}

impl Record {
    pub fn load(&self, file: &mut File, layers: &World) -> Result<Page> {
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = vec![0; self.length];
        file.read_exact(&mut bytes)?;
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
