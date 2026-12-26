//! The one engine holder every cad-view test uses, so tests do not name
//! Open CASCADE themselves.

pub use crate::engine_setting::Kernel as TestKernel;

/// A fresh engine holder with the default engine.
pub fn kernel() -> TestKernel {
    TestKernel::default()
}
