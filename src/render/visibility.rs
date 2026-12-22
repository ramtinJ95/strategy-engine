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

    pub(super) fn range(&self) -> Range<u32> {
        self.range.clone()
    }

    #[cfg(test)]
    pub(super) fn contains(&self, point: Vec3) -> bool {
        (point - self.center).abs().cmple(self.half).all()
    }

    pub(super) fn outside(&self, m: Mat4) -> bool {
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

fn without_roof(range: Range<u32>, hidden: Option<&Range<u32>>, emit: &mut impl FnMut(Range<u32>)) {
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
    runs(chunks, 0..count, matrix, indices_per_unit, |range| {
        without_roof(range, hidden, &mut emit);
    });
}

/// The chunks before, inside and after `run`, for chunks in index order.
pub(super) fn around<'c>(chunks: &'c [Chunk], run: &Range<u32>) -> [&'c [Chunk]; 3] {
    let start = chunks.partition_point(|c| c.range.start < run.start);
    let end = chunks.partition_point(|c| c.range.start < run.end);
    [&chunks[..start], &chunks[start..end], &chunks[end..]]
}

/// Like [`ranges`] for a page without building shells, leaving out the
/// run `skip` that another pass draws.
pub(super) fn ranges_without(
    chunks: &[Chunk],
    count: u32,
    skip: &Range<u32>,
    matrix: Mat4,
    hidden: Option<&Range<u32>>,
    mut emit: impl FnMut(Range<u32>),
) {
    let [before, _, after] = around(chunks, skip);
    for (chunks, span) in [(before, 0..skip.start), (after, skip.end..count)] {
        runs(chunks, span, matrix, 1, |range| {
            without_roof(range, hidden, &mut emit);
        });
    }
}

/// Whether any chunk of `run` can be in view. Unchunked, it always can.
pub(super) fn any_in_view(chunks: &[Chunk], run: &Range<u32>, matrix: Mat4) -> bool {
    let [_, inside, _] = around(chunks, run);
    !run.is_empty() && (inside.is_empty() || inside.iter().any(|c| !c.outside(matrix)))
}

/// Visible runs of `span`, whose chunks tile it in order.
pub(super) fn runs(
    chunks: &[Chunk],
    span: Range<u32>,
    matrix: Mat4,
    indices_per_unit: u32,
    mut draw: impl FnMut(Range<u32>),
) {
    let mut first = span.start;
    let mut chunks = chunks.iter().peekable();
    while let Some(chunk) = chunks.next() {
        if !chunk.outside(matrix) {
            continue;
        }
        let mut end = chunk.range.end;
        // Offer the entire rejected gap to the building page's budget,
        // even if the neighbouring props alone wouldn't merit a split.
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
            || end == span.end
            || (end - chunk.range.start).saturating_mul(indices_per_unit) >= 3 * MIN_GAP_TRIANGLES
        {
            if first < chunk.range.start {
                draw(first..chunk.range.start);
            }
            first = end;
        }
    }
    if first < span.end {
        draw(first..span.end);
    }
}

// Shells stay in spatial order. Two tails hold the hearths, then the
// furnishings. Only indices move.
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
        range: Range<u32>,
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
            range,
            shell,
            hearth,
            front,
            reach,
            rise,
            sideways,
        }
    }

    // Group by door side, nearest to the jamb first. This keeps likely
    // exposures together without baking a particular sun into the page.
    // The per-frame test still uses each group's actual bounds.
    pub fn furnishing_order(&self) -> (i8, i8, u32) {
        (
            self.front.x as i8,
            self.front.z as i8,
            self.reach.max(0.).to_bits(),
        )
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
    Sun(Vec3),
    #[cfg(test)]
    AllRooms,
}

// Pool the split budget across shells and both tails. Prefix/suffix
// trims are free. Keep the largest gaps, not the first: a short run of
// rooms must not displace a whole rejected street. No frame allocations.
const EXTRA_SPLITS: usize = 2;
const MAX_GAPS: usize = 6;
const BUILDING_GAP_TRIANGLES: usize = 1024;

#[derive(Default)]
struct Runs {
    span: Range<u32>,
    gaps: arrayvec::ArrayVec<Range<u32>, MAX_GAPS>,
}

impl Runs {
    fn include(&mut self, r: Range<u32>, minimum: usize) {
        if r.is_empty() {
            return;
        }
        if self.span.is_empty() {
            self.span = r;
            return;
        }
        debug_assert!(self.span.end <= r.start);
        let gap = self.span.end..r.start;
        if gap.len() >= minimum {
            if !self.gaps.is_full() {
                self.gaps.push(gap);
            } else {
                let small = self.gaps.iter_mut().min_by_key(|r| r.len()).unwrap();
                if gap.len() > small.len() {
                    *small = gap;
                }
            }
        }
        self.span.end = r.end;
    }

    fn emit(
        mut self,
        budget: usize,
        hidden: Option<&Range<u32>>,
        mut emit: impl FnMut(Range<u32>),
    ) {
        if self.gaps.len() > budget {
            self.gaps
                .sort_unstable_by_key(|r| std::cmp::Reverse(r.len()));
            self.gaps.truncate(budget);
        }
        self.gaps.sort_unstable_by_key(|r| r.start);
        let mut start = self.span.start;
        for gap in self.gaps {
            without_roof(start..gap.start, hidden, &mut emit);
            start = gap.end;
        }
        without_roof(start..self.span.end, hidden, &mut emit);
    }
}

impl Buildings {
    pub fn ranges(
        &self,
        chunks: &[Chunk],
        count: u32,
        matrix: Mat4,
        hidden: Option<&Range<u32>>,
        view: &View,
        emit: impl FnMut(Range<u32>),
    ) {
        if self.shells.is_empty() {
            return ranges(chunks, count, matrix, hidden, 1, emit);
        }
        let mut runs = Runs::default();
        // A shell gap can skip most of a building. Once we reach the
        // tails, require the full cell threshold. On the cut page even
        // short gaps before a restored room can compete for a split.
        // Subtract the roof last so bridging never puts it back (at most
        // one further camera draw).
        let tail = self.rooms.first().map_or(count, |room| room.range.start);
        let credit = self.candidates(chunks, count, matrix, hidden, view, |r| {
            let min = if r.start < tail {
                BUILDING_GAP_TRIANGLES
            } else if hidden.is_some() {
                1
            } else {
                MIN_GAP_TRIANGLES as usize
            };
            runs.include(r, 3 * min);
        });
        runs.emit(credit + EXTRA_SPLITS, hidden, emit);
    }

    // Unmerged for the submission oracle; actual draws always use ranges.
    pub fn candidates(
        &self,
        chunks: &[Chunk],
        count: u32,
        matrix: Mat4,
        hidden: Option<&Range<u32>>,
        view: &View,
        mut keep: impl FnMut(Range<u32>),
    ) -> usize {
        let mut shells = self.shells.iter().peekable();
        let end = self.rooms.first().map_or(count, |room| room.range.start);
        // Each credited gap separates two nonempty runs of cells or
        // uncullable geometry. Restoring detached rooms can only lengthen
        // that rejected gap, so the original walk also paid for the split.
        let (mut last, mut credit) = (0, 0);
        ranges(chunks, end, matrix, None, 1, |mut r| {
            if last != 0 && r.start - last >= 3 * MIN_GAP_TRIANGLES {
                credit += 1;
            }
            last = r.end;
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
        if last == 0 {
            return 0;
        }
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
                View::Sun(dir) => room.hearth || room.exposed(*dir),
                #[cfg(test)]
                View::AllRooms => true,
            };
            if visible {
                keep(room.range.clone());
            }
        }
        credit
    }
}
