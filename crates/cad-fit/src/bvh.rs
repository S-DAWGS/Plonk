//! A bounding-volume tree over a part's triangles: boxes inside boxes, so a
//! distance or collision query can skip whole regions that are too far away.
use crate::geometry::Triangle;
use glam::DVec3;

/// Triangles per leaf. Small leaves mean tight boxes; four is a common choice.
const LEAF: usize = 4;

pub struct Bvh {
    nodes: Vec<Node>,
    /// Triangle numbers, grouped so each leaf's are next to each other.
    order: Vec<usize>,
}

struct Node {
    low: DVec3,
    high: DVec3,
    /// Leaf: a range of `order`. Branch: the two child nodes.
    content: Content,
}

enum Content {
    Leaf { start: usize, end: usize },
    Branch { left: usize, right: usize },
}

impl Bvh {
    pub fn new(triangles: &[Triangle]) -> Self {
        let mut bvh = Self {
            nodes: Vec::new(),
            order: (0..triangles.len()).collect(),
        };
        if !triangles.is_empty() {
            bvh.split(triangles, 0, triangles.len());
        }
        bvh
    }

    /// Build the node for `order[start..end]`, returning its index.
    fn split(&mut self, triangles: &[Triangle], start: usize, end: usize) -> usize {
        let (mut low, mut high) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        for &t in &self.order[start..end] {
            for p in triangles[t] {
                low = low.min(p);
                high = high.max(p);
            }
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            low,
            high,
            content: Content::Leaf { start, end },
        });
        if end - start <= LEAF {
            return index;
        }
        // Halve along the box's longest side, at the median triangle centre.
        let centre = |t: usize| (triangles[t][0] + triangles[t][1] + triangles[t][2]) / 3.;
        let extent = high - low;
        let axis = if extent.x >= extent.y && extent.x >= extent.z {
            0
        } else if extent.y >= extent.z {
            1
        } else {
            2
        };
        let middle = (start + end) / 2;
        self.order[start..end].select_nth_unstable_by(middle - start, |&a, &b| {
            centre(a)[axis].total_cmp(&centre(b)[axis])
        });
        let left = self.split(triangles, start, middle);
        let right = self.split(triangles, middle, end);
        self.nodes[index].content = Content::Branch { left, right };
        index
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn bounds(&self) -> Option<(DVec3, DVec3)> {
        self.nodes.first().map(|n| (n.low, n.high))
    }

    /// Every pair of triangles whose boxes come within `reach` of each other.
    pub fn pairs_near(&self, other: &Bvh, reach: f64, visit: &mut impl FnMut(usize, usize)) {
        if self.is_empty() || other.is_empty() {
            return;
        }
        let mut stack = vec![(0, 0)];
        while let Some((a, b)) = stack.pop() {
            let (na, nb) = (&self.nodes[a], &other.nodes[b]);
            if box_gap(na, nb) > reach {
                continue;
            }
            match (&na.content, &nb.content) {
                (Content::Leaf { start: s, end: e }, Content::Leaf { start: t, end: f }) => {
                    for &i in &self.order[*s..*e] {
                        for &j in &other.order[*t..*f] {
                            visit(i, j);
                        }
                    }
                }
                (Content::Branch { left, right }, Content::Leaf { .. }) => {
                    stack.extend([(*left, b), (*right, b)]);
                }
                (Content::Leaf { .. }, Content::Branch { left, right }) => {
                    stack.extend([(a, *left), (a, *right)]);
                }
                (
                    Content::Branch { left, right },
                    Content::Branch {
                        left: l2,
                        right: r2,
                    },
                ) => {
                    // Open the bigger box first; it narrows things down faster.
                    if size(na) >= size(nb) {
                        stack.extend([(*left, b), (*right, b)]);
                    } else {
                        stack.extend([(a, *l2), (a, *r2)]);
                    }
                }
            }
        }
    }

    /// The smallest value of `distance(i, j)` over triangle pairs, skipping any
    /// pair whose boxes are already further apart than the best found so far.
    /// `distance` may return 0 to stop early (the parts touch or cross).
    pub fn nearest(&self, other: &Bvh, distance: &mut impl FnMut(usize, usize) -> f64) -> f64 {
        let mut best = f64::INFINITY;
        if self.is_empty() || other.is_empty() {
            return best;
        }
        let mut stack = vec![(0, 0)];
        while let Some((a, b)) = stack.pop() {
            let (na, nb) = (&self.nodes[a], &other.nodes[b]);
            if box_gap(na, nb) >= best {
                continue;
            }
            match (&na.content, &nb.content) {
                (Content::Leaf { start: s, end: e }, Content::Leaf { start: t, end: f }) => {
                    for &i in &self.order[*s..*e] {
                        for &j in &other.order[*t..*f] {
                            best = best.min(distance(i, j));
                            if best <= 0. {
                                return 0.;
                            }
                        }
                    }
                }
                _ => {
                    let children = match (&na.content, &nb.content) {
                        (Content::Branch { left, right }, Content::Leaf { .. }) => {
                            [(*left, b), (*right, b)]
                        }
                        (Content::Leaf { .. }, Content::Branch { left, right }) => {
                            [(a, *left), (a, *right)]
                        }
                        (
                            Content::Branch { left, right },
                            Content::Branch {
                                left: l2,
                                right: r2,
                            },
                        ) => {
                            if size(na) >= size(nb) {
                                [(*left, b), (*right, b)]
                            } else {
                                [(a, *l2), (a, *r2)]
                            }
                        }
                        _ => unreachable!(),
                    };
                    // Nearer pair last, so it comes off the stack first.
                    let gap = |&(x, y): &(usize, usize)| box_gap(&self.nodes[x], &other.nodes[y]);
                    let [first, second] = children;
                    if gap(&first) <= gap(&second) {
                        stack.extend([second, first]);
                    } else {
                        stack.extend([first, second]);
                    }
                }
            }
        }
        best
    }
}

/// How far apart two boxes are (0 when they overlap).
fn box_gap(a: &Node, b: &Node) -> f64 {
    let outside = (a.low - b.high).max(b.low - a.high).max(DVec3::ZERO);
    outside.length()
}

fn size(node: &Node) -> f64 {
    (node.high - node.low).length_squared()
}
