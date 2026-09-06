//! Stage 1 of binary emission: LLVM module → native object file, and the
//! entry points that compose that with the link.
//!
//! Split by step: [`plan`] names what an emit site was asked for, [`machine`]
//! turns one module into one file, [`scratch`] owns the per-build directory
//! those files land in, and [`compose`] is the module → executable entry
//! points that put the three together.

mod compose;
mod machine;
mod plan;
mod scratch;

pub use compose::{ir_to_binary, module_to_binary, module_to_binary_with_cpu};
pub use compose::{module_to_binary_with_machine, objects_to_binary};
pub(crate) use machine::write_module;
pub use plan::{BinaryEmitPlan, TargetCpu};
pub(crate) use plan::{MachineSource, ObjectEmit};
pub(crate) use scratch::object_path;
