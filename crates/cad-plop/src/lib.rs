//! Plop, Plonk's own engine.
//!
//! Plop takes over jobs from Open CASCADE one piece at a time, rewritten in plain
//! Rust. Each piece must give the same answers as the code it replaces. See
//! `docs/PLOP.md` for the plan.
//!
//! Pieces so far:
//! * [`weld`]: joins triangle corners into shared vertices and checks the edges.
//! * [`engine`]: the [`Plop`] trait the UI asks for meshes, and the [`Engine`]
//!   choice made once at start.

pub mod engine;
pub mod weld;

pub use engine::{CylinderFace, Edge, EdgeKind, Engine, Facts, Plop, Shown};

/// A point in millimetres: x, y, z.
pub type Point = [f64; 3];
