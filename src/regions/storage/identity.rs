//! Headless scenario preflight. Walk the pinned read transaction in logical
//! key order, then hand that same connection to the survey for bake-only maps.
use super::{Header, Result, Store, halo, write_package};
use crate::{
    Landscape, Recipe, Site,
    fingerprint::{Canonical, Section, record, tags},
    regions::{Cache, SIDE, Stream, large::STEP},
};
use rusqlite::{Connection, OpenFlags, limits::Limit};
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, path::Path};

tags!(Landscape { Hillside = 0, Meadow = 1, Street = 2, Town = 3, Highlands = 4 });
record!(Recipe: seed, landscape, side, homes, trees, forest, roadside, rocks, hydrology);

pub(crate) fn recipe_id(recipe: Recipe) -> String {
    let mut section = Section::new("recipe");
    recipe.feed(&mut section);
    section.finish()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bake {
    recipe: String,
    routes: String,
    sites: String,
    terrain: String,
    water: String,
    overview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    navigation: Option<String>,
}

fn read_only(dir: &Path) -> Result<Connection> {
    let dir = dir.canonicalize()?;
    let path = dir.join("regions.sqlite");
    let info = path.symlink_metadata()?;
    if !info.is_file() || info.len() > 384 << 20 {
        return Err("expected regular region package up to 384 MiB".into());
    }
    // A read-only WAL connection can still create shared memory. Only
    // accept a closed standalone rollback-mode file, never recover it.
    let mut header = [0; 20];
    File::open(&path)?.read_exact(&mut header)?;
    if header[18..] != [1, 1] {
        return Err("expected standalone SQLite header without WAL".into());
    }
    for suffix in ["-wal", "-shm", "-journal"] {
        if dir.join(format!("regions.sqlite{suffix}")).try_exists()? {
            return Err("region package has a sidecar".into());
        }
    }
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    // Even a full wet forest row is only 57² × 24 bytes.
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 80 << 10)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN")?;
    let version: i64 = db.query_one("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 2 {
        return Err("scenario requires region schema 2".into());
    }
    // Resolve both columns used by the chunk loader even on an empty table.
    let dirty: bool = db.query_one(
        "SELECT revision != 0 OR EXISTS(SELECT id,change FROM saves) FROM clock",
        [],
        |r| r.get(0),
    )?;
    if dirty {
        return Err("dirty region package: expected zero revision and no saves".into());
    }
    db.query_one("SELECT 1 FROM source", [], |_| Ok(()))?;
    db.query_one("SELECT 1 FROM routes", [], |_| Ok(()))?;
    Ok(db)
}

// Run the same bounded structural checks as the survey first. They prove
// containment, not the exact extent of each baked navigation cover.
fn navigation(store: &Store, header: &Header) -> Result<Option<String>> {
    if store.navigation(header)?.is_none() {
        return Ok(None);
    }
    let db = &store.db;
    let mut section = Section::new("bake/navigation");
    let (version, recipe, counts): (i32, String, [i32; 3]) = db.query_one(
        "SELECT version,recipe,roads,paths,points FROM navigation",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, [r.get(2)?, r.get(3)?, r.get(4)?])),
    )?;
    version.feed(&mut section);
    serde_json::from_str::<Recipe>(&recipe)?.feed(&mut section);
    counts.feed(&mut section);
    let mut lines = db.prepare(
        "SELECT rank,revision,id,level,entrance,opted_out,vertices,points FROM nav_lines ORDER BY rank",
    )?;
    let mut rows = lines.query([])?;
    while let Some(row) = rows.next()? {
        row.get::<_, i32>(0)?.feed(&mut section);
        row.get::<_, i32>(1)?.feed(&mut section);
        row.get_ref(2)?.as_str()?.feed(&mut section);
        row.get_ref(3)?.as_str()?.feed(&mut section);
        row.get::<_, Option<String>>(4)?
            .as_deref()
            .map(serde_json::from_str::<crate::Side>)
            .transpose()?
            .feed(&mut section);
        row.get::<_, i32>(5)?.feed(&mut section);
        row.get::<_, i32>(6)?.feed(&mut section);
        section.blob(row.get_ref(7)?.as_blob()?);
    }
    let mut cover =
        db.prepare("SELECT id,revision,x0,z0,x1,z1 FROM nav_cover ORDER BY id COLLATE BINARY")?;
    let mut rows = cover.query([])?;
    while let Some(row) = rows.next()? {
        row.get_ref(0)?.as_str()?.feed(&mut section);
        for col in 1..=5 {
            row.get::<_, i32>(col)?.feed(&mut section);
        }
    }
    Ok(Some(section.finish()))
}

impl Bake {
    fn walk(store: &Store, header: &Header) -> Result<Self> {
        let db = &store.db;
        let mut recipe = Section::new("bake/recipe");
        // The enclosing manifest also pins the executable that ran the baker.
        "STRG/2/highlands".feed(&mut recipe);
        SIDE.feed(&mut recipe);
        STEP.feed(&mut recipe);
        halo(header.recipe).feed(&mut recipe);
        header.recipe.feed(&mut recipe);

        let mut routes = Section::new("bake/routes");
        // SQLite REAL is f64; bind even changes below the f32 survey's precision.
        let bounds: [f64; 2] = db.query_one("SELECT floor,ceiling FROM routes", [], |r| {
            Ok([r.get(0)?, r.get(1)?])
        })?;
        bounds.feed(&mut routes);
        for group in [&header.roads, &header.paths] {
            group.len().feed(&mut routes);
            for points in group {
                points.feed(&mut routes);
            }
        }

        let mut sites = Section::new("bake/sites");
        // 64 sectors of 240 trees and 64 rocks, plus four houses.
        let count: u32 = db.query_one(
            "SELECT count(*) FROM (SELECT 1 FROM sites LIMIT 19461)",
            [],
            |r| r.get(0),
        )?;
        if count > 19460 {
            return Err("too many baked sites".into());
        }
        count.feed(&mut sites);
        let mut query = db.prepare("SELECT id,x,z,plan FROM sites ORDER BY id COLLATE BINARY")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            row.get_ref(0)?.as_str()?.feed(&mut sites);
            row.get::<_, i32>(1)?.feed(&mut sites);
            row.get::<_, i32>(2)?.feed(&mut sites);
            serde_json::from_str::<Site>(row.get_ref(3)?.as_str()?)?.feed(&mut sites);
        }

        let mut terrain = Section::new("bake/terrain");
        let mut water = Section::new("bake/water");
        let n = store.side / SIDE;
        let count: i32 = db.query_one(
            "SELECT count(*) FROM (SELECT 1 FROM terrain LIMIT 4097)",
            [],
            |r| r.get(0),
        )?;
        if count != n * n {
            return Err("wrong region count".into());
        }
        let mut query = db.prepare("SELECT x,z,samples,water FROM terrain ORDER BY x,z")?;
        let mut rows = query.query([])?;
        for i in 0..count {
            let row = rows.next()?.ok_or("missing terrain row")?;
            let key = [row.get::<_, i32>(0)?, row.get::<_, i32>(1)?];
            if key != [i / n, i % n] {
                return Err("unexpected region key".into());
            }
            key.feed(&mut terrain);
            terrain.blob(row.get_ref(2)?.as_blob()?);
            // NULL (dry recipe), zero bytes (dry region) and a full water
            // field are distinct at every key, regardless of bed elevation.
            key.feed(&mut water);
            let mut checksum = Section::new("bake/region/water");
            if let Some(bytes) = row.get_ref(3)?.as_blob_or_null()? {
                checksum.blob(bytes);
            }
            checksum.finish().feed(&mut water);
        }

        let mut overview = Section::new("bake/overview");
        if Recipe::bake_only(header.recipe.side) {
            let bytes: Vec<u8> = db.query_one("SELECT heights FROM overview", [], |r| r.get(0))?;
            overview.blob(&bytes);
        }
        Ok(Self {
            recipe: recipe.finish(),
            routes: routes.finish(),
            sites: sites.finish(),
            terrain: terrain.finish(),
            water: water.finish(),
            overview: overview.finish(),
            navigation: navigation(store, header)?,
        })
    }

    fn check(&self, expected: &Self) -> Result<()> {
        for (name, a, b) in [
            ("recipe", &self.recipe, &expected.recipe),
            ("routes", &self.routes, &expected.routes),
            ("sites", &self.sites, &expected.sites),
            ("terrain", &self.terrain, &expected.terrain),
            ("water", &self.water, &expected.water),
            ("overview", &self.overview, &expected.overview),
        ] {
            if a != b {
                return Err(format!("bake {name} mismatch").into());
            }
        }
        if self.navigation != expected.navigation {
            return Err("bake navigation mismatch".into());
        }
        Ok(())
    }
}

// The live viewer shares only the immutable bake. Each opening gets its
// own read transaction, worker, resident pages and session edits.
#[cfg(feature = "viewer")]
pub(crate) fn valley(
    root: &Path,
    recipe: Recipe,
    renderer: &crate::render::Renderer,
) -> std::result::Result<Cache, String> {
    let key = recipe_id(recipe);
    // Bump this epoch when generation changes without a recipe change.
    let dir = root.join(format!("river-v1-{key}"));
    let path = dir.join("regions.sqlite");
    let open = || -> Result<Cache> {
        if !path.try_exists()? {
            std::fs::create_dir_all(&dir)?;
            // Publish only a closed, complete database. Concurrent starts
            // can race to publish; neither opens the other's partial bake.
            use std::sync::atomic::{AtomicU64, Ordering};
            static BAKE: AtomicU64 = AtomicU64::new(0);
            let serial = BAKE.fetch_add(1, Ordering::Relaxed);
            let tmp = dir.join(format!("bake-{}-{serial}.sqlite", std::process::id()));
            super::bake(recipe, &tmp, true)?;
            let published = std::fs::hard_link(&tmp, &path);
            std::fs::remove_file(tmp)?;
            if let Err(e) = published
                && e.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(e.into());
            }
        }
        let (store, header) = Store::read(read_only(&dir)?)?;
        if recipe_id(header.recipe) != key {
            return Err("cached recipe does not match the bundled river".into());
        }
        let cache = Cache::from_store(store, header, Some(renderer))?;
        cache.worker.navigation()?;
        Ok(cache)
    };
    open().map_err(|e| format!("River cache {}: {e}", path.display()))
}

pub(crate) struct Verified(Store, Header);

impl Verified {
    pub fn survey(self) -> std::result::Result<Stream, String> {
        Ok(Stream {
            cache: Cache::from_store(self.0, self.1, None)?,
            renderer: None,
        })
    }
}

pub(crate) fn verify(
    dir: &Path,
    layout: &str,
    expected: Option<&Bake>,
) -> Result<(Bake, Verified)> {
    let (store, header) =
        Store::read(read_only(dir)?).map_err(|e| format!("invalid region header: {e}"))?;
    let actual = Bake::walk(&store, &header)?;
    let recipe = header.recipe;
    let wide = Recipe::bake_only(recipe.side);
    let rebuilt = if let Some(expected) = expected {
        actual.check(expected)?;
        None
    } else {
        // Never bless arbitrary rows at authoring time. Rebuild once with
        // this executable, in memory, and compare the logical sections.
        let (db, world) = write_package(recipe, None, actual.navigation.is_some())?;
        let (reference, source) = Store::read(db)?;
        actual.check(&Bake::walk(&reference, &source)?)?;
        Some(world)
    };
    let generated = if wide {
        recipe_id(recipe)
    } else {
        let world = match rebuilt {
            Some(world) => world,
            None => recipe.build()?,
        };
        Section::plan(&world).finish()
    };
    if generated != layout {
        return Err("bake incompatible with authored plan".into());
    }
    Ok((actual, Verified(store, header)))
}
