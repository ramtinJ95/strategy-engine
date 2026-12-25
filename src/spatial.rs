//! Plan geometry: upright boxes, the same boxes turned with a plot or a
//! deck, and an immutable 2D broad phase. Leaves retain original IDs; callers
//! own the exact geometric predicate and any ordering used for tie breaks.
use glam::{DVec2, DVec3, Vec3Swizzles};

#[derive(Clone, Copy, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
pub(crate) struct Bounds {
    pub min: DVec2,
    pub max: DVec2,
}

crate::state::state!(plain Bounds);
crate::fingerprint::record!(Bounds: min, max);

impl Bounds {
    pub fn segment(a: DVec2, b: DVec2) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }
    pub fn contains(self, point: DVec2) -> bool {
        point.cmpge(self.min).all() && point.cmple(self.max).all()
    }
    pub fn overlaps(self, other: Self) -> bool {
        self.min.cmple(other.max).all() && self.max.cmpge(other.min).all()
    }
    pub(crate) fn expanded(self, margin: f64) -> Self {
        Self {
            min: self.min - margin,
            max: self.max + margin,
        }
    }
    pub(crate) fn crowds(self, other: Self) -> bool {
        self.min.cmplt(other.max).all() && other.min.cmplt(self.max).all()
    }
    // Clip a segment to the open interior. Touching a padded edge is legal:
    // that's precisely where a detour follows the side of a building.
    pub(crate) fn cuts(&self, a: DVec2, b: DVec2) -> bool {
        self.clip(a, b).is_some()
    }
    pub(crate) fn corners(&self) -> [DVec2; 4] {
        [
            self.min,
            DVec2::new(self.max.x, self.min.y),
            self.max,
            DVec2::new(self.min.x, self.max.y),
        ]
    }
    /// The parameters along `a` to `b` strictly inside the box. A segment
    /// running along an edge stays outside.
    pub fn clip(self, a: DVec2, b: DVec2) -> Option<[f64; 2]> {
        let mut span = [0., 1.];
        for axis in 0..2 {
            if a[axis] == b[axis] {
                if a[axis] <= self.min[axis] || a[axis] >= self.max[axis] {
                    return None;
                }
                continue;
            }
            span = slab(span, a[axis], b[axis], self.min[axis], self.max[axis]);
        }
        (span[0] < span[1]).then_some(span)
    }
}

/// The plan of a box from its lowest to its highest corner.
pub(crate) fn projection([lo, hi]: [DVec3; 2]) -> Bounds {
    Bounds {
        min: lo.xz(),
        max: hi.xz(),
    }
}

/// Narrows `span`, parameters along a segment whose ends sit at `u` and `v`
/// on one axis, to where it lies between `lo` and `hi` there. The ends must
/// differ on that axis.
pub(crate) fn slab([t0, t1]: [f64; 2], u: f64, v: f64, lo: f64, hi: f64) -> [f64; 2] {
    let [x, y] = [lo, hi].map(|e| (e - u) / (v - u));
    [t0.max(x.min(y)), t1.min(x.max(y))]
}

/// A plan turned about a pivot. Local points keep world units and the
/// pivot, so anything worked out for an upright plan holds in here as is,
/// and an upright frame changes no bit of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Frame {
    pivot: DVec2,
    along: DVec2,
}

impl Frame {
    pub const UPRIGHT: Self = Self {
        pivot: DVec2::ZERO,
        along: DVec2::X,
    };

    pub fn new(pivot: DVec2, along: DVec2) -> Self {
        if along == DVec2::X {
            return Self::UPRIGHT;
        }
        Self { pivot, along }
    }

    /// Turn a direction with the frame.
    pub fn turn(self, v: DVec2) -> DVec2 {
        self.along.rotate(v)
    }

    /// Read a direction in the frame.
    pub fn unturn(self, v: DVec2) -> DVec2 {
        DVec2::new(v.dot(self.along), self.along.perp_dot(v))
    }

    pub fn world(self, p: DVec2) -> DVec2 {
        self.pivot + self.turn(p - self.pivot)
    }

    pub fn local(self, p: DVec2) -> DVec2 {
        self.pivot + self.unturn(p - self.pivot)
    }
}

/// The one oriented rectangle: what a plot at any angle, its setback, yard,
/// steps and doorstep, or a deck covers on the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rect {
    pub frame: Frame,
    pub local: Bounds,
}

crate::state::state!(Frame { kept: pivot, along; });
crate::state::state!(Rect { kept: frame, local; });

impl From<Bounds> for Rect {
    fn from(local: Bounds) -> Self {
        Self {
            frame: Frame::UPRIGHT,
            local,
        }
    }
}

impl Rect {
    /// Rounding between two frames may not turn a shared edge into a clash.
    const TOUCH: f64 = 1e-9;

    /// The ground within `half` to either side of a line.
    pub fn strip(a: DVec2, b: DVec2, half: f64) -> Self {
        if a.x == b.x || a.y == b.y {
            let side = (b - a).normalize_or_zero().perp() * half;
            let mut area = Bounds::segment(a - side, b - side);
            let other = Bounds::segment(a + side, b + side);
            area.min = area.min.min(other.min);
            area.max = area.max.max(other.max);
            return area.into();
        }
        Self {
            frame: Frame::new(a, (b - a).normalize()),
            local: Bounds {
                min: a - DVec2::Y * half,
                max: a + DVec2::new(a.distance(b), half),
            },
        }
    }

    pub fn expanded(self, margin: f64) -> Self {
        Self {
            local: self.local.expanded(margin),
            ..self
        }
    }

    pub fn corners(&self) -> [DVec2; 4] {
        self.local.corners().map(|c| self.frame.world(c))
    }

    pub fn center(self) -> DVec2 {
        self.frame.world(self.local.min.midpoint(self.local.max))
    }

    pub fn size(self) -> DVec2 {
        self.local.max - self.local.min
    }

    /// The upright box around it.
    pub fn bounds(self) -> Bounds {
        self.seen_from(Frame::UPRIGHT)
    }

    fn seen_from(self, frame: Frame) -> Bounds {
        if self.frame == frame {
            return self.local;
        }
        let [a, b, c, d] = self.corners().map(|p| frame.local(p));
        Bounds {
            min: a.min(b).min(c).min(d),
            max: a.max(b).max(c).max(d),
        }
    }

    pub fn contains(self, p: DVec2) -> bool {
        self.local.contains(self.frame.local(p))
    }

    pub fn cuts(&self, a: DVec2, b: DVec2) -> bool {
        self.local.cuts(self.frame.local(a), self.frame.local(b))
    }

    /// Whether the two share any ground, an edge included.
    pub fn overlaps(self, other: impl Into<Self>) -> bool {
        let other = other.into();
        self.local.overlaps(other.seen_from(self.frame))
            && (self.frame == other.frame || other.local.overlaps(self.seen_from(other.frame)))
    }

    /// Whether they share more than an edge.
    pub fn crowds(self, other: impl Into<Self>) -> bool {
        let other = other.into();
        if self.frame == other.frame {
            return self.local.crowds(other.local);
        }
        let slim = self.expanded(-Self::TOUCH);
        slim.local.crowds(other.seen_from(self.frame))
            && other.local.crowds(slim.seen_from(other.frame))
    }
}

#[derive(Debug)]
enum Node {
    Leaf(usize),
    Branch { bounds: Bounds, end: usize },
}

#[derive(Debug, Default)]
pub(crate) struct Index(Vec<Node>);

impl Index {
    // Full binary tree, plus the temporary permutation of leaf IDs.
    pub(crate) fn build_bytes(leaves: usize) -> usize {
        Self::node_count(leaves) * size_of::<Node>() + leaves * size_of::<usize>()
    }

    fn node_count(leaves: usize) -> usize {
        (2 * leaves).saturating_sub(1)
    }

    pub fn new(bounds: &[Bounds]) -> Self {
        let mut tree = Self(Vec::with_capacity(Self::node_count(bounds.len())));
        if !bounds.is_empty() {
            tree.build(bounds, &mut (0..bounds.len()).collect::<Vec<_>>());
        }
        tree
    }

    fn build(&mut self, boxes: &[Bounds], ids: &mut [usize]) {
        if ids.len() == 1 {
            self.0.push(Node::Leaf(ids[0]));
            return;
        }
        let mut bounds = boxes[ids[0]];
        for &id in &ids[1..] {
            bounds.min = bounds.min.min(boxes[id].min);
            bounds.max = bounds.max.max(boxes[id].max);
        }
        let extent = bounds.max - bounds.min;
        let axis = usize::from(extent.y > extent.x);
        let mid = ids.len() / 2;
        let center = |&i: &usize| boxes[i].min[axis] + boxes[i].max[axis];
        ids.select_nth_unstable_by(mid, |a, b| center(a).total_cmp(&center(b)));
        let node = self.0.len();
        self.0.push(Node::Branch { bounds, end: 0 });
        let (left, right) = ids.split_at_mut(mid);
        self.build(boxes, left);
        self.build(boxes, right);
        self.0[node] = Node::Branch {
            bounds,
            end: self.0.len(),
        };
    }

    pub fn candidates(&self, area: Bounds) -> impl Iterator<Item = usize> {
        let mut i = 0;
        std::iter::from_fn(move || {
            while let Some(node) = self.0.get(i) {
                i += 1;
                match *node {
                    Node::Leaf(id) => return Some(id),
                    Node::Branch { bounds, end } if !area.overlaps(bounds) => i = end,
                    _ => {}
                }
            }
            None
        })
    }
}
