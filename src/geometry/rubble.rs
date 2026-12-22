//! What comes down when a part breaks. The loss follows the kit's support
//! links; what fell lies on the ground as chunks of the lost pieces. Both
//! follow from the plan alone, so nothing about them is ever saved.
use super::{BODY_CLEARANCE, Model, Paint, Shape};
use crate::{
    Part, Site,
    barrier::{Kit, Piece, Rubble, seat::Seat},
    spatial::Bounds,
};
use glam::{DVec2, Vec2, Vec3, Vec3Swizzles};

/// Chunks this low stop nobody. Every moving body clears them, also on a
/// slope, where the ground ahead of a body is higher than under it.
const LOW: f32 = BODY_CLEARANCE as f32 - 0.1;

/// The part names each piece of a kit draws, with every option fitted.
pub(crate) fn drawn_parts(kit: &Kit) -> [(Piece, Vec<&str>); 3] {
    let level = Seat::level(0.);
    let plot = |size: [f64; 2]| Site::new([0.; 2], size, None);
    let names = |draw: &dyn Fn(&mut Model)| {
        let mut model = Model::default();
        draw(&mut model);
        model.sections.iter().map(|s| s.name).collect::<Vec<_>>()
    };
    let gate = plot([kit.opening.width, kit.opening.depth]);
    let panel: Vec<&str> = kit.section.parts.iter().map(|(n, _)| n.as_str()).collect();
    let tower = match &kit.tower.form {
        crate::barrier::TowerForm::Masonry => vec!["wall", "crenels", "posts", "roof"],
        crate::barrier::TowerForm::Frame(_) => {
            let mut parts = panel.clone();
            parts.extend(["frame", "breastwork", "roof"]);
            parts
        }
    };
    [
        (Piece::Panel, panel),
        (Piece::Tower, tower),
        (
            Piece::Opening,
            names(&|m| m.gatehouse(&gate, kit, false, &level)),
        ),
    ]
}

/// A repeatable stream of fractions in 0..1.
struct Dice(u64);

impl Dice {
    fn new(name: &str, at: DVec2) -> Self {
        let seed = at.to_array().map(f64::to_bits);
        let bytes = name
            .bytes()
            .chain(seed.into_iter().flat_map(u64::to_le_bytes));
        Self(bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        }))
    }

    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn within(&mut self, reach: f32) -> f32 {
        (self.roll() * 2. - 1.) * reach
    }
}

/// A chunk at rest: its middle on the plan, its reach there and its top.
struct Rest {
    at: Vec2,
    reach: f32,
    top: f32,
}

impl Model {
    /// Drop every part of this piece that `site` no longer holds up.
    pub(super) fn wreck(&mut self, site: &Site, kit: &Kit, piece: Piece, seat: &Seat) {
        let parts = kit.parts(piece);
        let whole = std::mem::take(self);
        let mut fallen = Vec::new();
        for section in &whole.sections {
            let pieces = &whole.pieces[section.range.clone()];
            if parts.stands(section.name, &site.broken) {
                self.named(section.part, section.name, |m| {
                    m.pieces.extend_from_slice(pieces);
                });
            } else {
                fallen.push((section.name, pieces));
            }
        }
        // Chunks lie clear of whatever still stands on the ground.
        let still = self.ground_blocks(|p| seat.ground(site, p));
        let mut rests = Vec::new();
        for (name, pieces) in fallen {
            let rubble = &kit.rubble[parts.falls(name)];
            let mut dice = Dice::new(name, site.center);
            self.named(Part::Rubble, "", |m| {
                m.heap(site, seat, rubble, pieces, &still, &mut rests, &mut dice);
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn heap(
        &mut self,
        site: &Site,
        seat: &Seat,
        rubble: &Rubble,
        fallen: &[(Shape, Paint)],
        still: &[Bounds],
        rests: &mut Vec<Rest>,
        dice: &mut Dice,
    ) {
        let blocks: Vec<(f32, Paint)> = (fallen.iter())
            .filter_map(|(shape, paint)| match shape {
                Shape::Block {
                    axes: [x, y, z], ..
                } => Some((8. * x.length() * y.length() * z.length(), *paint)),
                Shape::Triangle(_) => None,
            })
            .collect();
        let volume: f32 = blocks.iter().map(|b| b.0).sum();
        if volume == 0. {
            return;
        }
        let [long, high, deep] = rubble.chunk;
        let count = (volume * rubble.bulk / (long * high * deep)).ceil();
        let axis = site.line_axis();
        let half = site.size.as_vec2() * 0.5;
        for _ in 0..(count as u16).clamp(1, rubble.most) {
            // Big pieces leave most of the chunks.
            let mut pick = dice.roll() * volume;
            let paint = (blocks.iter())
                .find(|(size, _)| {
                    pick -= size;
                    pick <= 0.
                })
                .unwrap_or(&blocks[0])
                .1;
            let [long, high, deep] = [long, high, deep].map(|m| m * (1. + dice.within(0.3)));
            let reach = Vec2::new(long, deep).length() * 0.5;
            for _ in 0..8 {
                let at = Vec2::new(
                    dice.within(half.x + rubble.spread),
                    dice.within(half.y + rubble.spread),
                );
                if (still.iter()).any(|b| b.expanded(0.1).contains(at.as_dvec2())) {
                    continue;
                }
                let ground = seat.ground(site, at.as_dvec2());
                // It falls straight down onto the highest thing under it.
                let floor = (rests.iter())
                    .filter(|r| r.at.distance(at) < (r.reach + reach) * 0.55)
                    .fold(ground, |y, r| y.max(r.top));
                let on_plot = (at.abs() + reach).cmple(half).all();
                let in_way = at[axis].abs() < rubble.way * 0.5 + reach;
                let most = if on_plot && !in_way {
                    rubble.height
                } else {
                    LOW
                };
                // Loose ground takes a chunk that would stand too proud.
                let sunk = if floor == ground {
                    (high - most).max(high * 0.15)
                } else {
                    0.
                };
                let top = floor + high - sunk;
                if top > ground + most {
                    continue;
                }
                let turn = dice.roll() * std::f32::consts::TAU;
                let (s, c) = turn.sin_cos();
                self.oriented_block(
                    Vec3::new(at.x, top - high * 0.5, at.y),
                    Vec3::new(c, 0., s) * (long * 0.5),
                    Vec3::Y * (high * 0.5),
                    Vec3::new(-s, 0., c) * (deep * 0.5),
                    paint,
                );
                rests.push(Rest { at, reach, top });
                break;
            }
        }
    }

    /// The plan of every piece that a body walking on the `ground` meets.
    fn ground_blocks(&self, ground: impl Fn(DVec2) -> f32) -> Vec<Bounds> {
        let head = BODY_CLEARANCE + crate::traffic::BODY.y;
        (self.pieces.iter())
            .map(|&(shape, _)| Self::footprint(std::iter::once(shape)))
            .filter(|[lo, hi]| {
                let y = f64::from(ground((lo.xz() + hi.xz()) * 0.5));
                hi.y > y + BODY_CLEARANCE && lo.y < y + head
            })
            .map(crate::routes::projection)
            .collect()
    }
}

impl Seat {
    /// The ground at a point of the plot or just off it, from its middle.
    fn ground(&self, site: &Site, at: DVec2) -> f32 {
        let t = (at / site.size + 0.5)
            .clamp(DVec2::ZERO, DVec2::ONE)
            .as_vec2();
        let [a, b, c, d] = self.corners;
        let near = a + (b - a) * t.x;
        near + (d + (c - d) * t.x - near) * t.y
    }
}

impl Site {
    fn model(&self) -> Option<Model> {
        let barrier = self.barrier.as_ref()?;
        Some(Model::barrier(self, barrier, &Seat::level(0.)))
    }

    /// This site as it stood before anything of it broke.
    fn mended(&self) -> Self {
        let mut whole = self.clone();
        whole.broken.clear();
        whole
    }

    /// The parts of this site that stand, by the names its kit gives them.
    pub(crate) fn standing_parts(&self) -> Vec<&'static str> {
        let sections = self.model().map(|m| m.sections).unwrap_or_default();
        let names = sections.iter().map(|s| s.name);
        names.filter(|name| !name.is_empty()).collect()
    }

    /// Break one standing part. Returns what comes down with it. Leaves
    /// that lose one of their number hang open and close no more.
    pub(crate) fn break_part(&mut self, part: &str) -> Result<Vec<String>, String> {
        let before = self.standing_parts();
        if !before.contains(&part) {
            return Err(if self.barrier.is_none() {
                "its kit names no parts to break".into()
            } else if before.is_empty() {
                "nothing of it stands any more".into()
            } else {
                format!("no standing part {part}: choose from {}", before.join(", "))
            });
        }
        self.broken.push(part.into());
        self.broken.sort();
        if !self.can_close() {
            self.set_gate_closed(false);
        }
        let after = self.standing_parts();
        Ok(before
            .into_iter()
            .filter(|name| *name != part && !after.contains(name))
            .map(str::to_owned)
            .collect())
    }

    /// Every standing part, with what would come down if it broke.
    #[cfg(feature = "viewer")]
    pub(crate) fn breakable(&self) -> Vec<(&'static str, Vec<String>)> {
        (self.standing_parts().into_iter())
            .filter_map(|part| Some((part, self.clone().break_part(part).ok()?)))
            .collect()
    }

    /// Whether every leaf of a gate still hangs.
    pub(crate) fn can_close(&self) -> bool {
        if self.broken.is_empty() {
            return self.gate();
        }
        let leaves = |site: &Site| {
            Some(
                site.model()?
                    .sections
                    .iter()
                    .filter(|s| s.part == Part::Door)
                    .count(),
            )
        };
        self.gate() && leaves(self) == leaves(&self.mended())
    }

    /// Where a damaged piece still stops a body on the ground: what stands
    /// of it and the rubble too high to walk over. None while it is whole.
    pub(crate) fn wreckage(&self) -> Option<Vec<Bounds>> {
        if self.broken.is_empty() {
            return None;
        }
        Some(self.model()?.ground_blocks(|_| 0.))
    }

    /// Check the damage of a plan against the parts its kit names.
    pub(crate) fn validate_damage(&self) -> Result<(), String> {
        if self.broken.is_empty() {
            return Ok(());
        }
        let parts = self.mended().standing_parts();
        if let Some(name) = self.broken.iter().find(|n| !parts.contains(&n.as_str())) {
            return Err(format!("no part {name} to break"));
        }
        if !self.broken.is_sorted_by(|a, b| a < b) {
            return Err("broken parts must be sorted and named once".into());
        }
        if self.gate_closed() && !self.can_close() {
            return Err("a gate off its hinges cannot be closed".into());
        }
        Ok(())
    }
}

#[test]
fn every_kit_drops_what_it_carried_and_leaves_the_way_its_rubble_says() {
    for kit in crate::barrier::kit_names() {
        let arms = [[-20, 0], [0, 0], [20, 0]];
        let pieces = crate::wall::lay(kit, None, "w", &arms, &[[10, 0]]).unwrap();
        for (id, site) in pieces {
            let across = [-9., 9.].map(|z| DVec2::new(site.center.x, z));
            let bars = |s: &Site| s.obstructs(&across, 1.);
            assert!(bars(&site), "{kit} {id}");
            for part in site.standing_parts() {
                let mut hit = site.clone();
                let dropped = hit.break_part(part).unwrap();
                hit.validate_damage().unwrap();
                match (site.piece().unwrap(), part) {
                    // The arch needs both of its sides; the far side stands.
                    (Piece::Opening, "jamb_a" | "post_a") => {
                        assert!(dropped.contains(&"leaf_a".into()) && !hit.can_close());
                        let up = hit.standing_parts();
                        assert!(up.contains(&"leaf_b") && !up.contains(&"vault"));
                        assert!(!bars(&hit), "{kit} {id} {part}");
                    }
                    (Piece::Opening, _) => assert!(!bars(&hit), "{kit} {id} {part}"),
                    // A breached panel is a way through, a fallen tower a heap.
                    // So is a timber tower without its stakes, between its posts.
                    (Piece::Panel, "wall") | (_, "stakes") => {
                        assert!(!dropped.is_empty() && !bars(&hit), "{kit} {id}");
                    }
                    _ => assert!(bars(&hit), "{kit} {id} {part}"),
                }
            }
        }
    }
}
