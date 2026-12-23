//! Independent expansion of each physical ring, without reading template
//! vertices, partner codes or either index list.
use super::*;
use crate::{
    PlacedSite, Prop,
    geometry::{Model, Section, Shape, nature},
};
use glam::Vec3;

// The beam's projected diagonal is twice its radius times √2. Shrink
// about its inner face from one pixel to 0.3, independently of page LOD.
pub(super) fn retention(diameter: f32) -> f32 {
    let pixels = diameter * nature::BEAM_RADIUS * 2. * std::f32::consts::SQRT_2;
    let t = ((pixels - 0.3) / (1. - 0.3)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

pub(super) fn expanded(site: &PlacedSite, detail: trees::Detail, diameter: f32) -> PlacedSite {
    let fir = site.prop == Some(Prop::Fir);
    let mut model = Model::default();
    let mut parts = site.model.parts();
    let (wood, pieces) = parts.next().unwrap();
    model
        .pieces
        .extend(pieces.take(if detail.hidden_limbs { 1 } else { 5 }));
    let retain = retention(diameter);
    if retain < 1. {
        for (beam, _) in &mut model.pieces[1..] {
            let Shape::Block { center, axes } = beam else {
                panic!()
            };
            let root = *center - axes[0];
            for axis in axes.iter_mut() {
                *axis *= retain;
            }
            *center = root + axes[0];
        }
    }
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
        let full = points;
        if fir || i == 4 {
            let pairs: &[usize] = if !fir || i == 3 { &[0, 2, 4] } else { &[0, 3] };
            for ring in points[2..]
                .as_chunks_mut::<7>()
                .0
                .iter_mut()
                .take(if fir { 1 } else { 2 })
            {
                for &j in pairs {
                    ring[j] = (ring[j] + ring[j + 1]) * 0.5;
                    ring[j + 1] = ring[j];
                }
            }
        } else {
            // Rim X/Z and the height halfway up to the shoulder.
            for j in 2..9 {
                points[j].y = (points[j].y + points[j + 7].y) * 0.5;
                points[j + 7] = points[j];
            }
        }
        // Literal reference thresholds: detect drift in Rust or the shader.
        let t = ((diameter - 16.125) / (20. - 16.125)).clamp(0., 1.);
        if t > 0. {
            for (p, original) in points.iter_mut().zip(full) {
                if *p != original {
                    *p = p
                        .as_dvec3()
                        .lerp(original.as_dvec3(), f64::from(t * t * (3. - 2. * t)))
                        .as_vec3();
                }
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
    model.bounds = site.model.bounds;
    PlacedSite {
        model: model.into(),
        ..site.clone()
    }
}

#[test]
#[ignore = "check the actual index switch on a forest; requires a wgpu adapter"]
fn changing_only_the_page_index_list_changes_no_samples() {
    let mut r = Renderer::new().unwrap();
    let g = r.upload(&load("forest"), None).unwrap();
    let target = r.target([960, 600]);
    let coarse = r.trees.each_ref().map(|t| t.coarse);
    // Smoke uploads its flues once, with the first picture.
    let mut still = Frame::default();
    still.effects.set(effects::Effect::Wind, false);
    for span in [
        174., 195., 210., 225., 240., 254.9, 255., 255.1, 275., 313.8, 313.9, 320.,
    ] {
        let cam = camera([0., -41.], span, 0., 63.);
        let mut frame = |counts| {
            for (tree, n) in r.trees.iter_mut().zip(counts) {
                tree.coarse = n;
            }
            let stats = r.draw(&g, cam, &target, None, &still);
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
                195. => (0, 68),
                210. => (68, 136),
                // One-pass planting puts tree10 on the 3.75 m page.
                // At 4 m another eight firs and eight oaks qualify;
                // tree8 and tree48 are still outside the camera at 240 m.
                225. => (272, 340),
                240. => (860, 996),
                254.9 => (996, 996),
                _ => (11298, 11298),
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
            let mut reference = world.clone();
            if coarse {
                for site in reference.sites.values_mut() {
                    *site = expanded(
                        site,
                        trees::Detail {
                            coarse: true,
                            hidden_limbs: false,
                        },
                        site.size.x as f32 * size[0] as f32 / span,
                    );
                }
            }
            let cpu = r.upload_copies(&reference).unwrap();
            let mut capture = |g: &Geometry| {
                let s = r.draw(g, cam, &target, None, &Frame::default());
                (
                    s.last_static,
                    r.readback(&target.output).unwrap(),
                    r.readback(r.shadow.texture()).unwrap(),
                )
            };
            let (counts, colour, shadow) = capture(&g);
            let (_, a, b) = capture(&cpu);
            let (oak, fir) = if coarse { (132, 54) } else { (200, 68) };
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
            for pixels in [
                13.01, 12.99, 16.01, 15.99, 16.125, 20., 17., 10., 4., 3., 1.,
            ] {
                let detail =
                    trees::Detail::for_page(fir, radius, trees::limb_scale(width / pixels));
                assert_eq!(detail.coarse, pixels <= 16.);
                assert_eq!(detail.hidden_limbs, !fir && pixels <= 3.);
            }
        }
    }
}
