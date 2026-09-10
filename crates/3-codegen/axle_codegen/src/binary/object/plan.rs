//! What an emit site was asked for: which CPU to target, where the machine
//! comes from, and everything the object → executable half needs.
//!
//! Data only — no LLVM call happens here.

use std::path::Path;

use inkwell::targets::TargetMachine;
use inkwell::OptimizationLevel;

use axle_codegen_kernel::machine::{EmitFormat, Reloc};
use axle_common::Profiler;

use crate::binary::linker::LinkConfig;
use crate::target::TargetSpec;

/// Which CPU to target when emitting object code. `Generic` favours
/// reproducibility (same bytes on any x86-64 host); `Native` switches
/// to the host CPU + features, costing portability but unlocking
/// AVX/SSE in tight loops. `Native` is only correct when the emit
/// target is the host — a cross-compile must use `Generic`, else the
/// host's instructions land in an object for a foreign target CPU
/// (`SIGILL` at runtime). Callers gate the choice accordingly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetCpu {
    #[default]
    Generic,
    Native,
}

/// Where the `TargetMachine` an emit site codegens through comes from.
///
/// An enum rather than an optional machine beside a CPU / opt / reloc trio,
/// because in each shape the other fields mean nothing: a shared machine was
/// built with its own tuning and cannot be re-aimed, and a machine built here
/// has no caller to inherit from.
pub(crate) enum MachineSource<'a> {
    /// A machine the caller already built and wants reused — the pass
    /// pipeline's, so the object is emitted for exactly the target the module
    /// was optimised for, and the machine is built once per compile.
    Shared(&'a TargetMachine),
    /// Build one for the module's own embedded triple.
    Build {
        cpu: TargetCpu,
        opt: OptimizationLevel,
        reloc: Reloc,
    },
}

/// One module → one native file: the artefact kind, the machine, and where the
/// timings go.
pub(crate) struct ObjectEmit<'a> {
    /// Object or assembly.
    pub file_type: EmitFormat,
    /// Where the machine comes from.
    pub machine: MachineSource<'a>,
    /// `None` on every path that is not a profiled build, and on every path
    /// that runs concurrently: [`Profiler`] collects through interior
    /// mutability and belongs to one thread.
    pub prof: Option<&'a Profiler>,
}

impl<'a> ObjectEmit<'a> {
    /// Emit an object file (`.o` / `.obj`) — the shape behind the linker.
    pub(crate) fn object(machine: MachineSource<'a>, prof: Option<&'a Profiler>) -> Self {
        Self {
            file_type: EmitFormat::Object,
            machine,
            prof,
        }
    }
}

/// Everything the object → executable half of emission needs, other
/// than the module and how to codegen it.
///
/// The five travel together through every entry point down into
/// [`objects_to_binary`](super::objects_to_binary), and `reloc` is the reason
/// they are grouped rather than threaded: a built `TargetMachine` exposes no
/// getter for its relocation model, yet the linker stage needs it to decide
/// `-no-pie`, so the value must arrive at both ends unchanged. Carrying them as
/// one named plan is what keeps the two ends reading the same field instead of
/// two positional arguments that can drift apart.
#[derive(Clone, Copy)]
pub struct BinaryEmitPlan<'a> {
    /// Triple, `.obj` vs `.o`, and the linker choice. Anything reading
    /// `cfg!(windows)` instead would ignore a cross-compile request.
    pub target: &'a TargetSpec,
    /// Where the linked executable lands.
    pub output: &'a Path,
    /// Project / CLI-supplied libraries and search paths.
    pub link: &'a LinkConfig,
    /// Must match the model the object was emitted with.
    pub reloc: Reloc,
    /// `None` on every path that is not a profiled build.
    pub prof: Option<&'a Profiler>,
}

#[cfg(test)]
mod tests {
    use axle_codegen_kernel::machine;

    use super::*;

    /// `TargetCpu::default()` keeps the generic CPU — an accidental
    /// flip to `Native` would silently change reproducibility for
    /// every caller of `module_to_binary` (which forwards the
    /// default).
    #[test]
    fn test_default_target_cpu_is_generic() {
        assert_eq!(TargetCpu::default(), TargetCpu::Generic);
    }

    /// The object constructor names the artefact the linker expects. A caller
    /// that has to spell `EmitFormat` itself is a caller that can spell the
    /// wrong one, and lld's complaint about the result would name neither.
    #[test]
    fn test_object_constructor_asks_for_an_object_file() {
        let object = ObjectEmit::object(
            MachineSource::Build {
                cpu: TargetCpu::Generic,
                opt: OptimizationLevel::None,
                reloc: machine::DEFAULT_RELOC,
            },
            None,
        );
        assert!(matches!(object.file_type, EmitFormat::Object));
    }
}
