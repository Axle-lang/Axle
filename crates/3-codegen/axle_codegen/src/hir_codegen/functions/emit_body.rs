//! Pass 3: lower a `HirFunction`'s body into LLVM IR.
//!
//! Builds the entry block, drives the `EmitFnCtx` lifetime guard,
//! delegates statement lowering to [`crate::hir_codegen::dispatch_stmt`], and
//! installs a fallback terminator when the body leaves its block
//! unterminated.

use axle_hir::HirFunction;

use super::bind_params::bind_parameters;
use super::return_policy::{emit_default_return, signature_return_type};
use super::{main_prologue, prof_hooks};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::exit::ExitReason;
use crate::hir_codegen::{alloc, builtins, dispatch_stmt as stmt, read, EmitFnCtx, ProgramCodegen};
use crate::labels::LL_ENTRY_BB;

/// Emit the body of `f`. Walks `f.body.stmts`,
/// handles the trailing `result` expression (invariant I11), and
/// inserts a fallback terminator when the body doesn't explicitly
/// return.
pub(in crate::hir_codegen) fn emit_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // Pass 2 declared every `hir.functions` entry, so `f.id` resolves;
    // propagate a typed internal error on drift rather than panicking.
    let llvm_fn = cg
        .mcg
        .function(f.id)
        .ok_or_else(|| internal_err(msg::EMIT_BODY_FN_INDEX_OUT_OF_RANGE))?;
    let entry = cg.ir().append_in(llvm_fn, LL_ENTRY_BB);
    cg.ir().position(entry);

    // The per-function lifetime is the `EmitFnCtx` guard: `new` resets the
    // state at construction and `Drop` resets it on scope exit, so the reset
    // is tied to the body's scope, not to per-boundary book-keeping.
    let mut emit = EmitFnCtx::new(cg);
    // Entry-block defs dominate every other BB, so they are the fn-scope
    // heap-pointer cache's dominance reference: stash the entry BB so
    // `record_heap_ptr` can promote an entry whose def site is it.
    emit.state.bindings.entry_block = Some(entry);

    seed_per_function_state(&mut emit, f)?;

    bind_parameters(&mut emit, llvm_fn, f)?;

    // The profiler's entry hook, before the body and after the parameters:
    // the depth it answers is stored in an entry-block slot every exit reads.
    // Emits nothing at all unless this is a profiling build.
    emit.state.bindings.prof_depth_slot = prof_hooks::emit_enter(emit.cg, f)?;

    // Snapshot the inherited arena position while still in the entry block:
    // the mark must dominate every rewinding exit, and emitting it before any
    // body allocation keeps the rewind to this frame's chunks.
    emit.cg.emit_arena_mark_if_used()?;

    emit_program_entry_prologue(&mut emit, f)?;

    // When the source used an implicit tail expression for a non-Unit return
    // (parked by sema in `block.result`), route it into a real `ret`; every
    // other shape stays on the standard `lower_block` path.
    let body_result = lower_body(&mut emit, f);

    // Insert a fallback terminator if the body didn't branch/return.
    // `emit_default_return` routes Unit / main-promoted exits through
    // `emit_function_exit`, which owns the canonical
    // cleanup → arena rewind → ret chain.
    if body_result.is_ok() && !emit.current_block_is_terminated() {
        let effective_return = signature_return_type(f);
        emit_default_return(&mut emit, f, &effective_return)?;
    }

    // Assert cleanliness at the leak site, not at the next `EmitFnCtx::new`'s
    // pre-check: skipped on Err so a sema-bug codegen error surfaces with its
    // own diagnostic intact, and safe to drop while unwinding.
    if body_result.is_ok() {
        emit.assert_per_function_state_clean();
    }
    // `emit` drops here → Drop impl runs reset_per_function_state
    // (no asserts; safe to drop while unwinding).
    body_result
}

/// Anchor, on `EmitState`, the per-function facts every lowering below reads:
/// which parameter is `self`, the current-fn anchor, and the local index.
/// Every other per-function fact — the FP mode, the arena flags, the
/// entry-point flag — is read off that anchor through
/// [`ProgramCodegen::current_fn`] rather than copied here (CONV-004).
fn seed_per_function_state(
    emit: &mut EmitFnCtx<'_, '_, '_>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // `self` is recorded on `HirFunctionKind::{Method, Constructor,
    // Destructor}`; reading it there rather than assuming `params.first()`
    // means a change to parameter layout cannot silently misroute it.
    emit.state.bindings.current_self = read::function::kind(f).self_param().map(|p| p.0);
    // Set the current-fn anchor so `cg.current_local(id)` resolves to
    // the matching `HirLocal` in `f.locals`. Reading `slot_class`,
    // `owns_ffi_string`, and `static_buf_count` off that record avoids
    // any per-function HashMap mirror of those fields.
    emit.state.bindings.current_fn_id = Some(f.id);
    // Build the O(1) `LocalId.0 → f.locals position` index once for
    // this body so `cg.current_local(id)` is a Vec index, not an O(L)
    // linear scan repeated on every per-expression local read.
    emit.build_local_index(f)?;
    Ok(())
}

/// The prologue only the program entry point runs, each half gated on the sema
/// flag that says the program can observe it.
///
/// **Which way a wrong gate fails.** Every gate here is one-sided: a false
/// positive costs a prologue nobody reads, a false negative leaves a global at
/// its zero initialiser and every later load silently answers with that — no
/// crash, no diagnostic, and an `internal` global with no store is a constant
/// to LLVM, so one GlobalOpt run freezes the zero.
///
/// The three gates are not equally strong against that. `uses_hash_key` is
/// written by a whole-program HIR analysis, because an AST-lowering site
/// cannot see a call inside a stdlib container template, whose body is cloned
/// from `stdlib_meta.bin` and never crosses the lowerer —
/// `tools/watchdogs/check_hash_seed_before_use.sh` holds that shape. `uses_simd`
/// and `uses_exceptions` are written at AST-lowering time
/// (`hir_builder::expr::dispatch::calls::vector_builtins` and
/// `hir_builder::stmt::exceptions`), so they answer for what the user source
/// spells; a `VectorBuiltin` or a `throw` that reaches the final HIR by any
/// other route would find its half of the prologue skipped.
fn emit_program_entry_prologue(
    emit: &mut EmitFnCtx<'_, '_, '_>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    if !f.is_program_entry() {
        return Ok(());
    }
    // Resolve the CPU's SIMD level once before user code runs so every
    // `__axle_simd_*` trampoline reads the best kernel pointer. Gated on
    // sema's `uses_simd` stamp, so a binary calling no `VectorBuiltin` pays
    // neither the `cpuid` probe nor its stores.
    if read::program::needs_simd_init(emit.cg) {
        main_prologue::emit_simd_init(emit.cg)?;
    }
    // The class registry is consulted by `axle_native_throw` at a catch site.
    // Gated on sema's `uses_exceptions`: without any `try` / `catch` / `throw` a
    // native throw walks straight to `axle_unhandled_exception`, so the
    // per-class registration prologue would never be read.
    if read::program::needs_class_registry(emit.cg) {
        main_prologue::emit_class_registry(emit)?;
    }
    // Gated on sema's `uses_hash_key`: when no `hash_key` call survives in the
    // final HIR the seed is dead state, and when one does the store must be
    // emitted here or its loads read zero.
    if read::program::needs_hash_seed(emit.cg) {
        builtins::emit_hash_seed_init(emit.cg)?;
    }
    // Before any user statement can switch contexts (see `arena_ops`).
    if read::program::needs_arena_ops(emit.cg) {
        alloc::arena_ops::emit_registration(emit.cg)?;
    }
    Ok(())
}

/// Lower a function body, turning an implicit tail expression into
/// an explicit `return` when the function's effective return type is
/// non-Unit. Covers the `fn f() : i32 { 1 + 1 }` shape that D4
/// introduced at the HIR level — `lower_block` alone would discard
/// the tail and the E16 default-return policy would then emit
/// `unreachable`.
///
/// **`f.return_type == Unit` always wins over `effective_return_type`**.
/// `fn main() : void { println(...) }` is promoted to `i32 main()` at
/// the LLVM signature level so the C runtime sees a well-formed
/// entry point, but the user-declared return type is still `Unit`.
/// The body's last expression (here `println(...)` returning the
/// `unit_placeholder` `i8 0`) is **not** a return value — it's a
/// statement evaluated for its side effects. Routing it through
/// `ExitReason::TailExpr` would emit `ret i8 0` from a function
/// declared `i32`, which is malformed IR (LLVM accepts it on the
/// linker side because the OS reads the exit code from a register
/// that happens to hold zero, but it's a latent bug). Instead, fall
/// through to `lower_block` so the trailing expression is lowered
/// for its effect and `emit_default_return` fires the canonical
/// `ret i32 0` for the main-promoted exit.
fn lower_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // Sema's `hir_analyses::tail_expr` decides this and stamps
    // `f.tail_expr_returns`; codegen reads the field rather than re-deriving
    // it from `body.result` and the declared / effective return types.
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
    // Route the tail-expression terminator through the canonical
    // exit chain so synchronized cleanups fire before the mutex-
    // holding return. Symmetric with `lower_return`.
    cg.emit_function_exit(ExitReason::TailExpr { value: v })
}
