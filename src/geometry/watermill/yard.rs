//! Along the frontage, +X faces the wheel; +Z runs from the threshold
//! to the street. Nothing extends back into the future millrace.
use super::{END, IRON, Model, Paint, TIMBER, UP, Vec3, finish};

const BRASS: Paint = [209, 146, 60, finish::PLAIN];
const OCHRE: Paint = [181, 133, 87, finish::DIRT];

impl Model {
    pub(in crate::geometry) fn mill_yard(&mut self, t: Vec3, width: f32, depth: f32) {
        let n = UP.cross(t);
        let at = |x, y, z| n * (depth * 0.5 + z) + t * x + UP * y;
        let size = |w, h, d| t.abs() * w + UP * h + n.abs() * d;
        let half = (width * 0.5).min(3.2);
        // A shallow, worn apron below both the path and road ribbons.
        // Leave the far corner clear where traffic cuts back to the lane.
        let edge = [
            (-half, 0.),
            (-half, 0.54),
            (-half + 0.21, 0.88),
            (-half + 0.51, 1.04),
            (-half + 0.68, 1.34),
            (-1.11, 1.5),
            (1.42, 1.5),
            (half - 0.23, 1.38),
            (half + 0.13, 1.29),
            (half + 0.34, 0.90),
            (half + 0.37, 0.45),
            (half + 0.22, 0.),
        ];
        for pair in edge.array_windows::<2>() {
            let [a, b] = pair.map(|(x, z)| at(x, 0.005, z));
            self.triangle([at(0., 0.005, 0.), a, b], OCHRE);
        }
        // Broken flags at the sides; bare earth down the worn centre.
        // Facing mills can share a strip of ground. Stagger the tops
        // by shade to avoid coincident faces with different pigments.
        let pale = ([191, 164, 132, finish::ROCK], 0.009);
        let warm = ([162, 136, 106, finish::ROCK], 0.007);
        let sand = ([201, 167, 119, finish::ROCK], 0.008);
        for (x, z, w, d, (stone, h)) in [
            (-2.15_f32, 0.39, 0.46, 0.41, warm),
            (-1.6, 0.43, 0.53, 0.49, pale),
            (-1.53, 0.88, 0.52, 0.28, sand),
            (-1.04, 0.99, 0.38, 0.35, warm),
            (-0.66, 1.22, 0.27, 0.29, pale),
            (0.82, 1.14, 0.57, 0.37, pale),
            (1.36, 0.96, 0.38, 0.29, warm),
            (1.6, 0.47, 0.53, 0.53, sand),
            (1.98, 0.99, 0.73, 0.36, pale),
            (2.16, 0.51, 0.48, 0.46, warm),
            (2.58, 0.86, 0.36, 0.33, sand),
            (2.59, 0.39, 0.27, 0.42, pale),
        ] {
            if x.abs() + w * 0.5 <= half + 0.27 {
                self.block(at(x, h * 0.5, z), size(w, h, d), stone);
            }
        }
        // Even the strap heads stay below the 22 cm walking plane.
        self.block(at(0., 0.072, 0.42), size(2.48, 0.14, 0.62), TIMBER);
        for i in 0..11 {
            let x = (i - 5) as f32 * 0.23;
            let oak = if i % 3 == 1 {
                [166, 105, 61, finish::TIMBER]
            } else {
                END
            };
            self.block(at(x, 0.169, 0.411), size(0.219, 0.052, 0.66), oak);
        }
        for sign in [-1., 1.] {
            let x = 1.07 * sign;
            self.block(at(x, 0.2, 0.42), size(0.079, 0.016, 0.64), IRON);
            self.block(at(x, 0.11, 0.73), size(0.079, 0.19, 0.03), IRON);
            for z in [0.21, 0.62] {
                self.block(at(x, 0.208, z), size(0.038, 0.012, 0.038), BRASS);
            }
        }
    }

    pub(in crate::geometry) fn ear_of_wheat(&mut self, center: Vec3, n: Vec3) {
        let t = UP.cross(n);
        let teal = [44, 85, 80, finish::TIMBER];
        self.block(center, t.abs() * 0.83 + UP * 1.04 + n.abs() * 0.065, teal);
        let mid = center + n * 0.046;
        let grain = [249, 198, 95, finish::PLAIN];
        self.block(
            mid - UP * 0.075,
            t.abs() * 0.044 + UP * 0.685 + n.abs() * 0.04,
            BRASS,
        );
        for i in 0..3 {
            let joint = mid + UP * (i as f32 * 0.169 - 0.248);
            for sign in [-1., 1.] {
                let d = t * sign * (0.223 - i as f32 * 0.028) + UP * 0.19;
                self.oriented_block(
                    joint + d * 0.61,
                    d * 0.49,
                    n * 0.032,
                    d.normalize().cross(n) * 0.048,
                    grain,
                );
            }
        }
        self.block(
            mid + UP * 0.319,
            t.abs() * 0.10 + UP * 0.194 + n.abs() * 0.065,
            grain,
        );
    }
}
