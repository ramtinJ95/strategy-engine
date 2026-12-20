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
}

impl Chunk {
    pub fn new(start: usize, end: usize, [lo, hi]: [DVec3; 2]) -> Self {
        Self {
            range: start as u32..end as u32,
            center: ((lo + hi) * 0.5).as_vec3(),
            // Round outward for f32 assembly corners and matrix products
            // near the +/-10 km camera limits. Never shrink a shadow caster.
            half: ((hi - lo) * 0.5).as_vec3() + Vec3::splat(0.02),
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
        while let Some(next) =
            chunks.next_if(|next| next.range.start == end && next.outside(matrix))
        {
            end = next.range.end;
        }
        // Trimming a prefix or suffix never adds a draw. In particular,
        // don't bind a small page just to draw an entirely hidden group.
        if chunk.range.start == first
            || end == count
            || (end - chunk.range.start).saturating_mul(indices_per_unit) >= 3 * MIN_GAP_TRIANGLES
        {
            draw(first..chunk.range.start);
            first = end;
        }
    }
    draw(first..count);
}
