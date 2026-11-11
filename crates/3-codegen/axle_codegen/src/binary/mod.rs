//! Binary emission: LLVM IR → object file → executable.
//!
//! Three sub-modules, one concern each:
//!
//! - `object` — LLVM module → native `.o` / `.obj` through the kernel's
//!   `Machine`, and the orchestration entry points (`module_to_binary`,
//!   `ir_to_binary`).
//! - `linker` — `.o` → executable. `lld-link` in-process for Windows targets;
//!   lld through `cc -fuse-ld=lld` for Unix targets, with an `ld.lld` alias for
//!   distros that ship only versioned binaries.
//! - `lib_lookup` — the precompiled Axle staticlibs, found by a relocatable
//!   search over dev (`target/{profile}/`) and FHS (`<prefix>/lib/axle/`)
//!   layouts. The set is that module's `ARCHIVES` table and is not restated
//!   here: a link line carrying a subset of it compiles nothing.
//! - `system_libs` — the Windows SDK and C runtime import libraries a Windows
//!   image links, and which source serves them: a sysroot, or the linker's own
//!   search.

mod lib_lookup;
mod linker;
mod object;
pub mod system_libs;

pub use linker::{LinkConfig, ENV_AXLE_DEBUG_INFO};
pub use object::{
    ir_to_binary, module_to_binary, module_to_binary_with_cpu, module_to_binary_with_machine,
    objects_to_binary, BinaryEmitPlan, TargetCpu,
};
pub(crate) use object::{object_path, write_module, MachineSource, ObjectEmit};
