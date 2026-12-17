//! Message templates for the driver's diagnostics, flat-re-exported so call
//! sites stay on `error::msg::FOO`.
//! * [`target_cpu`] — a `--target-cpu` value that names no processor.
//! * [`target_features`] — a `--target-features` entry the target cannot take.

mod linker;
mod target;
mod target_cpu;
mod target_features;

pub(crate) use linker::*;
pub(crate) use target::*;
pub use target_cpu::*;
pub use target_features::*;
