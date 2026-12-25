//! Spans, terraces, stairs, retaining walls, decks and arches: what is
//! built into the ground rather than placed on it.

use super::*;

impl<'a> Mesh<'a> {
    pub(super) fn span(&mut self, id: &'a str, span: crate::Span, links: crate::Crossing) {
        let [first, last, cap] = span.slabs_over(span.extent());
        self.rock(first, finish::ROCK);
        self.rock(last, finish::ROCK);
        if let Some(f) = span.flight() {
            self.stairs(f, span.height, finish::STONE);
        }
        self.crossing(links.ground, 0.02);
        for grade in links.grades() {
            self.crossing(grade, span.top() as f32 + 0.02);
        }
        // The cap and its road are one eye-only exclusion. The sun
        // still sees the entire terrain page and casts into the passage.
        let start = self.indices.len();
        self.rock(cap, finish::STONE);
        self.crossing(links.upper, span.top() as f32 + 0.02);
        self.sections.push(Section {
            id,
            part: Part::Roof,
            range: start..self.indices.len(),
        });
    }

    // The reserved ends of a crossing are measured in f64. Apply the
    // full offset before rounding, including on the landing discs.
    pub(super) fn crossing(&mut self, [a, b]: [DVec2; 2], height: f32) {
        let offset = if a.x == b.x { DVec2::X } else { -DVec2::Y } * ROAD_RADIUS;
        self.quad(
            [a - offset, b - offset, b + offset, a + offset].map(|p| ground(p, height)),
            ROAD,
        );
        self.landing(a, height);
        self.landing(b, height);
    }

    pub(super) fn landing(&mut self, p: DVec2, height: f32) {
        self.disc(ground(p, height), ROAD, |d| {
            ground(p + d.as_dvec2() * ROAD_RADIUS, height)
        });
    }

    // Round each face once, rather than recovering the minimum from
    // max - width in f32. The latter can lose the gap near the origin.
    pub(super) fn slab_top(s: &crate::terrain::Slab) -> [Vec3; 4] {
        let a = s.min.as_vec3();
        let b = s.max.as_vec3();
        [
            Vec3::new(a.x, b.y, a.z),
            Vec3::new(b.x, b.y, a.z),
            b,
            Vec3::new(a.x, b.y, b.z),
        ]
    }

    pub(super) fn rock(&mut self, s: crate::terrain::Slab, finish: u8) {
        let h = Vec3::Y * (s.max.y as f32 - s.min.y as f32);
        let stone = [148, 135, 118, finish];
        let top = Self::slab_top(&s);
        self.quad(top, GRASS);
        self.quad(top.map(|p| p - h), stone);
        for i in 0..4 {
            let (a, b) = (top[i], top[(i + 1) % 4]);
            self.quad([a - h, b - h, b, a], stone);
        }
    }

    pub(super) fn terrace(&mut self, t: crate::Terrace) {
        let shelf = t.slabs().next().unwrap();
        let top = Self::slab_top(&shelf);
        let [_, _, b, a] = top;
        let h = Vec3::Y * b.y;
        self.quad(top, GRASS);
        self.quad([a - h, b - h, b, a], [148, 135, 118, finish::STONE]);
        self.stairs(t.flight(), t.rise(), finish::PLAIN);
    }

    pub(super) fn stairs(&mut self, t: crate::terrain::Flight, height: f64, tread: u8) {
        let stone = [148, 135, 118, finish::STONE];
        for (i, s) in t.treads().enumerate() {
            let top = Self::slab_top(&s);
            let [nw, ne, b, a] = top;
            let h = Vec3::Y * b.y;
            let surface = if i % 2 == 1 {
                [211, 191, 151, tread]
            } else {
                [193, 175, 139, tread]
            };
            self.quad(top, surface);
            self.quad([a - h, b - h, b, a], stone);
            for (south, north) in [(a, nw), (b, ne)] {
                self.quad([south - h, north - h, north, south], stone);
            }
        }
        let [top, bottom] = t.landings();
        // Keep the ground ribbons on their level. The treads themselves
        // supply the sloping connection; never drape a road over them.
        for (p, end, y) in [(top, t.edge_z, height), (bottom, t.toe(), 0.)] {
            let h = y as f32 + 0.02;
            let b = DVec2::new(t.stair_x, end);
            let x = DVec2::X * ROAD_RADIUS;
            self.quad([p - x, p + x, b + x, b - x].map(|q| ground(q, h)), ROAD);
            self.landing(p, h);
        }
    }

    /// The retaining masonry of a graded plan: a coped wall over every cell
    /// where the ground steps down, a pier where a run ends or turns, and
    /// paving from the coping to the level ground behind it. A flight
    /// breaks the wall with its own cheeks. `owned` picks this page's cells.
    pub(crate) fn retaining(
        &mut self,
        field: &crate::terrain::Field,
        owned: impl Fn(DVec2) -> bool,
    ) {
        let Some(bench) = field.bench else { return };
        let Some(step) = bench.incline.and_then(|r| r.step) else {
            return;
        };
        let kit = step.wall.kit();
        let flat = |v: DVec2| Vec3::new(v.x as f32, 0., v.y as f32);
        let mut cells = field.retained();
        cells.retain(|c| {
            let mid = c.nw.as_dvec2() + 0.5;
            !field.decks.iter().any(|d| d.station(mid).is_some())
        });
        let runs = |at: glam::IVec2, out| cells.iter().any(|c| c.nw == at && c.out == Some(out));
        let [rise, depth, proud] = kit.cope;
        for cell in &cells {
            let mid = cell.nw.as_dvec2() + 0.5;
            if !owned(cell.nw.as_dvec2()) {
                continue;
            }
            let foot = cell.low - 0.35;
            let pier = |mesh: &mut Self, at: DVec2, top: f32| {
                let half = kit.pier[0] * 0.5;
                let cap = top + (rise + kit.pier[1]) as f32;
                let tall = Vec3::Y * ((cap - foot) * 0.5);
                let [x, z] = [Vec3::X, Vec3::Z].map(|v| v * half as f32);
                let base = flat(at) + Vec3::Y * foot;
                mesh.oriented_block(base + tall, x, tall, z, kit.pier_paint());
                let slab = Vec3::Y * 0.05;
                let lip = 1. + (proud / half) as f32;
                let top = base + tall * 2. + slab;
                mesh.oriented_block(top, x * lip, slab, z * lip, kit.cope_paint());
            };
            // The face stands a hand's breadth inside the low edge of the
            // cell, so that the coping's lip hides the ground's own facet.
            let front = 0.5 - proud;
            let axis = front - depth * 0.5;
            // One cell's masonry facing `out`, along part of its side.
            let course =
                |mesh: &mut Self, out: glam::IVec2, [from, to]: [f64; 2], ends: [f32; 2]| {
                    let along = out.perp().as_dvec2();
                    let out = out.as_dvec2();
                    let level = |t: f64| {
                        let [a, b] = ends.map(f64::from);
                        a + (b - a) * (t + 0.5)
                    };
                    let stones = ((to - from) / kit.block).round().max(1.) as usize;
                    for k in 0..stones {
                        let [t0, t1] =
                            [k, k + 1].map(|k| from + (to - from) * k as f64 / stones as f64);
                        let t = (t0 + t1) * 0.5;
                        let half = along * ((t1 - t0) * 0.5);
                        let z = flat(half) + Vec3::Y * ((level(t1) - level(t0)) * 0.5) as f32;
                        let p = mid + along * t;
                        let tone = (p.x * 7.3 + p.y * 12.7).rem_euclid(5.) as i8 * 4 - 8;
                        // Where two runs cross at a corner, one lies lower.
                        let top = level(t) - out.x.abs() * 0.008;
                        for (back, face, low, high, paint, gap) in [
                            (
                                front - depth,
                                front,
                                f64::from(foot),
                                top,
                                kit.face_paint(),
                                1.,
                            ),
                            (
                                front - depth,
                                0.5,
                                top,
                                top + rise,
                                weathered(kit.cope_paint(), tone),
                                0.97,
                            ),
                            (
                                -0.75,
                                front - depth,
                                top - 0.6,
                                top + 0.04,
                                weathered(kit.paving_paint(), tone),
                                0.97,
                            ),
                        ] {
                            let center = mid + along * t + out * ((back + face) * 0.5);
                            mesh.oriented_block(
                                flat(center) + Vec3::Y * ((low + high) * 0.5) as f32,
                                flat(out * ((face - back) * 0.5)),
                                Vec3::Y * ((high - low) * 0.5) as f32,
                                z * gap,
                                paint,
                            );
                        }
                    }
                };
            let Some(out) = cell.out else {
                // The runs beside a corner carry on until they meet, and
                // the pier stands where they do.
                let ways = [
                    glam::IVec2::X,
                    glam::IVec2::Y,
                    glam::IVec2::NEG_X,
                    glam::IVec2::NEG_Y,
                ];
                let arms: Vec<_> = (ways.into_iter())
                    .filter_map(|way| {
                        let next = cells.iter().find(|c| c.nw == cell.nw + way)?;
                        next.out
                            .filter(|out| out.dot(way) == 0)
                            .map(|out| (way, out))
                    })
                    .collect();
                let meet = |along: bool| {
                    let held = arms.iter().find(|(way, _)| (way.x != 0) == along);
                    held.map_or(DVec2::ZERO, |(_, out)| out.as_dvec2() * axis)
                };
                let at = meet(true) + meet(false);
                for &(way, out) in &arms {
                    let side = out.perp();
                    let stop = at.dot(side.as_dvec2());
                    let span = if way == side {
                        [stop, 0.5]
                    } else {
                        [-0.5, stop]
                    };
                    course(self, out, span, cell.top);
                }
                pier(self, mid + at, cell.top[0]);
                continue;
            };
            course(self, out, [-0.5, 0.5], cell.top);
            let side = out.perp();
            for (way, end, top) in [(side, 0.5_f64, cell.top[1]), (-side, -0.5, cell.top[0])] {
                let next = cell.nw + way;
                let turns = cells.iter().any(|c| c.nw == next && c.out.is_none());
                if !turns && !runs(next, out) {
                    let inset = end - end.signum() * kit.pier[0] * 0.5;
                    let at = side.as_dvec2() * inset + out.as_dvec2() * axis;
                    pier(self, mid + at, top);
                }
            }
        }
    }

    /// A flight from its kit: solid treads with a proud lip, down to the
    /// ground they stand on, between coped cheek walls, and a paved landing
    /// on the ground at each end.
    pub(super) fn flight(
        &mut self,
        deck: &crate::terrain::Deck,
        kit: &crate::terrain::Steps,
        field: &crate::terrain::Field,
        owned: impl Fn(DVec2) -> bool,
    ) {
        let flat = (deck.b - deck.a) / deck.len();
        let falls = deck.top(0.) > deck.top(deck.len());
        let down = if falls { flat } else { -flat };
        let brow = if falls { deck.a } else { deck.b };
        let [along, across] = [down, down.perp()].map(|v| Vec3::new(v.x as f32, 0., v.y as f32));
        let at = |d: f64, y: f64| {
            let p = brow + down * d;
            Vec3::new(p.x as f32, y as f32, p.y as f32)
        };
        let half = deck.half as f32;
        let wall = deck.cheek() as f32;
        let low = deck.top(0.).min(deck.top(deck.len()));
        let foot = low - 0.35;
        let mut solid =
            |from: f64, to: f64, bottom: f64, top: f64, side: [f32; 2], paint: Paint| {
                if !owned(brow + down * ((from + to) * 0.5)) {
                    return;
                }
                let mid = at((from + to) * 0.5, (top + bottom) * 0.5);
                let [l, r] = side;
                self.oriented_block(
                    mid + across * ((l + r) * 0.5),
                    along * ((to - from) * 0.5) as f32,
                    Vec3::Y * ((top - bottom) * 0.5) as f32,
                    across * ((r - l) * 0.5),
                    paint,
                );
            };
        let run = deck.len();
        let tread = run / deck.treads().count() as f64;
        let inner = half - wall;
        for (k, (_, level)) in deck.treads().enumerate() {
            let from = k as f64 * tread;
            let level = level + crate::terrain::lip(k);
            let tread_paint = weathered(kit.tread_paint(), ((k * 7) % 3) as i8 * 4 - 4);
            let slab = 0.05;
            solid(
                from,
                from + tread,
                foot,
                level - slab,
                [-inner, inner],
                kit.riser_paint(),
            );
            solid(
                from,
                from + tread + kit.nosing,
                level - slab,
                level,
                [-inner, inner],
                tread_paint,
            );
            // The cheeks step down with the treads.
            for side in [[-half, -inner], [inner, half]] {
                solid(
                    from,
                    from + tread,
                    foot,
                    level + kit.cheek - slab,
                    side,
                    kit.cheek_paint(),
                );
                solid(
                    from,
                    from + tread + kit.nosing,
                    level + kit.cheek - slab,
                    level + kit.cheek,
                    side,
                    tread_paint,
                );
            }
        }
        // Flags on the ground at both ends, clear of the flight.
        let [length, width] = kit.landing;
        for start in [-length, run] {
            let courses = (length / 0.55).round().max(1.);
            // Mortar under the flags, so neither grass nor road shows in the
            // joints. The ground at a landing is level.
            let half = (width * 0.5) as f32;
            let ground = field.height(brow + down * (start + length * 0.5));
            let bed = [ground - 0.1, ground + 0.026];
            let mortar = kit.riser_paint();
            solid(start, start + length, bed[0], bed[1], [-half, half], mortar);
            for i in 0..courses as usize {
                let flags = 3 + i % 2;
                let from = start + length * i as f64 / courses;
                let to = from + length / courses - 0.03;
                for j in 0..flags {
                    let [l, r] = [j, j + 1].map(|j| width * (j as f64 / flags as f64 - 0.5));
                    let level = field.height(brow + down * ((from + to) * 0.5));
                    let paint = weathered(kit.paving_paint(), ((i * 5 + j * 3) % 4) as i8 * 4 - 6);
                    let side = [l as f32, r as f32 - 0.03];
                    solid(from, to, level - 0.1, level + 0.04, side, paint);
                }
            }
        }
    }

    // A deck from its kit: boards at the deck's own top over a stringer
    // under each edge, a kerb rail on posts, bents standing on the bed
    // under a long span, and a seat across each end where it meets the
    // bank. Every dimension comes from the kit. A page draws the parts whose
    // station it `owned`, so a deck over a seam is whole as soon as every
    // page under it is drawn, and none of it hangs over a missing one.
    pub(crate) fn deck(
        &mut self,
        deck: &crate::terrain::Deck,
        field: &crate::terrain::Field,
        legs: &[([glam::DVec2; 2], f64)],
        owned: impl Fn(DVec2) -> bool,
    ) {
        let kit = match &deck.kit().form {
            crate::terrain::Form::Steps(steps) => return self.flight(deck, steps, field, owned),
            crate::terrain::Form::Arch(arch) => return self.arches(deck, arch, field, legs, owned),
            crate::terrain::Form::Span(span) => span,
        };
        let thick = kit.deck_thickness as f32;
        let half = deck.half as f32;
        let length = deck.len();
        let flat = (deck.b - deck.a) / length;
        let along = Vec3::new(flat.x as f32, 0., flat.y as f32);
        let across = Vec3::new(-along.z, 0., along.x);
        let at = |s: f64| {
            let p = deck.a + flat * s;
            Vec3::new(p.x as f32, deck.top(s) as f32, p.y as f32)
        };
        let owns = |s: f64| owned(deck.a + flat * s);
        // Spread `spacing` evenly over the deck: the stations of n + 1
        // marks, both ends included.
        let marks = |spacing: f64| {
            let n = (length / spacing).ceil().max(1.) as usize;
            (0..=n).map(move |k| length * k as f64 / n as f64)
        };
        // Boards and stringers share the kit's deck thickness, the depth
        // the design keeps clear of the water.
        let [plank, stringer] = [thick * 0.3, thick * 0.7];
        let [plank_mid, stringer_mid] = [plank * 0.5, plank + stringer * 0.5].map(|d| Vec3::Y * d);
        let tops: Vec<Vec3> = deck.samples().map(|p| p.as_vec3()).collect();
        let spans = || {
            tops.windows(2).filter(|pair| {
                let mid = (pair[0] + pair[1]).as_dvec3() * 0.5;
                owned(DVec2::new(mid.x, mid.z))
            })
        };
        if kit.board > 0. {
            // Each board stops short of the next; weathering varies its tone.
            let stations: Vec<f64> = marks(kit.board).collect();
            for (k, pair) in stations.windows(2).enumerate() {
                if !owns((pair[0] + pair[1]) * 0.5) {
                    continue;
                }
                let gap = (pair[1] - pair[0]) * 0.1;
                self.beam(
                    Vec3::ZERO,
                    at(pair[0]) - plank_mid,
                    at(pair[1] - gap) - plank_mid,
                    [2. * half, plank],
                    weathered(kit.deck_paint(), ((k * 7) % 5) as i8 * 3 - 6),
                );
            }
        } else {
            for pair in spans() {
                let [p, q] = [pair[0], pair[1]].map(|t| t - plank_mid);
                self.beam(Vec3::ZERO, p, q, [2. * half, plank], kit.deck_paint());
            }
        }
        for pair in spans() {
            for side in [-1., 1.] {
                let edge = across * (side * (half - 0.15)) - stringer_mid;
                let [p, q] = [pair[0], pair[1]].map(|t| t + edge);
                self.beam(Vec3::ZERO, p, q, [0.2, stringer], kit.beam_paint());
            }
        }
        if kit.rail_height > 0. {
            // Posts stand flush with each edge, inside the kerb. Each side's
            // rail runs only between its openings, with a post at both ends
            // of every run.
            let rise = kit.rail_height as f32;
            let post = kit.post as f32;
            for (side, runs) in
                [-1_f32, 1.]
                    .into_iter()
                    .zip(deck.guarded(field, legs, kit.post * 0.5))
            {
                let edge = across * (side * (half - post * 0.5));
                for [lo, hi] in runs {
                    if hi - lo < kit.post {
                        continue;
                    }
                    // Keep each end post on the deck, beside its opening.
                    let (lo, hi) = (lo + kit.post * 0.5, hi - kit.post * 0.5);
                    let n = ((hi - lo) / kit.post_spacing).ceil().max(1.) as usize;
                    let posts: Vec<f64> = (0..=n)
                        .map(|k| lo + (hi - lo) * k as f64 / n as f64)
                        .collect();
                    for &s in posts.iter().filter(|s| owns(**s)) {
                        let up = Vec3::Y * (rise * 0.5);
                        let [x, z] = [along, across].map(|v| v * (post * 0.5));
                        self.oriented_block(at(s) + edge + up, x, up, z, kit.beam_paint());
                    }
                    let top = Vec3::Y * (rise - kit.rail as f32 * 0.5);
                    for pair in posts.windows(2) {
                        if !owns((pair[0] + pair[1]) * 0.5) {
                            continue;
                        }
                        let [p, q] = [pair[0], pair[1]].map(|s| at(s) + edge + top);
                        let rail = kit.rail as f32;
                        self.beam(Vec3::ZERO, p, q, [rail, rail], kit.beam_paint());
                    }
                }
            }
        }
        for bent in deck.bents(field).iter().filter(|b| owns(b.station)) {
            use crate::terrain::{BENT_CAP, BENT_FOOT};
            let cap = at(bent.station) - Vec3::Y * (thick + BENT_CAP as f32);
            let [x, y] = [along * 0.12, Vec3::Y * BENT_CAP as f32];
            self.oriented_block(cap, x, y, across * half, kit.beam_paint());
            for (footing, foot) in bent.posts {
                let top = Vec3::new(footing.x as f32, cap.y - BENT_CAP as f32, footing.y as f32);
                let mid = Vec3::Y * ((top.y - foot as f32) * 0.5);
                let [x, z] = [along, across].map(|v| v * BENT_FOOT as f32);
                self.oriented_block(top - mid, x, mid, z, kit.beam_paint());
            }
        }
        let seat = kit.seat as f32 * 0.5;
        for (s, end) in [(0., tops[0]), (length, tops[tops.len() - 1])] {
            if !owns(s) {
                continue;
            }
            let center = end - Vec3::Y * (thick + 0.45);
            self.oriented_block(
                center,
                along * seat,
                Vec3::Y * 0.45,
                across * (half + 0.1),
                kit.seat_paint(),
            );
        }
    }

    // A masonry crossing from its kit, in the blocks and coping of the
    // retaining kit it names: rings of voussoirs on the abutments and
    // piers, spandrels filled up to a paved road, and coped parapets.
    pub(super) fn arches(
        &mut self,
        deck: &crate::terrain::Deck,
        kit: &crate::terrain::Arch,
        field: &crate::terrain::Field,
        legs: &[([DVec2; 2], f64)],
        owned: impl Fn(DVec2) -> bool,
    ) {
        let wall = kit.wall.kit();
        let length = deck.len();
        let flat = (deck.b - deck.a) / length;
        let side = flat.perp();
        let [along, across] = [flat, side].map(|v| Vec3::new(v.x as f32, 0., v.y as f32));
        let owns = |s: f64| owned(deck.a + flat * s);
        // Station, metres to the side, level.
        let at = |s: f64, l: f64, y: f64| {
            let p = deck.a + flat * s + side * l;
            Vec3::new(p.x as f32, y as f32, p.y as f32)
        };
        let half = deck.half;
        let foot = |s: f64| {
            let bed = [-half, 0., half].map(|l| field.height(deck.a + flat * s + side * l));
            bed.into_iter().fold(f64::MAX, f64::min) - 0.4
        };
        let tone = |paint, k: usize| weathered(paint, (k * 7 % 5) as i8 * 4 - 8);
        // Stations at most `pitch` apart from `lo` to `hi`, as pairs.
        let courses = |lo: f64, hi: f64, pitch: f64| {
            let n = ((hi - lo) / pitch).ceil().max(1.) as usize;
            (0..n).map(move |k| [k, k + 1].map(|k| lo + (hi - lo) * k as f64 / n as f64))
        };
        // A stone along the road, its top and underside following it.
        let stone = |mesh: &mut Self,
                     [s0, s1]: [f64; 2],
                     [l0, l1]: [f64; 2],
                     [low, high]: [f64; 2],
                     paint: Paint| {
            let (s, l) = ((s0 + s1) * 0.5, (l0 + l1) * 0.5);
            if s1 - s0 < 1e-6 || !owns(s) {
                return;
            }
            let [y0, y1] = [s0, s1].map(|s| deck.top(s));
            let run = along * ((s1 - s0) * 0.5) as f32 + Vec3::Y * ((y1 - y0) * 0.5) as f32;
            mesh.oriented_block(
                at(s, l, (y0 + y1 + low + high) * 0.5),
                run,
                Vec3::Y * ((high - low) * 0.5) as f32,
                across * ((l1 - l0) * 0.5) as f32,
                paint,
            );
        };
        // The faces: down to the bed beside the openings, down to the middle
        // of the ring over them, so no joint between two stones shows light.
        let mut solid = 0.;
        let mut faces = Vec::new();
        for arch in &deck.arches {
            faces.extend(courses(solid, arch.from, wall.block).map(|c| (c, None)));
            faces.extend(courses(arch.from, arch.to(), 0.25).map(|c| (c, Some(arch))));
            solid = arch.to();
        }
        faces.extend(courses(solid, length, wall.block).map(|c| (c, None)));
        for ([s0, s1], arch) in faces {
            if s1 - s0 < 1e-6 || !owns((s0 + s1) * 0.5) {
                continue;
            }
            let low = |s: f64| match arch {
                Some(arch) => arch.over(s, kit.ring * 0.5).expect("over the opening"),
                None => foot(s0).min(foot(s1)),
            };
            for l in [-half, half] {
                let high = |s: f64| deck.top(s);
                let mut face = [
                    at(s0, l, low(s0)),
                    at(s1, l, low(s1)),
                    at(s1, l, high(s1)),
                    at(s0, l, high(s0)),
                ];
                if l < 0. {
                    face.reverse();
                }
                self.quad(face, wall.face_paint());
            }
        }
        for (i, arch) in deck.arches.iter().enumerate() {
            // The abutment or pier faces that the opening looks onto.
            for (s, out) in [(arch.from, 1.), (arch.to(), -1.)] {
                if !owns(s) {
                    continue;
                }
                let (low, high) = (foot(s), arch.spring + kit.ring * 0.5);
                let l = half * out;
                let face = [
                    at(s, l, low),
                    at(s, -l, low),
                    at(s, -l, high),
                    at(s, l, high),
                ];
                self.quad(face, wall.face_paint());
            }
            let (centre, radius) = arch.circle();
            let sweep = (arch.width * 0.5 / radius).min(1.).asin();
            let stones = (2. * sweep * radius / wall.block * 0.5 - 0.5)
                .round()
                .max(1.) as usize;
            let stones = 2 * stones + 1;
            let wedge = 2. * sweep / stones as f64;
            for k in 0..stones {
                let turn = (k as f64 + 0.5) * wedge - sweep;
                let key = if k == stones / 2 { 0.07 } else { 0. };
                let (sin, cos) = turn.sin_cos();
                // The keystone hangs below the ring: the paving lies close over it.
                let mid = centre + DVec2::new(sin, cos) * (radius + (kit.ring - key) * 0.5);
                if !owns(mid.x) {
                    continue;
                }
                let tangent = along * cos as f32 - Vec3::Y * sin as f32;
                let up = along * sin as f32 + Vec3::Y * cos as f32;
                self.oriented_block(
                    at(mid.x, 0., mid.y),
                    tangent * (radius * (wedge * 0.5).tan()) as f32,
                    up * ((kit.ring + key) * 0.5) as f32,
                    across * (half + 0.05 + key * 0.6) as f32,
                    tone(wall.cope_paint(), k),
                );
            }
            // A cutwater splits the stream on each side of a pier.
            let next = deck.arches.get(i + 1).map(|n| n.from);
            let Some(next) = next.filter(|n| n - arch.to() < kit.pier + 1e-6) else {
                continue;
            };
            let s = (arch.to() + next) * 0.5;
            if !owns(s) {
                continue;
            }
            let (low, high) = (foot(s), arch.spring + arch.rise * 0.6);
            let quarter = (kit.pier * 0.25) as f32;
            for l in [-half, half] {
                let mut course = |low: f64, high: f64, scale: f32, paint: Paint| {
                    let [x, z] = [along + across, across - along].map(|v| v * quarter * scale);
                    let y = Vec3::Y * ((high - low) * 0.5) as f32;
                    self.oriented_block(at(s, l, (low + high) * 0.5), x, y, z, paint);
                };
                course(low, high, 1., wall.pier_paint());
                course(high, high + 0.1, 1.15, wall.cope_paint());
                course(high + 0.1, high + 0.24, 0.7, wall.cope_paint());
            }
        }
        // The road: flags on a bed of mortar, their tops where feet stand.
        let kerb = deck.kerb();
        let inner = half - kerb;
        for (i, [s0, s1]) in courses(0., length, 0.5).enumerate() {
            let bed = [-kit.cover - 0.05, -0.02];
            stone(self, [s0, s1], [-inner, inner], bed, wall.pier_paint());
            let flags = 2 + i % 2;
            for j in 0..flags {
                let [l0, l1] = [j, j + 1].map(|j| inner * (2. * j as f64 / flags as f64 - 1.));
                stone(
                    self,
                    [s0, s1 - 0.03],
                    [l0, l1 - 0.03],
                    [-kit.cover, 0.],
                    tone(wall.paving_paint(), i * 5 + j * 3),
                );
            }
        }
        // Parapets stand on the kerbs, with a string course under them on
        // the outer face, and break where a leg or another deck comes on.
        let [rise, _, proud] = wall.cope;
        let runs = deck.guarded(field, legs, wall.pier[0] * 0.5);
        for (out, runs) in [-1., 1.].into_iter().zip(runs) {
            let strip = |lo: f64, hi: f64| {
                let [a, b] = [out * lo, out * hi];
                [a.min(b), a.max(b)]
            };
            let kerbs = strip(inner, half);
            for (k, course) in courses(0., length, 2. * wall.block).enumerate() {
                let lip = strip(inner, half + proud);
                stone(self, course, lip, [-0.14, 0.02], tone(wall.cope_paint(), k));
            }
            for [lo, hi] in runs {
                if hi - lo < 2. * wall.pier[0] {
                    continue;
                }
                let body = [0.02, kit.parapet - rise];
                for (k, [s0, s1]) in courses(lo, hi, 2. * wall.block).enumerate() {
                    stone(self, [s0, s1], kerbs, body, wall.face_paint());
                    let cap = strip(inner, half + proud);
                    let over = [kit.parapet - rise, kit.parapet];
                    let paint = tone(wall.cope_paint(), k + 2);
                    stone(self, [s0, s1 - 0.02], cap, over, paint);
                }
                let [size, tall] = wall.pier;
                for s in [lo, hi - size] {
                    let post = strip(inner, inner + size);
                    let cap = strip(inner, inner + size + proud);
                    let top = kit.parapet + tall;
                    stone(self, [s, s + size], post, [-0.6, top], wall.pier_paint());
                    let slab = [top, top + crate::terrain::PIER_LID];
                    let lid = [s - proud, s + size + proud];
                    stone(self, lid, cap, slab, wall.cope_paint());
                }
            }
        }
    }
}
