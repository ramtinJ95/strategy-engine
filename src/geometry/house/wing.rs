//! A wing behind a building's body: a lower joined range under its own
//! gable. It reuses the body's kit: its side bays, plaster, frame timber
//! and shared window parts.
use super::{Facade, Panel, RoofFrame, THICKNESS, UP, WingFrame};
use crate::geometry::{Model, Paint};
use crate::kit::BuildingKit;

impl Model {
    pub(super) fn wing_floor(&mut self, f: &WingFrame, kit: &BuildingKit) {
        let size = |across: f32, height: f32, along: f32| {
            f.side.abs() * across + UP * height + f.back.abs() * along
        };
        self.block(
            f.center + UP * 0.07,
            size(f.width + 0.09, 0.14, f.depth + 0.09),
            kit.foundation.paint(),
        );
        self.block(
            f.center + UP * 0.16,
            size(f.width - 0.02, 0.04, f.depth - 0.02),
            kit.floor.paint(),
        );
    }

    /// The end wall and both side walls; the body closes the fourth.
    pub(super) fn wing_walls(&mut self, f: &WingFrame, kit: &BuildingKit, plaster: Paint) {
        for n in [f.back, f.side, -f.side] {
            let (length, across) = if n == f.back {
                (f.width, f.depth)
            } else {
                (f.depth, f.width)
            };
            let line = f.center + n * (across * 0.5) - n * (THICKNESS * 0.5);
            self.facade(
                line,
                n,
                length,
                f.wall,
                Facade {
                    kit,
                    fitted: true,
                    plaster,
                    center: Panel::Bay(f.bay),
                    flanks: f.bay,
                },
            );
        }
    }

    /// A gable whose ridge runs away from the body. The body's landmark
    /// stays on the body's roof.
    pub(super) fn wing_roof(
        &mut self,
        f: &WingFrame,
        kit: &BuildingKit,
        body: &crate::Site,
        plaster: Paint,
        tile: Paint,
    ) {
        // Keep the inner gable a centimetre off the body's wall.
        let frame = RoofFrame {
            eaves: f.center + f.back * 0.005 + UP * f.wall,
            axis: f.back,
            width: f.depth - 0.01,
            depth: f.width,
            rise: f.rise,
            plaster,
            fitted: true,
            lip: f.lip,
        };
        let mut bare = body.clone();
        bare.landmark = None;
        self.roof(&frame, kit, &bare, tile);
    }
}
