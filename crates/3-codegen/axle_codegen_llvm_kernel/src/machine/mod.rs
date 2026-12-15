//! Target, optimisation, emission — from a module to a file.
//!
//! The vocabulary of machine construction, in this crate's words rather than
//! LLVM's: [`Reloc`](Reloc) names the two relocation models with a
//! linker half. Beside it the passes, the format, and the linker, driven in this
//! process so it cannot be a version other than the one the compiler was built
//! against.

pub(crate) mod cache;
pub(crate) mod emit;
pub(crate) mod features;
pub(crate) mod host;
pub(crate) mod layout;
pub(crate) mod lld;
pub(crate) mod module_target;
pub(crate) mod passes;
pub(crate) mod processors;
pub(crate) mod target;
pub(crate) mod target_cpu;
pub(crate) mod units;

pub use crate::cleanup_function_passes;
pub use cache::MachineCache;
pub use emit::{verify_and_write, BackendError, EmitFormat, EmitTimings};
pub use features::{Feature, FeatureFault, FeatureRefusal, Features};
pub use host::{
    baseline_cpu, ensure_backends_for, host_cpu, host_triple, X86_64_BASELINE_FEATURES,
};
pub use layout::AbiLayout;
pub use lld::{link as lld_link, Flavor as LldFlavor, LldError};
pub use module_target::{pin_reloc_flags, pin_to_triple, records_pic};
pub use passes::{run_pipeline, MergeFunctions, PassPipeline};
pub use processors::Processors;
pub use target::{
    build_machine, build_machine_for_key, Machine, MachineKey, OptLevel, Reloc, TargetMachineError,
    DEFAULT_RELOC, GENERIC_CPU, UNNAMED_CPU,
};
pub use target_cpu::CpuNameFault;
pub use units::{emit_units, UnitEmitError};
