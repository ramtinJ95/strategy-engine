//! Fit the recipe's defence lines to the ground the street was given.
//! A gate in a straight line is flanked by a tower on each side, and a
//! line the world refuses (off graded ground, across a road no gate can
//! serve, or shutting a building off) is shortened from its far end, then
//! its near end, until it fits. A line that fits nowhere is left out; it
//! never fails the settlement.
use super::{RecipeWall, Street};
use crate::World;
use glam::IVec2;

#[derive(Clone)]
struct Line {
    id: String,
    points: [IVec2; 3],
    openings: Vec<IVec2>,
}

impl Line {
    fn arms(&self) -> [IVec2; 2] {
        [
            self.points[0] - self.points[1],
            self.points[2] - self.points[1],
        ]
    }

    // Pull one arm's end a metre towards the tower.
    fn shorter(&self, end: usize) -> Self {
        let mut points = self.points;
        let arm = points[end] - points[1];
        points[end] -= arm.signum();
        Self {
            id: self.id.clone(),
            points,
            openings: self.openings.clone(),
        }
    }
}

/// A straight line with one gate becomes two lines whose towers stand
/// either side of it, one shortest panel clear. The line whose tower was
/// already on that side keeps the id and the gate. Any other line, or a
/// kit whose gate or towers do not sit on whole metres, stays as it is.
fn flanked(wall: &RecipeWall, id: &str) -> Option<[Line; 2]> {
    let [start, tower, end] = wall.points.map(IVec2::from);
    let [gate] = *wall.openings else { return None };
    let gate = IVec2::from(gate);
    let axis = (end - start).signum();
    if axis.min_element().abs() + axis.max_element().abs() != 1
        || (tower - start).perp_dot(axis) != 0
        || (gate - start).perp_dot(axis) != 0
    {
        return None;
    }
    let kit = wall.kit.kit();
    let (width, size) = (kit.opening.width, kit.tower.size);
    let panel = f64::from(kit.panel.length[0]).max(4. - size * 0.5);
    let reach = width * 0.5 + panel + size * 0.5;
    if (width * 0.5).fract() != 0. || reach.fract() != 0. {
        return None;
    }
    let (half, reach) = ((width * 0.5) as i32, reach as i32);
    let side = (tower - gate).dot(axis).signum();
    if side == 0 {
        return None;
    }
    // Each far arm keeps its end, or grows to the shortest arm a tower allows.
    let shortest = (size * 0.5 + f64::from(kit.panel.length[0])).ceil() as i32;
    let far = |s: i32, given: IVec2| {
        let tower = gate + axis * s * reach;
        let out = (given - tower).dot(axis * s).max(shortest.max(4));
        tower + axis * s * out
    };
    let given = |s: i32| if s > 0 { end } else { start };
    let near = gate - axis * side * half;
    Some([side, -side].map(|s| {
        let tower = gate + axis * s * reach;
        let owner = s == side;
        Line {
            id: if owner {
                id.to_owned()
            } else {
                format!("{id}-flank")
            },
            points: [near, tower, far(s, given(s))],
            openings: if owner { vec![gate] } else { Vec::new() },
        }
    }))
}

// Lay one line in world coordinates, adding a gate wherever a road the
// gate can serve crosses it. The world refuses a line that blocks a road
// or shuts a building off.
fn lay(world: &mut World, wall: &RecipeWall, line: &Line, street: Street) -> bool {
    let kit = wall.kit.name();
    let points = line.points.map(|p| street.at(p.x, p.y).to_array());
    let mut openings: Vec<[i32; 2]> = (line.openings.iter())
        .map(|p| street.at(p.x, p.y).to_array())
        .collect();
    for at in world.wall_crossings(kit, points).unwrap_or_default() {
        if !openings.contains(&at) {
            openings.push(at);
        }
    }
    (world.wall(kit, wall.top, line.id.clone(), points, &openings)).is_ok()
}

// Shorten the far arm, a metre at a time, down to the shortest arm that
// still lays a whole panel past the tower. With `near`, then shorten the
// near arm the same way, first beside the far arm as given, then beside
// the far arm at its shortest.
fn fit(world: &mut World, wall: &RecipeWall, given: Line, street: Street, near: bool) -> bool {
    let kit = wall.kit.kit();
    let shortest = (kit.tower.size * 0.5 + f64::from(kit.panel.length[0])).ceil() as i32;
    let mut shrink = |mut line: Line, end: usize| loop {
        if lay(world, wall, &line, street) {
            return Ok(());
        }
        if line.arms()[end / 2].abs().max_element() <= shortest.max(4) {
            return Err(line);
        }
        line = line.shorter(end);
    };
    let Err(short) = shrink(given.clone(), 2) else {
        return true;
    };
    near && (shrink(given, 0).is_ok() || shrink(short, 0).is_ok())
}

impl super::Recipe {
    /// Lay each recipe wall as `watch`, `watch2`, ... in the street frame.
    pub(super) fn defences(self, world: &mut World, street: Street) {
        for (i, wall) in self.walls.iter().enumerate() {
            let id = if i == 0 {
                "watch".to_owned()
            } else {
                format!("watch{}", i + 1)
            };
            // Both towers or neither; only the far arms give way.
            if let Some(pair) = flanked(wall, &id) {
                let before = world.clone();
                if pair
                    .into_iter()
                    .all(|line| fit(world, wall, line, street, false))
                {
                    continue;
                }
                *world = before;
            }
            let line = Line {
                id,
                points: wall.points.map(IVec2::from),
                openings: wall.openings.iter().copied().map(IVec2::from).collect(),
            };
            fit(world, wall, line, street, true);
        }
    }
}
