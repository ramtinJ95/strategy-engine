//! The goods door has its own lean-to. It stands on the wall section
//! independently of the loft roof, so lifting the loft keeps the posts.
use super::{Model, STONE, Site, TIMBER, painted};
use glam::Vec3;

const UP: Vec3 = Vec3::Y;

impl Site {
    // Includes both stone shoes and the outer fascia.
    pub(crate) const LOADING_REACH: f64 = 1.5;
}

impl Model {
    pub(super) fn loading_canopy(
        &mut self,
        kit: &crate::kit::BuildingKit,
        site: &Site,
        n: Vec3,
        width: f32,
        depth: f32,
    ) {
        let t = UP.cross(n);
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let oak = painted("timber", [133, 87, 54]);
        let iron = painted("plain", [61, 58, 52]);
        let span = (width - 0.4).min(5.6);
        let jamb = n * (depth * 0.5);
        let reach = Site::LOADING_REACH as f32;
        let rail = jamb + n * (reach - 0.42);
        let start = self.pieces.len();
        self.block(rail + UP * 2.48, size(span, 0.2, 0.23), TIMBER);
        self.block(jamb + UP * 2.89, size(span, 0.23, 0.25), TIMBER);
        self.mark("canopy", start);
        for (side, post) in [(-1., "post_a"), (1., "post_b")] {
            let start = self.pieces.len();
            let foot = rail + t * (side * (span * 0.5 - 0.4));
            self.block(foot + UP * 0.18, size(0.39, 0.36, 0.39), STONE);
            self.block(foot + UP * 0.37, size(0.44, 0.1, 0.44), STONE);
            self.block(foot + UP * 1.4, size(0.24, 2.1, 0.24), oak);
            for h in [0.55, 2.16] {
                self.block(foot + UP * h, size(0.27, 0.09, 0.27), iron);
            }
            let knee = foot + UP * 1.85;
            self.brace(knee, foot + UP * 2.48 - t * side * 0.68, n, 0.15, TIMBER);
            self.brace(knee, foot + UP * 2.86 - n * 1.03, t, 0.15, TIMBER);
            self.mark(post, start);
        }
        let start = self.pieces.len();
        let slope = n * (reach - 0.06) - UP * 0.49;
        let top = jamb + UP * 3.09;
        for i in 0..=6 {
            let start = top + t * (span - 0.12) * (i as f32 / 6. - 0.5) - UP * 0.13;
            self.brace(start, start + slope, t, 0.13, oak);
        }
        // One weathered plank bed across all the rafters: gaps between
        // battens must not leak rain or admit a pick ray.
        let up = slope.normalize().cross(t);
        self.oriented_block(
            top + slope * 0.5,
            t * (span * 0.5 + 0.06),
            up * 0.065,
            slope * 0.5,
            painted("timber", [133, 103, 76]),
        );
        for i in 0..=8 {
            let at = top + slope * 0.5 + t * (span * (i as f32 / 8. - 0.5));
            self.oriented_block(
                at + up * 0.08,
                t * 0.045,
                up * 0.035,
                slope * 0.49,
                painted("timber", [104, 72, 48]),
            );
        }
        self.carry(
            kit,
            site.construction
                .and_then(|c| kit.building(c.archetype).canopy_cover.as_ref()),
            (
                top + slope * 0.5 + up * 0.125,
                [t, up, slope.normalize()],
                Vec3::new(span * 0.5, 0.018, slope.length() * 0.5),
            ),
        );
        self.block(
            top + slope - UP * 0.08,
            size(span + 0.2, 0.17, 0.11),
            TIMBER,
        );
        let hem = (
            top + slope - UP * 0.27,
            [t, UP, n],
            Vec3::new(span * 0.5 + 0.08, 0.13, 0.02),
        );
        self.carry(kit, kit.canopy_trim.as_ref(), hem);
        self.mark("canopy", start);
    }
}
