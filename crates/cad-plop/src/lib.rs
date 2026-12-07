//! Plop, Plonk's own engine.
//!
//! Plop takes over jobs from Open CASCADE one piece at a time, rewritten in plain
//! Rust. Each piece must give the same answers as the code it replaces. See
//! `docs/PLOP.md` for the plan.
//!
//! Pieces so far:
//! * [`weld`]: joins triangle corners into shared vertices and checks the edges.

pub mod weld;

/// A point in millimetres: x, y, z.
pub type Point = [f64; 3];
