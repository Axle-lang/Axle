//! Pass 3: lower a `HirFunction`'s body into LLVM IR.
//!
//! Builds the entry block, drives the `EmitFnCtx` lifetime guard,
//! delegates statement lowering to [`crate::hir_codegen::dispatch_stmt`], and
//! installs a fallback terminator when the body leaves its block
//! unterminated.

use axle_hir::HirFunction;

use super::bind_params::bind_parameters;
use super::return_policy::{effective_return_type, emit_default_return};
use super::{main_prologue, prof_hooks};
use crate::error::{internal_err, msg, CodegenError};
use crate::hir_codegen::exit::ExitReason;
use crate::hir_codegen::{builtins, dispatch_stmt as stmt, read, EmitFnCtx, ProgramCodegen};
use crate::labels::LL_ENTRY_BB;

/// Emit the body of the `index`-th function. Walks `f.body.stmts`,
/// handles the trailing `result` expression (invariant I11), and
/// inserts a fallback terminator when the body doesn't explicitly
/// return.
pub(in crate::hir_codegen) fn emit_body<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    index: usize,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // Pass 2 declares every `hir.functions` entry into `mcg.functions`
    // in order, and pass 3 re-walks the same collection via
    // `enumerate()`, so `index` is always in range. Propagate a typed
    // internal error on a future drift rather than a raw index panic —
    // symmetric with the `.get().ok_or_else(internal_err)` guards on the
    // neighbouring table accesses (`bind_params`, `local_index`).
    let llvm_fn = *cg
        .mcg
        .functions
        .get(index)
        .ok_or_else(|| internal_err(msg::EMIT_BODY_FN_INDEX_OUT_OF_RANGE))?;
    let entry = cg.ir().append_in(llvm_fn, LL_ENTRY_BB);
    cg.ir().position(entry);

    // The per-function lifetime is a `EmitFnCtx<'cg, 'ctx, 'hir>`
    // guard. `EmitFnCtx::new` resets the per-function state at
    // construction; the `Drop` impl resets it again on scope exit,
    // so the reset is tied to the body's scope rather than to
    // explicit book-keeping at each body boundary.
    let mut emit = EmitFnCtx::new(cg);
    // Function-scoped heap-pointer cache uses entry-block defs as
    // its dominance reference: SSA values produced in entry
    // dominate every other BB in the function. Stash the entry BB
    // here so `record_heap_ptr` can promote a per-block entry to
    // the fn-scope cache when its def site is `entry`.
    emit.state.bindings.entry_block = Some(entry);

    seed_per_function_state(&mut emit, f)?;

    bind_parameters(&mut emit, llvm_fn, f)?;

    // The profiler's entry hook, before the body and after the parameters:
    // the depth it answers is stored in an entry-block slot every exit reads.
    // Emits nothing at all unless this is a profiling build.
    emit.state.bindings.prof_depth_slot = prof_hooks::emit_enter(emit.cg, f)?;

    // Snapshot the arena position this frame inherits, while the
    // builder is still in the entry block: the mark must dominate
    // every exit edge that rewinds to it. Emitted before any body
    // allocation so the rewind reclaims exactly this frame's chunks
    // and leaves the caller's untouched.
    emit.cg.emit_arena_mark_if_used()?;

    emit_program_entry_prologue(&mut emit, f)?;

    // Lower the body. When the source used an implicit tail
    // expression for a non-Unit return (`fn f() : i32 { 1 + 1 }`, whose
    // tail sema parks in `block.result`), route the tail into
    // a real `ret`. Everything else — explicit `return`, void fns,
    // early terminators — stays on the standard `lower_block` path.
    let body_result = lower_body(&mut emit, f);

    // Insert a fallback terminator if the body didn't branch/return.
    // `emit_default_return` routes Unit / main-promoted exits through
    // `emit_function_exit`, which owns the canonical
    // cleanup → arena rewind → ret chain.
    if body_result.is_ok() && !emit.current_block_is_terminated() {
        let effective_return = effective_return_type(f);
        emit_default_return(&mut emit, f, &effective_return)?;
    }

    // Catch leaks at the leak site (this function's success tail),
    // not at the next `EmitFnCtx::new`'s pre-check. Only fires on
    // the success path — a panic in Drop would abort the process
    // during unwind. Skipped on Err so a sema-bug-triggered
    // codegen error surfaces with its own diagnostic intact.
    if body_result.is_ok() {
        emit.assert_per_function_state_clean();
    }
    // `emit` drops here → Drop impl runs reset_per_function_state
    // (no asserts; safe to drop while unwinding).
    body_result
}

/// Anchor, on `EmitState`, the per-function facts every lowering below reads:
/// which parameter is `self`, which class owns the body, the FP mode, the
/// local index, and the arena / entry-point flags.
fn seed_per_function_state(
    emit: &mut EmitFnCtx<'_, '_, '_>,
    f: &HirFunction,
) -> Result<(), CodegenError> {
    // `self` is recorded on `HirFunctionKind::{Method, Constructor,
    // Destructor}`; reading it there rather than assuming `params.first()`
    // means a change to parameter layout cannot silently misroute it.
    emit.state.bindings.current_self = f.kind.self_param().map(|p| p.0);
    emit.state.bindings.current_class = f.kind.class().map(|tid| tid.0);
    // Snapshot the function's FP mode so every `build_float_*`
    // lowering can stamp the matching fast-math flag bundle on
    // the resulting instruction.
    emit.state.bindings.current_fp_mode = f.fp_mode;
    // Set the current-fn anchor so `cg.current_local(id)` resolves to
    // the matching `HirLocal` in `f.locals`. Reading `slot_class`,
    // `owns_ffi_string`, and `static_buf_count` off that record avoids
    // any per-function HashMap mirror of those fields.
    emit.state.bindings.current_fn_id = Some(f.id);
    // Build the O(1) `LocalId.0 → f.locals position` index once for
    // this body so `cg.current_local(id)` is a Vec index, not an O(L)
    // linear scan repeated on every per-expression local read.
    emit.build_local_index(f)?;
    // The "function uses arena" decision is precomputed by sema's
    // `hir_analyses::arena_usage::compute` and stored on
    // `HirFunction::uses_arena`. Mirror the flag onto the per-fn
    // `EmitState` slot so the arena-scope helpers read a single
    // `bool` instead of dereferencing through `cg.hir.functions[i]`
    // at every exit path.
    emit.state.bindings.current_fn_uses_arena = f.uses_arena;
    emit.state.bindings.current_fn_uses_arena_finalizers = f.uses_arena_finalizers;
    emit.state.bindings.current_fn_is_program_entry = f.is_program_entry();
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
    // `__axle_simd_fma_*` / `_reduce_*` trampoline reads the best
    // multi-versioned kernel pointer (`axle_runtime::simd_dispatch`).
    // Gated on `uses_simd` — stamped by sema's
    // `vector_builtins::make_vec_call` — so a binary that calls no
    // `VectorBuiltin` pays neither the `cpuid` probe nor its stores.
    if read::program::needs_simd_init(emit.cg) {
        main_prologue::emit_simd_init(emit.cg)?;
    }
    // Class registry is queried by `axle_native_throw` when a
    // catch site needs the class id. Without any `try` / `catch`
    // / `throw` in the program (sema's `uses_exceptions` flag),
    // a native throw walks straight to `axle_unhandled_exception`
    // and the registry would never be consulted — skip the
    // per-class `axle_register_exception_class` prologue.
    if read::program::needs_class_registry(emit.cg) {
        main_prologue::emit_class_registry(emit)?;
    }
    // `@axle_hash_seed_lo` / `_hi` are loaded by every `hash_key`
    // site — the inline integer mix and the seeded string backend
    // alike. Gated on sema's `uses_hash_key`, which
    // `hir_analyses::hash_key_usage` derives from the very property
    // this prologue must match: does a `hash_key` builtin call
    // survive in the final HIR? When none does, the seed is dead
    // state — skip the `__axle_stdlib_random_nextI64` runtime call
    // AND the global store entirely. When one does, the store must
    // be emitted here or the loads read zero
    // (`tools/watchdogs/check_hash_seed_before_use.sh`).
    if read::program::needs_hash_seed(emit.cg) {
        builtins::emit_hash_seed_init(emit.cg)?;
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
    // Whether the implicit tail expression must be routed into a
    // real `ret` is decided by sema's `hir_analyses::tail_expr` and
    // stamped on `f.tail_expr_returns`; codegen reads the field
    // (CONV-001) rather than re-deriving it from `body.result` + the
    // declared / effective return types.
    let tail = f.body.result.as_ref();
    if !f.tail_expr_returns {
        return stmt::lower_block(cg, &f.body);
    }
    for s in &f.body.stmts {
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
