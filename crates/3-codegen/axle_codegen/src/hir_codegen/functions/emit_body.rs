//! Pass 3: lower a `HirFunction`'s body into LLVM IR.
//!
//! Builds the entry block, drives the `EmitFnCtx` lifetime guard, delegates
//! statement lowering to [`crate::hir_codegen::dispatch_stmt`], and installs a
//! fallback terminator when the body leaves its block unterminated.

use axle_hir::HirFunction;

use super::bind_params::bind_parameters;
use super::return_policy::{emit_default_return, signature_return_type};
use super::{main_prologue, prof_hooks};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::exit::ExitReason;
use crate::hir_codegen::{alloc, builtins, dispatch_stmt as stmt, read, EmitFnCtx, ProgramCodegen};
use crate::labels::LL_ENTRY_BB;

/// Emits the body of `f`: its statements, the trailing `result` expression, and
/// a fallback terminator when the body does not explicitly return.
pub(in crate::hir_codegen) fn emit_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // Pass 2 declared every `hir.functions` entry; a miss is drift.
    let llvm_fn = cg
        .mcg
        .function(f.id)
        .ok_or_else(|| internal_err(msg::EMIT_BODY_FN_INDEX_OUT_OF_RANGE))?;
    let entry = cg.ir().append_in(llvm_fn, LL_ENTRY_BB);
    cg.ir().position(entry);

    // `EmitFnCtx::new` resets the per-function state and `Drop` resets it again,
    // tying the reset to the body's scope.
    let mut emit = EmitFnCtx::new(cg);
    // Entry-block defs dominate every block, so `record_heap_ptr` can promote a
    // cache entry whose def site is the entry block.
    emit.state.bindings.entry_block = Some(entry);

    seed_per_function_state(&mut emit, f)?;

    bind_parameters(&mut emit, llvm_fn, f)?;

    // After the parameters; the depth it answers goes in an entry-block slot
    // every exit reads. Nothing is emitted outside a profiling build.
    emit.state.bindings.prof_depth_slot = prof_hooks::emit_enter(emit.cg, f)?;

    // The mark must dominate every rewinding exit and precede any body
    // allocation, so the rewind covers only this frame's chunks.
    emit.cg.emit_arena_mark_if_used()?;

    emit_program_entry_prologue(&mut emit, f)?;

    let body_result = lower_body(&mut emit, f);

    // `emit_default_return` routes Unit / main-promoted exits through
    // `emit_function_exit`, which owns the cleanup, arena rewind, `ret` chain.
    if body_result.is_ok() && !emit.current_block_is_terminated() {
        let effective_return = signature_return_type(f);
        emit_default_return(&mut emit, f, &effective_return)?;
    }

    // Asserted here, at the leak site, rather than at the next `EmitFnCtx::new`;
    // skipped on Err so the codegen error keeps its own diagnostic.
    if body_result.is_ok() {
        emit.assert_per_function_state_clean();
    }
    body_result
}

/// Anchors on `EmitState` the per-function facts every lowering reads: which
/// parameter is `self`, the current function, and the local index. Every other
/// fact (FP mode, arena flags, entry-point flag) is read off that anchor through
/// [`ProgramCodegen::current_fn`], never copied.
fn seed_per_function_state(
    emit: &mut EmitFnCtx<'_, '_, '_>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // `self` is read off the `HirFunctionKind` that records it rather than
    // assumed to be `params.first()`.
    emit.state.bindings.current_self = read::function::kind(f).self_param().map(|p| p.0);
    // Lets `cg.current_local(id)` resolve the `HirLocal` and read its stamps
    // without a per-function mirror map.
    emit.state.bindings.current_fn_id = Some(f.id);
    // Makes `cg.current_local(id)` a Vec index rather than a linear scan.
    emit.build_local_index(f)?;
    Ok(())
}

/// The prologue only the program entry point runs, each half gated on the sema
/// flag that says the program can observe it.
///
/// A wrong gate fails one way: a false positive costs a prologue nobody reads,
/// a false negative leaves a global at its zero initialiser and every later
/// load silently answers with that — and an `internal` global with no store is
/// a constant to LLVM, so one GlobalOpt run freezes the zero.
///
/// The gates are not equally strong. `uses_hash_key` comes from a whole-program
/// HIR analysis, because an AST-lowering site cannot see a call inside a stdlib
/// container template cloned from `stdlib_meta.bin`. `uses_simd` and
/// `uses_exceptions` are written at AST-lowering time and answer for what the
/// user source spells; a `VectorBuiltin` or a `throw` that reaches the final
/// HIR by any other route would find its half of the prologue skipped.
fn emit_program_entry_prologue(
    emit: &mut EmitFnCtx<'_, '_, '_>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    if !f.is_program_entry() {
        return Ok(());
    }
    // Resolves the CPU's SIMD level before user code runs, so every
    // `__axle_simd_*` trampoline reads the best kernel pointer.
    if read::program::needs_simd_init(emit.cg) {
        main_prologue::emit_simd_init(emit.cg)?;
    }
    // `axle_native_throw` consults the class registry; without any `try` /
    // `catch` / `throw` it is never read.
    if read::program::needs_class_registry(emit.cg) {
        main_prologue::emit_class_registry(emit)?;
    }
    // Every surviving `hash_key` load reads this store.
    if read::program::needs_hash_seed(emit.cg) {
        builtins::emit_hash_seed_init(emit.cg)?;
    }
    // Before any user statement can switch contexts (see `arena_ops`).
    if read::program::needs_arena_ops(emit.cg) {
        alloc::arena_ops::emit_registration(emit.cg)?;
    }
    Ok(())
}

/// Lowers a function body, turning an implicit tail expression into an explicit
/// `return` when the effective return type is non-Unit (`fn f() : i32 { 1 + 1 }`);
/// `lower_block` alone would discard the tail and the default return would emit
/// `unreachable`.
///
/// `f.return_type == Unit` always wins over `effective_return_type`.
/// `fn main() : void { println(...) }` is promoted to `i32 main()` in the LLVM
/// signature, but its last expression is a statement evaluated for effect, not
/// a return value: routing it through `ExitReason::TailExpr` would emit
/// `ret i8 0` from a function declared `i32`. It falls through to
/// `lower_block`, and `emit_default_return` fires the canonical `ret i32 0`.
fn lower_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    let body = read::function::body(f);
    let tail = body.result.as_ref();
    if !read::function::tail_expr_returns(f) {
        return stmt::lower_block(cg, body);
    }
    for s in &body.stmts {
        stmt::lower(cg, s)?;
        if cg.current_block_is_terminated() {
            return Ok(());
        }
    }
    let v = cg.lower_expr(tail.ok_or_else(|| internal_err(msg::TAIL_RETURNS_NO_RESULT))?)?;
    // The exit chain fires `synchronized` cleanups before the return, as in
    // `lower_return`.
    cg.emit_function_exit(ExitReason::TailExpr { value: v })
}
