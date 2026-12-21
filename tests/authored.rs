mod common;
#[path = "authored/wire.rs"]
mod wire;

use common::TempDir;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
use strategy_engine::scenario::{AuthoredBounds, Scenario};

const READY: &str = include_str!("../scenes/readiness.jsonl");
const MAP: &str = r#"{"op":"map","plan":{"sites":{}}}"#;
const EXTENT: &str =
    r#"{"version":1,"origin_m":[-1536,-2304],"regions":[64,64],"exterior":"flat-dry-v1"}"#;
const LAYOUT: &str = "c2b86fb55eb13bf276ca8276d404057f5a3af36793435a125fb856e356089131";

fn fixture(plan: &str) -> (TempDir, Scenario) {
    let dir = TempDir::new("authored");
    let revision = dir.0.join("v1");
    fs::create_dir(&revision).unwrap();
    fs::write(revision.join("plan.jsonl"), plan).unwrap();
    fs::write(revision.join("extent.json"), EXTENT).unwrap();
    let scenario = Scenario::new(&dir.0).unwrap();
    (dir, scenario)
}

#[test]
fn readiness_descriptor_and_authored_digest() {
    // Literal vectors from Python hashlib + struct.pack, not Section.
    // LAYOUT is the resident map's layout on b01ed11.
    let (dir, scenario) = fixture(READY);
    let extent = dir.0.join("v1/extent.json");
    for text in [
        EXTENT.to_owned(),
        format!(
            "{:4096}",
            r#" { "exterior":"flat\u002ddry-v1","regions":[64,64],"origin_m":[-1536,-2304],"version":1 }"#
        ),
    ] {
        fs::write(&extent, text).unwrap();
        let input = scenario.read_authored("v1").unwrap();
        assert_eq!(input.origin_m(), [-1536, -2304]);
        assert_eq!(input.regions(), [64, 64]);
        let plan = input.plan();
        assert_eq!(plan.sites.len(), 753);
        assert_eq!(plan.relief.unwrap().seed, 26);
        assert_eq!(plan.relief.unwrap().side, 384);
        assert_eq!(plan.hydrology.unwrap().spillway.at, [88, 40]);
        assert_eq!(
            input.source(),
            "dd373eb378439da509e80d5c638dee2287786781068f041e773853f96d1407fe"
        );
        assert_eq!(
            input.digest_for_layout(LAYOUT).as_deref(),
            Some("3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599")
        );
    }
    assert_eq!(
        fs::read_to_string(dir.0.join("v1/plan.jsonl")).unwrap(),
        READY
    );
}

#[test]
fn descriptor_encoding_distinguishes_axis_order_sign_and_width() {
    // Encoding only, not a valid placement. Exercise the full wire ranges.
    let (dir, scenario) = fixture(MAP);
    fs::write(dir.0.join("v1/extent.json"),
        r#"{"version":1,"origin_m":[-2147483648,2147483647],"regions":[0,4294967295],"exterior":"flat-dry-v1"}"#).unwrap();
    let input = scenario.read_authored("v1").unwrap();
    assert_eq!(input.origin_m(), [i32::MIN, i32::MAX]);
    assert_eq!(input.regions(), [0, u32::MAX]);
    assert_eq!(
        input.source(),
        "918e16da2ec15547a0a007ebc747cad6a746c48d886b1d819e1d7ef64fa006a9"
    );
    let layout = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    assert_eq!(
        input.digest_for_layout(layout).as_deref(),
        Some("37144a3a1a0325e2365fc3b9c844da75152d503396252e919bbf7d6be0cc19a8")
    );
    for bad in [
        layout[..63].to_owned(),
        format!("{layout}0"),
        layout.to_uppercase(),
        "g".repeat(64),
    ] {
        assert_eq!(input.digest_for_layout(&bad), None);
    }
}

#[derive(Debug, PartialEq)]
enum Entry {
    Directory,
    File(Vec<u8>),
    Link(std::ffi::OsString),
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, (SystemTime, Entry)> {
    let mut tree = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        let entry = if meta.is_dir() {
            pending.extend(fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
            Entry::Directory
        } else if meta.is_symlink() {
            Entry::Link(fs::read_link(&path).unwrap().into_os_string())
        } else {
            assert!(meta.is_file(), "unexpected file type: {}", path.display());
            Entry::File(fs::read(&path).unwrap())
        };
        let relative = path.strip_prefix(root).unwrap().to_owned();
        tree.insert(relative, (meta.modified().unwrap(), entry));
    }
    tree
}

fn add_notes(revision: &Path) {
    let notes = revision.join("notes");
    fs::create_dir_all(notes.join("empty")).unwrap();
    fs::write(notes.join("plan.jsonl"), b"draft").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("missing", notes.join("link")).unwrap();
}

#[test]
fn snapshot_tracks_nested_entries_without_following_links() {
    let (dir, _) = fixture(MAP);
    let revision = dir.0.join("v1");
    add_notes(&revision);
    let before = snapshot(&revision);
    assert_eq!(before[Path::new("notes/empty")].1, Entry::Directory);
    #[cfg(unix)]
    assert_eq!(
        before[Path::new("notes/link")].1,
        Entry::Link("missing".into())
    );

    // Detect a timestamp-only touch and a same-size edit with the timestamp restored.
    let note = revision.join("notes/plan.jsonl");
    let old = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    let open = || fs::File::options().write(true).open(&note).unwrap();
    open().set_modified(old).unwrap();
    let touched = snapshot(&revision);
    assert_ne!(before, touched);
    fs::write(&note, b"final").unwrap();
    open().set_modified(old).unwrap();
    assert_ne!(touched, snapshot(&revision));
}

#[test]
fn descriptor_refusals_are_strict_ordered_and_read_only() {
    let (dir, scenario) = fixture(MAP);
    let revision = dir.0.join("v1");
    let path = revision.join("extent.json");
    let reject = |text: &str, expected: &str| {
        fs::write(&path, text).unwrap();
        let before = snapshot(&revision);
        assert_eq!(
            scenario.read_authored("v1").unwrap_err(),
            expected,
            "{text}"
        );
        assert_eq!(snapshot(&revision), before);
    };
    for bad in [
        "".to_owned(),
        "null".into(),
        r#"[1,[-1536,-2304],[64,64],"flat-dry-v1"]"#.into(),
        format!("{EXTENT}{EXTENT}"),
        // Pass the object check and put deeply nested JSON where a coordinate belongs.
        EXTENT.replace(
            "-1536",
            &format!("{}0{}", "[".repeat(2000), "]".repeat(2000)),
        ),
        EXTENT.replace(r#""version":1,"#, ""),
        EXTENT.replace(r#""version":1"#, r#""version":1,"ver\u0073ion":1"#),
        EXTENT.replace(r#""version":1"#, r#""version":2,"path":"other""#),
        EXTENT.replace("-1536", "-2147483649"),
        EXTENT.replace("-2304", "2147483648"),
        EXTENT.replace("64,64", "1"),
        EXTENT.replace("64,64", "64,64,64"),
        EXTENT.replace("64,64", "-1,1"),
        EXTENT.replace("64,64", "1,4294967296"),
        EXTENT.replace("64,64", "1.0,1"),
        EXTENT.replace("64,64", r#""64",64"#),
        EXTENT.replace(r#""flat-dry-v1""#, "null"),
        EXTENT.replace(":1,", ":-1,"),
        EXTENT.replace(":1,", ":4294967296,"),
    ] {
        reject(&bad, "invalid extent descriptor");
    }
    let unknown = EXTENT.replace("flat-dry-v1", "flat-dry-v2");
    reject(&unknown.replace(":1,", ":2,"), "unsupported extent version");
    reject(&unknown, "unsupported exterior generator");
    reject(
        &format!("{EXTENT:4097}"),
        "extent.json: expected regular file up to 4096 bytes",
    );
    fs::write(&path, [0xff]).unwrap();
    assert!(
        scenario
            .read_authored("v1")
            .unwrap_err()
            .starts_with("extent.json:")
    );
    fs::remove_file(&path).unwrap();
    assert!(
        scenario
            .read_authored("v1")
            .unwrap_err()
            .starts_with("extent.json:")
    );
    #[cfg(unix)]
    {
        fs::write(revision.join("other"), EXTENT).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        assert_eq!(
            scenario.read_authored("v1").unwrap_err(),
            "extent.json: expected regular file up to 4096 bytes"
        );
        fs::remove_file(&path).unwrap();
    }
    fs::create_dir(&path).unwrap();
    assert_eq!(
        scenario.read_authored("v1").unwrap_err(),
        "extent.json: expected regular file up to 4096 bytes"
    );
}

#[test]
fn plan_limits_and_command_precede_the_descriptor() {
    let (dir, scenario) = fixture(MAP);
    let revision = dir.0.join("v1");
    let resident = || serde_json::to_vec(&scenario.describe("v1").unwrap()).unwrap();
    let original = resident();
    fs::write(revision.join("extent.json"), "not json").unwrap();
    assert_eq!(resident(), original);
    fs::remove_file(revision.join("extent.json")).unwrap();
    assert_eq!(resident(), original);
    let refuse = |text: &str| {
        fs::write(revision.join("plan.jsonl"), text).unwrap();
        scenario.read_authored("v1").unwrap_err()
    };
    assert_eq!(
        refuse(include_str!("../scenes/long-river.jsonl")),
        "authored source requires one map"
    );
    assert_eq!(
        refuse(r#"{"op":"inspect"}"#),
        "authored source requires one map"
    );
    assert!(refuse(&format!("{MAP}\n{MAP}")).starts_with("invalid plan: trailing characters"));
    assert_eq!(refuse(&"[".repeat(4097)), "plan exceeds collection limits");
    assert_eq!(
        refuse(&format!("{MAP}{}", " ".repeat((1 << 20) + 1 - MAP.len()))),
        "plan.jsonl: expected regular file up to 1048576 bytes"
    );
    assert!(scenario.read_authored("../v1").is_err());
}

const OUTSIDE: &str = "authored geometry outside extent";
const TERRACE: &str = "authored source cannot contain a terrace";

fn terraced(stair_x: i32) -> serde_json::Value {
    serde_json::json!({"op":"map","plan":{
        "sites":{}, "terrace":{"edge_z":0,"stair_x":stair_x,"steps":4}
    }})
}

fn checker() -> impl Fn(&str, [i32; 2], [u32; 2]) -> Result<AuthoredBounds, String> {
    // Hash this executable once per test, not once per descriptor variant.
    let (dir, scenario) = fixture(MAP);
    move |plan, origin_m, regions| {
        let revision = dir.0.join("v1");
        fs::write(revision.join("plan.jsonl"), plan).unwrap();
        let descriptor = serde_json::json!({
            "version":1, "origin_m":origin_m, "regions":regions, "exterior":"flat-dry-v1"
        });
        fs::write(revision.join("extent.json"), descriptor.to_string()).unwrap();
        let before = snapshot(&revision);
        let result = scenario.read_authored("v1").unwrap().preflight();
        assert_eq!(snapshot(&revision), before);
        result
    }
}

#[test]
fn preflight_keeps_the_lodge_only_in_the_offset_square() {
    let preflight = checker();
    let bounds = preflight(READY, [-1536, -2304], [64; 2]).unwrap();
    assert_eq!(bounds.origin_m(), [-1536, -2304]);
    assert_eq!(bounds.upper_m(), [1536, 768]);
    assert_eq!(bounds.owner([364., -2150.]), Some([39, 3]));
    assert_eq!(preflight(READY, [-1536; 2], [64; 2]).unwrap_err(), OUTSIDE);
}

#[test]
fn preflight_refuses_the_whole_terrace_even_when_the_stairs_fit() {
    let preflight = checker();
    for x in [5000, 0] {
        assert_eq!(
            preflight(&terraced(x).to_string(), [-48; 2], [2; 2]).unwrap_err(),
            TERRACE
        );
    }
}

#[test]
fn preflight_orders_extent_checks_before_scratch_map_errors() {
    let preflight = checker();
    let bad = r#"{"op":"map","plan":{"sites":{"bad":{"center":[0,0],"size":[0,1]}}}}"#;
    let terrace = terraced(0).to_string();
    let (dir, scenario) = fixture(&terrace);
    fs::write(
        dir.0.join("v1/extent.json"),
        EXTENT.replace("flat-dry-v1", "other"),
    )
    .unwrap();
    assert_eq!(
        scenario.read_authored("v1").unwrap_err(),
        "unsupported exterior generator"
    );
    for origin in [[-49, 0], [0, 1], [i32::MIN, i32::MAX]] {
        assert_eq!(
            preflight(bad, origin, [0; 2]).unwrap_err(),
            "unaligned region origin"
        );
    }
    const LAST: i32 = 2147483616;
    for dims in [[0; 2], [65; 2], [1, 2], [u32::MAX; 2]] {
        assert_eq!(
            preflight(bad, [LAST; 2], dims).unwrap_err(),
            "invalid region dimensions"
        );
    }
    for origin in [[LAST, 0], [0, LAST]] {
        assert_eq!(
            preflight(bad, origin, [1; 2]).unwrap_err(),
            "region extent overflow"
        );
    }
    assert_eq!(
        preflight(&terrace, [LAST; 2], [1; 2]).unwrap_err(),
        "region extent overflow"
    );
    // A bad site would fail map execution; a distant one would fail containment.
    for size in [[0, 1], [4, 4]] {
        let mut plan = terraced(0);
        plan["plan"]["sites"]["h"] = serde_json::json!({"center":[200,200],"size":size});
        assert_eq!(
            preflight(&plan.to_string(), [-48; 2], [2; 2]).unwrap_err(),
            TERRACE
        );
    }
    assert_eq!(
        preflight(bad, [0; 2], [1; 2]).unwrap_err(),
        "site bad: site center must be within +/-10000 m and dimensions in 1..10000 m"
    );
    let bounds = preflight(MAP, [-LAST, LAST - 48], [1; 2]).unwrap();
    assert_eq!(bounds.upper_m(), [-LAST + 48, LAST]);
    assert_eq!(bounds.owner([-2147483616., 2147483616.]), Some([0, 0]));
}

#[test]
fn preflight_owns_exact_seams_not_adjacent_exterior_points() {
    let preflight = checker();
    let b = preflight(MAP, [-96, -48], [4; 2]).unwrap();
    assert_eq!(b.owner([-96., -48.]), Some([0, 0]));
    assert_eq!(b.owner([96., 144.]), Some([3, 3]));
    assert_eq!(b.owner([-48., 0.]), Some([1, 1]));
    assert_eq!(b.owner([0., 96.]), Some([2, 3]));
    assert_eq!(
        b.owner([0_f64.next_down(), 96_f64.next_down()]),
        Some([1, 2])
    );
    assert_eq!(b.owner([96., 0_f64.next_up()]), Some([3, 1]));
    for p in [
        [(-96_f64).next_down(), 0.],
        [96_f64.next_up(), 0.],
        [0., (-48_f64).next_down()],
        [0., 144_f64.next_up()],
        [f64::NAN, 0.],
        [0., f64::INFINITY],
        [f64::NEG_INFINITY, 0.],
    ] {
        assert_eq!(b.owner(p), None);
    }
}

#[test]
fn preflight_checks_both_relief_corners() {
    let preflight = checker();
    let plan = r#"{"op":"map","plan":{"sites":{},"relief":{"half_pass":10,"peak":14.0,"seed":26,"side":384}}}"#;
    preflight(plan, [-192; 2], [8; 2]).unwrap();
    for origin in [[-144, -192], [-192, -240]] {
        assert_eq!(preflight(plan, origin, [8; 2]).unwrap_err(), OUTSIDE);
    }
}

#[test]
fn preflight_checks_full_parcels_and_resolved_span_envelopes() {
    let preflight = checker();
    let check = |plan: &str| preflight(plan, [-48; 2], [2; 2]);
    let touching = r#"{"op":"map","plan":{"sites":{"h":{"center":[46,0],"size":[4,4]}}}}"#;
    check(touching).unwrap();
    assert_eq!(
        check(&touching.replace("46", "-46.01")).unwrap_err(),
        OUTSIDE
    );
    // The oak trunk fits, the parcel does not.
    let oak = r#"{"op":"map","plan":{"sites":{"t":{"center":[47,0],"size":[4,4],"high_crown":true,"prop":"oak"}}}}"#;
    assert_eq!(check(oak).unwrap_err(), OUTSIDE);
    for span in [
        r#""center":[40,0],"east_bank":{"length":2,"height":4}"#,
        r#""center":[0,40],"stair_x":-6"#,
        r#""center":[0,41],"orientation":"north_south""#,
    ] {
        let plan = concat!(
            r#"{"op":"map","plan":{"sites":{},"spans":{"s":{SPAN,"size":[16,8],"#,
            r#""height":4,"clear_height":3.4,"opening_width":3}}}}"#
        )
        .replace("SPAN", span);
        preflight(&plan, [-96; 2], [4; 2]).unwrap();
        assert_eq!(check(&plan).unwrap_err(), OUTSIDE, "{span}");
    }
}

#[test]
fn preflight_checks_every_resolved_road_and_path_vertex() {
    let preflight = checker();
    for plan in [
        // Only the middle road point escapes.
        r#"{"sites":{},"roads":{"b":[[0,0],[49,2],[0,8]]}}"#,
        // The parcel ends at 48; the doorway path reaches 48.75.
        r#"{"sites":{"h":{"center":[46,0],"size":[4,4],"door":"east"}},"roads":{"front":[[38,8],[42,8]]}}"#,
        // The generated road ends at 48.05; both paths fit.
        r#"{"sites":{"a":{"center":[43.8,0],"size":[4,4],"door":"east"},"b":{"center":[0,0],"size":[4,4],"door":"east"}},"auto_roads":true}"#,
    ] {
        let map = format!(r#"{{"op":"map","plan":{plan}}}"#);
        assert_eq!(
            preflight(&map, [-48; 2], [2; 2]).unwrap_err(),
            OUTSIDE,
            "{plan}"
        );
    }
}

const DOOR_MAP: &str = concat!(
    r#"{"op":"map","plan":{"sites":{"h":{"center":[2,1],"size":[4,6],"door":"east"}},"#,
    r#""roads":{"r":{"level":"ground","points":[[12,-8],[12,8]]}}}}"#
);
const SMALL: &str =
    r#"{"version":1,"origin_m":[-48,-96],"regions":[3,3],"exterior":"flat-dry-v1"}"#;

#[test]
fn bind_pins_exact_source_resolved_layout_and_extent() {
    // Independent Python hashlib + struct.pack vectors, including layout:
    // this map has no spans, so the ground road resolves to a plain road.
    let (dir, scenario) = fixture(DOOR_MAP);
    let revision = dir.0.join("v1");
    let bind = |plan: &str, descriptor: &str| {
        fs::write(revision.join("plan.jsonl"), plan).unwrap();
        fs::write(revision.join("extent.json"), descriptor).unwrap();
        let before = snapshot(&revision);
        let id = scenario.read_authored("v1").unwrap().bind().unwrap();
        assert_eq!(snapshot(&revision), before);
        [id.source, id.layout, id.authored]
    };
    let source = "ef1c9098222d507de6b66bfb8a981abd410548139c268d77f0f0679e226cf3dd";
    let layout = "73aa8dd11178ce863902f36baa3ad37ff0d7209b49b90c350e333a2733cb0b5a";
    let original = bind(DOOR_MAP, SMALL);
    assert_eq!(
        original,
        [
            source,
            layout,
            "453b862666fc2df6258a64a5f12f7aad98dafa4d23e6640c6dd35e1996bab2af"
        ]
    );
    let reordered =
        r#" { "regions":[3,3],"exterior":"flat-dry-v1","origin_m":[-48,-96],"version":1 }"#;
    assert_eq!(bind(DOOR_MAP, reordered), original);
    assert_eq!(
        bind(&format!("{DOOR_MAP}\n"), SMALL),
        [
            "04f249fb878a189d476acec12cc3327846bc79eed3756ec3fabaeec7db23ef62",
            layout,
            "f60a11f490d77fb47bd330c7c8479f83001fed4907a990ea1dc7d99e173021ca",
        ]
    );
    assert_eq!(
        bind(&DOOR_MAP.replace("east", "west"), SMALL),
        [
            "a0f3b756312e7530234112607ba044ae27e67fe4813e1358496ab0469cc403d9",
            "2647f7ece31747fa148434f23f8528d8a73b47f18a81761115519c8358825144",
            "16a0004bb8d64a39ba7082b08e6a8d14f88c394187390a20ca038168f71a4aa8",
        ]
    );
    assert_eq!(
        bind(DOOR_MAP, &SMALL.replace("-48", "-96")),
        [
            source,
            layout,
            "5f88e4eae695f17270c490ff993f054b4e0ba531364c09c8f77962b1bf3f13da",
        ]
    );
    assert_eq!(
        bind(DOOR_MAP, &SMALL.replace("3,3", "4,4")),
        [
            source,
            layout,
            "ae874cc98a6a9a71ecf969cd711a850d1b2492647c9877375fb928489d02f39f",
        ]
    );
}

#[test]
fn bind_uses_one_read_of_the_readiness_revision() {
    let (dir, scenario) = fixture(READY);
    let input = scenario.read_authored("v1").unwrap();
    let revision = dir.0.join("v1");
    fs::write(revision.join("plan.jsonl"), MAP).unwrap();
    fs::write(revision.join("extent.json"), SMALL).unwrap();
    let before = snapshot(&revision);
    let id = input.bind().unwrap();
    assert_eq!(
        id.source,
        "dd373eb378439da509e80d5c638dee2287786781068f041e773853f96d1407fe"
    );
    assert_eq!(id.layout, LAYOUT);
    assert_eq!(
        id.authored,
        "3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599"
    );
    assert_eq!(snapshot(&revision), before);
}

#[test]
fn bind_refuses_unresolved_or_out_of_bounds_inputs() {
    let (dir, scenario) = fixture(DOOR_MAP);
    let revision = dir.0.join("v1");
    let refuse = |descriptor: &str, expected: &str| {
        fs::write(revision.join("extent.json"), descriptor).unwrap();
        let before = snapshot(&revision);
        assert_eq!(
            scenario
                .read_authored("v1")
                .and_then(|input| input.bind())
                .unwrap_err(),
            expected
        );
        assert_eq!(snapshot(&revision), before);
    };
    refuse(
        &SMALL.replace("flat-dry-v1", "flat-dry-v2"),
        "unsupported exterior generator",
    );
    refuse(&SMALL.replace("-48", "-47"), "unaligned region origin");
    refuse(&SMALL.replace("-48", "48"), OUTSIDE);
    fs::write(
        revision.join("plan.jsonl"),
        DOOR_MAP.replace("[4,6]", "[0,6]"),
    )
    .unwrap();
    refuse(
        SMALL,
        "site h: site center must be within +/-10000 m and dimensions in 1..10000 m",
    );
}

fn assert_terrace_not_bound(plan: serde_json::Value) {
    let (dir, scenario) = fixture(&plan.to_string());
    let revision = dir.0.join("v1");
    fs::write(
        revision.join("extent.json"),
        r#"{"version":1,"origin_m":[-48,-48],"regions":[2,2],"exterior":"flat-dry-v1"}"#,
    )
    .unwrap();
    let before = snapshot(&revision);
    let input = scenario.read_authored("v1").unwrap();
    assert_eq!(input.bind().unwrap_err(), TERRACE);
    assert_eq!(snapshot(&revision), before);
}

#[test]
fn bind_refuses_the_whole_terrace_even_when_the_stairs_fit() {
    for x in [5000, 0] {
        assert_terrace_not_bound(terraced(x));
    }
}

#[test]
fn bind_refuses_a_terrace_before_scratch_map_errors() {
    let mut plan = terraced(0);
    plan["plan"]["sites"]["h"] = serde_json::json!({"center":[200,200],"size":[0,1]});
    assert_terrace_not_bound(plan);
}
