//! Binary emission: LLVM IR → object file → executable.
//!
//! Split into three sub-modules so each concern stays under ~250
//! lines and can be reasoned about independently:
//!
//! - [`object`] — LLVM Module → native `.o` / `.obj` (inkwell
//!   `TargetMachine`) + the orchestration entrypoints
//!   (`module_to_binary`, `ir_to_binary`), itself split by step:
//!   what was asked for, the module → file write, the scratch dir,
//!   and the composition with the link.
//! - [`linker`] — `.o` → executable. Selects `lld-link` for Windows
//!   targets and drives lld through `cc -fuse-ld=lld` for Unix
//!   targets, including the `ld.lld` alias dance for distros that
//!   ship only versioned binaries.
//! - [`lib_lookup`] — locate the precompiled Axle staticlibs
//!   (`libaxle_stdlib.a` / `libaxle_runtime.a` / `libaxle_tls.a`)
//!   using a relocatable
//!   search that supports both dev (`target/{profile}/`) and FHS
//!   (`<prefix>/lib/axle/`) layouts.

mod lib_lookup;
mod linker;
mod object;

pub use lib_lookup::runtime_lib_paths;
pub(crate) use lib_lookup::verify_runtime_libs_available;
pub use linker::{LinkConfig, ENV_AXLE_DEBUG_INFO};
pub use object::{
    ir_to_binary, module_to_binary, module_to_binary_with_cpu, module_to_binary_with_machine,
    objects_to_binary, BinaryEmitPlan, TargetCpu,
};
pub(crate) use object::{object_path, write_module, MachineSource, ObjectEmit};
