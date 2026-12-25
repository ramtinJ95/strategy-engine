//! Rain in the air: streaks drawn last in the water pass, over whatever
//! they fall in front of. Each falls as the wind leans it onto the first
//! still surface in its way, the one that also decides what the rain wets,
//! so none is ever under a roof, a deck or a crown.

/// Streaks per square of the view's own size in the hardest rain.
const DENSITY: f32 = 5000.;

/// Minimum side in metres of the square of ground the streaks repeat over.
pub(super) const MIN_SQUARE: f32 = 16.;

/// The side in metres of the square of ground the streaks repeat over, for
/// a view this wide. Mirrored by `square` in rain.wgsl.
fn square(span: f32) -> f32 {
    (span * 2.).max(MIN_SQUARE).log2().ceil().exp2()
}

/// How many streaks fall in the square, for the same number in any view.
pub(super) fn drops(rain: f32, span: f32) -> u32 {
    let views = square(span) / (span * 2.).max(MIN_SQUARE);
    (DENSITY * rain * views * views) as u32
}
