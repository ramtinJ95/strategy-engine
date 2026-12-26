//! Fitted to the doorway before the assembly moves to its parcel.
mod yard;
use super::{
    ASHLAR, IRON, Model, OAK, Paint, STONE, Site, TIMBER, finish,
    house::{RoofFrame, on_side},
};
use crate::kit::ROOFS;
use glam::Vec3;
use std::f32::consts::PI;

const UP: Vec3 = Vec3::Y;
const END: Paint = [194, 128, 69, finish::TIMBER];

impl Site {
    /// The farthest any kit rotor reaches out from its wall: the longest
    /// axle the kit admits and its tip beyond the hub.
    pub(crate) const WHEEL_REACH: f64 = 3.31;

    /// The rotor this building's kit carries and the outward axle it
    /// turns about in the upright plot, without cloning `Site`.
    pub(crate) fn upright_rotor(&self) -> Option<(&'static crate::kit::Rotor, Vec3)> {
        self.door?;
        let archetype = self.construction?.archetype;
        let rotor = crate::kit::kit().ok()?.rotor(archetype)?;
        let axle = match rotor.mount {
            crate::kit::Mount::End => self.upright_jamb().0.cross(UP),
        };
        Some((rotor, axle))
    }

    /// The rotor this building's kit carries and the outward axle it
    /// turns about. None without a door: the walls it mounts on are only
    /// known from one, and such a plan is refused when it is placed.
    pub(crate) fn rotor(&self) -> Option<(&'static crate::kit::Rotor, Vec3)> {
        self.door?;
        let archetype = self.construction?.archetype;
        let rotor = crate::kit::kit().ok()?.rotor(archetype)?;
        let axle = match rotor.mount {
            crate::kit::Mount::End => self.jamb().0.cross(UP),
        };
        Some((rotor, axle))
    }

    pub(crate) fn wheel_end(&self) -> Option<Vec3> {
        self.rotor().map(|(_, axle)| axle)
    }
}

impl Model {
    pub(super) fn waterwheel(
        &mut self,
        out: Vec3,
        width: f32,
        depth: f32,
        wall: f32,
        kit: &crate::kit::Rotor,
    ) {
        let along = UP.cross(out);
        let r = (depth * 0.44)
            .min((wall - 0.42) * 0.5)
            .min(f32::from(kit.radius_cm) / 100.);
        // The inner rim clears the sill ends; the outermost piece is
        // the axle end (see kit::Rotor::reach).
        const TIP: f32 = crate::kit::Rotor::TIP as f32;
        let axle = f32::from(kit.axle_cm) / 100.;
        let hub = out * (width * 0.5 + axle) + UP * (r + 0.10);
        let size = |w, h, d| along.abs() * w + UP * h + out.abs() * d;
        // The bearing housing is seated with the wheel but never turns.
        let frame = self.pieces.len();
        self.block(hub - out * (axle - 0.1), size(0.61, 0.65, 0.36), ASHLAR);
        let first = self.pieces.len();
        self.block(hub, size(0.45, 0.45, 0.54), IRON);
        // From inside the wall to the tip beyond the hub.
        let length = axle + 0.12 + TIP;
        self.block(
            hub + out * (TIP - length * 0.5),
            size(0.3, 0.3, length),
            END,
        );
        let buckets = kit.paddles;
        let half_step = PI / buckets as f32;
        for i in 0..buckets {
            let (s, c) = (2. * half_step * i as f32).sin_cos();
            let radial = UP * c + along * s;
            let tangent = along * c - UP * s;
            if i % 2 == 0 {
                self.oriented_block(
                    hub + radial * (r * 0.44),
                    radial * (r * 0.44),
                    tangent * 0.071,
                    out * 0.19,
                    OAK,
                );
                self.oriented_block(
                    hub + radial * (r * 0.83) + out * 0.231,
                    radial * 0.055,
                    tangent * 0.055,
                    out * 0.038,
                    END,
                );
            }
            let half = half_step.tan() * r;
            for side in [-1., 1.] {
                let rim = hub + out * (0.192 * side);
                self.oriented_block(
                    rim + radial * (r * 0.84),
                    radial * 0.102,
                    tangent * (half * 0.91),
                    out * 0.052,
                    TIMBER,
                );
            }
            // Cant the scoops forward between the two segmented cheeks.
            self.oriented_block(
                hub + radial * (r - 0.15),
                (radial + tangent * 0.4) * 0.14,
                (tangent - radial * 0.4) * 0.036,
                out * 0.225,
                if i % 3 == 0 { END } else { OAK },
            );
        }
        self.rotors.push(super::Rotor {
            hub,
            axle: out,
            radius: r,
            dip: f32::from(kit.dip_cm) / 100.,
            rim_ratio: kit.rim_ratio,
            frame: frame..first,
            rest: hub.y,
            pieces: first..self.pieces.len(),
            race: kit.race,
        });
    }

    /// A coped ridge and braced gables, each part named by what it stands on.
    pub(super) fn dressed_gables(
        &mut self,
        frame: &RoofFrame,
        door: Vec3,
        tile: Paint,
        coping: bool,
    ) {
        let RoofFrame {
            axis,
            eaves,
            width,
            depth,
            rise,
            lip,
            ..
        } = *frame;
        let front = axis.cross(UP);
        let size = |w, h, d| axis.abs() * w + UP * h + front.abs() * d;
        let peak = eaves + UP * rise;
        let run = depth * 0.5;
        let half = width * 0.5;
        // A roof-craft recipe already supplies its ridge and rake members.
        // The vents and end trusses remain, whichever recipe dresses them.
        if coping {
            self.span("ridge", |m| {
                m.block(peak, size(width + 2. * lip + 0.1, 0.18, 0.27), tile);
            });
        }
        for sign in [-1., 1.] {
            let start = self.pieces.len();
            let n = axis * sign;
            let base = eaves + n * half;
            self.block(base - UP * 0.08, size(0.19, 0.18, depth), OAK);
            // Recessed slats under a peaked hood break up the plaster
            // on both gables, including the end away from the wheel.
            let vent = base + n * 0.065 + UP * (rise * 0.39);
            self.block(vent, size(0.13, 0.66, 0.68), TIMBER);
            for k in -2..=2 {
                self.block(
                    vent + n * 0.09 + UP * (k as f32 * 0.115),
                    size(0.11, 0.073, 0.57),
                    OAK,
                );
            }
            self.block(vent - UP * 0.33, size(0.25, 0.09, 0.84), OAK);
            for dir in [-1., 1.] {
                let end = front * dir;
                self.brace(
                    vent + end * 0.42 + UP * 0.27,
                    vent + UP * 0.48,
                    n,
                    // Proud of the 13 cm vent board it hoods.
                    0.15,
                    OAK,
                );
                self.brace(
                    base + end * (run * 0.57),
                    base + UP * (rise * 0.8),
                    n,
                    0.13,
                    TIMBER,
                );
                if coping {
                    let top = peak + n * (half + lip);
                    let toe = eaves
                        + n * (half + lip)
                        + end * (run + lip)
                        + UP * (0.09 - (rise - 0.09) * lip / run);
                    self.brace(top, toe, n, 0.165, OAK);
                }
            }
            self.mark(on_side(ROOFS, door, n), start);
        }
    }

    /// Stepped flue over the shared hearth.
    pub(super) fn flue(&mut self, frame: &RoofFrame, kit: &crate::kit::BuildingKit) {
        let RoofFrame {
            axis,
            eaves,
            depth,
            rise,
            ..
        } = *frame;
        let front = axis.cross(UP);
        let size = |w, h, d| axis.abs() * w + UP * h + front.abs() * d;
        let start = self.pieces.len();
        let flue = eaves - front * (depth * 0.5 - 0.55);
        self.block(flue + UP * (rise * 0.5), size(0.68, rise, 0.66), STONE);
        self.block(flue + UP * (rise - 0.16), size(0.82, 0.16, 0.8), ASHLAR);
        let pot = (
            flue + UP * (rise + 0.21),
            [axis, UP, front],
            Vec3::new(0.325, 0.23, 0.325),
        );
        if self.carry(kit, kit.flue_pot.as_ref(), pot) {
            self.block(flue + UP * (rise + 0.45), size(0.4, 0.04, 0.4), IRON);
        }
        self.mark("chimney", start);
    }

    /// A projecting hoist loft straddles the front slope. Its cheeks
    /// start at the tiles, so that nothing of it hangs into the room.
    pub(super) fn hoist_loft(&mut self, frame: &RoofFrame, tile: Paint, [width, hood]: [f32; 2]) {
        let RoofFrame {
            axis,
            eaves,
            depth,
            rise,
            lip,
            plaster,
            ..
        } = *frame;
        let front = axis.cross(UP);
        let size = |w, h, d| axis.abs() * w + UP * h + front.abs() * d;
        let run = depth * 0.5;
        let start = self.pieces.len();
        let face = eaves + front * (run + lip);
        let h = rise * 0.94;
        let half = width * 0.5;
        let reach = run + lip;
        self.block(
            face - front * 0.04 + UP * (h * 0.5),
            size(width, h, 0.16),
            plaster,
        );
        // Where the slope, a little under its tiles, rises to the plate.
        let slope = |y: f32| front * (run * (1. - y / rise));
        for sign in [-1., 1.] {
            let cheek = eaves + axis * (sign * half);
            let toe = -rise * lip / run - 0.05;
            self.triangle(
                [
                    cheek + slope(h + 0.05) + UP * h,
                    cheek + front * reach + UP * h,
                    cheek + front * reach + UP * toe,
                ],
                plaster,
            );
        }
        self.block(face, size(width + 0.3, 0.23, 0.39), TIMBER);
        self.block(
            face + UP * (h * 0.5),
            size(width - 0.5, h - 0.12, 0.19),
            crate::Finish::Oak.paint(),
        );
        self.block(face + UP * h, size(width + 0.21, 0.22, 0.28), TIMBER);
        let apex = face + UP * (h + hood);
        for end in [face, eaves] {
            self.triangle(
                [
                    end - axis * half + UP * h,
                    end + axis * half + UP * h,
                    end + UP * (h + hood),
                ],
                plaster,
            );
        }
        for sign in [-1., 1.] {
            let side = axis * sign;
            self.block(
                face + side * (half - 0.06) + UP * (h * 0.5),
                size(0.16, h, 0.2),
                TIMBER,
            );
            self.brace(
                face + side * (half - 0.16) + UP * 0.12,
                face + UP * (h - 0.12),
                front,
                0.14,
                TIMBER,
            );
            let lip_end = apex + front * 0.17;
            let edge = lip_end + side * (half + 0.25) - UP * (hood * (half + 0.25) / half);
            let tail = front * (reach + 0.17);
            self.quad([lip_end, edge, edge - tail, lip_end - tail], tile);
            self.brace(lip_end, edge, front, 0.14, OAK);
            self.block(
                edge - tail * 0.5 - UP * 0.06,
                size(0.12, 0.13, tail.length()),
                TIMBER,
            );
        }
        self.block(
            apex - front * (reach * 0.5 - 0.09),
            size(0.18, 0.14, reach + 0.25),
            tile,
        );
        self.block(
            face + UP * (h + 0.33) + front * 0.07,
            size(0.26, 0.25, 0.6),
            TIMBER,
        );
        let tackle = face + UP * (h + 0.19) + front * 0.3;
        self.block(tackle, size(0.23, 0.4, 0.12), IRON);
        self.block(tackle - UP * 0.85, size(0.065, 1.4, 0.065), END);
        self.block(tackle - UP * 1.6, size(0.23, 0.22, 0.15), IRON);
        self.brace(
            face + UP * (h - 0.5),
            face + UP * (h + 0.2) + front * 0.26,
            axis,
            0.18,
            OAK,
        );
        self.mark("loft", start);
    }
}
