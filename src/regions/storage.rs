//! Version 1 packages are disposable bakes plus a transactional save layer.
//! The streaming worker owns the only open connection during playback.
use super::{Change, Chunk, Key, SIDE, owner, start};
use crate::{Landscape, PlacedSite, Recipe, Site, terrain::Lattice};
use glam::DVec2;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    path::Path,
    time::Duration,
};

pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

// Forest windows need the ground under the entire crown, even if a
// neighbour isn't resident. 2.5 m max radius + 1 m body, rounded up.
pub(super) fn halo(recipe: Recipe) -> i32 {
    if recipe.forest { 4 } else { 1 }
}

pub(super) struct Header {
    pub recipe: Recipe,
    pub ceiling: f32,
    pub roads: Vec<Vec<DVec2>>,
    pub paths: Vec<Vec<DVec2>>,
    pub revision: i64,
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path.canonicalize()?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")?;
    Ok(db)
}

pub(super) fn bake(recipe: Recipe, path: &Path) -> Result<usize> {
    if recipe.hydrology.is_some() {
        return Err(
            "hydrology requires a resident map; region packages currently store only dry terrain"
                .into(),
        );
    }
    if recipe.landscape != Landscape::Highlands {
        return Err("only highlands recipes support region baking".into());
    }
    let wide = Recipe::bake_only(recipe.side);
    let world = if wide {
        recipe.validate()?;
        let mut session = crate::Session::default();
        recipe.pass(&mut session)?;
        session.world
    } else {
        recipe.build()?
    };
    let map = world.snapshot();
    let roads: Vec<_> = map.roads().collect();
    let paths: Vec<_> = map.paths.values().flatten().collect();
    let side = i32::from(recipe.side);
    let count = side / SIDE;
    // Reserve the name before opening SQLite. Never truncate an old save.
    drop(File::create_new(path)?);
    let write = || -> Result<()> {
        let mut db = connect(path)?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "
            PRAGMA application_id=0x53545247;
            PRAGMA user_version=1;
            CREATE TABLE source(recipe TEXT NOT NULL);
            CREATE TABLE routes(ceiling REAL NOT NULL, roads TEXT NOT NULL, paths TEXT NOT NULL);
            CREATE TABLE terrain(x INTEGER,z INTEGER, samples BLOB NOT NULL, PRIMARY KEY(x,z));
            CREATE TABLE sites(id TEXT PRIMARY KEY, x INTEGER,z INTEGER, plan TEXT NOT NULL,
                FOREIGN KEY(x,z) REFERENCES terrain(x,z));
            CREATE INDEX owners ON sites(x,z);
            CREATE TABLE saves(id TEXT PRIMARY KEY REFERENCES sites(id), change TEXT NOT NULL);
            CREATE TABLE clock(revision INTEGER NOT NULL);
            INSERT INTO clock VALUES(0);",
        )?;
        tx.execute(
            "INSERT INTO source VALUES(?)",
            [serde_json::to_string(&recipe)?],
        )?;
        let ceiling = if wide {
            super::large::write(&tx, recipe, &world, &paths)?
        } else {
            let field = world.relief.as_ref().unwrap();
            let halo = halo(recipe);
            let stride = (SIDE + 1 + 2 * halo) as usize;
            for z in 0..count {
                for x in 0..count {
                    let origin = start(side, [x, z]);
                    let mut bytes = Vec::with_capacity(stride * stride * 4);
                    for j in -halo..=SIDE + halo {
                        for i in -halo..=SIDE + halo {
                            let p = origin + DVec2::new(i.into(), j.into());
                            bytes.extend_from_slice(&(field.height(p) as f32).to_le_bytes());
                        }
                    }
                    tx.execute("INSERT INTO terrain VALUES(?,?,?)", params![x, z, bytes])?;
                }
            }
            world.ceiling()
        };
        tx.execute(
            "INSERT INTO routes VALUES(?,?,?)",
            params![
                ceiling,
                serde_json::to_string(&roads)?,
                serde_json::to_string(&paths)?
            ],
        )?;
        for (id, site) in &world.sites {
            let [x, z] = owner(side, site.center);
            tx.execute(
                "INSERT INTO sites VALUES(?,?,?,?)",
                params![id, x, z, serde_json::to_string(site)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    };
    if let Err(e) = write() {
        if let Err(cleanup) = std::fs::remove_file(path) {
            return Err(format!("{e}; failed to remove incomplete package: {cleanup}").into());
        }
        return Err(e);
    }
    Ok((count * count) as usize)
}

pub(super) struct Store {
    db: Connection,
    side: i32,
    halo: i32,
}

impl Store {
    pub fn open(path: &Path) -> Result<(Self, Header)> {
        let db = connect(path)?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let application: i32 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        if application != i32::from_be_bytes(*b"STRG") || version != 1 {
            return Err("expected version 1 region package".into());
        }
        let source: String = db.query_row("SELECT recipe FROM source", [], |row| row.get(0))?;
        let recipe: Recipe = serde_json::from_str(&source)?;
        recipe.validate()?;
        if recipe.landscape != Landscape::Highlands
            || !(matches!(recipe.side, 96 | 192 | 384) || Recipe::bake_only(recipe.side))
        {
            return Err("invalid region source".into());
        }
        if Recipe::bake_only(recipe.side) {
            let valid: bool = db
                .query_one(
                    "SELECT typeof(heights)='blob' AND length(heights)=? FROM overview",
                    [(i32::from(recipe.side) / super::large::STEP as i32).pow(2)],
                    |row| row.get(0),
                )
                .map_err(|e| format!("invalid region overview: {e}"))?;
            if !valid {
                return Err("invalid region overview data".into());
            }
        }
        let (ceiling, roads, paths): (f32, String, String) =
            db.query_row("SELECT ceiling, roads, paths FROM routes", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        let revision = db.query_row(
            "SELECT min(revision) FROM clock HAVING count(*)=1",
            [],
            |r| r.get(0),
        )?;
        let header = Header {
            recipe,
            ceiling,
            roads: serde_json::from_str(&roads)?,
            paths: serde_json::from_str(&paths)?,
            revision,
        };
        if !(18.0..=32.).contains(&ceiling)
            || header.roads.is_empty()
            || header
                .roads
                .iter()
                .chain(&header.paths)
                .any(|p| p.len() < 2 || !p.iter().copied().all(crate::in_bounds))
        {
            return Err("invalid region geometry".into());
        }
        Ok((
            Self {
                db,
                side: recipe.side.into(),
                halo: halo(recipe),
            },
            header,
        ))
    }

    #[cfg(feature = "viewer")]
    pub fn overview(&self) -> Result<Option<Vec<u8>>> {
        if !Recipe::bake_only(self.side as u16) {
            return Ok(None);
        }
        Ok(Some(self.db.query_one(
            "SELECT heights FROM overview",
            [],
            |row| row.get(0),
        )?))
    }

    pub fn load(&self, coord: Key) -> Result<Chunk> {
        let bytes: Vec<u8> = self.db.query_row(
            "SELECT samples FROM terrain WHERE x=? AND z=?",
            coord,
            |row| row.get(0),
        )?;
        let stride = (SIDE + 1 + 2 * self.halo) as usize;
        if bytes.len() != stride * stride * 4 {
            return Err("wrong region sample count".into());
        }
        let samples: Vec<_> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if samples.iter().any(|h| !(0.0..=14.).contains(h)) {
            return Err("invalid terrain sample".into());
        }
        let grid = Lattice::new(
            start(self.side, coord),
            SIDE as usize,
            self.halo as usize,
            samples,
        );
        let mut sites = BTreeMap::new();
        let mut query = self.db.prepare_cached(
            "SELECT id, plan, change FROM sites LEFT JOIN saves USING(id)
             WHERE x=? AND z=? ORDER BY id",
        )?;
        let mut rows = query.query(coord)?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let mut plan: Site = serde_json::from_str(&row.get::<_, String>(1)?)?;
            crate::validate_id(&id)?;
            crate::validate_site(&plan)?;
            if owner(self.side, plan.center) != coord
                || plan.size.max_element() > 5.
                || (plan.high_crown && self.halo < 4)
                || plan.prop.is_some() == plan.door.is_some()
            {
                return Err(format!("invalid baked site {id}").into());
            }
            if let Some(data) = row.get::<_, Option<String>>(2)? {
                let edit: Change = serde_json::from_str(&data)?;
                if edit.id() != id {
                    return Err("mismatched save identity".into());
                }
                if !edit.apply(&mut plan)? {
                    continue;
                }
            }
            let y = if plan.center.abs().max_element() >= f64::from(self.side / 2) {
                0.
            } else {
                grid.height(plan.center) as f32
            };
            let placed = PlacedSite::assemble(&id, plan, y, Some(&grid));
            sites.insert(id, placed);
        }
        Ok(Chunk { grid, sites })
    }

    pub fn save(&mut self, changes: Vec<Change>) -> Result<(i64, BTreeSet<Key>)> {
        if changes.is_empty() || changes.len() > 308 {
            return Err("save requires 1..308 changes".into());
        }
        let tx = self.db.transaction()?;
        let mut touched = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for change in &changes {
            let id = change.id();
            if !ids.insert(id) {
                return Err(format!("duplicate change for {id}").into());
            }
            let (owner, data): (Key, String) = tx
                .query_row("SELECT x,z,plan FROM sites WHERE id=?", [id], |r| {
                    Ok(([r.get(0)?, r.get(1)?], r.get(2)?))
                })
                .optional()?
                .ok_or_else(|| format!("unknown site {id}"))?;
            change.apply(&mut serde_json::from_str(&data)?)?;
            tx.execute(
                "INSERT INTO saves VALUES(?,?) ON CONFLICT(id) DO UPDATE SET change=excluded.change",
                params![id,serde_json::to_string(change)?]
            )?;
            touched.insert(owner);
        }
        let revision = tx.query_row(
            "UPDATE clock SET revision=revision+1 RETURNING revision",
            [],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok((revision, touched))
    }
}
