//! The tunables one lowering run is given: which optional mechanisms are on,
//! the target, the opt level, and the share of the program this module emits.
//!
//! Entry: built by the driver from its `Compiler` configuration. Exit: moved
//! into `ProgramCodegen::new_with_opts` and read for the whole run.

use axle_common::target::Target;

use crate::opt_level::OptLevel;
use crate::units::UnitPlan;

/// Codegen tunables threaded into `ProgramCodegen`. The default emits the
/// plain whole-program build, with every optional mechanism off.
#[derive(Debug, Default, Clone)]
pub struct CodegenOptions {
    /// Gives every user function except `main` and native declarations internal
    /// linkage. The stdlib bitcode build leaves it off so post-link resolution
    /// can bind user calls to stdlib bodies.
    pub internal_linkage_default: bool,
    /// `"target-cpu"` string attribute stamped on every fn. The driver always
    /// resolves one, the portable baseline when host tuning is refused, at every
    /// optimisation level; `None` only for a hand-built options value.
    pub target_cpu: Option<String>,
    /// `"target-features"` string attribute. Paired with `target_cpu`.
    pub target_features: Option<String>,
    /// What the emitted code can execute, resolved by the driver from the CPU /
    /// feature pair stamped on every function (the answer sema plans against).
    /// A lowering choosing between an inline instruction and a runtime-dispatched
    /// kernel reads it. The default claims nothing, so the dispatched path stays.
    pub simd: axle_common::SimdCapabilities,
    /// The requested optimisation level, gating transforms whose payoff depends
    /// on the LLVM pipeline (the loop-invariant divisor magic-multiply wins
    /// only once LICM hoists its prep, see
    /// [`OptLevel::wants_runtime_div_magic`]). Defaults to `O0`, where those
    /// stay off.
    pub opt_level: OptLevel,
    /// True when it is safe to call the `axle_sdiv_magic` linkonce native-IR leaf
    /// (the loop-invariant divisor magic-multiply). Both conditions are needed:
    /// - **host target**: `import_native_ir` folds the leaf only on a host
    ///   target; a cross target would pull the monolithic `libaxle_runtime.a`
    ///   object and clash with the folded `runtime.bc`.
    /// - **not Win64**: the leaf returns `{ i64, i64 }`, which SysV and AAPCS
    ///   return in two GP registers as codegen's IR type does, while the x86-64
    ///   Windows C ABI returns it via a hidden `sret` pointer, so the leaf and
    ///   the call would disagree. Codegen has no `sret` path.
    ///
    /// Defaults to `false`.
    pub runtime_div_magic_ok: bool,
    /// Whether a call may name the runtime's vector math kernels; see
    /// [`VectorKernels`].
    pub vector_kernels: VectorKernels,
    /// The target this module is emitted for, when the caller resolved one.
    /// `ProgramCodegen::new_with_opts` pins the triple and data layout from it
    /// **before** any IR exists: LLVM bakes the ABI alignment into each load and
    /// store at creation, so a layout installed later leaves earlier
    /// instructions with the previous alignment.
    ///
    /// `None` means the host.
    pub target: Option<Target>,
    /// Which function bodies this module emits, and where the module-scope state
    /// the whole binary shares lives. Defaults to the whole program in one module
    /// with private state, the shape of every emit path but a split binary build.
    pub unit: UnitPlan,
    /// Emits the profiler's entry / exit hooks into every function this module
    /// lowers; off leaves the IR free of any profiling code.
    pub profile: bool,
    /// Whether an array release states the byte size it gives back.
    pub freed_size: ReleaseSize,
}

/// Whether the runtime's vector math kernels are folded into this module.
///
/// A call names a kernel only when its body will be in the module: a kernel
/// left as a declaration is a call into the runtime archive.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum VectorKernels {
    /// No call names a kernel.
    #[default]
    Absent,
    /// The compiler folds in the kernels this module names.
    Folded,
}

/// Whether an array release computes and passes the byte size it gives back.
///
/// The runtime release routes by its own mapping record and ignores the size;
/// only the `--alloc-stats` stand-in reads it. Any other build would pay a
/// shift, an add and a header load per release for a number nothing reads, so
/// the size is stated only when a reader exists.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseSize {
    /// The release passes a constant zero; the signature is unchanged.
    #[default]
    Unreported,
    /// The release recomputes the allocation's byte size from the header.
    Reported,
}
