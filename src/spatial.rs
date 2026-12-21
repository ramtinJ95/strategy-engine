//! Immutable 2D broad phase. Leaves retain original IDs; callers own the
//! exact geometric predicate and any ordering used for tie breaks.
use glam::DVec2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bounds {
    pub min: DVec2,
    pub max: DVec2,
}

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
