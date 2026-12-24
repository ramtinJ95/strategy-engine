//! Check what was assembled, not a second version of the builder's dimensions.
use crate::geometry::{Cast, Model, Paint, Shape};
use crate::{
    Bay, Landmark, Part, Roof, Side, Site,
    kit::{BuildingKit, kit},
};
use glam::DVec3 as V;

mod envelope;
mod town;

// Same SAT tolerance everywhere, even where an f32 step is nearly 1 mm.
const EPS: f64 = 1e-5;
fn conflicts(area: f64, span: f64) -> bool {
    area > 1e-4 || area > span * EPS
}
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
    fn shared_face(&self, other: &Self, ground: f64) -> Option<(V, f64)> {
        let first = self.shared_faces(other, ground).into_iter().next();
        first.map(|(n, area, _)| (n, area))
    }

    // Each co-facing skin the two share in different paints: its outward
    // normal, its area and the middle of the shared patch.
    fn shared_faces(&self, other: &Self, ground: f64) -> Vec<(V, f64, V)> {
        let mut shared = Vec::new();
        if self.paint == other.paint {
            return shared;
        }
        if self.aligned && other.aligned {
            let (lo, hi) = (self.lo.max(other.lo), self.hi.min(other.hi));
            let overlap = hi - lo;
            for (i, n) in V::AXES.into_iter().enumerate() {
                let area = overlap[(i + 1) % 3] * overlap[(i + 2) % 3];
                if !conflicts(area, overlap[(i + 1) % 3].max(overlap[(i + 2) % 3])) {
                    continue;
                }
                let mut at = (lo + hi) * 0.5;
                if (self.hi[i] - other.hi[i]).abs() < EPS {
                    at[i] = self.hi[i];
                    shared.push((n, area, at));
                }
                if (self.lo[i] - other.lo[i]).abs() < EPS && (i != 1 || self.lo.y > ground + EPS) {
                    at[i] = self.lo[i];
                    shared.push((-n, area, at));
                }
            }
            return shared;
        }
        let faces = other.faces();
        for (n, a) in self.faces() {
            if n.y < -1. + 1e-10 && self.lo.y <= ground + EPS {
                continue;
            }
            for (m, b) in &faces {
                if n.dot(*m) < 1. - 1e-10 || b.iter().any(|p| n.dot(*p - a[0]).abs() > EPS) {
                    continue;
                }
                let patch = clipped(a.clone(), b, n);
                let (area, span) = clipped_area(a.clone(), b, n);
                if conflicts(area, span) {
                    let middle = patch.iter().sum::<V>() / patch.len() as f64;
                    shared.push((n, area, middle));
                }
            }
        }
        shared
    }

    // Whether a point lies strictly inside this block.
    fn encloses(&self, p: V) -> bool {
        let Shape::Block { center, axes } = self.shape else {
            return false;
        };
        axes.iter().all(|a| {
            let a = a.as_dvec3();
            let reach = a.length_squared();
            reach > 0. && ((p - center.as_dvec3()).dot(a) / reach).abs() < 1. - 1e-6
        })
    }
}

// Clip one convex face by the inward half-planes of the other.
fn clipped(mut poly: Vec<V>, clip: &[V], n: V) -> Vec<V> {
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
    poly
}

fn clipped_area(poly: Vec<V>, clip: &[V], n: V) -> (f64, f64) {
    let poly = clipped(poly, clip, n);
    let span = poly
        .iter()
        .flat_map(|p| poly.iter().map(|q| p.distance(*q)))
        .fold(0., f64::max);
    // Fan from a clipped vertex. Subtracting large world-space cross
    // products gave positive area to a zero-width join (seed 1, mill-15).
    let area = poly
        .windows(3)
        .map(|v| (v[1] - poly[0]).cross(v[2] - poly[0]).dot(n))
        .sum::<f64>()
        .abs()
        * 0.5;
    (area, span)
}

fn covered(pieces: &[Piece], start: V, delta: V) -> bool {
    let cast = Cast {
        start,
        delta,
        half: V::ZERO,
        limit: 0.40,
        along: glam::DVec2::X,
    };
    pieces.iter().any(|p| {
        matches!(p.part, Part::Wall | Part::Door)
            && cast.reaches([p.lo, p.hi])
            && cast.contact(p.shape).is_some_and(|t| t > 0.)
    })
}

// Fractional offsets straddle the f32 exponent changes at the centre
// and at the wall. Include axes with unlike spacing, not just diagonals.
fn placements() -> impl Iterator<Item = ([f64; 2], [f64; 2])> {
    [
        (8191.9994, 0., [4., 4.]),
        (4095.9997, 0., [4., 4.]),
        (9900.0004, 0., [4.01, 4.01]),
        (1500.31723, 0.136, [4.013, 5.117]),
        (4096.0003, 1500.00007, [5.017, 4.253]),
        (8192.0006, 4095.9997, [6.127, 4.01]),
        (9900.1435, 8191.9994, [4.01, 4.01]),
        (9999.7996, 9900.0004, [4.57, 6.131]),
    ]
    .into_iter()
    .flat_map(|(a, b, size)| [[a, -b], [-a, b], [b, a], [-b, -a]].map(|xy| (xy, size)))
}

fn normal(site: &Site) -> V {
    let v = site.entrance().unwrap().0 - site.center;
    V::new(v.x, 0., v.y).normalize()
}

fn origin(site: &Site) -> V {
    V::new(site.center.x, 0., site.center.y)
}

fn extent(site: &Site, n: V) -> f64 {
    V::new(site.size.x, 0., site.size.y).dot(n).abs() * 0.5
}

fn placed_layouts() -> Vec<Site> {
    let mut sites = Vec::new();
    for (center, size) in placements() {
        for side in SIDES {
            for roof in [Roof::Hip, Roof::Gable] {
                for (i, mark) in [
                    None,
                    Some(Landmark::Sails),
                    Some(Landmark::Lantern),
                    Some(Landmark::TwinStacks),
                ]
                .into_iter()
                .enumerate()
                {
                    let mut site = sample(
                        center,
                        side,
                        [Bay::Window, Bay::Slit, Bay::Solid, Bay::Window][i],
                    );
                    site.size = size.into();
                    site.landmark = mark;
                    site.construction.as_mut().unwrap().roof = roof;
                    sites.push(site);
                }
            }
        }
    }
    sites
}

fn seal(site: &Site, pieces: &[Piece], kit: &BuildingKit) -> Option<String> {
    let n = normal(site);
    let origin = origin(site) + V::Y * pieces[0].lo.y;
    let door = &kit.door;
    let mut openings = vec![(
        n,
        extent(site, n),
        0.,
        f64::from(door.width) * 0.5,
        [0.19, 1.2, f64::from(door.head) - 0.015],
    )];
    for p in pieces.iter().filter(|p| p.paint == kit.glass.paint()) {
        let c = (p.lo + p.hi) * 0.5 - origin;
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
            [
                p.lo.y - origin.y + 0.12,
                c.y + 0.08,
                p.hi.y - origin.y - 0.015,
            ],
        ));
    }
    for (n, depth, offset, half, heights) in openings {
        let t = V::Y.cross(n);
        for height in heights {
            for x in [
                -half - 0.015,
                -half,
                -half + 0.015,
                0.,
                half - 0.015,
                half,
                half + 0.015,
            ] {
                let tangent = offset + x;
                let at = origin + n * (depth - 0.35) + t * tangent + V::Y * height;
                // A maximum-width bay on a fractional plot can put
                // the launch point *inside* the perpendicular wall.
                // Move only embedded starts back into the room.
                let at = if pieces.iter().any(|p| {
                    p.part == Part::Wall
                        && p.aligned
                        && at.cmpge(p.lo).all()
                        && at.cmple(p.hi).all()
                }) {
                    at - t * tangent.signum() * 0.16
                } else {
                    at
                };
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
    None
}

// Require every corner of an upright emerging through the roof to be
// inside the shell: a side joint alone could hide a post over thin air.
fn unsupported_foot(site: &Site, pieces: &[Piece]) -> Option<String> {
    let wall = pieces[0].lo.y + f64::from(site.wall_height.unwrap());
    let ridge = wall + f64::from(site.rise());
    for p in pieces.iter().filter(|p| {
        p.part == Part::Roof
            && p.aligned
            && p.lo.y <= ridge - 0.1
            && (p.hi.y >= ridge - EPS || (p.lo.y < wall && p.hi.y > wall + 0.1))
    }) {
        for x in [p.lo.x, p.hi.x] {
            for z in [p.lo.z, p.hi.z] {
                if (x - site.center.x).abs() > site.size.x * 0.5 + EPS
                    || (z - site.center.y).abs() > site.size.y * 0.5 + EPS
                {
                    return Some(format!("outside footprint: {p:?}"));
                }
                if p.hi.y < ridge - EPS {
                    // A recessed king post no longer reaches the tile
                    // plane. Require its entire foot inside the beam.
                    let foot = V::new(x, p.lo.y, z);
                    if !pieces.iter().any(|beam| {
                        beam.part == Part::Wall
                            && beam.aligned
                            && (foot - beam.lo).min(beam.hi - foot).min_element() >= 0.01 - EPS
                    }) {
                        return Some(format!("unseated king post at {foot}"));
                    }
                    continue;
                }
                let cast = Cast {
                    start: V::new(x, p.lo.y - EPS, z),
                    delta: V::Y,
                    half: V::ZERO,
                    limit: p.hi.y - p.lo.y + 2. * EPS,
                    along: glam::DVec2::X,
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

// The hinge is the full vertical edge of the board against its own
// reveal. A brace touching a post, or a single point, is not a hinge.
fn on_jamb(site: &Site, board: &Piece, jamb: &Piece) -> bool {
    let n = normal(site);
    let t = V::Y.cross(n);
    let Shape::Block {
        center,
        axes: [x, _, z],
    } = board.shape
    else {
        panic!("board")
    };
    let (left, right) = jamb.project(t);
    let mid = origin(site).dot(t);
    if right - left > 0.10
        || (left + right - 2. * mid) * (center.as_dvec3().dot(t) - mid) <= 0.
        || jamb.lo.y > board.lo.y + EPS
        || jamb.hi.y < board.hi.y - EPS
    {
        return false;
    }
    let back = jamb.project(n).0;
    for u in [x, -x] {
        for v in [z, -z] {
            let corner = center.as_dvec3() + u.as_dvec3() + v.as_dvec3();
            if (corner.dot(n) - back).abs() < EPS
                && (left + 0.01..=right - 0.01).contains(&corner.dot(t))
            {
                return true;
            }
        }
    }
    false
}

#[derive(Default, Debug, PartialEq)]
struct Audit {
    seal: Option<String>,
    support: Option<String>,
    hinge: Option<String>,
    collision: Option<String>,
    face: Option<String>,
    seam: Option<String>,
}

fn inspect(site: &Site, model: &Model, faults: &mut Audit, kit: &BuildingKit, elevation: f32) {
    let closed = site.door_angle == Some(0.);
    let pieces = parts(model);
    let ground = f64::from(elevation);
    assert_eq!(pieces[0].part, Part::Floor);
    assert!((pieces[0].lo.y - ground).abs() <= EPS);
    let leaves: Vec<_> = model
        .sections
        .iter()
        .filter(|s| s.part == Part::Door)
        .map(|s| s.range.clone())
        .collect();
    assert_eq!(
        leaves.len(),
        if site.construction.is_some() { 2 } else { 1 }
    );
    let door = leaves[0].start..leaves.last().unwrap().end;
    let leaf = |i| leaves.iter().position(|r| r.contains(&i));
    if closed {
        faults.seal = seal(site, &pieces, kit);
        faults.support = unsupported_foot(site, &pieces);
    }
    let mut neighbours = vec![vec![]; pieces.len()];
    let mut hinges = vec![false; leaves.len()];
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
                && let Some(face) = a.shared_face(b, ground)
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
                    (l, i, b)
                } else {
                    (leaf(j).unwrap(), j, a)
                };
                if leaves[d].start == moving
                    && other.part == Part::Wall
                    && other.paint == kit.frame.paint()
                {
                    hinges[d] |= on_jamb(site, &pieces[moving], other);
                }
            }
        }
        if a.lo.y <= ground + EPS || (!closed && a.part != Part::Door) {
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
        [4.5, 4.5],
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
                    for (a, kind) in [
                        crate::kit::shape("house"),
                        crate::kit::shape("mill"),
                        crate::kit::shape("store"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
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
                                // Keep the original sweep intact. Exercise
                                // all bay choices on the first furnished size.
                                if size == [4.5, 4.5] {
                                    c.front_bay =
                                        [Bay::Window, Bay::Slit, Bay::Solid][(d + m + h) % 3];
                                    c.side_bay =
                                        [Bay::Window, Bay::Slit, Bay::Solid][(a + r + h) % 3];
                                } else {
                                    c.front_bay = Bay::Window;
                                    c.side_bay = if a == 0 { Bay::Window } else { Bay::Slit };
                                }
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

fn matrix(sites: Vec<Site>, legacy: bool) {
    check_layouts(sites, legacy, 0.);
}

// Town itself is level. Repeat on the lowest and highest legal terraces
// and a mid-flight shelf as well, including the second f32 translation.
const RAISED: [(f32, f32, u32); 3] = [(2.6, 0.5, 2), (3.2, 4., 13), (6., 4., 24)];

fn shelf(z: f64, steps: u32) -> crate::Terrace {
    crate::Terrace {
        edge_z: z + 6.,
        stair_x: 0.,
        steps,
    }
}

fn check_layouts(sites: Vec<Site>, legacy: bool, elevation: f32) {
    let count = sites.len();
    let mut failures = [0; 6];
    for mut site in sites {
        let mut audit = Audit::default();
        for angle in ANGLES {
            site.door_angle = Some(angle);
            inspect(
                &site,
                &Model::build("b", &site, elevation, 0.),
                &mut audit,
                kit().unwrap(),
                elevation,
            );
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
        "legacy={legacy} elevation={elevation} {count} layouts x {} poses; failures [seal, support, hinge, collision, face, kit seam] = {failures:?}",
        ANGLES.len()
    );
    if !legacy {
        assert_eq!(failures, [0; 6]);
    }
}

#[test]
fn rain_cannot_slip_behind_closed_jamb() {
    let mut site = Site::new([0.; 2], [4.; 2], Some(Side::South));
    kit()
        .unwrap()
        .roll(&mut site, crate::kit::shape("house"), 0);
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
    let hit = s.world.shelter([0.515, 1.2, 1.72], [1., -1.]).unwrap();
    assert!(hit.as_ref().is_some_and(|h| h.distance > 0.));
    assert_eq!(hit.map(|h| h.part), Some(Part::Door));
}

#[test]
fn closed_boards_share_an_exact_seam_off_origin() {
    // At 13.6 cm the two centres round in opposite directions. A gap
    // smaller than EPS is still wide enough for a point ray.
    for &side in &SIDES {
        for center in translations().chain([0.136, -0.317, 15.99, -255.98, 9999.8].map(|x| [x, 0.]))
        {
            let mut site = Site::new(center, [4.; 2], Some(side));
            kit()
                .unwrap()
                .roll(&mut site, crate::kit::shape("house"), 0);
            site.door_angle = Some(0.);
            let model = Model::build("b", &site, 0., 0.);
            let t = if matches!(side, Side::North | Side::South) {
                V::X
            } else {
                V::Z
            };
            let mut boards: Vec<_> = model
                .sections
                .iter()
                .filter(|s| s.part == Part::Door)
                .map(|s| Piece::new(Part::Door, model.pieces[s.range.start]).project(t))
                .collect();
            boards.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert_eq!(boards[0].1, boards[1].0, "centre {center:?} {side:?}");
        }
    }
}

#[test]
fn assembled_buildings() {
    matrix(layouts(false, false), false);
}

#[test]
#[ignore = "complete roof, landmark, footprint and hinge matrix; run in release"]
fn assembly_sweep() {
    matrix(layouts(true, true), true);
    matrix(layouts(true, false), false);
}

#[test]
#[ignore = "the same SAT on fractional plots; run in release mode"]
fn translated_assemblies() {
    matrix(placed_layouts(), false);
    for (wall, rise, steps) in RAISED {
        let mut sites = placed_layouts();
        for site in &mut sites {
            site.wall_height = Some(wall);
            site.roof_rise = Some(rise);
            crate::validate_site(site).unwrap();
        }
        check_layouts(sites, false, shelf(0., steps).rise() as f32);
    }
}

const SIDES: [Side; 4] = [Side::South, Side::North, Side::East, Side::West];

fn translations() -> impl Iterator<Item = [f64; 2]> {
    [
        0.136, -0.317, 15.99, -255.98, 1500.317, 2047.99, 2048.01, 4095.98, 4096.02, 6000.,
        8191.875, 8192.125, 9900.143, 9999.8,
    ]
    .into_iter()
    .flat_map(|x| [[x, -x], [-x, x]])
}

fn sample(center: [f64; 2], side: Side, bay: Bay) -> Site {
    let mut site = Site::new(center, [4.; 2], Some(side));
    kit()
        .unwrap()
        .roll(&mut site, crate::kit::shape("house"), 25);
    site.door_angle = Some(0.);
    site.wall_height = Some(3.);
    site.roof_rise = Some(1.5);
    let c = site.construction.as_mut().unwrap();
    c.front_bay = bay;
    c.side_bay = bay;
    c.roof = Roof::Gable;
    site
}

#[test]
fn glass_jamb_regressions() {
    let mut s = crate::Session::default();
    s.execute(serde_json::from_str(include_str!("../../scenes/street.jsonl")).unwrap())
        .unwrap();
    let mut far = crate::World::default();
    far.place("b".into(), sample([6000., 0.], Side::South, Bay::Slit))
        .unwrap();
    let hits = [
        (&s.world, [-10.840000115334988, 1.21, 9.85]),
        (&far, [5998.486455075443, 1.47, 1.60]),
    ]
    .map(|(world, p)| world.shelter(p, [0., -10.]).unwrap().map(|h| h.part));
    assert_eq!(hits, [Some(Part::Wall); 2]);
}

// The collision solver promotes centre and half axes separately to f64.
// Checking the final f32 vertex alone would miss a sub-ulp crack.
fn stops(site: &Site, pieces: &[Piece]) -> bool {
    let n = normal(site);
    let t = V::Y.cross(n);
    let mid = origin(site).dot(t);
    let wall = origin(site).dot(n) + extent(site, n);
    let mut boards = pieces.iter().filter(|p| {
        p.part == Part::Door && p.project(t).1 - p.project(t).0 > 0.5 && p.hi.y - p.lo.y > 1.8
    });
    let back = boards.next().unwrap().project(n).1;
    let mut count = 0;
    for p in pieces.iter().filter(|p| p.part == Part::Wall) {
        let (lo, hi) = p.project(n);
        let (a, b) = p.project(t);
        if (hi - lo - 0.25).abs() < EPS
            && (hi - wall).abs() < 0.06
            && a >= mid - 0.62
            && b <= mid + 0.62
        {
            count += 1;
            if lo.to_bits() != back.to_bits() {
                return false;
            }
        }
    }
    count == 4 && boards.next().unwrap().project(n).1.to_bits() == back.to_bits()
}

#[test]
fn stops_share_the_closed_plane() {
    let mut failures = 0;
    for site in placed_layouts() {
        let pieces = parts(&Model::build("b", &site, 0., 0.));
        failures += usize::from(!stops(&site, &pieces));
    }
    eprintln!("closed plane failures: {failures}");
    assert_eq!(failures, 0);
}

#[test]
fn grazing_rain_stops_at_the_near_leaf() {
    let mut w = crate::World::default();
    w.place(
        "b".into(),
        sample([0., 8191.9994], Side::South, Bay::Window),
    )
    .unwrap();
    let hits = [(8193.78482421875, -0.25), (8193.79443359375, 0.)].map(|(z, d)| {
        w.shelter([0.9, 1.2, z], [10., d])
            .unwrap()
            .filter(|h| h.distance > 0. && h.distance < 0.5)
            .map(|h| h.part)
    });
    assert_eq!(hits, [Some(Part::Door); 2]);
}

// Shrink each solid by 5 mm on all four projected edges. Sweep every
// strip between successive heights: uncovered area means a butt joint
// or <10 mm of overlap, even when the point rays happen to pass.
fn unsealed_strips(site: &Site, pieces: &[Piece]) -> Vec<(V, f64, f64)> {
    let mut gaps = Vec::new();
    if !stops(site, pieces) {
        gaps.push((normal(site), 0., 1.2));
    }
    let origin = V::new(site.center.x, 0., site.center.y);
    let size = V::new(site.size.x, 0., site.size.y);
    for n in [V::X, -V::X, V::Z, -V::Z] {
        let t = V::Y.cross(n);
        let wall = origin.dot(n) + size.dot(n).abs() * 0.5;
        let half = size.dot(t).abs() * 0.5;
        let mut spans = Vec::new();
        let bottom = pieces[0].lo.y + f64::from(super::house::FLOOR);
        let top = pieces[0].lo.y + f64::from(site.wall_height.unwrap()) - 0.005;
        let mut cuts = vec![bottom, top];
        for p in pieces
            .iter()
            .filter(|p| p.aligned && matches!(p.part, Part::Wall | Part::Door | Part::Roof))
        {
            let (inner, outer) = p.project(n);
            if inner < wall - 0.34 || outer > wall + 0.12 {
                continue;
            }
            let (a, b) = p.project(t);
            let low = (p.lo.y + 0.005).max(bottom);
            let high = (p.hi.y - 0.005).min(top);
            if low >= high {
                continue;
            }
            cuts.extend([low, high]);
            spans.push((
                a + 0.005,
                b - 0.005,
                low,
                high,
                inner,
                outer,
                p.part == Part::Door,
            ));
        }
        cuts.sort_by(f64::total_cmp);
        for h in cuts.windows(2) {
            if h[1] - h[0] < EPS {
                continue;
            }
            let y = (h[0] + h[1]) * 0.5;
            // A strip needs a connected path through the solid depths,
            // not just an unbroken silhouette. Traverse both ways: a
            // deeper return can connect two otherwise disjoint pieces.
            let start = origin.dot(t) - half + 0.005;
            let mut end = start;
            let mut reached = vec![false; spans.len()];
            let mut stack = Vec::new();
            for (i, &(a, b, low, high, ..)) in spans.iter().enumerate() {
                if low <= y && y <= high && a <= start + EPS && b >= start - EPS {
                    reached[i] = true;
                    stack.push(i);
                }
            }
            while let Some(i) = stack.pop() {
                let (l, r, _, _, inner, outer, door) = spans[i];
                end = end.max(r);
                for (j, &(a, b, low, high, inside, outside, moving)) in spans.iter().enumerate() {
                    if reached[j] || low > y || high < y || a > r + EPS || l > b + EPS {
                        continue;
                    }
                    // Moving parts can bear on a stop, but cannot
                    // penetrate it. Fixed joints must interlock by 1 cm.
                    let lap = outer.min(outside) - inner.max(inside);
                    let required = if door || moving { 0. } else { 0.01 - EPS };
                    if lap >= required {
                        reached[j] = true;
                        stack.push(j);
                    }
                }
            }
            if end < origin.dot(t) + half - 0.005 - EPS {
                gaps.push((n, end, y));
            }
        }
    }
    gaps
}

fn parts(model: &Model) -> Vec<Piece> {
    model
        .sections
        .iter()
        .flat_map(|s| {
            s.range
                .clone()
                .map(move |i| Piece::new(s.part, model.pieces[i]))
        })
        .collect()
}

#[test]
fn all_wall_joints_have_a_margin() {
    let mut failures = 0;
    for (center, size) in translations().map(|p| (p, [4.; 2])).chain(placements()) {
        for side in SIDES {
            for bay in [Bay::Window, Bay::Slit, Bay::Solid] {
                let mut site = sample(center, side, bay);
                site.size = size.into();
                for roof in [Roof::Hip, Roof::Gable] {
                    site.construction.as_mut().unwrap().roof = roof;
                    let pieces = parts(&Model::build("b", &site, 0., 0.));
                    let gaps = unsealed_strips(&site, &pieces);
                    if !gaps.is_empty() {
                        if failures == 0 {
                            eprintln!(
                                "wall gaps at {center:?} {side:?} {roof:?} {bay:?}: {:?}",
                                &gaps[..gaps.len().min(12)]
                            );
                        }
                        failures += 1;
                    }
                }
            }
        }
    }
    eprintln!("wall margin failures: {failures}");
    assert_eq!(failures, 0);
}

// Launch from beside the jamb (not inside a board). Aim just inside
// the common contact plane. Even a sub-mm discontinuity lets the ray
// cross to the other side of the opening before it touches anything.
fn weather(world: &crate::World, site: &Site, parts: &[Piece]) -> (usize, usize) {
    let c = origin(site) + V::Y * parts[0].lo.y;
    let front = normal(site);
    let wall = extent(site, front);
    let back = parts
        .iter()
        .filter(|p| {
            p.part == Part::Wall
                && (p.project(front).1 - c.dot(front) - wall - 0.045).abs() < 0.003
                && p.hi.y > c.y + 2.
                && p.lo.y < c.y + 0.2
        })
        .map(|p| p.project(front).0)
        .next()
        .unwrap();
    let mut rays = 0;
    let mut leaks = 0;
    let mut check = |at: V, wind: V, door: bool| {
        let hit = world.shelter(at.into(), [wind.x, wind.z]).unwrap();
        rays += 1;
        if !hit.as_ref().is_some_and(|h| {
            h.site == "b"
                && h.distance > 0.
                && if door {
                    h.part == Part::Door && h.distance < 0.5
                } else {
                    let d = (h.position - c).abs();
                    d.x <= site.size.x * 0.5 + 0.01 && d.z <= site.size.y * 0.5 + 0.01
                }
        }) {
            if leaks == 0 {
                eprintln!("grazing {at} wind {wind}: {hit:?}");
            }
            leaks += 1;
        }
    };
    for t in [V::Y.cross(front), -V::Y.cross(front)] {
        for y in [0.24, 1.20, 2.1] {
            for slope in [0., 0.001, 0.01, 0.025, 0.1, 0.3] {
                // Reach the hinge side of the board (53 cm from centre)
                // on the room side. A clear path across the door fails.
                let at = t * (c.dot(t) + 0.9)
                    + front * (back - 0.00005 - 0.37 * slope)
                    + V::Y * (c.y + y);
                check(at, (t - front * slope) * 10., true);
            }
        }
    }
    for n in [V::X, -V::X, V::Z, -V::Z] {
        let t = V::Y.cross(n);
        let edge = extent(site, t);
        let wall = f64::from(site.wall_height.unwrap());
        for x in [
            -edge,
            -edge + 0.04,
            -edge * 0.5,
            0.,
            edge * 0.5,
            edge - 0.04,
            edge,
        ] {
            let toward = x.signum();
            for y in [
                wall - 0.09,
                wall - 0.001,
                wall,
                wall + 0.001,
                wall + 0.04,
                wall + 0.09,
            ] {
                let target = c + n * extent(site, n) + t * x + V::Y * y;
                for sway in [0.5, 1.25] {
                    // A metre inside also clears the chimney at the rear.
                    let delta = n + t * (toward * sway);
                    let from = target - delta - V::Y * 0.15;
                    check(from, -delta / 0.15, false);
                    check(from, V::ZERO, false);
                }
            }
        }
    }
    (rays, leaks)
}

#[test]
#[ignore = "full public shelter sweep; run in release mode"]
fn translated_openings_stop_rain_before_it_leaves_the_wall() {
    let (mut rays, mut leaks) = (0, 0);
    for (center, size) in translations().map(|pos| (pos, [4.; 2])).chain(placements()) {
        for roof in [Roof::Gable, Roof::Hip] {
            for (wall_height, rise, steps) in [(3., 1.5, 0)].into_iter().chain(RAISED) {
                // At the north/south world limit there's no room for a
                // landing south of this plot. Retain its flat case.
                let terrace = (steps > 0).then(|| shelf(center[1], steps));
                if steps > 0 && center[1] > 9980. {
                    continue;
                }
                let y = terrace.map_or(0., |t| {
                    t.validate().unwrap();
                    t.rise()
                });
                for side in SIDES {
                    for bay in [Bay::Window, Bay::Slit] {
                        let mut world = crate::World {
                            terrace,
                            ..Default::default()
                        };
                        let mut site = sample(center, side, bay);
                        site.wall_height = Some(wall_height);
                        site.roof_rise = Some(rise);
                        site.size = size.into();
                        site.construction.as_mut().unwrap().roof = roof;
                        world.place("b".into(), site.clone()).unwrap();
                        let (count, bad) = opening_rain(&world, &site, y);
                        rays += count;
                        leaks += bad;
                    }
                }
            }
        }
    }
    eprintln!("translated rain leaks: {leaks}/{rays}");
    assert_eq!(leaks, 0);
}

// Probe all four edges of each of the four lights. The target follows
// the timber, not the glass extent: shrinking the pane must fail even
// when a later hit on the jamb would still count as indoor shelter.
fn glass_joints(world: &crate::World, parts: &[Piece], glass: &Piece, n: V) -> (usize, usize) {
    let t = V::Y.cross(n);
    let frame = kit().unwrap().frame.paint();
    let face = glass.project(n).0;
    let mid = (glass.lo + glass.hi) * 0.5;
    let mut rays = 0;
    let mut misses = 0;
    for x in [-0.09, 0.09] {
        for y in [-0.12, 0.12] {
            let light = mid + t * x + V::Y * y;
            for toward in [t, -t, V::Y, -V::Y] {
                // Nearest jamb, mullion, head or sill in this direction
                // on the room-side glass plane.
                let along = n.cross(toward);
                let edge = parts
                    .iter()
                    .filter(|p| {
                        let (back, front) = p.project(n);
                        let (lo, hi) = p.project(along);
                        p.part == Part::Wall
                            && p.paint == frame
                            && (back..=front).contains(&face)
                            && (lo..=hi).contains(&light.dot(along))
                    })
                    .map(|p| p.project(toward).0 - light.dot(toward))
                    .filter(|&d| d > 0.)
                    .min_by(f64::total_cmp)
                    .unwrap();
                // Half a millimetre onto the glass side of the joint.
                let target = light + toward * (edge - 0.0005) + n * (face - light.dot(n));
                for sign in [-1., 1.] {
                    // Across the seam up to 89.4 degrees off normal,
                    // plus rising shots along each vertical joint.
                    for (normal, side) in
                        [(10., 10.), (2.5, 10.), (1., 10.), (0.1, 10.), (1., 0.001)]
                    {
                        let drift = n * normal + t * (side * sign);
                        let ray = drift + V::Y;
                        // Start up to 2 mm behind the face. Shorten the
                        // launch for a receding ray to stay out of wood.
                        let mut step = (0.002_f64 / normal).min(0.004);
                        let receding = -ray.dot(toward);
                        if receding > 0. {
                            step = step.min(0.00025 / receding);
                        }
                        let from = target - ray * step;
                        let hit = world.shelter(from.into(), [-drift.x, -drift.z]).unwrap();
                        rays += 1;
                        if !hit.as_ref().is_some_and(|h| {
                            h.site == "b"
                                && h.part == Part::Wall
                                && h.distance > 0.
                                && h.position.distance(target) <= EPS
                        }) {
                            if misses == 0 {
                                eprintln!(
                                    "joint from {from} toward {target}, drift {drift}: {hit:?}"
                                );
                            }
                            misses += 1;
                        }
                    }
                }
            }
        }
    }
    (rays, misses)
}

fn opening_rain(world: &crate::World, site: &Site, y: f64) -> (usize, usize) {
    let kit = kit().unwrap();
    let front = normal(site);
    let origin = origin(site);
    let size = site.size;
    let bay = site.construction.unwrap().side_bay;
    let pieces = parts(&world.sites["b"].model);
    let (mut rays, mut leaks) = weather(world, site, &pieces);
    let mut openings = vec![(front, 0., 0.5, [y + 0.19, y + 1.20, y + 2.19])];
    for p in pieces.iter().filter(|p| p.paint == kit.glass.paint()) {
        let mid = (p.hi + p.lo) * 0.5 - origin;
        let size = p.hi - p.lo;
        let n = if size.x < size.z {
            V::X * mid.x.signum()
        } else {
            V::Z * mid.z.signum()
        };
        let (joint_rays, misses) = glass_joints(world, &pieces, p, n);
        rays += joint_rays;
        leaks += misses;
        openings.push((
            n,
            mid.dot(V::Y.cross(n)),
            size.x.max(size.z) * 0.5,
            [p.lo.y + 0.12, mid.y - 0.09, p.hi.y - 0.06],
        ));
    }
    let panes = |length: f64| ((length / 2.).round() as usize) | 1;
    assert_eq!(openings.len(), 2 * (panes(size[0]) + panes(size[1])) - 1);
    for (i, (n, x, half, heights)) in openings.into_iter().enumerate() {
        let t = V::Y.cross(n);
        let center = origin.dot(t) + x;
        let wall = origin.dot(n) + extent(site, n);
        let mut lines = vec![center];
        for sign in [-1., 1.] {
            let edge = center + sign * half;
            // Actual glass edge, actual reveal and the midpoint
            // of any rounding gap. A probe on either face alone
            // can report cover on both sides of a crack.
            let jamb = pieces
                .iter()
                .filter(|p| {
                    p.part == Part::Wall
                        && p.paint == kit.frame.paint()
                        && p.lo.y < heights[1]
                        && p.hi.y > heights[1]
                        && (p.project(n).1 - wall).abs() < 0.08
                        && (p.project(t).1 - p.project(t).0 - 0.09).abs() < 0.002
                })
                .map(|p| {
                    if sign > 0. {
                        p.project(t).0
                    } else {
                        p.project(t).1
                    }
                })
                .min_by(|a, b| (a - edge).abs().total_cmp(&(b - edge).abs()))
                .unwrap();
            assert!((edge - jamb).abs() < 0.04);
            lines.extend([
                edge,
                jamb,
                (edge + jamb) * 0.5,
                jamb - sign * 0.015,
                jamb + sign * 0.015,
            ]);
        }
        for y in heights {
            for &line in &lines {
                let slopes: &[f64] = if i == 0 {
                    &[
                        -10., -4., -3., -2., -1., -0.5, -0.3, 0., 0.3, 0.5, 1., 2., 3., 4., 10.,
                    ]
                } else {
                    &[-10., -4., -1., -0.3, 0., 0.3, 1., 4., 10.]
                };
                for &slope in slopes {
                    let at = if slope.abs() <= 0.3 {
                        t * line + n * (wall - 0.40) + V::Y * y
                    } else if i == 0 {
                        // Clear the astragal and aim at the room side
                        // of the board (20.5 cm reveal + 6.25 cm leaf).
                        t * (line - 0.0525 * slope) + n * (wall - 0.32) + V::Y * y
                    } else {
                        // Aim at the reveal, not across the room at the hearth.
                        // Start 2 mm behind the jamb's inner face.
                        t * (line - 0.002 * slope) + n * (wall - 0.202) + V::Y * y
                    };
                    let wind = -(n + t * slope) * (10. / slope.abs().max(1.));
                    let hit = world.shelter(at.into(), [wind.x, wind.z]).unwrap();
                    rays += 1;
                    if !hit.as_ref().is_some_and(|h| {
                        h.site == "b"
                            && matches!(h.part, Part::Wall | Part::Door)
                            && h.distance > 0.
                            && h.position.dot(n) <= wall + 0.06
                    }) {
                        if leaks < 2 {
                            eprintln!("leak {bay:?} from {at} wind {wind}: {hit:?}");
                        }
                        leaks += 1;
                    }
                }
            }
        }
    }
    (rays, leaks)
}

// Assemble through the same builder with alternate validated data, not
// a scaled copy of a model made using the shipped kit.
#[test]
fn opening_limits_fit() {
    opening_limits(&[([0.; 2], [4.; 2], Roof::Gable, (2.6, 0.5, 0))]);
}

#[test]
#[ignore = "all accepted opening limits at translated placements; run in release mode"]
fn translated_opening_limits_fit() {
    let mut cases = vec![];
    for (center, size) in placements() {
        for roof in [Roof::Gable, Roof::Hip] {
            for profile in [(2.6, 0.5, 0)].into_iter().chain(RAISED) {
                cases.push((center, size, roof, profile));
            }
        }
    }
    opening_limits(&cases);
}

type OpeningCase = ([f64; 2], [f64; 2], Roof, (f32, f32, u32));
fn opening_limits(cases: &[OpeningCase]) {
    let mut failures = [0; 5];
    let mut count = 0;
    for (width, head) in [(1., 2.10), (1.02, 2.24), (1.04, 2.28)] {
        for (span, sill) in [(0.25, 0.4), (0.95, 1.8), (0.25, 1.8), (0.95, 0.4)] {
            for top in [sill + 0.25, 2.28] {
                let mut data: serde_json::Value =
                    serde_json::from_str(include_str!("../../assets/buildings.json")).unwrap();
                // Allow the tallest head under the steepest generated hip.
                for shape in data["shapes"].as_array_mut().unwrap() {
                    let lowest = &mut shape["wall_cm"][0];
                    *lowest = lowest.as_u64().unwrap().max(300).into();
                }
                data["door"]["width"] = width.into();
                data["door"]["head"] = head.into();
                for name in ["window", "slit"] {
                    data[name] =
                        serde_json::json!({"width":span,"sill":sill,"head":top,"part":"glazed"});
                }
                let kit = BuildingKit::load(&data.to_string()).unwrap();
                for side in SIDES {
                    for bay in [Bay::Window, Bay::Slit] {
                        for &(center, size, roof, (wall, rise, steps)) in cases {
                            let mut site = sample(center, side, bay);
                            site.size = size.into();
                            site.wall_height = Some(wall);
                            site.roof_rise = Some(rise);
                            site.construction.as_mut().unwrap().roof = roof;
                            kit.validate(&site, side, site.construction.unwrap())
                                .unwrap();
                            let mut audit = Audit::default();
                            let mut gap = false;
                            for angle in ANGLES.into_iter().chain([85., 89.]) {
                                site.door_angle = Some(angle);
                                let mut model = Model::default();
                                let (plaster, tile) = super::pigments("b", &site);
                                model.house(&site, plaster, tile, &kit);
                                let elevation = shelf(0., steps).rise() as f32;
                                model.translate(glam::Vec3::Y * elevation);
                                if angle == 0. {
                                    gap = !unsealed_strips(&site, &parts(&model)).is_empty();
                                }
                                inspect(&site, &model, &mut audit, &kit, elevation);
                            }
                            count += 1;
                            for (i, f) in [
                                audit.hinge,
                                audit.collision,
                                audit.face,
                                audit.seal,
                                gap.then(|| "margin".into()),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                if let Some(message) = f {
                                    if failures[i] == 0 {
                                        eprintln!(
                                            "limit {i} door {width}/{head} bay {span}/{sill}/{top}: {message}"
                                        );
                                    }
                                    failures[i] += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("limit failures hinge/collision/face/seal/margin: {failures:?} of {count}");
    assert_eq!(failures, [0; 5]);
}

// Pairs of pieces whose co-facing skins share a face in two paints where
// it can be seen. Such faces z-fight: whole faces flicker as the view
// moves. A patch counts as covered only by a solid that stays put over
// it: a roof, which cutaways lift, or a swinging door covers only pieces
// of its own part.
fn shared_faces(model: &Model, ground: Option<f64>) -> Vec<String> {
    let pieces = parts(model);
    let ground =
        ground.unwrap_or_else(|| pieces.iter().map(|p| p.lo.y).fold(f64::INFINITY, f64::min));
    let mut faults = Vec::new();
    for (i, a) in pieces.iter().enumerate() {
        for b in &pieces[..i] {
            if a.gap(b) > EPS {
                continue;
            }
            let covers = |c: &&Piece| {
                !matches!(c.part, Part::Roof | Part::Door) || (c.part == a.part && c.part == b.part)
            };
            for (n, area, at) in a.shared_faces(b, ground) {
                let outside = at + n * 0.005;
                let mut over = pieces.iter().filter(covers);
                if !over.any(|c| c.encloses(outside) || c.encloses(at)) {
                    faults.push(format!("{n:?} {area:.4} m2 at {at:.2}: {a:?} {b:?}"));
                }
            }
        }
    }
    faults
}

#[test]
fn shown_models_share_no_faces() {
    use crate::{Command, Recipe, Session, barrier::Top};
    let mut worlds = Vec::new();
    // The default valley and the Terrace, as generated and as authored.
    let Command::Generate { recipe } =
        serde_json::from_str(include_str!("../../scenes/river.jsonl")).unwrap()
    else {
        unreachable!()
    };
    worlds.push(Recipe::build(recipe).unwrap());
    let mut terrace = Session::default();
    for line in include_str!("../../scenes/terrace.jsonl").lines() {
        terrace
            .execute(serde_json::from_str(line).unwrap())
            .unwrap();
    }
    worlds.push(terrace.world);
    // Every barrier kit's panels, towers under both tops, and gates.
    for kit in crate::barrier::kit_names() {
        for top in [Top::Roofed, Top::Crenellated] {
            let mut s = Session::default();
            s.execute(Command::Wall {
                id: "w".into(),
                points: [[-12, 0], [0, 0], [0, 24]],
                openings: vec![[0, 12], [-6, 0]],
                kit: kit.into(),
                top: Some(top),
            })
            .unwrap();
            worlds.push(s.world);
        }
    }
    let mut faults = Vec::new();
    for world in &worlds {
        for (id, placed) in &world.sites {
            let mut models = vec![placed.model.as_ref().clone()];
            if let Some(barrier) = &placed.plan.barrier {
                let mut plan = placed.plan.clone();
                plan.barrier.as_mut().unwrap().closed = !barrier.closed;
                models.push(Model::build(id, &plan, 0., 0.));
            }
            // Moving parts can dip below a foundation into water.
            let ground = world.surface(placed.center).0;
            faults.extend(
                models
                    .iter()
                    .flat_map(|m| shared_faces(m, Some(ground)))
                    .map(|f| format!("{id}: {f}")),
            );
        }
    }
    // Each shared part on its own, so a new part is checked before any
    // building places it.
    let kit = kit().unwrap();
    let parts = crate::kit::parts::parts();
    let slots = [
        kit.glass.paint(),
        [238, 210, 164, crate::geometry::finish::PLASTER],
    ];
    let units = [glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z];
    for id in (0..parts.len()).map(|i| crate::kit::parts::PartId(i as u16)) {
        let halves = [[0.45, 1., 1.], [0.8, 1.1, 1.], [0.3, 0.45, 1.]];
        for half in halves.map(glam::Vec3::from) {
            if !parts.fits(id, half) {
                continue;
            }
            let mut model = Model::default();
            model.section(Part::Wall, |m| {
                m.place(kit, id, (glam::Vec3::ZERO, units, half), slots);
            });
            let named = shared_faces(&model, None).into_iter();
            faults.extend(named.map(|f| format!("part {id:?} {half}: {f}")));
        }
    }
    assert!(
        faults.is_empty(),
        "{} shared faces: {faults:#?}",
        faults.len()
    );
}
