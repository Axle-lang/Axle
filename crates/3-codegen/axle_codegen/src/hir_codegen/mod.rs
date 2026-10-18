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
//! the facts sema stamped and re-derives no shape decision (CONV-001), and the
//! expression / statement dispatchers are exhaustive, so a new HIR variant
//! stops the build until it is handled (CONV-003).
//!
//! # `lower_*` vs `emit_*`
//!
//! **`lower_*`** is HIR → LLVM value (returns `Value` / `Function` / another
//! kernel handle the caller threads on); the per-`HirStmtKind` handlers
//! (`lower_if`, `lower_return`) are also `lower_*` for dispatcher consistency
//! even though they return `()`. **`emit_*`** is a pure side-effect on the
//! builder (unit or `Result<(), CodegenError>`). A `fn emit_*` returning a
//! value is a rename candidate.

// Every sub-module is crate-internal: the public surface of
// `axle_codegen::hir_codegen` is the `compile_hir_to_module*`
// free functions re-exported below. Down-stream crates that need
// to drive codegen go through `Compiler` in the crate root.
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

// Flat re-exports: call sites name these at `hir_codegen::<name>`, and every name
// kept has a reader — so this block needs no `#[allow(unused_imports)]`. A
// submodule with no such reader (`expr::calls`, `alloc::stack`) keeps one address.
pub(crate) use alloc::{free as free_stmt, heap as allocation, refcount};
pub(crate) use expr::{dispatcher as dispatch_expr, numeric};
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
pub(crate) use stmt::dispatcher as dispatch_stmt;

// The same trade for the families that moved under `types/`, `state/` and
// `exit/`: a reader that names a module by its own role (`array_storage`,
// `nullable`, `slot`) keeps that address, so the grouping costs it nothing.
pub(crate) use exit::termination;
pub(crate) use state::{shared_state, slot, spill};
pub(crate) use types::{array_storage, decl_types, nullable};

// Carrier / side-table types are re-exported at `hir_codegen::*` so sub-modules
// write `use super::ProgramCodegen` instead of `use super::ctx::ProgramCodegen`:
// reorganising `ctx/` then costs zero call-site churn.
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

/// Codegen tunables threaded into [`ProgramCodegen`]. Defaults
/// reproduce the pre-knob behaviour byte-for-byte.
#[derive(Debug, Default, Clone)]
pub struct CodegenOptions {
    pub internal_linkage_default: bool,
    /// `"target-cpu"` string attribute stamped on every fn. The driver always
    /// resolves one, the portable baseline when host tuning is refused, at every
    /// optimisation level; `None` only for a hand-built options value.
    pub target_cpu: Option<String>,
    /// `"target-features"` string attribute. Paired with `target_cpu`.
    pub target_features: Option<String>,
    /// What the code this module emits can execute, resolved by the driver from
    /// the very CPU/feature pair stamped on every function (the answer sema
    /// plans against). Read where a lowering has a choice between an inline
    /// instruction and a runtime-dispatched kernel: a target that already has
    /// the instruction needs no dispatch. The default claims nothing, so a
    /// hand-built options value keeps the dispatched path.
    pub simd: axle_common::SimdCapabilities,
    /// The requested optimisation level, propagated so IR emission can
    /// gate transforms whose payoff depends on the LLVM pass pipeline
    /// (e.g. the loop-invariant divisor magic-multiply, which only wins
    /// once LICM hoists its prep — see `OptLevel::wants_runtime_div_magic`).
    /// Defaults to `O0`, so those transforms stay off unless explicitly
    /// enabled.
    pub opt_level: OptLevel,
    /// True when it is safe to emit a call to the `axle_sdiv_magic` linkonce
    /// native-IR leaf (the loop-invariant divisor magic-multiply). Two
    /// conditions, both required:
    /// - **host target** — `import_native_ir` folds the leaf only on a host
    ///   target; a cross target would leave the call to pull the monolithic
    ///   `libaxle_runtime.a` object and clash with the folded `runtime.bc`.
    /// - **not Win64** — the leaf returns `{ i64, i64 }`, which SysV (Linux)
    ///   and AAPCS (AArch64) return in two GP registers, matching codegen's IR
    ///   return type; the x86-64 Windows C ABI returns a 16-byte struct via a
    ///   hidden `sret` pointer, so `rustc`'s leaf definition and codegen's
    ///   `{i64,i64}` call would disagree — a miscompile. Codegen has no `sret`
    ///   path, so the magic is confined to the register-pair-return targets.
    ///
    /// Defaults to `false`, so a caller that does not set it keeps those calls
    /// off.
    pub runtime_div_magic_ok: bool,
    /// The target this module is being emitted for, when the caller resolved
    /// one. `ProgramCodegen::new_with_opts` pins the module's triple and data
    /// layout from it **before** any IR exists, which is the only moment that
    /// choice can be made: LLVM bakes the ABI alignment into each load / store
    /// at instruction-creation time, so a layout installed afterwards leaves
    /// every already-emitted instruction carrying the earlier one's alignment.
    ///
    /// `None` means the host — the right answer for a native build and for
    /// every caller that never asked for a target.
    pub target: Option<crate::TargetSpec>,
    /// Which function bodies this module emits, and where the module-scope
    /// state the whole binary shares lives. Defaults to the whole program in
    /// one module with private state — the shape every emit path but a split
    /// binary build uses, and the shape that predates codegen units.
    pub unit: UnitPlan,
    /// Emit the profiler's entry / exit hooks into every function this module
    /// lowers.
    ///
    /// Default `false`, and `false` leaves the IR byte-identical to a build
    /// that has never heard of profiling: the hooks are the whole mechanism,
    /// so there is nothing to pay for when they are not emitted.
    pub profile: bool,
    /// Whether an array release states the byte size it gives back.
    pub freed_size: ReleaseSize,
}

/// Whether an array release computes and passes the byte size it gives back —
/// a mode of the release, not a report it produces.
///
/// The runtime release routes by its own mapping record and ignores the size;
/// only the `--alloc-stats` stand-in reads it, to total the bytes that came
/// back. A build that does not redirect onto that stand-in would pay a shift,
/// an add and a header load per release for a number nothing reads, so the
/// compiler states the size only when a reader exists.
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

/// Like [`compile_hir_to_module`] but with explicit stdlib metadata
/// so the [`crate::abi_resolver::AbiResolver`] can route internal
/// roles through the metadata's `internal_functions` map.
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

/// Most-general entry point — also accepts [`CodegenOptions`].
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

/// Shared fixtures for the codegen unit-test modules. Hosting the one
/// `(name, ret, stmts) -> HirFunction` builder here keeps the
/// per-construct test modules (`expr`, `ops`, `stmt`, `builtins`, …)
/// from each re-rolling their own copy.
#[cfg(test)]
pub(crate) mod test_support {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirStmt, HirType};

    /// Free `HirFunction` named `name`, returning `ret`, whose body is
    /// `stmts` wrapped in a block. Analysis-phase fields take their
    /// pre-analysis defaults.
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
        // Module verifies as valid LLVM IR.
        module
            .verify()
            .expect("empty module must verify as valid LLVM IR");
        // No functions emitted.
        assert!(module.first_function().is_none());
    }
}
