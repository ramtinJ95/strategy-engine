//! Substitute region-worker tree pages without changing the lens, light,
// ground or other sites. The public stream camera has a fixed 24 m span.
use super::*;
use crate::{Command, Prop};

struct Regrouped<'a> {
    base: &'a Geometry,
    trees: Vec<Page>,
}

impl Scene for Regrouped<'_> {
    fn pages(&self) -> impl Iterator<Item = &Page> {
        self.base
            .pages()
            .filter(|p| !matches!(p.kind, buffers::Kind::Trees { .. }))
            .chain(&self.trees)
    }
    fn height_bounds(&self) -> [f32; 2] {
        self.base.height_bounds()
    }
    fn last_upload(&self) -> StaticUpload {
        self.base.last_upload()
    }
}

fn staged<'a>(
    r: &Renderer,
    base: &'a Geometry,
    grid: &crate::terrain::Lattice,
    world: &World,
) -> Regrouped<'a> {
    let meshes = RegionMeshes::prepare(grid, &world.sites);
    let (mut trees, _) = r.region_pages(meshes).unwrap();
    trees.retain(|p| matches!(p.kind, buffers::Kind::Trees { .. }));
    Regrouped { base, trees }
}

fn draw(r: &mut Renderer, g: &impl Scene, cam: Camera, target: &Target) -> (u32, Vec<u8>, Vec<u8>) {
    let stats = r.draw(g, cam, target, None, &Frame::default());
    assert!(r.tree_draws.iter().all(|pass| !pass.is_empty()));
    (
        stats.last_static.camera,
        r.readback(&target.output).unwrap(),
        r.readback(r.shadow.texture()).unwrap(),
    )
}

#[test]
#[ignore = "compare region-worker and resident tree submissions; requires a wgpu adapter"]
fn streamed_tree_pages_match_at_both_levels_and_through_the_morph() {
    let mut r = Renderer::new().unwrap();
    let size = [480, 300];
    let target = r.target(size);
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../../../scenes/range.jsonl")).unwrap()
    else {
        unreachable!()
    };
    for forest in [false, true] {
        let mut session = crate::Session::default();
        session
            .execute(Command::Generate {
                recipe: Recipe { forest, ..recipe },
            })
            .unwrap();
        let world = session.world;
        let base = r.upload(&world, None).unwrap();
        let grid = &world.relief.as_ref().unwrap().grid;
        // Force every small crown to share the maximum of its species.
        let stream = staged(&r, &base, grid, &world);
        assert_eq!(stream.trees.len(), 2);
        for span in [if forest { 114. } else { 100. }, 160.] {
            let cam = Camera {
                size,
                ..camera([0.; 2], span, 0., 65.)
            };
            let (_, a, b) = draw(&mut r, &base, cam, &target);
            let (_, c, d) = draw(&mut r, &stream, cam, &target);
            assert!(a == c && b == d, "forest={forest}, span={span}");
            assert!(
                r.tree_draws
                    .iter()
                    .flatten()
                    .all(|draw| (draw.indices.start != 0) == (span == 160.))
            );
        }
    }

    // A wide neighbour in the same 48 m cell, outside both frusta.
    let size = [128, 128];
    let target = r.target(size);
    let range = load("range");
    let grid = &range.relief.as_ref().unwrap().grid;
    for prop in [Prop::Oak, Prop::Fir] {
        let mut world = single(prop, 0., 1., false, 17, 0.);
        let mut large = crate::Site::new([40., 0.], [4.25; 2], None);
        large.prop = Some(prop);
        world.place("large".into(), large).unwrap();
        let base = r.upload(&world, None).unwrap();
        let grouped = staged(&r, &base, grid, &world);
        world.sites.remove("large");
        let alone = staged(&r, &base, grid, &world);
        for diameter in [16.01, 15.99] {
            let cam = Camera {
                size,
                ..camera([0.; 2], size[0] as f32 / diameter, 0., 65.)
            };
            let (n, a, b) = draw(&mut r, &alone, cam, &target);
            let (m, c, d) = draw(&mut r, &grouped, cam, &target);
            assert_eq!(
                m - n,
                if diameter > 16. {
                    0
                } else if prop == Prop::Oak {
                    68
                } else {
                    14
                }
            );
            assert!(a == c && b == d, "{prop:?} at {diameter}px");
        }
    }
}
