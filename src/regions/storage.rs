//! Disposable bakes plus a transactional save layer. Version 1 is dry;
//! version 2 stores signed beds and optional water, never inferred at load.
//! The streaming worker owns the only open connection during playback.
pub(crate) mod identity;

use super::{Change, Chunk, Key, SIDE, owner, start};
use crate::{
    Landscape, PlacedSite, Recipe, Relief, Site,
    barrier::seat::Seat,
    fingerprint::{Canonical, Section},
    state::{Fields, Saved},
    terrain::{Lattice, Sample},
};
use glam::{DVec2, Vec2};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::File,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

/// A private directory removed when dropped, after any SQLite reader in it
/// has closed.
pub(super) struct Temporary(pub(super) std::path::PathBuf);

impl Temporary {
    pub(super) fn new() -> std::io::Result<Self> {
        for n in 0.. {
            let path =
                std::env::temp_dir().join(format!("strategy-regions-{}-{n}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            eprintln!("Removing temporary regions {}: {e}", self.0.display());
        }
    }
}

pub(super) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

use crate::MAX_BAKED_PARCEL;

/// A package's whole land, north up, for the viewer's map panel.
#[cfg(feature = "viewer")]
#[derive(Default)]
pub(crate) struct Overview {
    /// Metres per cell, and cells per side.
    pub step: usize,
    pub width: usize,
    /// Heights as a share of the highest ground, 0..255.
    pub heights: Vec<u8>,
    pub wet: Vec<bool>,
    /// The corners of the river's bounds in metres.
    pub river: Option<[Vec2; 2]>,
    /// Where its water can be heard; none on a land too large to survey.
    pub water: Vec<crate::sound::Water>,
}

// Forest windows need the ground under the entire crown, even if a
// neighbour isn't resident. 2.5 m max radius + 1 m body, rounded up.
pub(super) fn halo(recipe: Recipe) -> i32 {
    if recipe.forest { 4 } else { 1 }
}

pub(super) struct Header {
    pub recipe: Recipe,
    pub bench: Option<crate::Bench>,
    pub bounds: [f32; 2],
    /// The longest side of any baked plot, and at least a pass plot's.
    pub plot: f32,
    /// Every baked road keeps its kind: plain graded strips or native ribbons.
    pub roads: Vec<crate::Road>,
    /// The IDs of `roads`, in order: the recipe's own roads and the bake
    /// scene's lines, both read from the package source.
    pub road_ids: Vec<String>,
    pub paths: Vec<Vec<DVec2>>,
    pub revision: i64,
    /// The layers laid on the recipe's world: its terrain line, if any,
    /// then its road lines.
    pub scene: Vec<crate::Command>,
    /// The relief and river the package was baked on: its terrain line, or
    /// else its recipe's own. `None` for dry and bake-only packages.
    pub land: Option<(crate::Relief, crate::Hydrology)>,
    /// The sites whose race the bake dug: a typed baked fact, never
    /// inferred from plan text or today's kit. Older packages dug none.
    pub races: std::collections::BTreeSet<String>,
    /// The land under the town by what it is, see `land_digest`. None for a
    /// bake-only package from before the bake noted it.
    pub digest: Option<String>,
}

impl Header {
    /// The relief under the package now. Every streamed admission judges
    /// grading against it, never the recipe's opening land.
    pub(super) fn relief(&self) -> Relief {
        match self.scene.first() {
            Some(
                &(crate::Command::Relief { plan: relief } | crate::Command::Terrain { relief, .. }),
            ) => relief,
            _ => self.recipe.highland_relief(),
        }
    }

    /// The ground under the package now with its road beds and races dug,
    /// rebuilt the way the baker built it: the recipe's world with this
    /// scene laid on it. Its races are the ones the package baked, never
    /// what today's kit would dig, and its decks are laid on it. `None`
    /// when nothing baked shapes ground or carries a deck.
    pub(super) fn ground(&self) -> Result<Option<crate::terrain::Field>> {
        Ok(self.ground_arc()?.map(|field| (*field).clone()))
    }

    pub(super) fn ground_arc(&self) -> Result<Option<Arc<crate::terrain::Field>>> {
        let races = &self.races;
        let laid = |road: &crate::Road| road.shapes_ground() || road.decked();
        if races.is_empty() && !self.roads.iter().any(laid) {
            return Ok(None);
        }
        if Recipe::bake_only(self.recipe.side) {
            return Err("dug ground needs a resident-supported side".into());
        }
        let cached = cached_scene(self.recipe, &self.scene, Some(races))?;
        Ok(Some(cached.ground.clone().ok_or("road beds need relief")?))
    }
}

fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path.canonicalize()?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")?;
    Ok(db)
}

fn connect_bake(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path.canonicalize()?, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA synchronous=OFF; PRAGMA journal_mode=MEMORY; PRAGMA locking_mode=EXCLUSIVE;",
    )?;
    Ok(db)
}

// NULL means a dry recipe. An empty blob in a wet recipe means all
// samples are zero, including the halo. Otherwise keep all five f32s.
const WATER_BYTES: usize = 5 * 4;

pub(super) fn write_grid(
    tx: &rusqlite::Transaction<'_>,
    recipe: Recipe,
    key: Key,
    grid: &Lattice,
) -> Result<()> {
    write_grid_with_digest(tx, recipe, key, grid, None)
}

fn write_grid_with_digest(
    tx: &rusqlite::Transaction<'_>,
    recipe: Recipe,
    key: Key,
    grid: &Lattice,
    digest: Option<&mut Section>,
) -> Result<()> {
    let origin = start(recipe.side.into(), key);
    let halo = halo(recipe);
    let stride = (SIDE + 1 + 2 * halo) as usize;
    let mut bed = Vec::with_capacity(stride * stride * 4);
    let mut water = grid.water.as_ref().map(|_| Vec::new());
    for z in -halo..=SIDE + halo {
        for x in -halo..=SIDE + halo {
            let (h, sample) = grid.sample(origin + DVec2::new(x.into(), z.into()));
            if let (Some(s), Some(bytes)) = (sample, &mut water)
                && (!bytes.is_empty() || s != Sample::default())
            {
                if bytes.is_empty() {
                    bytes.reserve_exact(stride * stride * WATER_BYTES);
                    bytes.resize(bed.len() / 4 * WATER_BYTES, 0);
                }
                for v in [
                    s.depth,
                    s.current.x,
                    s.current.y,
                    s.wetness,
                    s.discharge_lps,
                ] {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
            bed.extend_from_slice(&h.to_le_bytes());
        }
    }
    if let Some(out) = digest {
        key.feed(out);
        out.blob(&bed);
        out.blob(water.as_deref().unwrap_or_default());
    }
    tx.prepare_cached("INSERT INTO terrain VALUES(?,?,?,?)")?
        .execute(params![key[0], key[1], bed, water])?;
    Ok(())
}

fn read_water(bytes: &[u8], stride: usize) -> Result<Vec<Sample>> {
    if bytes.is_empty() {
        return Ok(vec![Sample::default(); stride * stride]);
    }
    if bytes.len() != stride * stride * WATER_BYTES {
        return Err("wrong water sample count".into());
    }
    bytes
        .as_chunks::<WATER_BYTES>()
        .0
        .iter()
        .map(|row| {
            let [depth, x, z, wetness, discharge_lps] =
                std::array::from_fn(|i| f32::from_le_bytes(row.as_chunks::<4>().0[i]));
            if ![depth, x, z, discharge_lps].iter().all(|v| v.is_finite())
                || !(0.0..=1.).contains(&wetness)
                || discharge_lps < 0.
            {
                return Err("invalid water sample".into());
            }
            Ok(Sample {
                depth,
                current: Vec2::new(x, z),
                wetness,
                discharge_lps,
            })
        })
        .collect()
}

// Name every baked road from the source: the recipe's generated roads and
// the scene's lines, whose geometry must match exactly. Older packages
// have no scene lines.
fn source_roads(
    db: &Connection,
    recipe: Recipe,
    bench: Option<crate::Bench>,
    roads: &[crate::Road],
) -> Result<Vec<String>> {
    use crate::generate::{BRIDGE, PASS};
    let mut ids = vec![PASS.to_owned()];
    // A riverside street lays its own roads on its bench. One cut by a land
    // line comes without any.
    let bench = bench.filter(|_| recipe.siting == crate::Siting::Riverside);
    if bench.is_some_and(|b| b.incline.is_some()) {
        ids.push(crate::generate::RAMP.to_owned());
    }
    if bench.is_some_and(|b| b.incline.is_some_and(|r| r.step.is_some())) {
        ids.push(crate::generate::STAIRS.to_owned());
    }
    let mut lines = Vec::new();
    if db.table_exists(None, "source_roads")? {
        let mut rows = db.prepare("SELECT id, command FROM source_roads")?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let (key, text): (String, String) = (row.get(0)?, row.get(1)?);
            let crate::Command::Road { id, points, .. } = serde_json::from_str(&text)? else {
                return Err("a source road must be a road command".into());
            };
            if id != key || ids.contains(&id) || (recipe.crossing.is_some() && id == BRIDGE) {
                return Err("invalid source road id".into());
            }
            ids.push(id.clone());
            lines.push((id, points));
        }
    }
    // A crossing is a siting request, not a guarantee. Only the baked
    // routes tell us whether this recipe found both banks.
    if recipe.crossing.is_some() && roads.len() > ids.len() {
        ids.push(BRIDGE.to_owned());
    }
    ids.sort_unstable();
    let bits = |p: &[f64; 2]| p.map(f64::to_bits);
    if ids.len() != roads.len()
        || lines.iter().any(|(id, points)| {
            let road = &roads[ids.binary_search(id).unwrap()];
            !road
                .iter()
                .map(|p| bits(&p.to_array()))
                .eq(points.iter().map(bits))
        })
    {
        return Err("baked routes differ from the package source roads".into());
    }
    Ok(ids)
}

pub(super) fn bake(
    recipe: Recipe,
    roads: &[crate::Command],
    path: &Path,
    navigation: bool,
) -> Result<usize> {
    write_package(recipe, roads, Some(path), navigation)?;
    Ok((usize::from(recipe.side) / SIDE as usize).pow(2))
}

/// Bake a new land package and verify every region's terrain and site
/// invariants in memory without reopening SQLite or re-assembling models.
pub(super) fn bake_land(
    recipe: Recipe,
    scene: &[crate::Command],
    path: &Path,
    navigation: bool,
) -> Result<()> {
    let (_, world) = write_package(recipe, scene, Some(path), navigation)?;
    verify_baked(recipe, &world)
}

fn verify_baked(recipe: Recipe, world: &crate::World) -> Result<()> {
    let side = i32::from(recipe.side);
    let halo = halo(recipe);
    if let Some(field) = &world.relief {
        let floor = field.grid.floor();
        let count = side / SIDE;
        let wet = recipe.hydrology.is_some();
        for z in 0..count {
            for x in 0..count {
                let origin = start(side, [x, z]);
                let mut all_dry_default = true;
                let mut below_zero = false;
                for dz in -halo..=SIDE + halo {
                    for dx in -halo..=SIDE + halo {
                        let (h, sample) =
                            field.grid.sample(origin + DVec2::new(dx.into(), dz.into()));
                        if !(floor..=*Relief::PEAK.end()).contains(&h) {
                            return Err("invalid terrain sample".into());
                        }
                        if h < 0. {
                            below_zero = true;
                        }
                        if wet != sample.is_some() {
                            return Err("water samples do not match region source".into());
                        }
                        if let Some(s) = sample {
                            if s != Sample::default() {
                                all_dry_default = false;
                            }
                            if ![s.depth, s.current.x, s.current.y, s.discharge_lps]
                                .iter()
                                .all(|v| v.is_finite())
                                || !(0.0..=1.).contains(&s.wetness)
                                || s.discharge_lps < 0.
                            {
                                return Err("invalid water sample".into());
                            }
                        }
                    }
                }
                if wet && all_dry_default && below_zero {
                    return Err("empty water blob on a below-datum riverbed".into());
                }
            }
        }
    }
    for (id, site) in &world.sites {
        crate::validate_id(id)?;
        crate::validate_site(&site.plan)?;
        if site.plan.gate_closed() {
            return Err("a baked opening must be open; close gates in a session".into());
        }
        if site.plan.size.max_element() > MAX_BAKED_PARCEL
            || (site.plan.high_crown && halo < 4)
            || (site.plan.prop.is_some() || site.plan.defence()) == site.plan.door.is_some()
        {
            return Err(format!("invalid baked site {id}").into());
        }
    }
    Ok(())
}

const SCENE_CACHE_CAP: usize = 16;

#[derive(PartialEq, Eq)]
struct SceneKey {
    recipe: String,
    scene: String,
    races: Option<BTreeSet<String>>,
}

struct CachedScene {
    world: Arc<crate::World>,
    ground: Option<Arc<crate::terrain::Field>>,
    recipe_digs: BTreeSet<String>,
    final_digs: BTreeSet<String>,
    walked_legs: OnceLock<std::result::Result<Arc<[crate::admission::WalkedLeg]>, String>>,
}

type SceneCache = VecDeque<(SceneKey, Arc<CachedScene>)>;

static SCENE_CACHE: std::sync::LazyLock<Mutex<SceneCache>> =
    std::sync::LazyLock::new(|| Mutex::new(VecDeque::with_capacity(SCENE_CACHE_CAP)));

fn cached_scene(
    recipe: Recipe,
    scene: &[crate::Command],
    races: Option<&BTreeSet<String>>,
) -> Result<Arc<CachedScene>> {
    let recipe_s = serde_json::to_string(&recipe)?;
    let scene_s = serde_json::to_string(scene)?;
    {
        let mut cache = SCENE_CACHE.lock().unwrap();
        let hit = cache
            .iter()
            .position(|(k, _)| {
                k.recipe == recipe_s && k.scene == scene_s && k.races.as_ref() == races
            })
            .or_else(|| {
                let req = races?;
                cache.iter().position(|(k, entry)| {
                    k.recipe == recipe_s
                        && k.scene == scene_s
                        && k.races.is_none()
                        && entry.recipe_digs.is_subset(req)
                        && req.is_subset(&entry.final_digs)
                })
            });
        if let Some(i) = hit {
            let entry = cache.remove(i).unwrap();
            let result = entry.1.clone();
            cache.push_back(entry);
            return Ok(result);
        }
    }
    let (world, recipe_digs, final_digs) = build_scene_world(recipe, scene, races)?;
    let ground = world.relief.clone().map(Arc::new);
    let built = Arc::new(CachedScene {
        world: Arc::new(world),
        ground,
        recipe_digs,
        final_digs,
        walked_legs: OnceLock::new(),
    });
    let key = SceneKey {
        recipe: recipe_s,
        scene: scene_s,
        races: races.cloned(),
    };
    let mut cache = SCENE_CACHE.lock().unwrap();
    if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
        let entry = cache.remove(i).unwrap();
        let result = entry.1.clone();
        cache.push_back(entry);
        return Ok(result);
    }
    if cache.len() == SCENE_CACHE_CAP {
        cache.pop_front();
    }
    cache.push_back((key, built.clone()));
    Ok(built)
}

pub(super) fn scene_ground_and_legs(
    recipe: Recipe,
    scene: &[crate::Command],
    races: Option<&BTreeSet<String>>,
) -> Result<(
    Arc<crate::terrain::Field>,
    Arc<[crate::admission::WalkedLeg]>,
)> {
    let cached = cached_scene(recipe, scene, races)?;
    let ground = cached.ground.clone().ok_or("decked roads need relief")?;
    let legs = cached
        .walked_legs
        .get_or_init(|| cached.world.snapshot().walked_legs().map(Arc::from))
        .clone()?;
    Ok((ground, legs))
}

// The generated world with the scene's layers laid on it, exactly as a
// resident would: new land first, then sites, walls and road lines. The baker and its
// verifier both start here.
/// The world a package is baked on: the recipe's world with `scene` laid
/// on it. Given the races a package baked, only those are dug, from the
/// recipe's world on, so every scene line is replayed on the ground it
/// was baked beside; without, today's kit digs every race, as a bake does.
pub(super) fn scene_world(
    recipe: Recipe,
    scene: &[crate::Command],
    races: Option<&std::collections::BTreeSet<String>>,
) -> Result<crate::World> {
    Ok((*cached_scene(recipe, scene, races)?.world).clone())
}

fn build_scene_world(
    recipe: Recipe,
    scene: &[crate::Command],
    races: Option<&std::collections::BTreeSet<String>>,
) -> Result<(crate::World, BTreeSet<String>, BTreeSet<String>)> {
    let mut world = recipe.build()?;
    let digs = |world: &crate::World, id: &str| {
        world
            .sites
            .get(id)
            .is_some_and(crate::PlacedSite::shapes_ground)
    };
    let recipe_digs: BTreeSet<String> = world
        .sites
        .iter()
        .filter(|(_, site)| site.shapes_ground())
        .map(|(id, _)| id.clone())
        .collect();
    if let Some(races) = races {
        // Only a site's race shapes the ground: one whose race the package
        // never baked stands down before any line is laid.
        let unbaked: Vec<_> = (world.sites.keys())
            .filter(|id| !races.contains(*id) && digs(&world, id))
            .cloned()
            .collect();
        if !unbaked.is_empty() {
            for id in &unbaked {
                world.sites.remove(id);
            }
            world.reshape()?;
        }
    }
    let mut session = crate::Session {
        world,
        ..Default::default()
    };
    for (i, line) in scene.iter().enumerate() {
        match line {
            crate::Command::Terrain { relief, .. } | crate::Command::Relief { plan: relief } => {
                // A package keeps its recipe's side, halo and wet layout.
                if i != 0 {
                    return Err("a bake scene has at most one land line, before the rest".into());
                }
                let wet = matches!(line, crate::Command::Terrain { .. });
                if recipe.hydrology.is_some() != wet || relief.side != recipe.side {
                    return Err(
                        "a bake scene keeps its recipe's side: terrain for a river, relief for dry land"
                            .into(),
                    );
                }
                if recipe.siting == crate::Siting::Riverside
                    && matches!(line, crate::Command::Terrain { bench: Some(_), .. })
                {
                    return Err("a riverside recipe grades its own bench".into());
                }
                session
                    .execute(line.clone())
                    .map_err(|e| format!("land: {e}"))?;
            }
            crate::Command::Site { id, .. } | crate::Command::Wall { id, .. } => {
                if session.world.sites.contains_key(id) {
                    return Err(format!("{id}: a bake scene cannot replace a site").into());
                }
                session
                    .execute(line.clone())
                    .map_err(|e| format!("{id}: {e}"))?;
            }
            crate::Command::Road { id, points, .. } => {
                // The generated layout (and the bench fitted to it) stays as baked.
                if session.world.roads.contains_key(id)
                    || (recipe.crossing.is_some() && id == crate::generate::BRIDGE)
                {
                    return Err(
                        format!("road {id}: a bake scene cannot replace a generated road").into(),
                    );
                }
                // Publish only lines that a streamed reader can reopen.
                if points.len() > crate::routes::MAX_CART_POINTS
                    || points
                        .iter()
                        .any(|&p| super::check_point(recipe.side.into(), p.into()).is_err())
                {
                    return Err(format!(
                        "road {id}: a baked road needs at most 32 points inside the terrain"
                    )
                    .into());
                }
                session
                    .execute(line.clone())
                    .map_err(|e| format!("road {id}: {e}"))?;
            }
            _ => return Err(super::bake::LAYERS.into()),
        }
    }
    if let Some(id) = races
        .into_iter()
        .flatten()
        .find(|id| !digs(&session.world, id))
    {
        return Err(format!("baked race of {id} is not in its recipe; bake again").into());
    }
    let final_digs: BTreeSet<String> = session
        .world
        .sites
        .iter()
        .filter(|(_, site)| site.shapes_ground())
        .map(|(id, _)| id.clone())
        .collect();
    Ok((session.world, recipe_digs, final_digs))
}

/// The layers a package was baked with: its land line, if any, its sites
/// and walls in order, then its road lines.
pub(super) fn source_scene(db: &Connection) -> Result<Vec<crate::Command>> {
    let mut scene = Vec::new();
    for (table, query) in [
        (
            "source_land",
            "SELECT command FROM source_land ORDER BY rowid",
        ),
        (
            "source_roads",
            "SELECT command FROM source_roads ORDER BY rowid",
        ),
    ] {
        if !db.table_exists(None, table)? {
            continue;
        }
        let mut rows = db.prepare(query)?;
        let rows = rows.query_map([], |row| row.get::<_, String>(0))?;
        for text in rows {
            scene.push(serde_json::from_str(&text?)?);
        }
    }
    Ok(scene)
}

// Scenario authors compare with the same baker in memory, never a second file.
// Road commands are laid on the generated world exactly as a resident would.
fn write_package(
    recipe: Recipe,
    scene: &[crate::Command],
    path: Option<&Path>,
    navigation: bool,
) -> Result<(Connection, crate::World)> {
    if recipe.landscape != Landscape::Highlands {
        return Err("only highlands recipes support region baking".into());
    }
    let (world, wide) = if Recipe::bake_only(recipe.side) {
        if !scene.is_empty() {
            return Err("baked road lines need resident relief, not a bake-only side".into());
        }
        recipe.validate()?;
        let land = super::large::prepare(recipe)?;
        let mut session = crate::Session::default();
        recipe.pass(&mut session)?;
        (session.world, Some(land))
    } else {
        (scene_world(recipe, scene, None)?, None)
    };
    let map = world.snapshot();
    let roads: Vec<_> = map.roads().collect();
    let paths: Vec<_> = map.paths.values().flatten().collect();
    let side = i32::from(recipe.side);
    let count = side / SIDE;
    // Reserve the name before opening SQLite. Never truncate an old save.
    if let Some(path) = path {
        drop(File::create_new(path)?);
    }
    let write = || -> Result<Connection> {
        let mut db = match path {
            Some(path) => connect_bake(path)?,
            None => Connection::open_in_memory()?,
        };
        let tx = db.transaction()?;
        tx.execute_batch(
            "
            PRAGMA application_id=0x53545247;
            PRAGMA user_version=2;
            CREATE TABLE source(recipe TEXT NOT NULL);
            CREATE TABLE source_land(command TEXT NOT NULL);
            CREATE TABLE source_roads(id TEXT PRIMARY KEY, command TEXT NOT NULL);
            CREATE TABLE routes(floor REAL NOT NULL, ceiling REAL NOT NULL, roads TEXT NOT NULL, paths TEXT NOT NULL);
            CREATE TABLE terrain(x INTEGER,z INTEGER, samples BLOB NOT NULL, water BLOB, PRIMARY KEY(x,z));
            CREATE TABLE sites(id TEXT PRIMARY KEY, x INTEGER,z INTEGER, plan TEXT NOT NULL,
                FOREIGN KEY(x,z) REFERENCES terrain(x,z));
            CREATE INDEX owners ON sites(x,z);
            CREATE TABLE saves(id TEXT PRIMARY KEY REFERENCES sites(id), change TEXT NOT NULL);
            CREATE TABLE openings(id TEXT PRIMARY KEY REFERENCES sites(id));
            CREATE TABLE races(id TEXT PRIMARY KEY REFERENCES sites(id), rotor TEXT NOT NULL);
            CREATE TABLE clock(revision INTEGER NOT NULL);
            INSERT INTO clock VALUES(0);",
        )?;
        tx.execute(
            "INSERT INTO source VALUES(?)",
            [serde_json::to_string(&recipe)?],
        )?;
        // The small layout stays resident. A street's endpoints alone
        // no longer tell us which door ribbons stand above the river.
        if let Some(bench) = world.relief.as_ref().and_then(|f| f.bench) {
            tx.execute_batch("CREATE TABLE grading(bench TEXT NOT NULL);")?;
            tx.execute(
                "INSERT INTO grading VALUES(?)",
                [serde_json::to_string(&bench)?],
            )?;
        }
        for line in scene {
            let text = serde_json::to_string(line)?;
            match line {
                crate::Command::Road { id, .. } => tx
                    .prepare_cached("INSERT INTO source_roads VALUES(?,?)")?
                    .execute(params![id, text])?,
                _ => tx
                    .prepare_cached("INSERT INTO source_land VALUES(?)")?
                    .execute([text])?,
            };
        }
        if navigation {
            super::navigation::write(&tx, &map)?;
        }
        let mut land_out = wide.is_none().then(|| Section::new("bake/land"));
        let [floor, ceiling] = if let Some(land) = wide {
            super::large::write(&tx, recipe, land, &world, &paths, navigation)?
        } else {
            let field = world.relief.as_ref().unwrap();
            // Write in (x, z) primary-key order so the in-memory digest matches
            // `SELECT ... FROM terrain ORDER BY x,z`.
            for x in 0..count {
                for z in 0..count {
                    write_grid_with_digest(&tx, recipe, [x, z], &field.grid, land_out.as_mut())?;
                }
            }
            [field.grid.floor(), world.ceiling()]
        };
        tx.execute(
            "INSERT INTO routes VALUES(?,?,?,?)",
            params![
                floor,
                ceiling,
                serde_json::to_string(&roads)?,
                serde_json::to_string(&paths)?
            ],
        )?;
        for (id, site) in &world.sites {
            let [x, z] = owner(side, site.center);
            // A region reads its rotors' water from its own lattice. Refuse a
            // wheel the river turns from beyond it, rather than stop it.
            let low = start(side, [x, z]) - f64::from(halo(recipe));
            let high = low + f64::from(SIDE + 2 * halo(recipe));
            if site.model.rotors.iter().any(|rotor| {
                let p = rotor.bottom();
                (p.cmplt(low).any() || p.cmpgt(high).any())
                    && rotor.rate(|p| Some(world.water(p))) != 0.
            }) {
                return Err(
                    format!("a wheel of {id} turns in water beyond its region [{x},{z}]").into(),
                );
            }
            tx.prepare_cached("INSERT INTO sites VALUES(?,?,?,?)")?
                .execute(params![id, x, z, serde_json::to_string(site)?])?;
            if let Some(out) = &mut land_out
                && site.plan.prop.is_some()
            {
                // `world.sites` is a BTreeMap (UTF-8 binary order), matching
                // `ORDER BY id COLLATE BINARY` in `land_digest`.
                crate::validate_site(&site.plan)?;
                if site.plan.gate_closed() {
                    return Err("a baked opening must be open; close gates in a session".into());
                }
                id.as_str().feed(out);
                site.plan.feed(out);
            }
            if site.gate() {
                if site.gate_closed() {
                    return Err(format!("a bake stores openings open; open {id} first").into());
                }
                tx.prepare_cached("INSERT INTO openings VALUES(?)")?
                    .execute([id])?;
            }
            if navigation {
                super::navigation::cover(&tx, side, id, site)?;
            }
        }
        // The sites whose race the bake dug, read from the dug ground.
        let races: std::collections::BTreeSet<_> = world
            .relief
            .iter()
            .flat_map(|f| f.moved.values())
            .filter_map(|by| match by {
                crate::terrain::Mover::Race(id) => Some(id),
                crate::terrain::Mover::Road(_) => None,
            })
            .collect();
        for id in races {
            // The kit's wheel and race the bed was dug for.
            let rotor = crate::fingerprint::Section::rotor(&world.sites[id].plan)
                .ok_or("a race without a wheel")?;
            tx.prepare_cached("INSERT INTO races VALUES(?,?)")?
                .execute([id, &rotor])?;
        }
        if (!recipe.walls.is_empty() || recipe.homes > 4)
            && tx
                .prepare("SELECT 1 FROM sites GROUP BY x,z HAVING count(*) > 308")?
                .exists([])?
        {
            return Err("settlement exceeds the region site budget".into());
        }
        let digest = match land_out {
            Some(out) => out.finish(),
            None => land_digest(&tx)?,
        };
        tx.execute_batch("CREATE TABLE land(digest TEXT NOT NULL);")?;
        tx.execute("INSERT INTO land VALUES(?)", [digest])?;
        tx.commit()?;
        // A package this build writes is one this build reads.
        Ok(Store::read(db)?.0.db)
    };
    match write() {
        Ok(db) => Ok((db, world)),
        Err(e) => {
            if let Some(path) = path
                && let Err(cleanup) = std::fs::remove_file(path)
            {
                return Err(format!("{e}; failed to remove incomplete package: {cleanup}").into());
            }
            Err(e)
        }
    }
}

// Session overlay. A refitted baked door still takes its angle from saves;
// a new plot has no database row, and a vacancy masks an existing row.
#[derive(Clone, PartialEq)]
pub(super) enum Plot {
    Building {
        site: Box<Site>,
        foundation: Option<crate::geometry::Foundation>,
        // A moved baked site shadows its row even after changing owner.
        baked: Option<Key>,
        // Live equivalent of nav_cover, including the roof and wheel.
        cover: crate::spatial::Bounds,
    },
    /// A wall piece or opening: a pose override of a baked piece, or a
    /// piece a session edit laid. Like a building, a re-laid baked piece
    /// shadows its row wherever it now stands.
    Barrier {
        site: std::sync::Arc<Site>,
        baked: Option<Key>,
        cover: crate::spatial::Bounds,
    },
    Vacant,
}

impl Plot {
    pub(super) fn site(&self) -> Option<&Site> {
        match self {
            Self::Building { site, .. } => Some(site),
            Self::Barrier { site, .. } => Some(site),
            Self::Vacant => None,
        }
    }

    pub(super) fn reach(&self) -> f64 {
        self.cover().map_or(0., |(at, cover)| {
            (cover.max - at).max(at - cover.min).max_element()
        })
    }

    pub(super) fn standing(
        id: &str,
        site: Site,
        baked: Option<Key>,
        foundation: Option<crate::geometry::Foundation>,
    ) -> Self {
        if site.defence() {
            Self::barrier(id, site, baked)
        } else {
            Self::building(id, site, baked, foundation)
        }
    }

    pub(super) fn fitted(self, id: &str, baked: Option<Key>) -> Self {
        match self {
            Self::Building {
                site, foundation, ..
            } => Self::building(id, *site, baked, foundation),
            Self::Barrier { site, .. } => {
                Self::barrier(id, std::sync::Arc::unwrap_or_clone(site), baked)
            }
            Self::Vacant => Self::Vacant,
        }
    }

    pub(super) fn baked(&self) -> Option<Key> {
        match self {
            Self::Building { baked, .. } | Self::Barrier { baked, .. } => *baked,
            Self::Vacant => None,
        }
    }

    fn concerns(&self, side: i32, key: Key) -> bool {
        self.baked() == Some(key)
            || self
                .site()
                .is_none_or(|site| owner(side, site.center) == key)
    }

    fn cover(&self) -> Option<(DVec2, crate::spatial::Bounds)> {
        match self {
            Self::Building { site, cover, .. } => Some((site.center, *cover)),
            Self::Barrier { site, cover, .. } => Some((site.center, *cover)),
            Self::Vacant => None,
        }
    }

    pub(super) fn barrier(id: &str, site: Site, baked: Option<Key>) -> Self {
        let model = crate::geometry::Model::build(id, &site, 0., 0.);
        let cover = crate::spatial::projection(model.bounds).expanded(crate::network::EPS);
        Self::Barrier {
            site: std::sync::Arc::new(site),
            baked,
            cover,
        }
    }

    pub(super) fn building(
        id: &str,
        site: Site,
        baked: Option<Key>,
        foundation: Option<crate::geometry::Foundation>,
    ) -> Self {
        let mut model = crate::geometry::Model::build(
            id,
            &site,
            foundation.as_ref().map_or(0., |f| f.elevation as f32),
            0.,
        );
        if let Some(base) = &foundation {
            base.extend(&mut model, &site);
        }
        let cover = crate::spatial::projection(model.bounds).expanded(crate::network::EPS);
        Self::Building {
            site: Box::new(site),
            foundation,
            baked,
            cover,
        }
    }
}

// Its cover and the row it lies over are made, see `Plot::fitted`.
impl Saved for Plot {
    fn write(&self) -> std::result::Result<serde_json::Value, String> {
        let (site, foundation) = match self {
            Self::Building {
                site,
                foundation,
                baked: _,
                cover: _,
            } => (Some((**site).clone()), foundation.clone()),
            Self::Barrier {
                site,
                baked: _,
                cover: _,
            } => (Some((**site).clone()), None),
            Self::Vacant => (None, None),
        };
        let mut out = Fields::default();
        out.put("site", &site)?;
        out.put("foundation", &foundation)?;
        Ok(out.done())
    }

    fn read(from: serde_json::Value) -> std::result::Result<Self, String> {
        let mut from = Fields::of(from)?;
        let site: Option<Site> = from.take("site", None)?;
        let foundation = from.take("foundation", None)?;
        from.end(&[])?;
        let (baked, cover) = (None, DVec2::ZERO);
        let cover = crate::spatial::Bounds::segment(cover, cover);
        Ok(match site {
            None => Self::Vacant,
            Some(site) if site.defence() => Self::Barrier {
                site: site.into(),
                baked,
                cover,
            },
            Some(site) => Self::Building {
                site: site.into(),
                foundation,
                baked,
                cover,
            },
        })
    }
}

pub(super) enum PartState {
    Present,
    SiteGone,
    UnknownPart(String),
}

pub(super) struct Store {
    db: Connection,
    pub(super) plots: BTreeMap<String, Plot>,
    pub(super) undo: std::collections::VecDeque<super::physical::Undo>,
    /// Layout edits in force, also those too old to undo.
    pub(super) edits: usize,
    side: i32,
    halo: i32,
    legacy: bool,
    openings: bool,
    pub(super) wet: bool,
    floor: f32,
    baked_sides: OnceLock<Vec<(String, [Key; 3])>>,
}

/// What a session made of the package: its plots, the inverse of each edit
/// that can be undone, and how many edits are in force.
pub(super) type Edited = (
    BTreeMap<String, Plot>,
    std::collections::VecDeque<super::physical::Undo>,
    usize,
);

impl Store {
    /// All that a save holds of this. The rest is the package, open.
    pub(super) fn edited(&self) -> Edited {
        let Self {
            plots,
            undo,
            edits,
            db: _,
            side: _,
            halo: _,
            legacy: _,
            openings: _,
            wet: _,
            floor: _,
            baked_sides: _,
        } = self;
        (plots.clone(), undo.clone(), *edits)
    }

    pub(super) fn baked_town(&self) -> Result<BTreeMap<String, Site>> {
        let mut query = (self.db)
            .prepare("SELECT id, plan FROM sites WHERE json_extract(plan, '$.prop') IS NULL")?;
        let mut rows = query.query([])?;
        let mut town = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let site = self.baked_site(&id, row.get_ref(1)?.as_str()?)?;
            town.insert(id, site);
        }
        Ok(town)
    }

    pub(super) fn rebuilt(
        &self,
        before: &[(String, Option<Plot>)],
    ) -> std::result::Result<Vec<String>, String> {
        let stood = |id: &str, plot: Option<&Plot>| match plot {
            Some(plot) => Ok(plot.site().cloned()),
            None => self.as_baked(id).map_err(|e| e.to_string()),
        };
        let mut rebuilt = Vec::new();
        for (id, was) in before {
            let was = stood(id, was.as_ref())?;
            let now = stood(id, self.plots.get(id))?;
            if was.is_some_and(|was| now.is_none_or(|now| !now.built_as(&was))) {
                rebuilt.push(id.clone());
            }
        }
        Ok(rebuilt)
    }

    pub(super) fn as_baked(&self, id: &str) -> Result<Option<Site>> {
        let mut query = self
            .db
            .prepare_cached("SELECT plan FROM sites WHERE id=?")?;
        let row: Option<String> = query.query_row([id], |r| r.get(0)).optional()?;
        row.map(|plan| self.baked_site(id, &plan)).transpose()
    }

    pub fn open(path: &Path) -> Result<(Self, Header)> {
        Self::read(connect(path)?)
    }

    /// The package's rows in a new file, without this session's layout. An
    /// online backup also works from the shared valley's read transaction.
    pub fn copy(&self, path: &Path) -> Result<()> {
        let mut to = Connection::open(path)?;
        rusqlite::backup::Backup::new(&self.db, &mut to)?.step(-1)?;
        Ok(())
    }

    fn read(db: Connection) -> Result<(Self, Header)> {
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let application: i32 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        if application != i32::from_be_bytes(*b"STRG") || !matches!(version, 1 | 2) {
            return Err("expected version 1 or 2 region package".into());
        }
        let source: String = db.query_row("SELECT recipe FROM source", [], |row| row.get(0))?;
        let recipe: Recipe = serde_json::from_str(&source)?;
        recipe.validate()?;
        let legacy = version == 1;
        // Openings are a typed baked fact, never inferred from plan text.
        let openings: bool = db.query_one(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='openings'",
            [],
            |row| row.get::<_, i64>(0).map(|n| n == 1),
        )?;
        let races = races(&db)?;
        let digest = if db.table_exists(None, "land")? {
            Some(db.query_one("SELECT digest FROM land", [], |row| row.get(0))?)
        } else if Recipe::bake_only(recipe.side) {
            None
        } else {
            Some(land_digest(&db)?)
        };
        if !openings && !recipe.walls.is_empty() {
            return Err("this package predates baked openings; bake the recipe again".into());
        }
        let wet = recipe.hydrology.is_some();
        if legacy && wet {
            return Err("version 1 packages must be dry".into());
        }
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
        let routes = if legacy {
            "SELECT 0, ceiling, roads, paths FROM routes"
        } else {
            "SELECT floor, ceiling, roads, paths FROM routes"
        };
        let (floor, ceiling, roads, paths): (f32, f32, String, String) =
            db.query_row(routes, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        let revision = db.query_row(
            "SELECT min(revision) FROM clock HAVING count(*)=1",
            [],
            |r| r.get(0),
        )?;
        let roads: Vec<crate::Road> = serde_json::from_str(&roads)?;
        let bench: Option<crate::Bench> = if db.table_exists(None, "grading")? {
            let value: String = db.query_one("SELECT bench FROM grading", [], |row| row.get(0))?;
            Some(serde_json::from_str(&value)?)
        } else {
            None
        };
        let road_ids = source_roads(&db, recipe, bench, &roads)?;
        let scene = source_scene(&db)?;
        let land = match scene.first() {
            Some(&crate::Command::Terrain {
                relief, hydrology, ..
            }) => Some((relief, hydrology)),
            _ if Recipe::bake_only(recipe.side) => None,
            _ => recipe.hydrology.map(|h| (recipe.highland_relief(), h)),
        };
        // Packages baked before plots grew wings hold none longer than 5 m.
        let longest: Option<f64> = db.query_row(
            "SELECT max(side) FROM (SELECT max(json_extract(plan, '$.size[0]'),
                                               json_extract(plan, '$.size[1]')) AS side
                                    FROM sites)",
            [],
            |r| r.get(0),
        )?;
        let plot = longest.unwrap_or(0.).max(5.);
        let header = Header {
            bench,
            scene,
            land,
            races,
            digest,
            recipe,
            bounds: [floor, ceiling],
            plot: plot as f32,
            roads,
            road_ids,
            paths: serde_json::from_str(&paths)?,
            revision,
        };
        if bench.is_some_and(|b| !b.fits(header.relief())) {
            return Err("baked grading does not fit the landscape".into());
        }
        // A ceiling clears the lowest editable peak by the four metres
        // `World::ceiling` adds; no sample rises above the highest.
        if !(Relief::PEAK.start() + 4.0..=32.).contains(&ceiling)
            || !(-14.0..=0.).contains(&floor)
            || (!wet && floor != 0.)
            || header.roads.is_empty()
            || header
                .roads
                .iter()
                .map(|r| &r[..])
                .chain(header.paths.iter().map(Vec::as_slice))
                .any(|p| p.len() < 2 || !p.iter().copied().all(crate::in_bounds))
        {
            return Err("invalid region geometry".into());
        }
        // The survey limits both dimensions to the same span. A square
        // at maximum zoom-out bounds every landscape and portrait view.
        let widest = crate::Camera {
            span: super::SURVEY_NEAR_SPAN,
            tilt: Some(super::SURVEY_TILT),
            size: [1024; 2],
            ..Default::default()
        };
        let noon = widest.region_reach(
            header.bounds,
            header.plot,
            crate::environment::Light::NOON.direction,
        );
        if noon[0].max(noon[1]).max_element() > super::window::PREFETCH_LIMIT {
            return Err("region height range exceeds survey prefetch at maximum span".into());
        }
        Ok((
            Self {
                db,
                plots: BTreeMap::new(),
                undo: Default::default(),
                edits: 0,
                side: recipe.side.into(),
                halo: halo(recipe),
                legacy,
                openings,
                wet,
                floor,
                baked_sides: OnceLock::new(),
            },
            header,
        ))
    }

    #[cfg(feature = "viewer")]
    pub fn overview(&self) -> Result<Overview> {
        if Recipe::bake_only(self.side as u16) {
            let heights: Vec<u8> =
                self.db
                    .query_one("SELECT heights FROM overview", [], |row| row.get(0))?;
            return Ok(Overview {
                step: super::large::STEP,
                width: self.side as usize / super::large::STEP,
                wet: vec![false; heights.len()],
                heights,
                river: None,
                water: Vec::new(),
            });
        }
        // A smaller package bakes no overview. Read it off the same rows
        // the regions load, so the map shows the graded ground and river.
        const STEP: usize = 2;
        let width = self.side as usize / STEP;
        let mut land = vec![(0f64, false); width * width];
        let mut river: Option<[Vec2; 2]> = None;
        let mut water = Vec::new();
        let count = self.side / SIDE;
        for key in (0..count).flat_map(|z| (0..count).map(move |x| [x, z])) {
            let (grid, origin) = (self.grid(key)?, start(self.side, key));
            crate::sound::Water::survey(&grid, origin, SIDE as usize, &mut water);
            let block = SIDE as usize / STEP;
            for (j, i) in (0..block).flat_map(|j| (0..block).map(move |i| (j, i))) {
                let at = origin + DVec2::new((i * STEP + 1) as f64, (j * STEP + 1) as f64);
                let (height, water) = grid.sample(at);
                let [x, z] = key.map(|k| k as usize * block);
                let wet = water.is_some_and(|w| w.depth > 0.);
                land[(z + j) * width + x + i] = (height.into(), wet);
                if wet {
                    let at = at.as_vec2();
                    let [min, max] = river.unwrap_or([at; 2]);
                    river = Some([min.min(at), max.max(at)]);
                }
            }
        }
        let peak = land.iter().fold(1., |h: f64, l| h.max(l.0));
        Ok(Overview {
            step: STEP,
            width,
            heights: (land.iter())
                .map(|l| (l.0 * 255. / peak).round() as u8)
                .collect(),
            wet: land.iter().map(|l| l.1).collect(),
            river,
            water,
        })
    }

    pub fn navigation(&self, header: &Header) -> Result<Option<super::Navigation>> {
        let Some(mut nav) = super::navigation::read(&self.db, header)? else {
            return Ok(None);
        };
        // Every baked opening, however many lines the recipe laid.
        if self.openings {
            let mut gates = self
                .db
                .prepare("SELECT id, plan FROM openings JOIN sites USING(id) ORDER BY id")?;
            let mut rows = gates.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let plan = self.baked_site(&id, row.get_ref(1)?.as_str()?)?;
                if !plan.gate() {
                    return Err(format!("baked opening {id} is not an opening").into());
                }
                nav.passages.insert(id, std::sync::Arc::new(plan));
            }
        }
        Ok(Some(nav))
    }

    /// A baked plan, valid on its own and consistent with the opening table.
    /// Gate poses are session state; a baked opening is always open.
    fn baked_site(&self, id: &str, text: &str) -> Result<Site> {
        let plan = baked_plan(text)?;
        if plan.gate()
            && !(self.openings
                && self
                    .db
                    .prepare_cached("SELECT 1 FROM openings WHERE id=?")?
                    .exists([id])?)
        {
            return Err(format!("baked opening {id} is missing from the opening table").into());
        }
        Ok(plan)
    }

    /// Build a site on its region's `grid`. A rotor whose lowest point
    /// lies beyond that window stands on the water of the region that owns
    /// the point, as it does in the resident world.
    pub(super) fn assemble(
        &self,
        id: &str,
        plan: Site,
        elevation: f32,
        grid: &Lattice,
    ) -> Result<PlacedSite> {
        let base = match self.plots.get(id) {
            Some(Plot::Building { foundation, .. }) => foundation.as_ref(),
            _ => None,
        };
        let y = base.map_or(elevation, |f| f.elevation as f32);
        let mut site = PlacedSite::assemble(id, plan, y, Some(grid));
        if let Some(base) = base {
            base.extend(std::sync::Arc::make_mut(&mut site.model), &site.plan);
            site.support = Some(std::sync::Arc::new(crate::SiteSupport {
                level: crate::terrain::GROUND.into(),
                elevation: base.elevation,
                cap: None,
            }));
        }
        if let Some(barrier) = &site.plan.barrier
            && !grid.holds(site.parcel(0.).bounds())
        {
            let mut windows: Vec<(Key, Lattice)> = Vec::new();
            let seat = Seat::on(&site.plan, |p| {
                if super::check_point(self.side, p).is_err() {
                    return Ok(0.); // The land ends level.
                }
                let key = owner(self.side, p);
                if !windows.iter().any(|(k, _)| *k == key) {
                    windows.push((key, self.grid(key).map_err(|e| e.to_string())?));
                }
                let (_, land) = windows.iter().find(|(k, _)| *k == key).expect("loaded");
                Ok(land.map_height(self.side, p))
            })?
            .expect("a barrier piece");
            site.model =
                std::sync::Arc::new(crate::geometry::Model::barrier(&site.plan, barrier, &seat));
        }
        let mut beyond = Vec::new();
        for p in site.model.rotors.iter().map(|r| r.bottom()) {
            if grid.water_within(p).is_none() && super::check_point(self.side, p).is_ok() {
                beyond.push((p, self.grid(owner(self.side, p))?));
            }
        }
        if !beyond.is_empty() {
            site.seat(|p| {
                grid.water_within(p).or_else(|| {
                    let (_, owner) = beyond.iter().find(|(q, _)| *q == p)?;
                    owner.water_within(p)
                })
            });
        }
        Ok(site)
    }

    pub fn load(&self, coord: Key) -> Result<Chunk> {
        let grid = self.grid(coord)?;
        let mut sites = BTreeMap::new();
        self.visit_sites(coord, |id, plan| {
            let y = if plan.center.abs().max_element() >= f64::from(self.side / 2) {
                0.
            } else {
                grid.height(plan.center) as f32
            };
            let placed = self.assemble(&id, plan, y, &grid)?;
            sites.insert(id, placed);
            Ok(())
        })?;
        Ok(Chunk { grid, sites })
    }

    // Scenery, buildings and wall pieces share the region budget. Bound input
    // payloads before fetching blobs, parsing plans or allocating a page.
    pub fn physical_count(&self, coord: Key) -> Result<usize> {
        let (count, valid): (i64, bool) = self.db.query_one(
            "SELECT count(*), coalesce(min(octet_length(id)<=64 AND octet_length(plan)<=4096
              AND (change IS NULL OR octet_length(change)<=512)),1)
             FROM sites LEFT JOIN saves USING(id) WHERE x=? AND z=?",
            coord,
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let count = count + self.placed(coord).count() as i64;
        if !valid || count > 308 {
            return Err("physical region exceeds site budget".into());
        }
        let stride = SIDE + 1 + 2 * self.halo;
        let sql = if self.legacy {
            "SELECT octet_length(samples)<=4*?3 FROM terrain WHERE x=?1 AND z=?2"
        } else {
            "SELECT octet_length(samples)<=4*?3 AND (water IS NULL OR octet_length(water)<=20*?3)
             FROM terrain WHERE x=?1 AND z=?2"
        };
        if !self
            .db
            .query_one(sql, [coord[0], coord[1], stride * stride], |r| {
                r.get::<_, bool>(0)
            })
            .optional()?
            .ok_or_else(|| format!("missing terrain region {coord:?}"))?
        {
            return Err("physical region exceeds sample budget".into());
        }
        Ok(count as usize)
    }

    pub(super) fn plots_of(&self, key: Key) -> Vec<(String, Plot)> {
        (self.plots.iter())
            .filter(|(_, plot)| plot.concerns(self.side, key))
            .map(|(id, plot)| (id.clone(), plot.clone()))
            .collect()
    }

    pub fn side_owners(&self) -> Result<Vec<[Key; 3]>> {
        let baked = if let Some(baked) = self.baked_sides.get() {
            baked
        } else {
            let mut rows_vec = Vec::new();
            let mut sql = self.db.prepare_cached(
                "SELECT x,z,x0,z0,x1,z1,id FROM nav_cover JOIN sites USING(id)
                 WHERE x0!=x1 OR z0!=z1",
            )?;
            let mut rows = sql.query([])?;
            while let Some(row) = rows.next()? {
                let key =
                    |i: usize| -> rusqlite::Result<Key> { Ok([row.get(i)?, row.get(i + 1)?]) };
                rows_vec.push((row.get::<_, String>(6)?, [key(0)?, key(2)?, key(4)?]));
            }
            self.baked_sides.get_or_init(|| rows_vec)
        };
        let mut sides = Vec::with_capacity(baked.len() + self.plots.len());
        for (id, entry) in baked {
            if !self.plots.contains_key(id) {
                sides.push(*entry);
            }
        }
        // The worker stages this overlay before any loaded-route sweep.
        // Discover the centre owner from either side without duplicating
        // geometry, even for an edit that will ultimately be refused.
        for (center, cover) in self.plots.values().filter_map(Plot::cover) {
            let lo = owner(self.side, cover.min);
            let hi = owner(self.side, cover.max);
            if lo != hi {
                sides.push([owner(self.side, center), lo, hi]);
            }
        }
        Ok(sides)
    }

    pub fn grid(&self, coord: Key) -> Result<Lattice> {
        let sql = if self.legacy {
            "SELECT samples, NULL FROM terrain WHERE x=? AND z=?"
        } else {
            "SELECT samples, water FROM terrain WHERE x=? AND z=?"
        };
        let stride = (SIDE + 1 + 2 * self.halo) as usize;
        let wet = self.wet;
        let floor = self.floor;
        let mut stmt = self.db.prepare_cached(sql)?;
        let (samples, water) = stmt.query_row(coord, |row| {
            let bytes = row.get_ref(0)?.as_blob()?;
            let water = row.get_ref(1)?.as_blob_or_null()?;
            Ok(Self::decode_grid(bytes, water, wet, floor, stride))
        })??;
        Ok(Lattice::with_water(
            start(self.side, coord),
            SIDE as usize,
            self.halo as usize,
            samples,
            water,
        ))
    }

    fn decode_grid(
        bytes: &[u8],
        water: Option<&[u8]>,
        wet: bool,
        floor: f32,
        stride: usize,
    ) -> Result<(Vec<f32>, Option<Vec<Sample>>)> {
        if wet != water.is_some() {
            return Err("water samples do not match region source".into());
        }
        if bytes.len() != stride * stride * 4 {
            return Err("wrong region sample count".into());
        }
        let samples: Vec<_> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        if samples
            .iter()
            .any(|h| !(floor..=*Relief::PEAK.end()).contains(h))
        {
            return Err("invalid terrain sample".into());
        }
        // Only a carved channel can put the bed below native datum.
        // An empty blob promises a completely dry region and halo.
        if water == Some(&[]) && samples.iter().any(|&h| h < 0.) {
            return Err("empty water blob on a below-datum riverbed".into());
        }
        let water = water.map(|bytes| read_water(bytes, stride)).transpose()?;
        Ok((samples, water))
    }

    fn placed(&self, coord: Key) -> impl Iterator<Item = (&String, &Site)> {
        self.plots.iter().filter_map(move |(id, plot)| {
            let site = plot.site()?;
            (plot.baked() != Some(coord) && owner(self.side, site.center) == coord)
                .then_some((id, site))
        })
    }

    // Include non-door sites and vacated baked IDs, not only live entrances.
    #[cfg(feature = "viewer")]
    pub fn viewer_ids(&self) -> Result<BTreeSet<String>> {
        let mut query = self
            .db
            .prepare("SELECT id FROM sites WHERE id GLOB 'site[0-9]*'")?;
        Ok(query
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn has_site(&self, id: &str) -> Result<bool> {
        Ok(self.plots.contains_key(id)
            || self
                .db
                .prepare_cached("SELECT 1 FROM sites WHERE id=?")?
                .exists([id])?)
    }

    pub(super) fn baked_owner(&self, id: &str) -> Result<Option<Key>> {
        Ok(self
            .db
            .prepare_cached("SELECT x,z FROM sites WHERE id=?")?
            .query_row([id], |r| Ok([r.get(0)?, r.get(1)?]))
            .optional()?)
    }

    pub(super) fn baked_defence(&self, id: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT json_extract(plan, '$.barrier') IS NOT NULL FROM sites WHERE id=?",
            )?
            .query_row([id], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    pub(super) fn site_owner(&self, id: &str) -> Result<Option<Key>> {
        match self.plots.get(id) {
            Some(Plot::Vacant) => Ok(None),
            Some(plot) => Ok(plot.site().map(|s| owner(self.side, s.center))),
            None => self.baked_owner(id),
        }
    }

    pub(super) fn part_state(
        &self,
        (id, part): &super::harm::Part,
    ) -> std::result::Result<PartState, String> {
        let parts = std::slice::from_ref(part);
        if crate::dressing::is_prop(id) {
            if let Some(host) = crate::dressing::host(id)
                && (self.site_owner(host).map_err(|e| e.to_string())?).is_none()
            {
                return Ok(PartState::SiteGone);
            }
            return Ok(match crate::dressing::validate(id, parts) {
                Ok(()) => PartState::Present,
                Err(why) => PartState::UnknownPart(why),
            });
        }
        let find = || -> Result<Option<Site>> {
            match self.plots.get(id) {
                Some(Plot::Vacant) => return Ok(None),
                Some(plot @ (Plot::Building { .. } | Plot::Barrier { .. })) => {
                    let mut plan = plot.site().expect("standing plot").clone();
                    let saved = self
                        .db
                        .prepare_cached("SELECT change FROM saves WHERE id=?")?
                        .query_row([id], |r| r.get(0))
                        .optional()?;
                    return Ok(Self::apply_saved(id, &mut plan, saved)?.then_some(plan));
                }
                None => {}
            }
            let row: Option<(String, Option<String>)> = self
                .db
                .prepare_cached(
                    "SELECT plan, change FROM sites LEFT JOIN saves USING(id) WHERE id=?",
                )?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            let Some((plan_text, saved)) = row else {
                return Ok(None);
            };
            let mut plan = self.baked_site(id, &plan_text)?;
            Ok(Self::apply_saved(id, &mut plan, saved)?.then_some(plan))
        };
        let Some(plan) = find().map_err(|e| e.to_string())? else {
            return Ok(PartState::SiteGone);
        };
        Ok(match plan.unknown_part(parts) {
            None => PartState::Present,
            Some(part) => PartState::UnknownPart(format!("{id} has no part {part} here")),
        })
    }

    pub fn visit_sites(
        &self,
        coord: Key,
        mut visit: impl FnMut(String, Site) -> Result<()>,
    ) -> Result<()> {
        let mut query = self.db.prepare_cached(
            "SELECT id, plan, change FROM sites LEFT JOIN saves USING(id)
             WHERE x=? AND z=? ORDER BY id",
        )?;
        let mut rows = query.query(coord)?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            crate::validate_id(&id)?;
            let mut plan = self.baked_site(&id, row.get_ref(1)?.as_str()?)?;
            if owner(self.side, plan.center) != coord
                || plan.size.max_element() > MAX_BAKED_PARCEL
                || (plan.high_crown && self.halo < 4)
                || (plan.prop.is_some() || plan.defence()) == plan.door.is_some()
            {
                return Err(format!("invalid baked site {id}").into());
            }
            match self.plots.get(&id) {
                Some(Plot::Vacant) => continue,
                Some(plot @ (Plot::Building { .. } | Plot::Barrier { .. })) => {
                    let site = plot.site().expect("standing plot");
                    if owner(self.side, site.center) != coord {
                        continue;
                    }
                    plan = site.clone();
                }
                None => {}
            }
            if Self::apply_saved(&id, &mut plan, row.get(2)?)? {
                visit(id, plan)?;
            }
        }
        for (id, site) in self.placed(coord) {
            // A moved baked building still takes its door angle from saves.
            let mut plan = site.clone();
            let saved = self
                .db
                .prepare_cached("SELECT change FROM saves WHERE id=?")?
                .query_row([id], |r| r.get(0))
                .optional()?;
            if Self::apply_saved(id, &mut plan, saved)? {
                visit(id.clone(), plan)?;
            }
        }
        Ok(())
    }

    fn apply_saved(id: &str, plan: &mut Site, data: Option<String>) -> Result<bool> {
        let Some(data) = data else { return Ok(true) };
        let edit: Change = serde_json::from_str(&data)?;
        if edit.id() != id {
            return Err("mismatched save identity".into());
        }
        Ok(edit.apply(plan)?)
    }

    /// The overrides saved in this package, by site.
    pub fn saved(&self) -> Result<Vec<Change>> {
        let mut query = self.db.prepare("SELECT change FROM saves ORDER BY id")?;
        let rows = query.query_map([], |row| row.get::<_, String>(0))?;
        let mut changes = Vec::new();
        for text in rows {
            changes.push(serde_json::from_str(&text?)?);
        }
        Ok(changes)
    }

    pub fn save(
        &mut self,
        changes: Vec<Change>,
        active: Option<&super::physical::Owners>,
        nav: Option<&super::Navigation>,
    ) -> Result<(i64, BTreeSet<Key>)> {
        if changes.is_empty() || changes.len() > 308 {
            return Err("save requires 1..308 changes".into());
        }
        let tx = self.db.transaction()?;
        let mut touched = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for change in &changes {
            let id = change.id();
            if matches!(self.plots.get(id), Some(Plot::Vacant)) {
                return Err(format!("{id} is vacant").into());
            }
            if !ids.insert(id) {
                return Err(format!("duplicate change for {id}").into());
            }
            let (baked, data): (Key, String) = tx
                .query_row("SELECT x,z,plan FROM sites WHERE id=?", [id], |r| {
                    Ok(([r.get(0)?, r.get(1)?], r.get(2)?))
                })
                .optional()?
                .ok_or_else(|| format!("unknown site {id}"))?;
            let owner = self
                .plots
                .get(id)
                .and_then(Plot::site)
                .map_or(baked, |site| owner(self.side, site.center));
            if active.is_some_and(|pages| pages.contains(owner)) {
                return Err("cannot save a region used by the active walk".into());
            }
            let mut site = serde_json::from_str(&data)?;
            change.apply(&mut site)?;
            if matches!(change, Change::Prop { removed: false, .. })
                && let Some(nav) = nav
                && (nav
                    .roads()
                    .any(|(_, road)| site.obstructs(road, road.radius()))
                    || nav
                        .paths()
                        .filter_map(|(.., road)| road)
                        .any(|path| site.obstructs(path, crate::routes::PATH_RADIUS)))
            {
                return Err(format!("cannot restore {id} over a road or approach").into());
            }
            if matches!(change, Change::Prop { removed: false, .. })
                && self.plots.values().any(|plot| {
                    let Plot::Building { site: plan, .. } = plot else {
                        return false;
                    };
                    plan.setback().crowds(site.setback())
                        || (site.high_crown && plan.setback().overlaps(site.crown_envelope()))
                })
            {
                return Err(format!("cannot restore {id} over a session building").into());
            }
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

/// What a town stands on and a save does not hold: the ground, its water, and
/// the trees and rocks. A save of other land is refused.
fn land_digest(db: &Connection) -> Result<String> {
    let mut out = Section::new("bake/land");
    let mut query = db.prepare("SELECT x,z,samples,water FROM terrain ORDER BY x,z")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        [row.get::<_, i32>(0)?, row.get(1)?].feed(&mut out);
        out.blob(row.get_ref(2)?.as_blob()?);
        out.blob(row.get_ref(3)?.as_blob_or_null()?.unwrap_or_default());
    }
    let mut query = db.prepare(
        "SELECT id,plan FROM sites WHERE json_extract(plan, '$.prop') IS NOT NULL
         ORDER BY id COLLATE BINARY",
    )?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        row.get_ref(0)?.as_str()?.feed(&mut out);
        baked_plan(row.get_ref(1)?.as_str()?)?.feed(&mut out);
    }
    Ok(out.finish())
}

/// The races a package dug. A race dug for other wheel or race parameters
/// than today's kit gives is refused, like any other identity change.
fn races(db: &Connection) -> Result<std::collections::BTreeSet<String>> {
    if !dug_races(db)? {
        return Ok(Default::default());
    }
    if !db.column_exists(None, "races", "rotor")? {
        return Err("this package predates baked rotor parameters; bake the recipe again".into());
    }
    let mut query = db.prepare("SELECT races.id, rotor, plan FROM races JOIN sites USING(id)")?;
    let mut rows = query.query([])?;
    let mut races = std::collections::BTreeSet::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let today = crate::fingerprint::Section::rotor(&baked_plan(row.get_ref(2)?.as_str()?)?);
        if today.as_deref() != Some(row.get_ref(1)?.as_str()?) {
            return Err(format!(
                "the race of {id} was dug for other wheel parameters; bake the recipe again"
            )
            .into());
        }
        races.insert(id);
    }
    Ok(races)
}

/// Whether the package dug any race. Earlier bakes create the table even
/// when they dig nothing; such a package has no races to check.
pub(super) fn dug_races(db: &Connection) -> Result<bool> {
    Ok(db.table_exists(None, "races")?
        && db.query_one("SELECT EXISTS(SELECT 1 FROM races)", [], |r| r.get(0))?)
}

pub(super) fn baked_plan(text: &str) -> Result<Site> {
    let plan: Site = serde_json::from_str(text)?;
    crate::validate_site(&plan)?;
    if plan.gate_closed() {
        return Err("a baked opening must be open; close gates in a session".into());
    }
    Ok(plan)
}
