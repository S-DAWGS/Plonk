//! Geometry is stored in millimetres, with a right-handed, Z-up coordinate system.
mod bore;
pub use bore::{Cylinder, ThroughHole};

pub type Point = [f64; 3];

#[derive(Clone, Debug, PartialEq)]
pub enum Body {
    Box(Block),
    /// An extruded rectangle plus the features applied to it, in order.
    RectPrism {
        block: Block,
        reversed: bool,
        features: Vec<Feature>,
    },
    DrilledBox {
        block: Block,
        hole: ThroughHole,
    },
}

/// A modelling step applied to an extruded body. Positions are absolute, in mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Feature {
    /// Through-all cylindrical cut. `centre` lies on the picked face and `direction`
    /// is a unit vector into the material (the picked face's inward normal).
    Hole {
        centre: Point,
        direction: Point,
        diameter: f64,
    },
    /// Constant-radius round of the straight edge running from `start` to `end`.
    Fillet {
        start: Point,
        end: Point,
        radius: f64,
    },
}

impl Feature {
    /// Follow a block resize: a coordinate lying on a face of the old block moves with
    /// that face. A fillet on a corner edge stays on the corner; a hole started on the
    /// top face stays on the top face.
    pub fn remapped(&self, old: (Point, Point), new: (Point, Point)) -> Self {
        let follow = |p: Point| {
            let mut q = p;
            for axis in 0..3 {
                let (lo, hi) = (old.0[axis], old.0[axis] + old.1[axis]);
                if p[axis] == lo {
                    q[axis] = new.0[axis];
                } else if p[axis] == hi {
                    q[axis] = new.0[axis] + new.1[axis];
                }
            }
            q
        };
        match *self {
            Self::Hole {
                centre,
                direction,
                diameter,
            } => Self::Hole {
                centre: follow(centre),
                direction,
                diameter,
            },
            Self::Fillet { start, end, radius } => Self::Fillet {
                start: follow(start),
                end: follow(end),
                radius,
            },
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let finite = |p: &Point| p.iter().all(|v| v.is_finite());
        match self {
            Self::Hole {
                centre,
                direction,
                diameter,
            } => {
                let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
                if !finite(centre) || !finite(direction) || (length - 1.).abs() > 1e-9 {
                    return Err("Hole needs a finite centre and a unit drilling direction");
                }
                if !diameter.is_finite() || *diameter <= 0. {
                    return Err("Hole diameter must be a positive number of millimetres");
                }
            }
            Self::Fillet { start, end, radius } => {
                if !finite(start) || !finite(end) || start == end {
                    return Err("Fillet needs a straight edge with two distinct end points");
                }
                if !radius.is_finite() || *radius <= 0. {
                    return Err("Fillet radius must be a positive number of millimetres");
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    origin: Point,
    size: Point,
}

impl Body {
    pub fn new(origin: Point, size: Point) -> Result<Self, &'static str> {
        for (&start, &length) in origin.iter().zip(&size) {
            let end = start + length;
            if !start.is_finite()
                || !length.is_finite()
                || length <= 0.0
                || !end.is_finite()
                || end <= start
            {
                return Err(
                    "box requires finite coordinates and representable positive dimensions",
                );
            }
        }
        Ok(Self::Box(Block { origin, size }))
    }
    /// Extrude a closed axis-aligned rectangle from its sketch plane.
    pub fn extrude_rectangle(
        base: Point,
        width: f64,
        depth: f64,
        pull: f64,
    ) -> Result<Self, &'static str> {
        let [x, y, z] = base;
        if !pull.is_finite() || z + pull == z {
            return Err("Extrusion needs a finite, nonzero height");
        }
        let Self::Box(block) = Self::new([x, y, z.min(z + pull)], [width, depth, pull.abs()])?
        else {
            unreachable!()
        };
        Ok(Self::RectPrism {
            block,
            reversed: pull < 0.,
            features: Vec::new(),
        })
    }

    /// Features applied after the base shape (only extruded bodies carry them).
    pub fn features(&self) -> &[Feature] {
        match self {
            Self::RectPrism { features, .. } => features,
            _ => &[],
        }
    }

    /// This body without its last feature, or `None` if it has none.
    pub fn without_last_feature(&self) -> Option<Self> {
        let Self::RectPrism {
            block,
            reversed,
            features,
        } = self
        else {
            return None;
        };
        let (_, rest) = features.split_last()?;
        Some(Self::RectPrism {
            block: block.clone(),
            reversed: *reversed,
            features: rest.to_vec(),
        })
    }

    /// This body with one more feature appended. The input is unchanged.
    pub fn with_feature(&self, feature: Feature) -> Result<Self, &'static str> {
        feature.validate()?;
        let Self::RectPrism {
            block,
            reversed,
            features,
        } = self
        else {
            return Err("Holes and fillets apply to extruded bodies; draw one with Rectangle");
        };
        let mut features = features.clone();
        features.push(feature);
        Ok(Self::RectPrism {
            block: block.clone(),
            reversed: *reversed,
            features,
        })
    }

    /// Sketch plane origin and signed extrusion distance.
    pub fn extrusion(&self) -> Option<(Point, f64)> {
        let Self::RectPrism {
            block, reversed, ..
        } = self
        else {
            return None;
        };
        let mut base = block.origin;
        let h = block.size[2];
        if *reversed {
            base[2] += h;
        }
        Some((base, if *reversed { -h } else { h }))
    }

    fn block(&self) -> &Block {
        match self {
            Self::Box(block) | Self::RectPrism { block, .. } | Self::DrilledBox { block, .. } => {
                block
            }
        }
    }
    pub fn origin(&self) -> Point {
        self.block().origin
    }
    pub fn size(&self) -> Point {
        self.block().size
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BodyId(usize);

#[derive(Debug)]
enum Edit {
    Add(BodyId, Body),
    Resize(BodyId, Body, Body),
    Delete {
        id: BodyId,
        body: Body,
        next: Option<BodyId>,
    },
}

#[derive(Default, Debug)]
pub struct Document {
    bodies: Vec<Body>,
    ids: Vec<BodyId>,
    next_id: usize,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

impl Document {
    pub fn from_bodies(bodies: Vec<Body>) -> Self {
        Self {
            ids: (0..bodies.len()).map(BodyId).collect(),
            next_id: bodies.len(),
            bodies,
            ..Self::default()
        }
    }

    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }
    pub fn id_at(&self, index: usize) -> Option<BodyId> {
        self.ids.get(index).copied()
    }
    pub fn index_of(&self, id: BodyId) -> Option<usize> {
        self.ids.iter().position(|&item| item == id)
    }

    pub fn add(&mut self, body: Body) {
        let id = BodyId(self.next_id);
        self.next_id += 1;
        self.commit(Edit::Add(id, body));
    }

    pub fn resize(&mut self, id: BodyId, size: Point) -> Result<(), &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        let before = &self.bodies[index];
        let after = before.resized(size)?;
        if *before != after {
            self.commit(Edit::Resize(id, before.clone(), after));
        }
        Ok(())
    }

    /// Replace a body with an edited version as one undoable step.
    pub fn modify(&mut self, id: BodyId, after: Body) -> Result<(), &'static str> {
        let index = self.index_of(id).ok_or("body no longer exists")?;
        let before = &self.bodies[index];
        if *before != after {
            self.commit(Edit::Resize(id, before.clone(), after));
        }
        Ok(())
    }

    /// Number of edits that `undo` can revert.
    pub fn history_depth(&self) -> usize {
        self.undo.len()
    }

    pub fn delete(&mut self, id: BodyId) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        self.commit(Edit::Delete {
            id,
            body: self.bodies[index].clone(),
            next: self.id_at(index + 1),
        });
        true
    }

    fn remove(&mut self, id: BodyId) {
        let index = self.index_of(id).expect("history refers to a live body");
        self.ids.remove(index);
        self.bodies.remove(index);
    }

    fn replace(&mut self, id: BodyId, body: &Body) {
        let index = self.index_of(id).expect("history refers to a live body");
        self.bodies[index] = body.clone();
    }

    pub fn ids(&self) -> impl Iterator<Item = BodyId> + '_ {
        self.ids.iter().copied()
    }

    fn commit(&mut self, edit: Edit) {
        self.apply(&edit);
        self.undo.push(edit);
        self.redo.clear();
    }

    fn apply(&mut self, edit: &Edit) {
        match edit {
            Edit::Add(id, body) => {
                self.ids.push(*id);
                self.bodies.push(body.clone());
            }
            Edit::Resize(id, _, after) => self.replace(*id, after),
            Edit::Delete { id, .. } => self.remove(*id),
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(edit) = self.undo.pop() else {
            return false;
        };
        match &edit {
            Edit::Add(id, _) => self.remove(*id),
            Edit::Delete { id, body, next } => {
                let index = next.map_or(self.ids.len(), |next| {
                    self.index_of(next).expect("live successor")
                });
                self.ids.insert(index, *id);
                self.bodies.insert(index, body.clone());
            }
            Edit::Resize(id, before, _) => self.replace(*id, before),
        }
        self.redo.push(edit);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(edit) = self.redo.pop() else {
            return false;
        };
        self.apply(&edit);
        self.undo.push(edit);
        true
    }
}

/// Index into the face table of one evaluated body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaceId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Plane,
    Cylinder { radius: f64 },
    Other,
}

#[derive(Clone, Debug)]
pub struct Mesh {
    pub faces: Vec<Surface>,
    pub triangle_faces: Vec<FaceId>,
    pub vertices: Vec<Point>,
    /// Zero-based indices, outward counter-clockwise winding.
    pub triangles: Vec<[usize; 3]>,
}

/// Display and exchange consume this boundary independently of document history.
pub trait Tessellator {
    fn tessellate(&self, body: &Body) -> Mesh;
}
pub struct BoxKernel;
impl Tessellator for BoxKernel {
    fn tessellate(&self, body: &Body) -> Mesh {
        if let Some(cutter) = body.cutter() {
            return bore::mesh(body, cutter);
        }
        let [x, y, z] = body.origin();
        let [w, d, h] = body.size();
        let vertices = vec![
            [x, y, z],
            [x + w, y, z],
            [x + w, y + d, z],
            [x, y + d, z],
            [x, y, z + h],
            [x + w, y, z + h],
            [x + w, y + d, z + h],
            [x, y + d, z + h],
        ];
        let triangles = vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        Mesh {
            faces: vec![Surface::Plane; 6],
            triangle_faces: (0..6).flat_map(|i| [FaceId(i); 2]).collect(),
            vertices,
            triangles,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_extents_are_rejected() {
        for v in [0., -2., f64::NAN, f64::INFINITY] {
            assert!(Body::new([0.; 3], [v; 3]).is_err());
        }
        assert!(Body::new([1e300; 3], [1.; 3]).is_err());
    }

    #[test]
    fn branching_clears_redo() {
        let mut doc = Document::default();
        let body = Body::new([0.; 3], [1.; 3]).unwrap();
        doc.add(body.clone());
        assert!(doc.undo() && doc.redo() && doc.undo());
        doc.add(body);
        assert!(!doc.redo());
        assert_eq!(doc.bodies().len(), 1);
    }

    #[test]
    fn resize_and_delete_replay_by_body_id() {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        doc.add(Body::new([3.; 3], [2.; 3]).unwrap());
        let a = doc.id_at(0).unwrap();
        let b = doc.id_at(1).unwrap();
        let check = |doc: &Document, a_exists, b_size| {
            assert_eq!(doc.index_of(a).is_some(), a_exists);
            assert_eq!(doc.bodies()[doc.index_of(b).unwrap()].size(), b_size);
        };
        doc.resize(b, [4.; 3]).unwrap();
        check(&doc, true, [4.; 3]);
        assert!(doc.delete(a));
        check(&doc, false, [4.; 3]);
        assert!(doc.undo());
        check(&doc, true, [4.; 3]);
        assert_eq!(doc.id_at(0), Some(a));
        assert!(doc.undo());
        check(&doc, true, [2.; 3]);
        assert!(doc.redo());
        check(&doc, true, [4.; 3]);
        assert!(doc.redo());
        check(&doc, false, [4.; 3]);
    }

    #[test]
    fn oriented_closed_mesh_has_expected_volume() {
        use std::collections::BTreeMap;
        let mesh = BoxKernel.tessellate(&Body::new([1., 2., 3.], [2., 3., 4.]).unwrap());
        let mut edges = BTreeMap::new();
        let mut volume6 = 0.;
        for [i, j, k] in mesh.triangles {
            for (a, b) in [(i, j), (j, k), (k, i)] {
                *edges.entry((a, b)).or_insert(0usize) += 1;
            }
            let [a, b, c] = [i, j, k].map(|n| mesh.vertices[n]);
            volume6 += a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]);
        }
        assert!(edges
            .iter()
            .all(|(&(a, b), &n)| n == 1 && edges.get(&(b, a)) == Some(&1)));
        assert_eq!(volume6 / 6., 24.);
    }
}
