//! Dimensioned roof joinery. Every strip intersects the roof it dresses and
//! belongs to that face's real support/damage/cutaway section.
use super::{Model, RoofFrame, UP, on_side};
use crate::{
    Roof,
    kit::{BuildingKit, ROOFS, RoofCraft},
};

impl Model {
    pub(super) fn roof_craft(
        &mut self,
        roof: &RoofFrame,
        kit: &BuildingKit,
        (front, landmark): (glam::Vec3, Option<crate::Landmark>),
        craft: &RoofCraft,
        rhythm: u32,
    ) {
        let RoofFrame {
            eaves,
            axis,
            width,
            depth,
            rise,
            lip,
            form,
            ends,
            ..
        } = *roof;
        let across = axis.cross(UP);
        let run = depth * 0.5;
        let half = width * 0.5;
        let peak = eaves + UP * rise;
        let hip = form == Roof::Hip;
        let ridge = if hip {
            roof.hip_ridge(kit, landmark)
        } else {
            half
        };
        let paint = craft.trim.paint();
        let courses =
            craft.courses[0] + (rhythm % u32::from(craft.courses[1] - craft.courses[0] + 1)) as u8;
        let slope_height = rise - 0.09;
        for sign in [-1., 1.] {
            let start = self.pieces.len();
            let out = across * sign;
            let slope = (out * run - UP * slope_height).normalize();
            let normal = (UP * run + out * slope_height).normalize();
            // A deep fascia sits inside the existing eave envelope.
            let edge = eaves
                + UP * (0.09 - slope_height * lip / run)
                + out * (run + (lip - 0.06) * 0.5 - 0.015);
            self.block(
                edge - UP * (craft.edge * 0.5),
                axis.abs() * (width + ends[0] + ends[1] - 0.03)
                    + UP * craft.edge
                    + out.abs() * (lip + 0.06),
                paint,
            );
            // Broad cap courses, not individually tessellated tiles. A quiet
            // domestic recipe changes their count, keeping a single family.
            for course in 0..courses {
                let f = 0.76 - f32::from(course) * 0.2;
                let length = 2. * (half - if hip { (half - ridge) * (1. - f) } else { 0. });
                let at = peak + (out * run - UP * slope_height) * f;
                self.oriented_block(
                    at,
                    axis * (length * 0.5),
                    normal * 0.035,
                    slope * (craft.edge * 0.65),
                    paint,
                );
            }
            self.mark(on_side(ROOFS, front, out), start);

            let start = self.pieces.len();
            let end = axis * sign;
            let top = peak + end * ridge;
            for side in [-1., 1.] {
                let toe = eaves
                    + end * (half + ends[usize::from(sign > 0.)] - craft.edge)
                    + across * side * (run + lip - craft.edge)
                    + UP * (0.09 - slope_height * lip / run);
                // Hip rolls and gable bargeboards share the same fitted spar.
                self.brace(
                    top,
                    toe,
                    if hip {
                        (toe - top).cross(UP).normalize()
                    } else {
                        end
                    },
                    craft.edge,
                    paint,
                );
            }
            self.mark(on_side(ROOFS, front, end), start);
        }
        self.span("ridge", |m| {
            m.block(
                peak,
                axis.abs() * (ridge * 2. + if hip { 0. } else { lip })
                    + UP * (craft.ridge * 0.6)
                    + across.abs() * craft.ridge,
                paint,
            );
        });
    }
}
