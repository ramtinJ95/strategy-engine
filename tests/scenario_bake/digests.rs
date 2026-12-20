//! Independent format-2 reader for the required and optional bake sections.
//! Decode the SQLite values, not the engine's header, Site or Recipe types.
use rusqlite::Connection;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn section(name: &str) -> Sha256 {
    let mut hash = Sha256::new_with_prefix(b"strategy-engine/fingerprint\0");
    hash.update(2_u32.to_le_bytes());
    bytes(&mut hash, name.as_bytes());
    hash
}

fn bytes(hash: &mut Sha256, data: &[u8]) {
    hash.update((data.len() as u64).to_le_bytes());
    hash.update(data);
}

fn hex(hash: Sha256) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(64);
    for b in hash.finalize() {
        write!(out, "{b:02x}").unwrap();
    }
    out
}

fn tag(v: &Value, names: &str) -> u8 {
    names.split_whitespace().position(|name| v == name).unwrap() as u8
}

fn recipe(hash: &mut Sha256, r: &Value) {
    hash.update((r["seed"].as_u64().unwrap() as u32).to_le_bytes());
    hash.update([tag(
        &r["landscape"],
        "hillside meadow street town highlands",
    )]);
    hash.update((r["side"].as_u64().unwrap_or(96) as u16).to_le_bytes());
    hash.update([
        r["homes"].as_u64().unwrap() as u8,
        r["trees"].as_u64().unwrap() as u8,
        u8::from(r["forest"] == true),
        r["roadside"].as_u64().unwrap_or(0) as u8,
        r["rocks"].as_u64().unwrap() as u8,
    ]);
    let water = &r["hydrology"];
    hash.update([u8::from(!water.is_null())]);
    if !water.is_null() {
        let spill = &water["spillway"];
        hash.update((spill["id"].as_u64().unwrap() as u32).to_le_bytes());
        hash.update(2_u64.to_le_bytes());
        for v in serde_json::from_value::<[i32; 2]>(spill["at"].clone()).unwrap() {
            hash.update(v.to_le_bytes());
        }
        hash.update((spill["release_lps"].as_u64().unwrap() as u32).to_le_bytes());
        hash.update((water["runoff_mm_day"].as_u64().unwrap() as u16).to_le_bytes());
    }
}

fn pair(hash: &mut Sha256, values: [f64; 2]) {
    hash.update(2_u64.to_le_bytes());
    for x in values {
        hash.update(x.to_le_bytes());
    }
}

fn door(hash: &mut Sha256, value: &Value) {
    hash.update([u8::from(!value.is_null())]);
    if !value.is_null() {
        hash.update([tag(value, "north east south west")]);
    }
}

fn site(hash: &mut Sha256, plan: &Value) {
    let optional = |hash: &mut Sha256, v: &Value| {
        hash.update([u8::from(!v.is_null())]);
        !v.is_null()
    };
    for key in ["center", "size"] {
        pair(hash, serde_json::from_value(plan[key].clone()).unwrap());
    }
    door(hash, &plan["door"]);
    hash.update([u8::from(plan["disconnected"] == true)]);
    for key in ["wall_height", "roof_rise", "door_angle"] {
        if optional(hash, &plan[key]) {
            hash.update((plan[key].as_f64().unwrap() as f32).to_le_bytes());
        }
    }
    if optional(hash, &plan["landmark"]) {
        hash.update([tag(&plan["landmark"], "sails twin_stacks lantern")]);
    }
    let kit = &plan["construction"];
    if optional(hash, kit) {
        hash.update([
            kit.get("archetype")
                .map_or(0, |v| tag(v, "house mill store")),
            tag(&kit["roof"], "gable hip"),
        ]);
        if optional(hash, &kit["eave_lip"]) {
            hash.update((kit["eave_lip"].as_f64().unwrap() as f32).to_le_bytes());
        }
        hash.update([kit
            .get("crown_clearance")
            .map_or(0, |v| tag(v, "setback model"))]);
        for key in ["front_bay", "side_bay"] {
            hash.update([tag(&kit[key], "window slit solid")]);
        }
        for key in ["plaster", "tile"] {
            hash.update([tag(
                &kit[key],
                "lime ochre sage chalk tile clay slate timber stone oak brass plank glass",
            )]);
        }
    }
    if optional(hash, &plan["prop"]) {
        hash.update([tag(&plan["prop"], "oak fir boulder")]);
    }
    hash.update([u8::from(plan["high_crown"] == true)]);
    if optional(hash, &plan["asset_seed"]) {
        hash.update((plan["asset_seed"].as_u64().unwrap() as u32).to_le_bytes());
    }
}

pub(super) fn sites(db: &Connection) -> rusqlite::Result<String> {
    let mut sites = section("bake/sites");
    let count: u32 = db.query_one("SELECT count(*) FROM sites", [], |r| r.get(0))?;
    sites.update(count.to_le_bytes());
    let mut query = db.prepare("SELECT id,x,z,plan FROM sites ORDER BY id COLLATE BINARY")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        bytes(&mut sites, row.get_ref(0)?.as_str()?.as_bytes());
        sites.update(row.get::<_, i32>(1)?.to_le_bytes());
        sites.update(row.get::<_, i32>(2)?.to_le_bytes());
        site(
            &mut sites,
            &serde_json::from_str(row.get_ref(3)?.as_str()?).unwrap(),
        );
    }
    Ok(hex(sites))
}

fn navigation(db: &Connection) -> rusqlite::Result<String> {
    let mut hash = section("bake/navigation");
    db.query_one(
        "SELECT version,recipe,roads,paths,points FROM navigation",
        [],
        |row| {
            hash.update(row.get::<_, i32>(0)?.to_le_bytes());
            recipe(
                &mut hash,
                &serde_json::from_str(row.get_ref(1)?.as_str()?).unwrap(),
            );
            hash.update(3_u64.to_le_bytes());
            for col in 2..=4 {
                hash.update(row.get::<_, i32>(col)?.to_le_bytes());
            }
            Ok(())
        },
    )?;

    let mut lines = db.prepare(
        "SELECT rank,revision,id,level,entrance,opted_out,vertices,points FROM nav_lines ORDER BY rank",
    )?;
    let mut rows = lines.query([])?;
    while let Some(row) = rows.next()? {
        for col in [0, 1] {
            hash.update(row.get::<_, i32>(col)?.to_le_bytes());
        }
        for col in [2, 3] {
            bytes(&mut hash, row.get_ref(col)?.as_str()?.as_bytes());
        }
        let entrance = row.get_ref(4)?.as_str_or_null()?.unwrap_or("null");
        door(&mut hash, &serde_json::from_str(entrance).unwrap());
        for col in [5, 6] {
            hash.update(row.get::<_, i32>(col)?.to_le_bytes());
        }
        bytes(&mut hash, row.get_ref(7)?.as_blob()?);
    }
    let mut covers =
        db.prepare("SELECT id,revision,x0,z0,x1,z1 FROM nav_cover ORDER BY id COLLATE BINARY")?;
    let mut rows = covers.query([])?;
    while let Some(row) = rows.next()? {
        bytes(&mut hash, row.get_ref(0)?.as_str()?.as_bytes());
        for col in 1..=5 {
            hash.update(row.get::<_, i32>(col)?.to_le_bytes());
        }
    }
    Ok(hex(hash))
}

pub(super) fn check(db: &Connection, bake: &Value) -> rusqlite::Result<()> {
    let source: String = db.query_one("SELECT recipe FROM source", [], |row| row.get(0))?;
    let r: Value = serde_json::from_str(&source).unwrap();
    let mut header = section("bake/recipe");
    bytes(&mut header, b"STRG/2/highlands");
    header.update(48_i32.to_le_bytes());
    header.update(12_u64.to_le_bytes());
    header.update((if r["forest"] == true { 4_i32 } else { 1 }).to_le_bytes());
    recipe(&mut header, &r);

    let mut routes = section("bake/routes");
    db.query_one("SELECT floor,ceiling,roads,paths FROM routes", [], |row| {
        pair(&mut routes, [row.get(0)?, row.get(1)?]);
        for col in [2, 3] {
            let group: Vec<Vec<[f64; 2]>> =
                serde_json::from_str(row.get_ref(col)?.as_str()?).unwrap();
            routes.update((group.len() as u64).to_le_bytes());
            for line in group {
                routes.update((line.len() as u64).to_le_bytes());
                for p in line {
                    pair(&mut routes, p);
                }
            }
        }
        Ok(())
    })?;

    assert_eq!(bake["sites"], sites(db)?, "bake/sites");

    let mut terrain = section("bake/terrain");
    let mut water = section("bake/water");
    let mut query = db.prepare("SELECT x,z,samples,water FROM terrain ORDER BY x,z")?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        for h in [&mut terrain, &mut water] {
            h.update(2_u64.to_le_bytes());
            h.update(row.get::<_, i32>(0)?.to_le_bytes());
            h.update(row.get::<_, i32>(1)?.to_le_bytes());
        }
        bytes(&mut terrain, row.get_ref(2)?.as_blob()?);
        let mut inner = section("bake/region/water");
        if let Some(blob) = row.get_ref(3)?.as_blob_or_null()? {
            bytes(&mut inner, blob);
        }
        bytes(&mut water, hex(inner).as_bytes());
    }

    let mut overview = section("bake/overview");
    if matches!(r["side"].as_u64(), Some(768 | 1536 | 3072)) {
        let heights: Vec<u8> =
            db.query_one("SELECT heights FROM overview", [], |row| row.get(0))?;
        bytes(&mut overview, &heights);
    }

    for (name, hash) in [
        ("recipe", header),
        ("routes", routes),
        ("terrain", terrain),
        ("water", water),
        ("overview", overview),
    ] {
        assert_eq!(bake[name], hex(hash), "bake/{name}");
    }
    if db.table_exists(None, "navigation")? {
        assert_eq!(bake["navigation"], navigation(db)?, "bake/navigation");
    } else {
        assert!(bake.get("navigation").is_none());
    }
    Ok(())
}
