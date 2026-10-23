//! Code generator that consumes [`HirProgram`] directly.
//!
//! Three passes — declare LLVM struct types for every user type
//! ([`decl_types`]), declare every `HirFunction`'s signature, then emit each
//! body through the exhaustive expression / statement dispatchers. Runtime
//! symbols are declared lazily on first use ([`runtime`], [`builtins`]). The
//! carrier types (`ProgramCodegen`, `EmitState`, `EmitFnCtx`, side tables) live
//! in [`ctx`] and are re-exported so sub-modules can `use super::Foo`.
//!
//! [`compile_hir_to_module`] is the entry point; it returns once the module is
//! populated with a frozen function table and verified IR. Every lowerer reads
//! the facts sema stamped and re-derives no shape decision, and the expression
//! and statement dispatchers are exhaustive, so a new HIR variant stops the
//! build until it is handled.
//!
//! # `lower_*` vs `emit_*`
//!
//! **`lower_*`** is HIR → LLVM value (returns `Value` / `Function` / another
//! kernel handle the caller threads on); the per-`HirStmtKind` handlers
//! (`lower_if`, `lower_return`) are also `lower_*` for dispatcher consistency
//! even though they return `()`. **`emit_*`** is a pure side-effect on the
//! builder (unit or `Result<(), CodegenError>`). A `fn emit_*` returning a
//! value is a rename candidate.

// The public surface of `axle_codegen::hir_codegen` is the
// `compile_hir_to_module*` functions below; downstream crates drive codegen
// through `Compiler` in the crate root.
pub(crate) mod aggregates;
pub(crate) mod alloc;
pub(crate) mod assignment;
pub(crate) mod builtins;
pub(crate) mod closures;
pub(crate) mod concurrency;
mod ctx;
pub(crate) mod exceptions;
pub(crate) mod exit;
pub(crate) mod expr;
pub(crate) mod functions;
pub(crate) mod loops;
pub(crate) mod mem;
pub(crate) mod ops;
pub(crate) mod optimization;
pub(crate) mod read;
pub(crate) mod runtime;
pub(crate) mod state;
pub(crate) mod stmt;
pub(crate) mod types;
pub(crate) mod vector_builtins;

// Flat re-exports: call sites name these at `hir_codegen::<name>`. A submodule
// with no such reader (`expr::calls`, `alloc::stack`) keeps its one address.
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount};
pub(crate) use expr::{dispatcher as dispatch_expr, numeric};
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
pub(crate) use stmt::dispatcher as dispatch_stmt;

// Readers name the families under `types/`, `state/` and `exit/` by their own
// role (`array_storage`, `nullable`, `slot`), so the grouping costs them nothing.
pub(crate) use exit::termination;
pub(crate) use state::{shared_state, slot, spill};
pub(crate) use types::{array_storage, decl_types, nullable};

// Carrier and side-table types are re-exported so sub-modules write
// `use super::ProgramCodegen` and a reorganised `ctx/` costs no call site.
pub(crate) use ctx::{
    ArenaGlobals, ArithCacheKey, Cleanup, EmitFnCtx, HeapPtrSlot, LoopContext, ProgramCodegen,
};

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::HirProgram;

use axle_codegen_kernel::ir::Context;
use axle_codegen_kernel::module::Module;

use crate::config::OptLevel;
use crate::error::CodegenError;
use crate::units::UnitPlan;

/// Codegen tunables threaded into [`ProgramCodegen`]. The default emits the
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
    /// on the LLVM pipeline (the loop-invariant divisor magic-multiply wins only
    /// once LICM hoists its prep, see `OptLevel::wants_runtime_div_magic`).
    /// Defaults to `O0`, where those stay off.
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
    /// The target this module is emitted for, when the caller resolved one.
    /// `ProgramCodegen::new_with_opts` pins the triple and data layout from it
    /// **before** any IR exists: LLVM bakes the ABI alignment into each load and
    /// store at creation, so a layout installed later leaves earlier
    /// instructions with the previous alignment.
    ///
    /// `None` means the host.
    pub target: Option<crate::TargetSpec>,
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

/// Compile an HIR program into a fresh LLVM module (empty stdlib metadata).
///
/// The caller owns the [`Context`] so multiple modules can share one.
pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

/// [`compile_hir_to_module`] with explicit stdlib metadata, through which the
/// [`crate::abi_resolver::AbiResolver`] routes internal roles
/// (`internal_functions`).
pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta_and_opts(
        hir,
        context,
        module_name,
        meta,
        CodegenOptions::default(),
    )
}

/// The most general entry point: also takes [`CodegenOptions`].
pub fn compile_hir_to_module_with_meta_and_opts<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
    opts: CodegenOptions,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = ProgramCodegen::new_with_opts(context, module_name, meta.clone(), hir, opts)
        .map_err(|e| vec![e])?;
    cg.compile(hir)?;
    Ok(cg.into_module())
}

/// Fixtures shared by the codegen unit-test modules, so the per-construct modules
/// (`expr`, `ops`, `stmt`, `builtins`, …) share one `HirFunction` builder.
#[cfg(test)]
pub(crate) mod test_support {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirStmt, HirType};

    /// A free `HirFunction` named `name` returning `ret` with `stmts` as its body;
    /// analysis-phase fields keep their defaults.
    pub(crate) fn fn_from_stmts(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: name.into(),
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::HirProgram;

    use super::*;

    #[test]
    fn compile_empty_program_produces_empty_module() {
        let context = Context::new();
        let hir = HirProgram::new();
        let module = compile_hir_to_module(&hir, &context, "empty").expect("must compile");
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        assert!(module.first_function().is_none());
    }
}
