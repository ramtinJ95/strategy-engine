use super::*;
use crate::{Session, Traffic};

macro_rules! encode {
    ($($part:expr),+) => {{
        let mut section = Section::new("vector");
        $($part.feed(&mut section);)+
        section.finish()
    }};
}

#[test]
fn fingerprint_rejects_file_shorter_than_its_length_prefix() {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open("Cargo.toml").unwrap();
    // A nonzero cursor gives a deterministic short read without a file race.
    file.seek(SeekFrom::Start(1)).unwrap();
    assert!(Section::new("build").file(file).is_err());
}

#[test]
fn fingerprint_rejects_file_longer_than_its_length_prefix() {
    // Simulate growth after metadata was read, including a zero-length file.
    for length in [0, 3] {
        let mut bytes = &b"abcd"[..];
        let error = Section::new("build")
            .stream(&mut bytes, length)
            .unwrap_err();
        assert_eq!(error.to_string(), "file length changed while hashing");
        assert_eq!(bytes.len(), 3 - length as usize); // Read just one extra byte.
    }
}

#[cfg(unix)]
#[test]
fn fingerprint_rejects_file_longer_than_metadata() {
    // /dev/zero reports zero length but still supplies the overrun byte.
    let file = std::fs::File::open("/dev/zero").unwrap();
    let error = Section::new("build").file(file).unwrap_err();
    assert_eq!(error.to_string(), "file length changed while hashing");
}

#[test]
fn retained_fill_order_changes_inspect_but_not_the_plan_digest() {
    let line = include_str!("../../scenes/dry-landing.jsonl")
        .lines()
        .next()
        .unwrap();
    let crate::Command::Map { mut plan } = serde_json::from_str(line).unwrap() else {
        unreachable!()
    };
    let a = plan.fills[0];
    let b = crate::Fill {
        toe: [95, -64],
        end: [97, -68],
        top: 2.35,
    };
    // Independently packed v2 plan: no bytes for an empty list;
    // otherwise 255, count, then toe, end and top in toe order.
    let bare = "9bf981c11e265af86c71018fcace6bb7c790cc73d5e4476eab7c86f07b3024b8";
    let both = "0fc5baea501d31b520a1e790479271020a56f64a790ea8f9cbf5d4f55acb21ee";
    for (fills, expected) in [(vec![], bare), (vec![a, b], both), (vec![b, a], both)] {
        plan.fills = fills;
        let mut s = Session::default();
        s.execute(crate::Command::Map { plan: plan.clone() })
            .unwrap();
        let reply = s.execute(crate::Command::Inspect {}).unwrap();
        let view = serde_json::to_value(reply).unwrap();
        assert_eq!(view["fills"], serde_json::json!(plan)["fills"]);
        assert_eq!(Section::plan(&s.world).finish(), expected);
        assert_eq!(Section::resolved_plan(&plan).finish(), expected);
    }
}

#[test]
fn retained_fill_zero_has_one_stored_height_and_digest() {
    let crate::Command::Map { mut plan } = serde_json::from_str(
        r#"{"op":"map","plan":{
        "sites":{},"relief":{"seed":73,"peak":1,"half_pass":10},
        "fills":[{"toe":[10,39],"end":[12,42],"top":0.0}]
    }}"#,
    )
    .unwrap() else {
        unreachable!()
    };
    let expected = Section::resolved_plan(&plan).finish();
    plan.fills[0].top = -0.;
    let mut s = Session::default();
    s.execute(crate::Command::Map { plan: plan.clone() })
        .unwrap();
    let view = serde_json::to_value(s.execute(crate::Command::Inspect {}).unwrap()).unwrap();
    assert_eq!(view["fills"][0]["top"].as_f64().unwrap().to_bits(), 0);
    assert_eq!(Section::plan(&s.world).finish(), expected);
    assert_eq!(Section::resolved_plan(&plan).finish(), expected);
}

#[test]
fn terrace_attachment_precedes_span_orientation() {
    let plan: serde_json::Value = serde_json::from_str(
        include_str!("../../scenes/terrace-rim.jsonl")
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let span: Span = serde_json::from_value(plan["plan"]["spans"]["pass"].clone()).unwrap();
    // The attachment tag and X must be immediately before orientation.
    assert_eq!(
        encode!(span),
        encode!(
            span.center,
            span.size,
            span.height,
            span.clear_height,
            span.opening_width,
            span.stair_x,
            span.west_bank,
            span.east_bank,
            2u8,
            1_f64,
            span.orientation,
            span.north_bank,
            span.south_bank
        )
    );
}

#[test]
fn weather_suffix_follows_level_pairs_only_when_configured() {
    let line = include_str!("../../scenes/stacked-props.jsonl")
        .lines()
        .next()
        .unwrap();
    let crate::Command::Map { mut plan } = serde_json::from_str(line).unwrap() else {
        unreachable!()
    };
    let expected = || {
        let mut section = Section::new("plan");
        plan.feed(&mut section);
        for name in ["beside", "ground", "high", "pass", "low", "ground"] {
            name.feed(&mut section);
        }
        section
    };
    let plain = expected().finish();
    let mut configured = expected();
    // Framed ASCII label, seed 0x12345678, X = -800, Z = 799, rain = 1000.
    configured
        .1
        .update(b"\x0a\0\0\0\0\0\0\0weather.v1\x78\x56\x34\x12\xe0\xfc\x1f\x03\xe8\x03");
    let mut s = Session::default();
    s.execute(crate::Command::Map { plan: plan.clone() })
        .unwrap();
    assert_eq!(Section::resolved_plan(&plan).finish(), plain);
    assert_eq!(Section::plan(&s.world).finish(), plain);
    plan.environment = serde_json::from_str(
        r#"{"weather":{"seed":305419896,"wind_cm_s":[-800,799],"rain_permille":1000}}"#,
    )
    .unwrap();
    let digest = configured.finish();
    assert_eq!(Section::resolved_plan(&plan).finish(), digest);
    s.execute(crate::Command::Map { plan }).unwrap();
    assert_eq!(Section::plan(&s.world).finish(), digest);
}

#[test]
fn open_hall_appends_one_roof_tag() {
    assert_eq!(
        encode!(Roof::Gable, Roof::Hip, Roof::Open),
        encode!(0u8, 1u8, 2u8)
    );
}

#[test]
fn fingerprint_tags_absent_fields() {
    let some = Some(7u32);
    let none = None::<u32>;
    assert_ne!(encode!(some, none), encode!(none, some));
    assert_ne!(encode!(none), encode!(Some(0u32)));
}

#[test]
fn fingerprint_frames_variable_length_values() {
    // Two lists of choices, same ordered IDs, different crew boundary.
    assert_ne!(
        encode!(2usize, [0usize, 1], [2usize]),
        encode!(2usize, [0usize], [1usize, 2])
    );
    assert_ne!(encode!("ab", "c"), encode!("a", "bc"));
    let empty = Vec::<u32>::new();
    assert_ne!(encode!(empty), encode!(None::<[u32; 0]>));
    assert_ne!(encode!(empty, 7u32), encode!(7u32));
}

#[test]
fn terrace_rim_span_encodes_the_link_before_orientation() {
    let scene = include_str!("../../scenes/terrace-rim.jsonl");
    let crate::Command::Map { plan } = serde_json::from_str(scene.lines().next().unwrap()).unwrap()
    else {
        unreachable!()
    };
    // Independently packed v2 vector. After opening width: three absent
    // fields, tag 2 + x=1.0 (f64 LE), orientation 1, then north and south banks.
    assert_eq!(
        encode!(plan.spans["pass"]),
        "34c025befdda5d07ac508cca2017ecd4c6fba57954c701983fbc50a299b5dcd9"
    );
}

#[test]
fn fingerprint_v2_encoding_vector() {
    let mut s = Section::new("vector");
    0x12u8.feed(&mut s);
    true.feed(&mut s);
    0x3456u16.feed(&mut s);
    0x789abcdeu32.feed(&mut s);
    (-24i32).feed(&mut s);
    0x0123456789abcdefu64.feed(&mut s);
    259usize.feed(&mut s);
    (-0.0f32).feed(&mut s);
    (-0.0f64).feed(&mut s);
    1.25f32.feed(&mut s);
    (-2.5f64).feed(&mut s);
    "érable".feed(&mut s);
    Some(7u8).feed(&mut s);
    None::<u8>.feed(&mut s);
    [3u8, 5].as_slice().feed(&mut s);
    [8u8, 13].feed(&mut s);
    BTreeMap::from([("b".into(), 34u8), ("a".into(), 21)]).feed(&mut s);
    Side::South.feed(&mut s);
    // Independently packed little-endian bytes and SHA-256, not a second feed walk.
    assert_eq!(
        s.finish(),
        "6cc263edd7ae7116cd98fce87b792538c70b8159ca2578c7155228ea4f9f3fde"
    );
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "duplicate section: clock")]
fn fingerprint_rejects_duplicate_section_names() {
    Fingerprint::new(
        0,
        Section::new("plan").finish(),
        [Section::new("clock"), Section::new("clock")],
    );
}

pub(crate) struct Probe<'a> {
    pub traffic: Traffic,
    world: &'a World,
}

pub(crate) struct Case<T> {
    pub field: &'static str,
    pub sections: &'static [&'static str],
    pub change: fn(&mut T),
}

// Exhaustiveness is independent of record!: adding a field requires a row
// here as well as a decision in the walk. Each row can edit only its field.
// An empty section list checks that changing scratch does not change any digest.
macro_rules! fields {
    ($ty:ident($v:ident) {
        $($field:ident [$($section:literal),*] => $change:expr,)+
        $(; skip $($skip:ident),+)?
    }) => {{
        use $crate::fingerprint::tests::Case;
        let _: fn(&$ty) = |$ty { $($field: _,)+ $($($skip: _,)+)? }| {};
        &[$(Case {
            field: concat!(stringify!($ty), ".", stringify!($field)),
            sections: &[$($section),*],
            change: |row: &mut $ty| {
                let $v = &mut row.$field;
                $change;
            },
        },)+]
    }};
}
pub(crate) use fields;

#[test]
fn span_fingerprint_skips_only_the_resolved_north_face() {
    let span = Span::new([0., 0.2], [16.2, 12.], 3.6, 3.25, 5.);
    const BANK: Bank = Bank {
        length: 2.,
        height: 3.6,
        link_z: None,
    };
    const TURNED: NorthSouthBank = NorthSouthBank {
        length: 2.,
        height: 3.6,
        link_x: None,
    };
    // Each change is an encoding probe, not a plan to validate.
    for case in fields!(Span(v) {
        center ["plan"] => v[1] += 1.,
        size ["plan"] => v[0] += 1.,
        height ["plan"] => *v += 1.,
        clear_height ["plan"] => *v += 1.,
        opening_width ["plan"] => *v += 1.,
        stair_x ["plan"] => *v = Some(0.),
        west_bank ["plan"] => *v = Some(BANK),
        east_bank ["plan"] => *v = Some(BANK),
        orientation ["plan"] => *v = SpanOrientation::NorthSouth,
        north_bank ["plan"] => *v = Some(TURNED),
        south_bank ["plan"] => *v = Some(TURNED),
        north_terrace_x ["plan"] => *v = Some(1.),
        resolved_north_z [] => *v = Some(-7.9),
    }) {
        let mut edited = span;
        (case.change)(&mut edited);
        assert_ne!(edited, span, "{}", case.field);
        assert_eq!(
            encode!(span) == encode!(edited),
            case.sections.is_empty(),
            "{}",
            case.field
        );
    }
}

impl<'a> Probe<'a> {
    pub fn new(s: &'a Session) -> Self {
        Self {
            traffic: s.traffic().unwrap().clone(),
            world: &s.world,
        }
    }

    pub fn check<T>(&self, get: impl Fn(&mut Traffic) -> &mut T, cases: &[Case<T>]) {
        let before = self.traffic.fingerprint(self.world);
        for case in cases {
            let mut clone = self.traffic.clone();
            (case.change)(get(&mut clone));
            let after = clone.fingerprint(self.world);
            let changed: Vec<_> = before
                .sections
                .keys()
                .copied()
                .filter(|key| before.sections[key] != after.sections[key])
                .collect();
            assert_eq!(changed, case.sections, "{}", case.field);
            if case.sections.is_empty() {
                assert_eq!(before.combined, after.combined, "{}", case.field);
            } else {
                assert_ne!(before.combined, after.combined, "{}", case.field);
            }
        }
    }
}
