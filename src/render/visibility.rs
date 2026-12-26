//! Cull immutable index spans without changing their order or uploading
//! per-frame indices. Ground and ribbons live in gaps between spans.
use glam::{DVec3, Mat4, Vec3};
use std::ops::Range;

// Don't trade a few invisible props for another draw. This threshold is
// a batching heuristic, not a visibility limit.
const MIN_GAP_TRIANGLES: u32 = 2048;

/// Axis-aligned bounding box stored as centre and half-extents.
#[derive(Clone, Copy)]
pub(super) struct Bounds {
    center: Vec3,
    half: Vec3,
}

impl Bounds {
    /// Coarse bounds covering `span` iff `chunks` tiles `span` with no gaps.
    pub(super) fn covering(chunks: &[Chunk], span: Range<u32>) -> Option<Self> {
        if chunks.is_empty() || span.is_empty() {
            return None;
        }
        if chunks[0].range.start != span.start || chunks[chunks.len() - 1].range.end != span.end {
            return None;
        }
        let mut lo = chunks[0].center - chunks[0].half;
        let mut hi = chunks[0].center + chunks[0].half;
        let mut prev_end = chunks[0].range.end;
        for c in &chunks[1..] {
            if c.range.start != prev_end {
                return None;
            }
            lo = lo.min(c.center - c.half);
            hi = hi.max(c.center + c.half);
            prev_end = c.range.end;
        }
        Some(Self {
            center: (lo + hi) * 0.5,
            half: (hi - lo) * 0.5,
        })
    }
}

/// Pre-extracted orthographic clip test: caches `abs()` of matrix columns once per pass.
#[derive(Clone, Copy)]
pub(super) struct Frustum {
    matrix: Mat4,
    abs_x: Vec3,
    abs_y: Vec3,
    abs_z: Vec3,
}

impl Frustum {
    pub(super) fn new(matrix: Mat4) -> Self {
        Self {
            matrix,
            abs_x: matrix.x_axis.truncate().abs(),
            abs_y: matrix.y_axis.truncate().abs(),
            abs_z: matrix.z_axis.truncate().abs(),
        }
    }

    #[inline]
    fn project(&self, center: Vec3, half: Vec3) -> (Vec3, Vec3) {
        let c = self.matrix.transform_point3(center);
        let r = self.abs_x * half.x + self.abs_y * half.y + self.abs_z * half.z;
        (c, r)
    }

    #[inline]
    pub(super) fn outside_box(&self, center: Vec3, half: Vec3) -> bool {
        let (c, r) = self.project(center, half);
        (c - r).cmpgt(Vec3::ONE).any() || (c + r).cmplt(Vec3::new(-1., -1., 0.)).any()
    }

    #[inline]
    pub(super) fn inside_box(&self, center: Vec3, half: Vec3) -> bool {
        let (c, r) = self.project(center, half);
        (c + r).cmple(Vec3::ONE).all() && (c - r).cmpge(Vec3::new(-1., -1., 0.)).all()
    }

    #[inline]
    pub(super) fn outside_chunk(&self, chunk: &Chunk) -> bool {
        self.outside_box(chunk.center, chunk.half)
    }

    #[inline]
    pub(super) fn outside_bounds(&self, bounds: Bounds) -> bool {
        self.outside_box(bounds.center, bounds.half)
    }

    #[inline]
    pub(super) fn inside_bounds(&self, bounds: Bounds) -> bool {
        self.inside_box(bounds.center, bounds.half)
    }
}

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
}

/// A view that also takes in what stands up to this many metres outside it.
pub(super) fn widened(view: Mat4, metres: f32) -> Mat4 {
    let [x, y, z] = [0, 1, 2].map(|i| metres * view.row(i).truncate().length());
    let deep = 1. / (1. + 2. * z);
    Mat4::from_translation(Vec3::new(0., 0., z * deep))
        * Mat4::from_scale(Vec3::new(1. / (1. + x), 1. / (1. + y), deep))
        * view
}

pub(super) fn without_roof(
    range: Range<u32>,
    hidden: Option<&Range<u32>>,
    emit: &mut impl FnMut(Range<u32>),
) {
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
    frustum: Frustum,
    hidden: Option<&Range<u32>>,
    // The span is in index units for static mesh pages, in instance
    // units for stands. Split both at the same triangle work threshold.
    indices_per_unit: u32,
    mut emit: impl FnMut(Range<u32>),
) {
    runs(chunks, 0..count, frustum, indices_per_unit, |range| {
        without_roof(range, hidden, &mut emit);
    });
}

/// The chunks before, inside and after `run`, for chunks in index order.
pub(super) fn around<'c>(chunks: &'c [Chunk], run: &Range<u32>) -> [&'c [Chunk]; 3] {
    let start = chunks.partition_point(|c| c.range.start < run.start);
    let end = chunks.partition_point(|c| c.range.start < run.end);
    [&chunks[..start], &chunks[start..end], &chunks[end..]]
}

/// Whether any chunk of `run` can be in view. Unchunked, it always can.
pub(super) fn any_in_view(
    chunks: &[Chunk],
    run: &Range<u32>,
    bounds: Option<Bounds>,
    frustum: Frustum,
) -> bool {
    if run.is_empty() {
        return false;
    }
    if let Some(bounds) = bounds {
        if frustum.outside_bounds(bounds) {
            return false;
        }
        if frustum.inside_bounds(bounds) {
            return true;
        }
    }
    let [_, inside, _] = around(chunks, run);
    inside.is_empty() || inside.iter().any(|c| !frustum.outside_chunk(c))
}

/// Visible runs of `span`, whose chunks tile it in order.
pub(super) fn runs(
    chunks: &[Chunk],
    span: Range<u32>,
    frustum: Frustum,
    indices_per_unit: u32,
    mut draw: impl FnMut(Range<u32>),
) {
    let mut first = span.start;
    let mut chunks = chunks.iter().peekable();
    while let Some(chunk) = chunks.next() {
        if !frustum.outside_chunk(chunk) {
            continue;
        }
        let mut end = chunk.range.end;
        // Offer the entire rejected gap to the building page's budget,
        // even if the neighbouring props alone wouldn't merit a split.
        let mut split = chunk.has_building;
        while let Some(next) =
            chunks.next_if(|next| next.range.start == end && frustum.outside_chunk(next))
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
        let floor = site
            .support
            .as_ref()
            .map_or(site.model.bounds[0].y, |s| s.elevation);
        let door = local + crate::geometry::ground(site.center, floor as f32);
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
            (self.front.x * 127.) as i8,
            (self.front.z * 127.) as i8,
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
    #[allow(clippy::too_many_arguments)]
    pub fn ranges(
        &self,
        chunks: &[Chunk],
        count: u32,
        bounds: Option<Bounds>,
        frustum: Frustum,
        hidden: Option<&Range<u32>>,
        view: &View,
        mut emit: impl FnMut(Range<u32>),
    ) {
        if let Some(bounds) = bounds {
            if frustum.outside_bounds(bounds) {
                return;
            }
            if self.shells.is_empty() && frustum.inside_bounds(bounds) {
                without_roof(0..count, hidden, &mut emit);
                return;
            }
        }
        if self.shells.is_empty() {
            return ranges(chunks, count, frustum, hidden, 1, emit);
        }
        let mut runs = Runs::default();
        // A shell gap can skip most of a building. Once we reach the
        // tails, require the full cell threshold. On the cut page even
        // short gaps before a restored room can compete for a split.
        // Subtract the roof last so bridging never puts it back (at most
        // one further camera draw).
        let tail = self.rooms.first().map_or(count, |room| room.range.start);
        let credit = self.candidates(chunks, count, frustum, hidden, view, |r| {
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

    fn candidates(
        &self,
        chunks: &[Chunk],
        count: u32,
        frustum: Frustum,
        hidden: Option<&Range<u32>>,
        view: &View,
        mut keep: impl FnMut(Range<u32>),
    ) -> usize {
        // Cache shell outside tests (0 = untested, 1 = inside/visible, 2 = outside)
        // on the stack so rooms never re-project their shell's AABB.
        let mut shell_state = [0u8; 1024];
        let mut shell_idx = 0usize;
        let end = self.rooms.first().map_or(count, |room| room.range.start);
        // Each credited gap separates two nonempty runs of cells or
        // uncullable geometry. Restoring detached rooms can only lengthen
        // that rejected gap, so the original walk also paid for the split.
        let (mut last, mut credit) = (0, 0);
        ranges(chunks, end, frustum, None, 1, |mut r| {
            if last != 0 && r.start - last >= 3 * MIN_GAP_TRIANGLES {
                credit += 1;
            }
            last = r.end;
            while let Some(shell) = self.shells.get(shell_idx) {
                if shell.range.start >= r.end {
                    break;
                }
                if shell.range.end > r.start {
                    let outside = if let Some(slot) = shell_state.get_mut(shell_idx) {
                        if *slot == 0 {
                            *slot = if frustum.outside_chunk(shell) { 2 } else { 1 };
                        }
                        *slot == 2
                    } else {
                        frustum.outside_chunk(shell)
                    };
                    if outside {
                        keep(r.start..shell.range.start);
                        r.start = shell.range.end;
                    }
                }
                if shell.range.end > r.end {
                    break;
                }
                shell_idx += 1;
            }
            keep(r);
        });
        if last == 0 {
            return 0;
        }
        for room in &self.rooms {
            let shell = &self.shells[room.shell];
            let outside = match shell_state.get(room.shell).copied().unwrap_or(0) {
                1 => false,
                2 => true,
                _ => frustum.outside_chunk(shell),
            };
            if outside {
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
            };
            if visible {
                keep(room.range.clone());
            }
        }
        credit
    }
}
