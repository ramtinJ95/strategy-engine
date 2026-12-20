//! Cull immutable index spans without changing their order or uploading
//! per-frame indices. Ground and ribbons live in gaps between spans.
use glam::{DVec3, Mat4, Vec3};
use std::ops::Range;

// Don't trade a few invisible props for another draw. This threshold is
// a batching heuristic, not a visibility limit; see benchmark_visibility.
const MIN_GAP_TRIANGLES: u32 = 2048;

pub(super) struct Chunk {
    range: Range<u32>,
    center: Vec3,
    half: Vec3,
    pub has_building: bool,
}

impl Chunk {
    pub fn new(start: usize, end: usize, [lo, hi]: [DVec3; 2]) -> Self {
        Self {
            range: start as u32..end as u32,
            center: ((lo + hi) * 0.5).as_vec3(),
            // Round outward for f32 assembly corners and matrix products
            // near the +/-10 km camera limits. Never shrink a shadow caster.
            half: ((hi - lo) * 0.5).as_vec3() + Vec3::splat(0.02),
            has_building: false,
        }
    }

    #[cfg(test)]
    pub(super) fn contains(&self, point: Vec3) -> bool {
        (point - self.center).abs().cmple(self.half).all()
    }

    fn outside(&self, m: Mat4) -> bool {
        // Orthographic: w=1. Project the box's three half-axes onto
        // each clip axis. WebGPU depth is [0,1], unlike x/y in [-1,1].
        let center = m.transform_point3(self.center);
        let radius = m.x_axis.truncate().abs() * self.half.x
            + m.y_axis.truncate().abs() * self.half.y
            + m.z_axis.truncate().abs() * self.half.z;
        (center - radius).cmpgt(Vec3::ONE).any()
            || (center + radius).cmplt(Vec3::new(-1., -1., 0.)).any()
    }
}

// One run per useful gap, not one draw per building. Recoup the cost
// of splitting a draw only for a substantial run of rejected triangles.
pub(super) fn ranges(
    chunks: &[Chunk],
    count: u32,
    matrix: Mat4,
    hidden: Option<&Range<u32>>,
    // The span is in index units for static mesh pages, in instance
    // units for stands. Split both at the same triangle work threshold.
    indices_per_unit: u32,
    mut emit: impl FnMut(Range<u32>),
) {
    let mut draw = |range: Range<u32>| {
        if let Some(roof) = hidden
            && range.start < roof.end
            && roof.start < range.end
        {
            if range.start < roof.start {
                emit(range.start..roof.start);
            }
            if roof.end < range.end {
                emit(roof.end..range.end);
            }
        } else if !range.is_empty() {
            emit(range);
        }
    };
    let mut first = 0;
    let mut chunks = chunks.iter().peekable();
    while let Some(chunk) = chunks.next() {
        if !chunk.outside(matrix) {
            continue;
        }
        let mut end = chunk.range.end;
        // A rejected building already forces a split. Drop the whole
        // contiguous gap, even if the remaining props alone are cheap.
        let mut split = chunk.has_building;
        while let Some(next) =
            chunks.next_if(|next| next.range.start == end && next.outside(matrix))
        {
            end = next.range.end;
            split |= next.has_building;
        }
        // Trimming a prefix or suffix never adds a draw. In particular,
        // don't bind a small page just to draw an entirely hidden group.
        if split
            || chunk.range.start == first
            || end == count
            || (end - chunk.range.start).saturating_mul(indices_per_unit) >= 3 * MIN_GAP_TRIANGLES
        {
            draw(first..chunk.range.start);
            first = end;
        }
    }
    draw(first..count);
}

// Shells stay in spatial order. Two tails hold the hearths, then the
// furnishings. Each tail is in shell order too. Only indices move.
#[derive(Default)]
pub(super) struct Buildings {
    pub shells: Vec<Chunk>,
    pub rooms: Vec<Room>,
}

pub(super) struct Room {
    pub range: Range<u32>,
    pub shell: usize,
    pub hearth: bool,
    front: Vec3,
    reach: f32,
    rise: f32,
    sideways: f32,
}

impl Room {
    pub fn new(
        site: &crate::PlacedSite,
        shell: usize,
        hearth: bool,
        corners: impl Iterator<Item = Vec3>,
    ) -> Self {
        let (front, local) = site.jamb();
        let door = local + crate::geometry::ground(site.center, site.model.bounds[0].y as f32);
        let kit = crate::kit::kit().expect("validated building kit");
        let across = Vec3::Y.cross(front);
        // Enclose the actual pieces in jamb coordinates. Widen all three
        // distances beyond grid snapping and f32 translation at +/-10 km.
        let pad = 0.02;
        let mut reach = f32::INFINITY;
        let mut rise = 0f32;
        let mut sideways = 0f32;
        for p in corners {
            let d = door - p;
            reach = reach.min(d.dot(front) - pad);
            rise = rise.max(kit.door.head + d.y + pad);
            sideways = sideways.max(kit.door.width * 0.5 + d.dot(across).abs() + pad);
        }
        Self {
            range: 0..0,
            shell,
            hearth,
            front,
            reach,
            rise,
            sideways,
        }
    }

    // Orthographic rays point from the room to the eye or sun. To escape
    // through the opening, even the nearest point must get to the jamb
    // before rising past the head or sliding past the far post. Ignore
    // the sill and BOTH leaves at every angle. Glass writes opaque depth.
    fn exposed(&self, dir: Vec3) -> bool {
        let out = dir.dot(self.front);
        self.reach <= 0.
            || (out > 0.
                && dir.y * self.reach <= self.rise * out
                && dir.dot(Vec3::Y.cross(self.front)).abs() * self.reach <= self.sideways * out)
    }
}

pub(super) enum View {
    Eye(Vec3),
    Sun,
    #[cfg(test)]
    AllRooms,
}

impl Buildings {
    pub fn ranges(
        &self,
        chunks: &[Chunk],
        count: u32,
        matrix: Mat4,
        hidden: Option<&Range<u32>>,
        view: &View,
        mut emit: impl FnMut(Range<u32>),
    ) {
        if self.shells.is_empty() {
            return ranges(chunks, count, matrix, hidden, 1, emit);
        }
        // Merge neighbouring survivors, including across tail boundaries.
        // No per-frame mask, allocation, sorting or buffer writes.
        let mut pending = 0..0;
        let mut keep = |r: Range<u32>| {
            if r.is_empty() {
                return;
            }
            if pending.end == r.start {
                pending.end = r.end;
            } else {
                if !pending.is_empty() {
                    emit(pending.clone());
                }
                pending = r;
            }
        };
        let mut shells = self.shells.iter().peekable();
        let end = self.rooms.first().map_or(count, |room| room.range.start);
        // Existing chunk decisions still apply to the rest of the page.
        // A cutaway can split a shell; don't advance past it until both
        // sides have been visited.
        ranges(chunks, end, matrix, hidden, 1, |mut r| {
            while let Some(shell) = shells.peek() {
                if shell.range.start >= r.end {
                    break;
                }
                if shell.range.end > r.start && shell.outside(matrix) {
                    keep(r.start..shell.range.start);
                    r.start = shell.range.end;
                }
                if shell.range.end > r.end {
                    break;
                }
                shells.next();
            }
            keep(r);
        });
        for room in &self.rooms {
            let shell = &self.shells[room.shell];
            if shell.outside(matrix) {
                continue;
            }
            let visible = match view {
                View::Eye(dir) => {
                    hidden.is_some_and(|roof| shell.range.contains(&roof.start))
                        || room.exposed(*dir)
                }
                // The physical roof stays on. Bias makes the hearth at
                // the roof line significant even in an enclosed room.
                View::Sun => room.hearth || room.exposed(super::camera::SUN),
                #[cfg(test)]
                View::AllRooms => true,
            };
            if visible {
                keep(room.range.clone());
            }
        }
        if !pending.is_empty() {
            emit(pending);
        }
    }
}
