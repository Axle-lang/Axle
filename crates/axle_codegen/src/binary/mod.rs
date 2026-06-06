//! Binary emission: LLVM IR → object file → executable.
//!
//! Split into three sub-modules so each concern stays under ~250
//! lines and can be reasoned about independently:
//!
//! - [`object`] — LLVM Module → native `.o` / `.obj` (inkwell
//!   `TargetMachine`) + the orchestration entrypoints
//!   (`module_to_binary`, `ir_to_binary`).
//! - [`linker`] — `.o` → executable. Selects `lld-link` for Windows
//!   targets and drives lld through `cc -fuse-ld=lld` for Unix
//!   targets, including the `ld.lld` alias dance for distros that
//!   ship only versioned binaries.
//! - [`lib_lookup`] — locate the precompiled Axle staticlibs
//!   (`libaxle_stdlib.a` / `libaxle_runtime.a`) using a relocatable
//!   search that supports both dev (`target/{profile}/`) and FHS
//!   (`<prefix>/lib/axle/`) layouts.

mod lib_lookup;
mod linker;
mod object;

pub(crate) use lib_lookup::verify_runtime_libs_available;
pub use linker::LinkConfig;
pub(crate) use object::write_module_to_file;
pub use object::{
    ir_to_binary, module_to_binary, module_to_binary_with_cpu, module_to_binary_with_machine,
    TargetCpu,
};
