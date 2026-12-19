//! Check what was assembled, not a second version of the builder's dimensions.
use crate::geometry::{Cast, Model, Paint, Shape};
use crate::{Archetype, Bay, Landmark, Part, Roof, Side, Site, kit::kit};
use glam::DVec3 as V;

// All fixtures are local to the origin. Allow f32 roundoff at 20 m, not a
// construction gap. The face test ignores slivers below one square cm.
const EPS: f64 = 1e-5;
const AREA: f64 = 1e-4;
const ANGLES: [f32; 8] = [0., 1., 10., 15., 45., 75., 87., 90.];

#[derive(Debug)]
struct Piece {
    part: Part,
    paint: Paint,
    shape: Shape,
    lo: V,
    hi: V,
    aligned: bool,
}

impl Piece {
    fn new(part: Part, (shape, paint): (Shape, Paint)) -> Self {
        let (lo, hi, aligned) = match shape {
            Shape::Block { center, axes } => {
                let half: V = axes.iter().map(|a| a.abs().as_dvec3()).sum();
                let aligned = axes
                    .iter()
                    .all(|a| a.abs().element_sum() == a.abs().max_element());
                (center.as_dvec3() - half, center.as_dvec3() + half, aligned)
            }
            Shape::Triangle([a, b, c]) => (
                a.min(b).min(c).as_dvec3(),
                a.max(b).max(c).as_dvec3(),
                false,
            ),
        };
        Self {
            part,
            paint,
            shape,
            lo,
            hi,
            aligned,
        }
    }

    fn edges(&self) -> [V; 3] {
        match self.shape {
            Shape::Block { axes, .. } => axes.map(|a| a.as_dvec3()),
            Shape::Triangle([a, b, c]) => {
                [(a - b).as_dvec3(), (b - c).as_dvec3(), (c - a).as_dvec3()]
            }
        }
    }

    fn project(&self, n: V) -> (f64, f64) {
        match self.shape {
            Shape::Block { center, axes } => {
                let r: f64 = axes.iter().map(|a| a.as_dvec3().dot(n).abs()).sum();
                let c = center.as_dvec3().dot(n);
                (c - r, c + r)
            }
            Shape::Triangle(points) => {
                let d = V::from(points.map(|p| p.as_dvec3().dot(n)));
                (d.min_element(), d.max_element())
            }
        }
    }

    // Signed separating-axis gap: negative for penetration, zero for
    // touching. Include in-plane axes for coplanar roof triangles.
    fn gap(&self, b: &Self) -> f64 {
        let mut gap = (self.lo - b.hi).max(b.lo - self.hi).max_element();
        if gap > EPS || (self.aligned && b.aligned) {
            return gap;
        }
        let mut test = |n: V| {
            if n.length_squared() < 1e-20 {
                return;
            }
            let n = n.normalize();
            let (lo, hi) = self.project(n);
            let (min, max) = b.project(n);
            gap = gap.max(lo - max).max(min - hi);
        };
        for piece in [self, b] {
            let edges = piece.edges();
            match piece.shape {
                Shape::Block { .. } => edges.into_iter().for_each(&mut test),
                Shape::Triangle(_) => {
                    let n = edges[0].cross(edges[1]);
                    test(n);
                    for e in edges {
                        test(n.cross(e));
                    }
                }
            }
        }
        for u in self.edges() {
            for v in b.edges() {
                test(u.cross(v));
            }
        }
        gap
    }

    fn faces(&self) -> Vec<(V, Vec<V>)> {
        match self.shape {
            Shape::Triangle(points) => {
                let [a, b, c] = points.map(|p| p.as_dvec3());
                let n = (b - a).cross(c - a).normalize();
                vec![(n, vec![a, b, c]), (-n, vec![a, c, b])]
            }
            Shape::Block { center, .. } => {
                let edges = self.edges();
                let mut faces = Vec::with_capacity(6);
                for i in 0..3 {
                    let u = edges[(i + 1) % 3];
                    let v = edges[(i + 2) % 3];
                    for d in [edges[i], -edges[i]] {
                        let m = center.as_dvec3() + d;
                        let v = if u.cross(v).dot(d) > 0. { v } else { -v };
                        faces.push((
                            d.normalize(),
                            vec![m - u - v, m + u - v, m + u + v, m - u + v],
                        ));
                    }
                }
                faces
            }
        }
    }

    // Only co-facing skins can fight for the same pixels. Opposed
    // mating faces and undersides embedded in the ground are not skins.
    fn shared_face(&self, other: &Self) -> Option<(V, f64)> {
        if self.paint == other.paint {
            return None;
        }
        if self.aligned && other.aligned {
            let overlap = self.hi.min(other.hi) - self.lo.max(other.lo);
            for (i, n) in V::AXES.into_iter().enumerate() {
                let area = overlap[(i + 1) % 3] * overlap[(i + 2) % 3];
                if area <= AREA {
                    continue;
                }
                if (self.hi[i] - other.hi[i]).abs() < EPS {
                    return Some((n, area));
                }
                if (self.lo[i] - other.lo[i]).abs() < EPS && (i != 1 || self.lo.y > EPS) {
                    return Some((-n, area));
                }
            }
            return None;
        }
        let faces = other.faces();
        for (n, a) in self.faces() {
            for (m, b) in &faces {
                if n.dot(*m) < 1. - 1e-10 || b.iter().any(|p| n.dot(*p - a[0]).abs() > EPS) {
                    continue;
                }
                let area = clipped_area(a.clone(), b, n);
                if area > AREA {
                    return Some((n, area));
                }
            }
        }
        None
    }
}

// Clip one convex face by the inward half-planes of the other.
fn clipped_area(mut poly: Vec<V>, clip: &[V], n: V) -> f64 {
    for (&a, &b) in clip.iter().zip(clip.iter().cycle().skip(1)) {
        let inward = n.cross(b - a);
        let mut next = Vec::new();
        for (&p, &q) in poly.iter().zip(poly.iter().cycle().skip(1)) {
            let u = inward.dot(p - a);
            let v = inward.dot(q - a);
            if u >= 0. {
                next.push(p);
            }
            if (u >= 0.) != (v >= 0.) {
                next.push(p.lerp(q, u / (u - v)));
            }
        }
        poly = next;
    }
    poly.iter()
        .zip(poly.iter().cycle().skip(1))
        .map(|(p, q)| p.cross(*q).dot(n))
        .sum::<f64>()
        .abs()
        * 0.5
}

fn covered(pieces: &[Piece], start: V, delta: V) -> bool {
    let cast = Cast {
        start,
        delta,
        half: V::ZERO,
        limit: f64::INFINITY,
    };
    pieces
        .iter()
        .any(|p| cast.reaches([p.lo, p.hi]) && cast.contact(p.shape).is_some())
}

fn seal(site: &Site, pieces: &[Piece]) -> Option<String> {
    let center = site.entrance().unwrap().0;
    let n = V::new(center.x, 0., center.y).normalize();
    let door = &kit().unwrap().door;
    let mut openings = vec![(
        n,
        center.length(),
        0.,
        f64::from(door.width) * 0.5,
        [1.2, f64::from(door.head) - 0.015],
    )];
    for p in pieces
        .iter()
        .filter(|p| p.paint == kit().unwrap().glass.paint())
    {
        let c = (p.lo + p.hi) * 0.5;
        let span = p.hi - p.lo;
        let n = if span.x < span.z {
            V::X * c.x.signum()
        } else {
            V::Z * c.z.signum()
        };
        let depth = if n.x == 0. { site.size.y } else { site.size.x };
        openings.push((
            n,
            depth * 0.5,
            c.dot(V::Y.cross(n)),
            span.x.max(span.z) * 0.5,
            [c.y + 0.08, p.hi.y - 0.015],
        ));
    }
    for (n, depth, offset, half, heights) in openings {
        let t = V::Y.cross(n);
        for height in heights {
            for x in [-half - 0.015, -half + 0.015, 0., half - 0.015, half + 0.015] {
                for inset in [0.23, 0.31] {
                    let at = n * (depth - inset) + t * (offset + x) + V::Y * height;
                    for sideways in [-4., -1., 0., 1., 4.] {
                        for up in [0., 1.] {
                            let delta = n + t * sideways + V::Y * up;
                            if !covered(pieces, at, delta) {
                                return Some(format!("{at} along {delta}"));
                            }
                        }
                    }
                }
            }
        }
    }
    None
}

// Require every corner of an upright emerging through the roof to be
// inside the shell: a side joint alone could hide a post over thin air.
fn unsupported_foot(site: &Site, pieces: &[Piece]) -> Option<String> {
    let wall = f64::from(site.wall_height.unwrap());
    let ridge = wall + f64::from(site.rise());
    for p in pieces.iter().filter(|p| {
        p.part == Part::Roof && p.aligned && p.lo.y <= ridge - 0.1 && p.hi.y >= ridge - EPS
    }) {
        for x in [p.lo.x, p.hi.x] {
            for z in [p.lo.z, p.hi.z] {
                let cast = Cast {
                    start: V::new(x, p.lo.y - EPS, z),
                    delta: V::Y,
                    half: V::ZERO,
                    limit: p.hi.y - p.lo.y + 2. * EPS,
                };
                if !pieces.iter().any(|other| match other.shape {
                    Shape::Triangle(_) => {
                        other.hi.y <= ridge + EPS
                            && other.hi.y > wall
                            && cast.contact(other.shape).is_some()
                    }
                    Shape::Block { .. } => {
                        (other.hi.y - p.lo.y).abs() <= EPS
                            && other.lo.x <= x + EPS
                            && other.hi.x >= x - EPS
                            && other.lo.z <= z + EPS
                            && other.hi.z >= z - EPS
                    }
                }) {
                    return Some(format!("unsupported corner {} of {p:?}", cast.start));
                }
            }
        }
    }
    None
}

#[derive(Default, Debug)]
struct Audit {
    seal: Option<String>,
    support: Option<String>,
    hinge: Option<String>,
    collision: Option<String>,
    face: Option<String>,
    seam: Option<String>,
}

fn inspect(site: &Site, model: &Model, faults: &mut Audit) {
    let closed = site.door_angle == Some(0.);
    let pieces: Vec<_> = model
        .sections
        .iter()
        .flat_map(|s| {
            s.range
                .clone()
                .map(move |i| Piece::new(s.part, model.pieces[i]))
        })
        .collect();
    let door = model
        .sections
        .iter()
        .find(|s| s.part == Part::Door)
        .unwrap()
        .range
        .clone();
    let leaves = if site.construction.is_some() { 2 } else { 1 };
    assert_eq!(door.len() % leaves, 0);
    let leaf = |i| {
        door.contains(&i)
            .then(|| (i - door.start) / (door.len() / leaves))
    };
    if closed {
        faults.seal = seal(site, &pieces);
        faults.support = unsupported_foot(site, &pieces);
    }
    let mut neighbours = vec![vec![]; pieces.len()];
    let mut hinges = vec![false; leaves];
    let mut reached = vec![false; pieces.len()];
    let mut stack = Vec::new();
    for (i, a) in pieces.iter().enumerate() {
        let end = if closed || door.contains(&i) {
            i
        } else {
            i.min(door.end)
        };
        let start = if closed || door.contains(&i) {
            0
        } else {
            door.start
        };
        for j in start..end {
            let b = &pieces[j];
            let gap = a.gap(b);
            if gap > EPS {
                continue;
            }
            // A support must touch from below or engage the side,
            // not just touch the top. Static joints don't vary by pose.
            if a.lo.y < b.hi.y - EPS {
                neighbours[i].push(j);
            }
            if b.lo.y < a.hi.y - EPS {
                neighbours[j].push(i);
            }
            if faults.face.is_none()
                && let Some(face) = a.shared_face(b)
            {
                faults.face = Some(format!("{face:?} {a:?} {b:?}"));
            }
            // Even edge contact with a sloping tile can expose a line
            // of plaster at the join between roof and skirt.
            if faults.seam.is_none()
                && a.part == Part::Roof
                && b.part == Part::Wall
                && site
                    .construction
                    .is_some_and(|c| a.paint == c.tile.paint() && b.paint == c.plaster.paint())
            {
                faults.seam = Some(format!("plaster at roof seam: {a:?} {b:?}"));
            }
            if leaf(i) != leaf(j) {
                if gap < -EPS && faults.collision.is_none() {
                    faults.collision = Some(format!(
                        "angle {:?} gap {gap}: {a:?} {b:?}",
                        site.door_angle
                    ));
                }
                let (d, moving, other) = if let Some(l) = leaf(i) {
                    (l, a, b)
                } else {
                    (leaf(j).unwrap(), b, a)
                };
                if moving.paint == kit().unwrap().door.leaf.paint()
                    && other.part == Part::Wall
                    && other.lo.y < 0.25
                    && other.hi.y > 2.
                    && other.paint == kit().unwrap().frame.paint()
                {
                    hinges[d] = true;
                }
            }
        }
        if a.lo.y <= EPS || (!closed && a.part != Part::Door) {
            reached[i] = true;
            stack.push(i);
        }
    }
    if hinges.contains(&false) && faults.hinge.is_none() {
        faults.hinge = Some(format!("angle {:?}", site.door_angle));
    }
    while let Some(i) = stack.pop() {
        for &j in &neighbours[i] {
            if !reached[j] {
                reached[j] = true;
                stack.push(j);
            }
        }
    }
    if faults.support.is_none()
        && let Some(i) = reached.iter().position(|v| !v)
    {
        faults.support = Some(format!("unattached: {:?}", pieces[i]));
    }
}

fn layouts(full: bool, legacy: bool) -> Vec<Site> {
    let mut sites = vec![];
    let sizes = [
        [4., 4.],
        [4., 4.01],
        [4.01, 4.],
        [4., 16.],
        [4., 20.],
        [20., 4.],
        [20., 20.],
        [6., 5.25],
        [5.25, 6.],
    ];
    for (index, size) in sizes.into_iter().enumerate() {
        for (d, side) in [Side::South, Side::East, Side::West, Side::North]
            .into_iter()
            .enumerate()
        {
            for (m, mark) in [
                None,
                Some(Landmark::Sails),
                Some(Landmark::TwinStacks),
                Some(Landmark::Lantern),
            ]
            .into_iter()
            .enumerate()
            {
                for (r, roof) in [Roof::Gable, Roof::Hip].into_iter().enumerate() {
                    for (a, kind) in [Archetype::House, Archetype::Mill].into_iter().enumerate() {
                        if legacy && (r != 0 || a != 0) {
                            continue;
                        }
                        for (h, (wall, rise)) in [
                            (2.6, 0.5),
                            (2.6, 4.),
                            (6., 0.5),
                            (6., 4.),
                            (2.9, 3.2),
                            (3.2, 4.),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            if !full
                                && (d != index % 4
                                    || m != (index + r) % 4
                                    || a != index % 2
                                    || h != (index + r) % 6)
                            {
                                continue;
                            }
                            let mut site = Site::new([0.; 2], size, Some(side));
                            if !legacy {
                                kit().unwrap().roll(
                                    &mut site,
                                    kind,
                                    (index + d + m + r + h) as u32,
                                );
                                let c = site.construction.as_mut().unwrap();
                                c.roof = roof;
                                c.front_bay = Bay::Window;
                                c.side_bay = if a == 0 { Bay::Window } else { Bay::Slit };
                            }
                            site.landmark = mark;
                            site.wall_height = Some(wall);
                            site.roof_rise = Some(rise);
                            if let Err(e) = crate::validate_site(&site) {
                                assert!(e.contains("eaves") && wall == 2.6 && rise == 4., "{e}");
                                continue;
                            }
                            sites.push(site);
                        }
                    }
                }
            }
        }
    }
    sites
}

fn matrix(full: bool, legacy: bool) {
    let sites = layouts(full, legacy);
    let count = sites.len();
    let mut failures = [0; 6];
    for mut site in sites {
        let mut audit = Audit::default();
        for angle in ANGLES {
            site.door_angle = Some(angle);
            inspect(&site, &Model::build("b", &site, 0., 0.), &mut audit);
        }
        let messages = [
            audit.seal,
            audit.support,
            audit.hinge,
            audit.collision,
            audit.face,
            audit.seam,
        ];
        for (i, f) in messages.into_iter().enumerate() {
            if let Some(message) = f {
                failures[i] += 1;
                if failures[i] == 1 {
                    eprintln!(
                        "{} {:?}: {message}",
                        ["seal", "support", "hinge", "collision", "face", "seam"][i],
                        site
                    );
                }
            }
        }
    }
    eprintln!(
        "legacy={legacy} {count} layouts x {} poses; failures [seal, support, hinge, collision, face, kit seam] = {failures:?}",
        ANGLES.len()
    );
    if !legacy {
        assert_eq!(failures, [0; 6]);
    }
}

#[test]
fn rain_cannot_slip_behind_closed_jamb() {
    let mut site = Site::new([0.; 2], [4.; 2], Some(Side::South));
    kit().unwrap().roll(&mut site, Archetype::House, 0);
    site.construction.as_mut().unwrap().roof = Roof::Gable;
    site.wall_height = Some(3.);
    site.roof_rise = Some(2.);
    site.door_angle = Some(0.);
    let mut s = crate::Session::default();
    s.execute(crate::Command::Site {
        id: "b".into(),
        site,
    })
    .unwrap();
    let hit = s.world.shelter([0.515, 1.2, 1.77], [1., -1.]).unwrap();
    assert_eq!(hit.map(|h| h.part), Some(Part::Door));
}

#[test]
fn closed_boards_share_an_exact_seam_off_origin() {
    // At 13.6 cm the two centres round in opposite directions. A gap
    // smaller than EPS is still wide enough for a point ray.
    for x in [0.136, -0.317, 15.99, -255.98, 9999.8] {
        let mut site = Site::new([x, 0.], [4.; 2], Some(Side::South));
        kit().unwrap().roll(&mut site, Archetype::House, 0);
        site.door_angle = Some(0.);
        let model = Model::build("b", &site, 0., 0.);
        let door = model
            .sections
            .iter()
            .find(|s| s.part == Part::Door)
            .unwrap();
        let mut boards: Vec<_> = model.pieces[door.range.clone()]
            .iter()
            .copied()
            .filter(|(_, paint)| *paint == kit().unwrap().door.leaf.paint())
            .map(|piece| Piece::new(Part::Door, piece))
            .collect();
        boards.sort_by(|a, b| a.lo.x.total_cmp(&b.lo.x));
        assert_eq!(boards[0].hi.x, boards[1].lo.x, "centre {x}");
    }
}

#[test]
fn assembled_buildings() {
    matrix(false, false);
}

#[test]
#[ignore = "complete roof, landmark, footprint and hinge matrix; run in release"]
fn assembly_sweep() {
    matrix(true, true);
    matrix(true, false);
}
