//! Object emission: a finished LLVM module → a native object file, and the
//! entry points that hand the objects to the link.
//!
//! `object` goes from a module to a `.o` / `.obj` through the kernel's
//! `Machine`, and holds the orchestration entry points (`module_to_binary`,
//! `ir_to_binary`). The link itself — the archives, the system libraries, the
//! link line — is `axle_link`, which names no back end: `in_process_lld` lends
//! it the linker that runs in this process.

mod in_process_lld;
mod object;

pub use object::{
    ir_to_binary, module_to_binary, module_to_binary_with_cpu, module_to_binary_with_machine,
    objects_to_binary, BinaryEmitPlan, TargetCpu,
};
pub(crate) use object::{object_path, write_module, MachineSource, ObjectEmit};
