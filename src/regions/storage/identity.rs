//! Headless scenario preflight. Walk the pinned read transaction in logical
//! key order, then hand that same connection to the survey for bake-only maps.
use super::{Header, Result, Store, halo, write_package};
use crate::{
    Landscape, Recipe,
    fingerprint::{Canonical, Section, tags},
    regions::{Cache, SIDE, Stream, large::STEP},
};
use rusqlite::{Connection, OpenFlags, limits::Limit};
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, path::Path};

tags!(Landscape { Hillside = 0, Meadow = 1, Street = 2, Town = 3, Highlands = 4 });
impl Canonical for Recipe {
    fn feed(&self, out: &mut Section) {
        let Self {
            seed,
            landscape,
            side,
            homes,
            trees,
            forest,
            roadside,
            rocks,
            hydrology,
            siting,
            crossing,
            walls,
            wings,
            terrace,
        } = self;
        seed.feed(out);
        landscape.feed(out);
        side.feed(out);
        homes.feed(out);
        trees.feed(out);
        forest.feed(out);
        roadside.feed(out);
        rocks.feed(out);
        hydrology.feed(out);
        siting.feed(out);
        if let Some(bridge) = crossing {
            "crossing.v1".feed(out);
            bridge.plot.feed(out);
            // No kit is named so: the settlement chose.
            bridge.kit.unwrap_or("").feed(out);
        }
        // Keep the original identity for recipes without a curtain.
        if !walls.is_empty() {
            "walls.v1".feed(out);
            walls[..].feed(out);
        }
        // And for recipes that grow no wings.
        if *wings > 0 {
            "wings.v1".feed(out);
            wings.feed(out);
        }
        // And for recipes that leave the step between parcels a slope.
        if let Some(terrace) = terrace {
            "terrace.v1".feed(out);
            terrace.wall.name().feed(out);
            terrace.stairs.feed(out);
        }
    }
}

impl Canonical for crate::generate::RecipeWall {
    fn feed(&self, out: &mut Section) {
        let Self {
            kit,
            top,
            points,
            openings,
        } = self;
        points.feed(out);
        openings.feed(out);
        // Stone lines keep the identity they had before kits were data.
        if !kit.is_default() {
            "kit".feed(out);
            kit.name().feed(out);
        }
        if let Some(top) = top {
            "top".feed(out);
            (*top as u8).feed(out);
        }
    }
}

impl<T: Canonical, const N: usize> Canonical for crate::generate::Few<T, N> {
    fn feed(&self, out: &mut Section) {
        self[..].feed(out);
    }
}

impl Canonical for crate::Siting {
    fn feed(&self, out: &mut Section) {
        // Keep pre-bank recipe and navigation identities unchanged.
        match self {
            Self::Pass => {}
            Self::Riverside => "riverside.v1".feed(out),
        }
    }
}

// An invalid recipe has no identity, so it can never match a package
// that was baked from a valid one.
pub(crate) fn recipe_id(recipe: Recipe) -> std::result::Result<String, String> {
    recipe.validate()?;
    let mut section = Section::new("recipe");
    recipe.feed(&mut section);
    Ok(section.finish())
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

// Rows of an optional package table in key order; older packages lack it.
fn table_rows(db: &Connection, table: &str, select: &str) -> Result<Vec<(String, String)>> {
    if !db.table_exists(None, table)? {
        return Ok(Vec::new());
    }
    let mut query = db.prepare(&format!("{select} ORDER BY id COLLATE BINARY"))?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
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
        if let Some(bench) = header.bench {
            bench.feed(&mut routes);
        }
        // Plain roads keep their original identity; native ribbons add their kind.
        header.roads.len().feed(&mut routes);
        for road in &header.roads {
            if let crate::Road::Native {
                native_width,
                cart,
                earthwork,
                ..
            } = road
            {
                "native.v1".feed(&mut routes);
                native_width.feed(&mut routes);
                cart.feed(&mut routes);
                // Roads on natural ground keep their identity.
                if let Some(e) = earthwork {
                    "earthwork.v1".feed(&mut routes);
                    e.feed(&mut routes);
                }
            }
            road[..].feed(&mut routes);
        }
        header.paths.len().feed(&mut routes);
        for points in &header.paths {
            points.feed(&mut routes);
        }
        // Scene roads name baked lines; packages without them keep their identity.
        let scene = table_rows(db, "source_roads", "SELECT id, command FROM source_roads")?;
        if !scene.is_empty() {
            "source_roads.v1".feed(&mut routes);
            scene.len().feed(&mut routes);
            for (key, text) in &scene {
                let crate::Command::Road {
                    id, level, points, ..
                } = serde_json::from_str(text)?
                else {
                    return Err("a source road must be a road command".into());
                };
                key.as_str().feed(&mut routes);
                id.as_str().feed(&mut routes);
                level.feed(&mut routes);
                points[..].feed(&mut routes);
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
            super::baked_plan(row.get_ref(3)?.as_str()?)?.feed(&mut sites);
        }
        // Baked openings; packages without walls keep their identity.
        let openings = table_rows(db, "openings", "SELECT id, '' FROM openings")?;
        if !openings.is_empty() {
            "openings.v1".feed(&mut sites);
            openings.len().feed(&mut sites);
            for (id, _) in &openings {
                id.as_str().feed(&mut sites);
            }
        }
        // Dug races; packages without them keep their identity.
        let races = if super::dug_races(db)? {
            table_rows(db, "races", "SELECT id, rotor FROM races")?
        } else {
            Vec::new()
        };
        if !races.is_empty() {
            "races.v2".feed(&mut sites);
            races.len().feed(&mut sites);
            for (id, rotor) in &races {
                id.as_str().feed(&mut sites);
                rotor.as_str().feed(&mut sites);
            }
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

#[cfg(feature = "viewer")]
pub(crate) mod valley;

pub(crate) struct Verified(Store, Header);

impl Verified {
    pub fn survey(self) -> std::result::Result<Stream, String> {
        Ok(Stream {
            cache: Cache::from_store(self.0, self.1, false)?,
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
    // Rebuild from the package's own source: the recipe and its scene roads.
    let scene = super::source_scene(&store.db)?;
    let rebuilt = if let Some(expected) = expected {
        actual.check(expected)?;
        None
    } else {
        // Never bless arbitrary rows at authoring time. Rebuild once with
        // this executable, in memory, and compare the logical sections.
        let (db, world) = write_package(recipe, &scene, None, actual.navigation.is_some())?;
        let (reference, source) = Store::read(db)?;
        actual.check(&Bake::walk(&reference, &source)?)?;
        Some(world)
    };
    let generated = if wide {
        recipe_id(recipe)?
    } else {
        let world = match rebuilt {
            Some(world) => world,
            None => super::scene_world(recipe, &scene, None)?,
        };
        Section::plan(&world).finish()
    };
    if generated != layout {
        return Err("bake incompatible with authored plan".into());
    }
    Ok((actual, Verified(store, header)))
}

#[cfg(test)]
mod tests {
    use super::{Bake, Store, write_package};

    #[test]
    fn identity_covers_scene_road_names() {
        let (recipe, roads) = crate::regions::bake::scene_source(include_str!(
            "../../../scenes/riverside-cart-road.jsonl"
        ))
        .unwrap();
        let (db, _) = write_package(recipe, &roads, None, true).unwrap();
        let (store, header) = Store::read(db).unwrap();
        let walk = || Bake::walk(&store, &header).unwrap();
        let baked = walk();
        let rename = |from: &str, to: &str| {
            let sql = "UPDATE source_roads SET id=?2 WHERE id=?1";
            store.db.execute(sql, [from, to]).unwrap();
        };
        rename("bank_loop", "bank_lop");
        assert!(walk().check(&baked).is_err());
        rename("bank_lop", "bank_loop");
        walk().check(&baked).unwrap();

        // The verifier rebuilds the same package from its own source roads.
        let dir = std::env::temp_dir().join(format!("scene-identity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("regions.sqlite");
        let _ = std::fs::remove_file(&path);
        super::super::bake(recipe, &roads, &path, true).unwrap();
        let world = super::super::scene_world(recipe, &roads, None).unwrap();
        let layout = crate::fingerprint::Section::plan(&world).finish();
        let verified = super::verify(&dir, &layout, None).map(|(id, _)| id);
        std::fs::remove_dir_all(&dir).unwrap();
        verified.unwrap().check(&baked).unwrap();

        // A race dug for other wheel or race parameters than today's kit
        // is refused when read, never streamed on the old bed.
        let sql = "UPDATE races SET rotor='other kit'";
        assert!(store.db.execute(sql, []).unwrap() > 0);
        let races = |db| super::super::races(db);
        assert!(races(&store.db).is_err());
        // An earlier bake's race table without the record: empty, it holds
        // no races; with a race in it, that race is refused.
        let legacy = "DELETE FROM races; ALTER TABLE races DROP COLUMN rotor";
        store.db.execute_batch(legacy).unwrap();
        assert!(races(&store.db).unwrap().is_empty());
        store
            .db
            .execute("INSERT INTO races VALUES('plot2')", [])
            .unwrap();
        assert!(races(&store.db).is_err());
    }
}
