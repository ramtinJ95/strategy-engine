use super::{Camera, Mesh, World, load};
use crate::{Command, Recipe, Relief, Session, Terrace};

const RELIEF: Relief = Relief {
    age: 0.,
    side: 96,
    seed: 12,
    peak: 14.,
    half_pass: 14,
};

#[test]
#[ignore = "wear fixture lifetime after a capture; requires a wgpu adapter"]
fn wear_and_renderer_expire_together_on_replacement() {
    // Keep the entire span inside the relief pass so all four edits commit.
    let map: Command = serde_json::from_str(
        r#"{"op":"map","plan":{"sites":{},"spans":{
        "pass":{"center":[0,0],"size":[16,12],"height":5,"clear_height":3.25,"opening_width":5}
    }}}"#,
    )
    .unwrap();
    for (name, edit) in [
        ("map", map.clone()),
        ("relief", Command::Relief { plan: RELIEF }),
        (
            "generate",
            Command::Generate {
                recipe: Recipe::default(),
            },
        ),
        ("reset", Command::Reset {}),
    ] {
        let mut s = Session::default();
        s.execute(map.clone()).unwrap();
        s.load_wear_fixture_file("scenes/wear.json".as_ref())
            .unwrap();
        s.execute(Command::Capture {
            camera: Camera {
                size: [64, 64],
                ..Camera::default()
            },
            cutaway: None,
        })
        .unwrap();
        assert!(s.wear.is_some() && s.renderer.is_some(), "before {name}");
        s.execute(edit).unwrap();
        assert!(s.wear.is_none(), "wear after {name}");
        assert!(s.renderer.is_none(), "renderer after {name}");
    }
}

// Both triangles of an axis-aligned quad have the full face bounds.
// Select by geometry, not by emission order, paint or tag.
fn face_tag(mesh: &Mesh<'_>, lo: [f32; 3], hi: [f32; 3], expected: u8) {
    let mut found = 0;
    for tri in mesh.indices.as_chunks::<3>().0 {
        let vertices = tri.map(|i| mesh.vertices[i as usize]);
        let [a, b, c] = vertices.map(|v| glam::Vec3::from(v.position));
        if a.min(b).min(c).to_array() == lo && a.max(b).max(c).to_array() == hi {
            assert_eq!(
                vertices.map(|v| v.paint[3]),
                [expected; 3],
                "{lo:?}..{hi:?}"
            );
            found += 1;
        }
    }
    assert_eq!(found, 2, "{lo:?}..{hi:?}");
}

#[test]
fn wear_tags_treads_and_relief_but_not_vertical_stone() {
    // Ridge: a 2.5 m flight at x = -7 starts at z = 6. Kind 4 on
    // span index zero is 128 + 4; untreated stone is simply 4.
    let ridge = load("ridge");
    let mesh = Mesh::ground(&ridge, true);
    face_tag(&mesh, [-8.25, 5., 6.], [-5.75, 5., 6.5], 132);
    face_tag(&mesh, [-8.25, 0., 6.5], [-5.75, 5., 6.5], 4);
    for z in [-6., 6.] {
        face_tag(&mesh, [-2.5, 3.25, z], [2.5, 5., z], 4);
    }

    // Two 18 cm rises. Terrace treads use ground plain, not span stone.
    let terrace = World {
        terrace: Some(Terrace {
            edge_z: 0.,
            stair_x: 0.,
            steps: 2,
        }),
        ..World::default()
    };
    let mesh = Mesh::ground(&terrace, true);
    face_tag(&mesh, [-1.25, 0.36, 0.], [1.25, 0.36, 0.5], 128);
    face_tag(&mesh, [-1.25, 0., 0.5], [1.25, 0.36, 0.5], 4);

    // Every above-datum vertex here is relief (ground kind 7).
    let mut s = Session::default();
    s.execute(Command::Relief { plan: RELIEF }).unwrap();
    let mesh = Mesh::ground(&s.world, true);
    let mut raised = mesh
        .vertices
        .iter()
        .filter(|v| v.position[1] > 0.)
        .peekable();
    assert!(raised.peek().is_some());
    for v in raised {
        assert_eq!(v.paint[3], 135, "{:?}", v.position);
    }
}
