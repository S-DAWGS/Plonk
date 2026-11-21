use crate::{Document, Point};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaneAxis {
    #[default]
    XY,
    XZ,
    YZ,
}

impl PlaneAxis {
    pub const ALL: [Self; 3] = [Self::XY, Self::XZ, Self::YZ];

    pub fn label(self) -> &'static str {
        match self {
            Self::XY => "XY",
            Self::XZ => "XZ",
            Self::YZ => "YZ",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|axis| axis.label() == name)
    }

    pub fn perpendicular_axis(self) -> usize {
        match self {
            Self::XY => 2,
            Self::XZ => 1,
            Self::YZ => 0,
        }
    }

    pub fn planar_axes(self) -> [usize; 2] {
        match self {
            Self::XY => [0, 1],
            Self::XZ => [0, 2],
            Self::YZ => [1, 2],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workplane {
    name: String,
    axis: PlaneAxis,
    offset: f64,
}

impl Workplane {
    pub fn new(name: &str, axis: PlaneAxis, offset: f64) -> Result<Self, &'static str> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err("Enter a workplane name.");
        }
        if !offset.is_finite() {
            return Err("Enter a finite workplane offset in millimetres.");
        }
        Ok(Self { name, axis, offset })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn axis(&self) -> PlaneAxis {
        self.axis
    }

    pub fn offset(&self) -> f64 {
        self.offset
    }

    pub fn origin(&self) -> Point {
        let mut origin = [0.; 3];
        origin[self.axis.perpendicular_axis()] = self.offset;
        origin
    }

    pub fn normal(&self) -> Point {
        let mut normal = [0.; 3];
        normal[self.axis.perpendicular_axis()] = 1.;
        normal
    }
}

impl Document {
    pub fn workplanes(&self) -> &[Workplane] {
        &self.workplanes
    }

    pub fn add_workplane(&mut self, workplane: Workplane) -> usize {
        let id = self.workplanes.len();
        self.workplanes.push(workplane);
        id
    }

    pub fn active_workplane_index(&self) -> Option<usize> {
        self.active_workplane
    }

    pub fn active_workplane(&self) -> Option<&Workplane> {
        self.workplanes.get(self.active_workplane?)
    }

    pub fn activate_workplane(&mut self, index: Option<usize>) -> Result<(), &'static str> {
        if index.is_some_and(|index| index >= self.workplanes.len()) {
            return Err("The active workplane does not exist.");
        }
        self.active_workplane = index;
        Ok(())
    }

    pub fn replace_workplane(&mut self, index: usize, workplane: Workplane) {
        if let Some(slot) = self.workplanes.get_mut(index) {
            *slot = workplane;
        }
    }

    pub fn remove_workplane(&mut self, index: usize) {
        if index >= self.workplanes.len() {
            return;
        }
        self.workplanes.remove(index);
        self.active_workplane = match self.active_workplane {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
    }
}
