//! Call-site lowering for `HirExprKind::Call`.
//!
//! `HirCallTarget::Function` dispatches to the registered user
//! function. `HirCallTarget::Builtin` delegates to
//! [`super::builtins::lower_builtin_call`]. `HirCallTarget::Indirect`
//! loads a function value and emits an indirect call from its stamped
//! `FunctionSig`. An `Import` target is `Unsupported` (deferred link-time
//! resolution).

use std::mem;

use axle_hir::{CallEffect, HirCallTarget, HirExpr, HirType, TailPosition};

use axle_codegen_kernel::calls::Callee;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Function, Value};

use super::{allocation, args, builtins, exceptions, trait_dispatch, ProgramCodegen};
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::optimization::attrs::call_conv;
use crate::hir_codegen::read::function;
use crate::hir_codegen::{ops, vector_builtins};
use crate::labels::{LL_CALL, LL_FNVAL_CODE, LL_FNVAL_ENV};

pub(in crate::hir_codegen) fn lower_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirCallTarget,
    args: &[HirExpr],
    result_ty: &HirType,
    effect: &CallEffect,
) -> Result<Value<'ctx>, CodegenError> {
    // A call may clobber any cached local load — by writing an alias handed out
    // via `addr_of`, or a global a cached value depends on. Sema's
    // `hir_analyses::call_effects` stamps `preserves_caller_locals`; codegen reads
    // the field and keeps the cache across proven-safe helpers.
    if !effect.preserves_caller_locals {
        cg.clear_local_load_cache();
    }
    match target {
        HirCallTarget::Function(id) => {
            // Sema's `intrinsic_lowering` stamps `intrinsic` on a faithful libm
            // binding; when present, emit the `@llvm.<op>.f64` intrinsic instead
            // of a `call @<sym>`, reading the fact off the callee.
            if let Some(kind) = function::intrinsic(cg, *id) {
                return ops::lower_float_intrinsic(cg, kind, args);
            }
            // The same read for a stdlib atomic cell reached as a plain call.
            if let Some(kind) = function::atomic(cg, *id) {
                return ops::lower_atomic(cg, kind, args);
            }
            let fn_val = cg.resolve_function(*id)?;
            // Sema's `may_throw` analysis decides whether the
            // post-call exception poll can be skipped — pass the
            // callee id through so `lower_llvm_call` consults it.
            lower_llvm_call(cg, fn_val, args, result_ty, Some(*id), effect)
        }
        HirCallTarget::Builtin(id) => builtins::lower_builtin_call(cg, *id, args),
        HirCallTarget::VectorBuiltin { shape, op } => {
            vector_builtins::lower(cg, *shape, *op, args, effect.buffer_bytes)
        }
        HirCallTarget::Method { class, method } => {
            // Methods *do* carry a top-level FunctionId (the dispatch
            // table indexes into `program.functions`). Pass it through
            // so `may_throw` can elide the post-call exception poll
            // when sema has proven the method non-throwing.
            let (fn_val, fid) = cg.resolve_method_with_id(*class, *method)?;
            // A stdlib atomic-cell method is a class method, so it reaches
            // codegen here and not through `Function`.
            if let Some(kind) = function::atomic(cg, fid) {
                return ops::lower_atomic(cg, kind, args);
            }
            lower_llvm_call(cg, fn_val, args, result_ty, Some(fid), effect)
        }
        // RTTI-backed trait dispatch: sema typed the receiver as a
        // trait and resolved the contract slot. Select the concrete
        // body at runtime by the receiver's `__type_id`.
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => trait_dispatch::lower(cg, *trait_id, *method_index, args, result_ty, effect),
        HirCallTarget::Constructor(ty) => {
            // `Foo(args)` as a call means `new Foo(args)`: allocate, then let
            // `alloc_and_construct` invoke the ctor. This path always
            // heap-allocates — a stack-promoted construction arrives as
            // `StackAlloc`, so reaching here means the receiver genuinely escapes.
            let site = allocation::AllocSite::invoked(*ty, args, effect.unwind_replay(), None);
            allocation::heap_alloc(cg, site)
        }
        // Indirect call through a function value (a hoisted lambda / function
        // reference held in a local, param, or field). The callee's
        // `FunctionSig` — stamped on its `HirType::Function` — gives the LLVM
        // signature; codegen loads the pointer and emits an indirect call.
        HirCallTarget::Indirect(callee) => lower_indirect_call(cg, callee, args, result_ty, effect),
        // Import targets are a sema-time citizen (deferred link-time
        // resolution); codegen surfaces `Unsupported` for them.
        HirCallTarget::Import(_) => Err(unsupported(msg::call_target_not_implemented(
            mem::discriminant(target),
        ))),
    }
}

/// Lower an indirect call through a function value. The callee expression is
/// lowered to a function pointer and invoked with the LLVM signature built
/// from its stamped `FunctionSig`. There is no resolvable callee
/// `FunctionId`, so the post-call unwind check is always emitted
/// (conservative — mirrors `hir_analyses::may_throw`'s `Indirect` arm).
fn lower_indirect_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    callee: &HirExpr,
    args: &[HirExpr],
    result_ty: &HirType,
    effect: &CallEffect,
) -> Result<Value<'ctx>, CodegenError> {
    let HirType::Function(sig) = &callee.ty else {
        return Err(internal_err(msg::INDIRECT_CALLEE_NOT_FUNCTION));
    };
    let param_refs: Vec<&HirType> = sig.params.iter().collect();
    let callee_val = cg.lower_expr(callee)?;
    // Which callable shape this value is, read off the ABI sema stamped on its
    // type — never re-derived, since thin and fat look the same in a register. A
    // thin value *is* the code pointer; a fat one carries it in field 0 with the
    // environment in field 1, and the `Callee` carries that to the call.
    let callee_value = if sig.abi.is_thin() {
        let code = downcast::expect_ptr(callee_val, "a thin function value is a code pointer")?;
        Callee::Thin(code)
    } else {
        let fat =
            downcast::expect_struct(callee_val, "indirect call callee is a fat function value")?;
        let (code, env) = cg
            .ir()
            .split_fat_pointer(fat, LL_FNVAL_CODE, LL_FNVAL_ENV)?;
        Callee::Fat { code, env }
    };
    let fn_ty =
        cg.mcg
            .type_mapper
            .callable_fn_type(&sig.return_type, &param_refs, callee_value.shape())?;
    let lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    let site = cg
        .ir()
        .call_through(fn_ty, callee_value, &lowered, LL_CALL)?;
    let result = match (downcast::call_site_basic(site), result_ty) {
        (Some(v), _) => v,
        (None, HirType::Unit) => cg.unit_placeholder(),
        (None, _) => return Err(internal_err(msg::callee_void_but_non_unit(result_ty))),
    };
    exceptions::emit_post_call_unwind_check(cg, effect.unwind_replay())?;
    Ok(result)
}

/// Emit a call to a resolved declaration.
fn lower_llvm_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fn_val: Function<'ctx>,
    args: &[HirExpr],
    result_ty: &HirType,
    callee_id: Option<axle_hir::FunctionId>,
    effect: &CallEffect,
) -> Result<Value<'ctx>, CodegenError> {
    let lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    // The callee marks the arena cursor at its entry, so the bump slot the fast
    // path holds must reach the global before the call.
    arena_inline::sync_arena_cursor(cg)?;
    let site = cg.ir().call(fn_val, &lowered, LL_CALL)?;
    // It may have swapped the active chunk or rewound to its own mark.
    arena_inline::refill_chunk_slots(cg)?;
    // Stamp the LLVM `tail` qualifier on call sites sema proved eligible
    // (tail-position Return + by-value-scalar args). It permits (not forces)
    // tail-call optimisation; `musttail` is left for a pass that can verify ABI
    // match. Read off the call node's stamped `effect`.
    if matches!(effect.tail_position, TailPosition::Tail) {
        site.mark_tail_call();
    }
    // Mirror the declaration's calling convention (`functions::declare`): the
    // same `is_fastcc_eligible` predicate gates both sides, so a fastcc callee
    // is fastcc here and an ineligible or `None`-keyed one stays `ccc`.
    if let Some(id) = callee_id {
        call_conv::apply_to_call_site(cg, site, id);
    }
    let result = match (downcast::call_site_basic(site), result_ty) {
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
    // Polling-model propagation: the callee may have stashed an exception and
    // returned `undef`, so a try-scope needs the post-call check. Sema's
    // `may_throw` proves which callees never propagate; both `Function` and
    // `Method` carry a `FunctionId`, so only the rare `None`-keyed path keeps it.
    let skip_check = match callee_id {
        Some(id) => !cg.callee_may_throw(id),
        None => false,
    };
    if !skip_check {
        exceptions::emit_post_call_unwind_check(cg, effect.unwind_replay())?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };

    use axle_codegen_kernel::ir::Context;

    use crate::hir_codegen::expr::compile_hir_to_module;
    use crate::hir_codegen::test_support::fn_from_stmts as mk;

    fn int_lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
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
                callee_span: Span::dummy(),
                effect: Default::default(),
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

        let ctx = Context::new();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
    }
}
