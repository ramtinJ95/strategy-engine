//! Independent expansion of each physical ring, without reading template
//! vertices, partner codes or either index list.
use super::*;
use crate::{
    PlacedSite, Prop,
    geometry::{Model, Section, Shape, nature},
};
use glam::Vec3;

pub(super) fn merged(site: &PlacedSite, detail: trees::Detail) -> PlacedSite {
    let fir = site.prop == Some(Prop::Fir);
    let mut model = Model {
        bounds: site.model.bounds,
        ..Default::default()
    };
    let mut parts = site.model.parts();
    let (wood, pieces) = parts.next().unwrap();
    model
        .pieces
        .extend(pieces.take(if detail.hidden_limbs { 1 } else { 5 }));
    let start = model.pieces.len();
    model.sections.push(Section {
        part: wood,
        range: 0..start,
    });
    let (leaves, pieces) = parts.next().unwrap();
    let faces = nature::faces(fir).collect::<Vec<_>>();
    let triangles = pieces.collect::<Vec<_>>();
    assert_eq!(triangles.len(), faces.len() * if fir { 4 } else { 5 });
    for (i, layer) in triangles.chunks(faces.len()).enumerate() {
        if fir && i == 0 {
            model.pieces.extend_from_slice(layer);
            continue;
        }
        let mut points = [Vec3::ZERO; 16];
        for (&(face, _), &(shape, _)) in faces.iter().zip(layer) {
            let Shape::Triangle(p) = shape else { panic!() };
            for (i, v) in face.into_iter().zip(p) {
                points[i] = v;
            }
        }
        // Rim starts after the centre and tip. Shoulders use a second ring.
        for ring in points[2..]
            .as_chunks_mut::<7>()
            .0
            .iter_mut()
            .take(if fir { 1 } else { 2 })
        {
            for i in [0, 3] {
                ring[i] = (ring[i] + ring[i + 1]) * 0.5;
                ring[i + 1] = ring[i];
            }
        }
        for (&(face, _), &(_, paint)) in faces.iter().zip(layer) {
            let p @ [a, b, c] = face.map(|i| points[i]);
            if !detail.coarse || (a != b && a != c && b != c) {
                model.pieces.push((Shape::Triangle(p), paint));
            }
        }
    }
    model.sections.push(Section {
        part: leaves,
        range: start..model.pieces.len(),
    });
    PlacedSite {
        plan: site.plan.clone(),
        model: model.into(),
    }
}

#[test]
#[ignore = "check the actual index switch on a forest; requires a wgpu adapter"]
fn changing_only_the_page_index_list_changes_no_samples() {
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&load("forest"), None).unwrap();
    let target = r.target([960, 600]);
    let coarse = r.trees.each_ref().map(|t| t.coarse);
    for span in [174., 240., 275., 313.8, 313.9, 320.] {
        let cam = camera([0., -41.], span, 0., 63.);
        let mut frame = |counts| {
            for (tree, n) in r.trees.iter_mut().zip(counts) {
                tree.coarse = n;
            }
            let stats = r.draw(&g, cam, &target, None, &Poses::default());
            (
                stats,
                r.readback(&target.output).unwrap(),
                r.readback(r.shadow.texture()).unwrap(),
            )
        };
        // Same per-instance projection, but draw even the degenerate faces.
        let (long, a, b) = frame([0; 2]);
        let (short, c, d) = frame(coarse);
        assert!(a == c && b == d, "changed colour or depth at {span}");
        assert_eq!(long.draw_calls, short.draw_calls);
        assert_eq!(long.dynamic_upload_bytes, short.dynamic_upload_bytes);
        let full = long.last_static;
        let live = short.last_static;
        let savings = (full.camera - live.camera, full.shadow - live.shadow);
        assert_eq!(
            savings,
            match span {
                174. => (0, 0),
                240. => (0, 40),
                275. => (80, 80),
                313.8 => (1004, 1004),
                _ => (6996, 6996),
            },
            "{span}"
        );
    }
}

#[test]
#[ignore = "independent colour and sun submissions; requires a wgpu adapter"]
fn both_passes_follow_the_same_overrides_and_offscreen_casters() {
    let mut r = Renderer::new().unwrap();
    let size = [128, 128];
    let target = r.target(size);
    for (span, coarse) in [(24., false), (42., true)] {
        let cam = Camera {
            size,
            ..camera([0.; 2], span, 0., 65.)
        };
        let mut world = single(Prop::Oak, 0., 4., false, 7, 0.);
        for (id, prop, x) in [
            ("fir", Prop::Fir, 6.),
            ("caster", Prop::Oak, -span / 2. - 2.1),
        ] {
            let mut s = crate::Site::new([x.into(), 0.], [4.; 2], None);
            s.prop = Some(prop);
            s.high_crown = true;
            s.asset_seed = Some(17);
            world.place(id.into(), s).unwrap();
        }
        let mut previous = None;
        let mut last = None;
        for change in ["initial", "vary", "remove", "caster"] {
            match change {
                "vary" => {
                    let mut s = world.sites["tree"].plan.clone();
                    s.asset_seed = Some(41);
                    world.place("tree".into(), s).unwrap();
                }
                "remove" => {
                    world.sites.remove("fir");
                }
                "caster" => {
                    world.sites.remove("caster");
                }
                _ => {}
            }
            let g = r.upload(&world, previous.as_ref()).unwrap();
            let mut expanded = world.clone();
            if coarse {
                for site in expanded.sites.values_mut() {
                    *site = merged(
                        site,
                        trees::Detail {
                            coarse: true,
                            hidden_limbs: false,
                        },
                    );
                }
            }
            let cpu = r.upload_copies(&expanded).unwrap();
            let mut capture = |g: &Geometry| {
                let s = r.draw(g, cam, &target, None, &Poses::default());
                (
                    s.last_static,
                    r.readback(&target.output).unwrap(),
                    r.readback(r.shadow.texture()).unwrap(),
                )
            };
            let (counts, colour, shadow) = capture(&g);
            let (_, a, b) = capture(&cpu);
            let (oak, fir) = if coarse { (160, 56) } else { (200, 68) };
            let eye = 2
                + oak
                + if world.sites.contains_key("fir") {
                    fir
                } else {
                    0
                };
            assert_eq!(counts.camera, eye);
            assert_eq!(
                counts.shadow,
                eye + if change == "caster" { 0 } else { oak }
            );
            assert!(mean_change(&a, &colour) < 0.0001, "{span} {change}");
            assert!(
                shadow == b,
                "sun pass disagrees with expanded overrides at {span} {change}"
            );
            if let Some((old_colour, old_shadow)) = last {
                // In the last step only the offscreen tree changed. It
                // must still darken the ground before its removal.
                assert!(old_colour != colour, "no colour change: {span} {change}");
                assert!(old_shadow != shadow, "no shadow change: {span} {change}");
            }
            last = Some((colour, shadow));
            previous = Some(g);
        }
    }
}

#[test]
fn projected_crown_size_alone_selects_the_page_template() {
    for prop in [Prop::Oak, Prop::Fir] {
        let fir = prop == Prop::Fir;
        for width in [1., 2.25, 3.75, 4.25, 18.] {
            let world = single(prop, 0., width, true, 7, 0.);
            let radius = world.sites["tree"]
                .model
                .form
                .as_ref()
                .unwrap()
                .detail_radius();
            for pixels in [13.01, 12.99, 13.01, 12.99, 17., 10., 4., 3., 1.] {
                let detail =
                    trees::Detail::for_page(fir, radius, trees::limb_scale(width / pixels));
                assert_eq!(detail.coarse, pixels <= 13.);
                assert_eq!(detail.hidden_limbs, !fir && pixels <= 3.);
            }
        }
    }
}
