//! Call-site lowering for `HirExprKind::Call`.
//!
//! `HirCallTarget::Function` dispatches to the registered user
//! function. `HirCallTarget::Builtin` delegates to
//! [`super::builtins::lower_builtin_call`]. Lambda / Import targets
//! still return an Internal error — they need runtime-function
//! tables that are not yet plugged into the HIR codegen.

use super::ProgramCodegen;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels::LL_CALL;
use axle_hir::{HirCallTarget, HirExpr, HirNodeId, HirType};
use inkwell::values::BasicValueEnum;

pub(in crate::hir_codegen) fn lower_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirCallTarget,
    args: &[HirExpr],
    result_ty: &HirType,
    expr_id: HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // The callee is opaque to the cache — it might write through any
    // alias we previously gave out via `addr_of`, or read a global
    // whose value depends on a write we cached. Conservatively drop
    // everything, UNLESS the call is provably alias-free:
    //
    //   1. all args are by-value scalars (no pointer / borrow could
    //      reach a caller local through an alias), AND
    //   2. callee is in sema's non-`may_throw` set (i.e. the body
    //      can be reasoned about — no throw means no path to
    //      runtime helpers that allocate / free / mutate globals
    //      we'd care about).
    //
    // `lcg(state) : i32 → i32`, `hashStep(h, v)`, etc. are typical
    // hits; keeping the cache across them in tight loops avoids
    // re-loading every spilled local immediately after each call.
    if !call_is_pure(cg, target, args) {
        cg.clear_local_load_cache();
    }
    match target {
        HirCallTarget::Function(id) => {
            let fn_val = cg.resolve_function(*id)?;
            // Sema's `may_throw` analysis decides whether the
            // post-call exception poll can be skipped — pass the
            // callee id through so `lower_llvm_call` consults it.
            lower_llvm_call(cg, fn_val, args, result_ty, Some(*id), expr_id)
        }
        HirCallTarget::Builtin(id) => super::builtins::lower_builtin_call(cg, *id, args),
        HirCallTarget::Method { class, method } => {
            // Methods *do* carry a top-level FunctionId (the dispatch
            // table indexes into `program.functions`). Pass it through
            // so `may_throw` can elide the post-call exception poll
            // when sema has proven the method non-throwing.
            let (fn_val, fid) = cg.resolve_method_with_id(*class, *method)?;
            lower_llvm_call(cg, fn_val, args, result_ty, Some(fid), expr_id)
        }
        HirCallTarget::Constructor(ty) => {
            // `Foo(args)` as a call expression — treat as
            // `new Foo(args)`: allocate, then let
            // `alloc_and_construct` invoke the ctor.
            //
            // This path always heap-allocates.
            // If sema's escape-analysis pass had promoted the
            // construction to stack, the HIR carries
            // `HirExprKind::StackAlloc`, NOT this `Call(Constructor)`
            // variant — so reaching here means the receiver
            // genuinely escapes (assigned to a `let`, returned,
            // passed to an `own<T>` parameter) and heap is correct.
            // Sema/codegen contract: `HirCallTarget::Constructor`
            // implies "user wrote bare `Foo(args)` as an expression
            // and escape analysis found no stack candidate".
            super::allocation::heap_alloc(cg, *ty, args)
        }
        // Lambda / Import call targets are *deliberately* not
        // lowered yet — they're a missing
        // Lambda is rejected by sema's
        // `checks::unsupported_features` with E0700 — reaching this
        // arm means the check was bypassed. Import targets are
        // deliberately left as a sema-time citizen (deferred
        // link-time resolution); codegen surfaces `Unsupported`
        // until proper Import lowering lands.
        HirCallTarget::Lambda(_) => Err(internal_err(msg::LAMBDA_LEAKED_PAST_SEMA)),
        HirCallTarget::Import(_) => Err(unsupported(msg::call_target_not_implemented(
            std::mem::discriminant(target),
        ))),
    }
}

/// `true` when the call cannot mutate any caller-visible state we
/// cache (locals tracked via `local_load_cache`, heap pointers via
/// `heap_ptr_cache`). Keeping the caches across such calls is a
/// pure compile-time win at -O0 — eliminates the immediate-reload
/// pattern after `lcg(state)` style helper calls in tight loops.
///
/// Conservative rule:
///
///   - Only `HirCallTarget::Function(id)` participates. Methods,
///     constructors and builtins use the alias-free path elsewhere
///     or are too divergent to classify cheaply (we keep the
///     pre-existing always-clear behaviour for them).
///   - The callee must be absent from `may_throw` (sema's static
///     non-throwing set — see `axle_sema::hir_builder::may_throw`).
///   - Every argument's HIR type must be a by-value scalar. A
///     pointer / heap-owned / shared / borrow / array / class
///     argument could carry an alias to a caller local and the
///     callee could write through it.
fn call_is_pure<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    target: &HirCallTarget,
    args: &[HirExpr],
) -> bool {
    match target {
        HirCallTarget::Function(id) => {
            if cg.callee_may_throw(*id) {
                return false;
            }
            args.iter().all(|a| a.ty.is_by_value_scalar())
        }
        // Builtins synthesised by sema lower to LLVM intrinsics or to
        // stdlib FFI helpers that only touch stdio / process state /
        // `stderr` — none of them mutate caller-visible memory the
        // caches track (heap-pointer payloads, locals, GEPs).
        // `print` / `println` read the format string + scalar args
        // and write to stdout; `exit` terminates the process; `sleep`
        // / `now` go through the clock; `abs` is the LLVM intrinsic.
        // Treating all of them as cache-pure unlocks the hot path
        // through `for (...) { ... println(...) }` (the cache used
        // to be wiped by every printf in `intensive`).
        HirCallTarget::Builtin(_) => true,
        // Methods + constructors + lambda + import: keep the existing
        // pessimistic clear. Method receivers are pointer-typed so
        // an alias is possible; ctors run user code; lambda /
        // import rejected upstream.
        _ => false,
    }
}

/// LLVM's `tail` qualifier promises the called function won't touch
/// pointers into the caller's stack frame after the tail jump — the
/// optimiser is then free to deallocate the caller's allocas before
/// the jump. Passing a pointer to a caller alloca (e.g.
/// `return this.method()` where `this` aliases a stack-promoted
/// `new T(...)`) violates the contract: the alloca's bytes are
/// freed, and the callee's first stack push clobbers them.
///
/// Conservative gate: refuse the qualifier whenever any argument is
/// a pointer-shaped HIR type. By-value scalars stay eligible.
fn tail_call_safe_for_args(args: &[HirExpr]) -> bool {
    args.iter().all(|a| a.ty.is_by_value_scalar())
}

fn lower_llvm_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fn_val: inkwell::values::FunctionValue<'ctx>,
    args: &[HirExpr],
    result_ty: &HirType,
    callee_id: Option<axle_hir::FunctionId>,
    expr_id: HirNodeId,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let lowered = cg.lower_args(args)?;
    let site = cg.mcg.builder.build_call(fn_val, &lowered, LL_CALL)?;
    // Stamp the LLVM `tail` qualifier on call sites sema proved
    // are in tail position. The qualifier permits (but doesn't
    // force) tail-call optimisation; the strict `musttail` form
    // is left for a later pass that can verify ABI match.
    if cg.hir.tail_call_sites.contains(&expr_id) && tail_call_safe_for_args(args) {
        site.set_tail_call(true);
    }
    let result = match (
        super::super::ctx::llvm_helpers::call_site_basic(site),
        result_ty,
    ) {
        (Some(v), _) => v,
        // Callee returned void and HIR agrees: produce the canonical
        // Unit placeholder (`i8 0`) so the surrounding expression
        // still has a value.
        (None, HirType::Unit) => cg.unit_placeholder(),
        // Callee is void but HIR expected a non-Unit return. That's
        // a sema bug — fail loudly instead of silently synthesising
        // a zero that LLVM's verifier may or may not catch downstream.
        (None, _) => return Err(internal_err(msg::callee_void_but_non_unit(result_ty))),
    };
    // Polling-model exception propagation: the callee may have
    // stashed an exception via `__axle_throw` and returned
    // `undef`. Insert the post-call check so a try-scope can
    // dispatch immediately and an outer-frame catch eventually
    // picks it up frame by frame. Builtins and runtime calls go
    // through other lowering paths and don't throw — only
    // user-function and method calls land here.
    //
    // Skip-the-check optimisation: when sema's `may_throw` analysis
    // proved the callee never propagates an exception, the post-
    // call check is dead code. Both `Function` and `Method` carry a
    // `FunctionId` (`Method` via `resolve_method_with_id` — methods
    // ARE indexed in `program.functions`), so both participate in
    // the skip; only the rare `None`-keyed path keeps the check.
    let skip_check = match callee_id {
        Some(id) => !cg.callee_may_throw(id),
        None => false,
    };
    if !skip_check {
        super::exceptions::emit_post_call_unwind_check(cg)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn int_lit(v: i64) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn mk(name: &str, ret: HirType, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: ret,
            body: HirBlock::new(stmts, Span::dummy()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
            fp_mode: axle_hir::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: axle_hir::InlineHint::None,
            link_name: None,
        }
    }

    #[test]
    fn main_calls_helper_via_function_id() {
        // fn helper() : i32 { return 42; }
        // fn main() : i32 { return helper(); }
        let helper = mk(
            "helper",
            HirType::I32,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int_lit(42))),
                Span::dummy(),
            )],
        );
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(axle_hir::HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
            }),
        );
        let main = mk(
            "main",
            HirType::I32,
            vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
        );
        let mut hir = HirProgram::new();
        hir.push_function(helper);
        hir.push_function(main);

        let ctx = Context::create();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
