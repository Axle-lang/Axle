//! Call-site lowering — one arm per [`HirCallTarget`], each routing to the
//! lowerer that owns the shape.
//!
//! Two facts sema stamps decide what a site emits beyond the call itself, and
//! each is what [`exceptions::emit_post_call_unwind_check`] is gated on: the
//! **callee id**, for a target that resolves to a declaration, and the callee's
//! **ABI**, for one that is a function value. A callee `may_throw` proved clean
//! carries no check at all, and neither does a bare C address, which cannot
//! leave an Axle exception.
//!
//! What that check *tests* is the other stamped fact: a callee whose signature
//! carries the failure returns the tag that says so, and the site branches on
//! it, while a site whose callee raises through the runtime slot — a foreign
//! declaration, the one shape that cannot honour the transport — probes that
//! slot. The site also hands the callee the emplacement its failure will be
//! written to, which [`emplacement`] picks from the same classification.

use std::mem;

use axle_hir::expr::SiteShape;
use axle_hir::{CallEffect, FunctionId, HirCallTarget, HirExpr, HirType, TailPosition};

use axle_codegen_kernel::calls::Callee;
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Function, Int, Pointer, Value};

use super::{allocation, args, builtins, exceptions, trait_dispatch, ProgramCodegen};
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::optimization::attrs::call_conv;
use crate::hir_codegen::read::function;
use crate::hir_codegen::types::FailShape;
use crate::hir_codegen::{ops, vector_builtins};
use crate::labels;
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
            lower_llvm_call(cg, fn_val, args, result_ty, *id, effect)
        }
        HirCallTarget::Builtin(id) => builtins::lower_builtin_call(cg, *id, args),
        HirCallTarget::VectorBuiltin { shape, op } => {
            vector_builtins::lower(cg, *shape, *op, args, effect.buffer_bytes)
        }
        HirCallTarget::Method { class, method } => {
            // The class's positional dispatch table is what names the body, and
            // the `FunctionId` it hands back is what the poll is gated on — the
            // same question as for a free function.
            let (fn_val, fid) = cg.resolve_method_with_id(*class, *method)?;
            // A stdlib atomic-cell method is a class method, so it reaches
            // codegen here and not through `Function`.
            if let Some(kind) = function::atomic(cg, fid) {
                return ops::lower_atomic(cg, kind, args);
            }
            lower_llvm_call(cg, fn_val, args, result_ty, fid, effect)
        }
        // RTTI-backed trait dispatch: sema typed the receiver as a trait and
        // resolved the contract slot, and the concrete body is selected at
        // runtime by the receiver's `__type_id`.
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
        HirCallTarget::Indirect(callee) => lower_indirect_call(cg, callee, args, result_ty, effect),
        // An import is resolved at link time, one crate's symbol table over
        // another's: there is no body here to call.
        HirCallTarget::Import(_) => Err(unsupported(msg::call_target_not_implemented(
            mem::discriminant(target),
        ))),
    }
}

/// Emit a call to a resolved declaration, with the emplacement a fallible
/// callee takes and the check that follows it.
fn lower_llvm_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fn_val: Function<'ctx>,
    args: &[HirExpr],
    result_ty: &HirType,
    callee: FunctionId,
    effect: &CallEffect,
) -> Result<Value<'ctx>, CodegenError> {
    let fail = function::fail_shape_of(cg, callee);
    let mut lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    if fail == FailShape::Tagged {
        lowered.push(emplacement(cg, effect)?);
    }
    // The callee marks the arena cursor at its entry, so the bump slot the fast
    // path holds must reach the global before the call; it may then swap the
    // active chunk or rewind to its own mark, so the slots are refilled after.
    arena_inline::sync_arena_cursor(cg)?;
    let site = cg.ir().call(fn_val, &lowered, LL_CALL)?;
    arena_inline::refill_chunk_slots(cg)?;
    // Stamp the LLVM `tail` qualifier on call sites sema proved eligible
    // (tail-position Return + by-value-scalar args). It permits (not forces)
    // tail-call optimisation; `musttail` is left for a pass that can verify ABI
    // match. Read off the call node's stamped `effect`.
    //
    // A tagged callee is never tail-marked: the emplacement points into this
    // frame, and a tail call lets the callee's own frame start where this one
    // ends — the pointer would then name memory the callee is free to reuse.
    if matches!(effect.tail_position, TailPosition::Tail) && fail == FailShape::None {
        site.mark_tail_call();
    }
    // Mirror the declaration's calling convention (`functions::declare`): the
    // same `is_fastcc_eligible` predicate gates both sides, so a fastcc callee
    // is fastcc here and an ineligible one stays `ccc`.
    call_conv::apply_to_call_site(cg, site, callee);
    let raw = downcast::call_site_basic(site);
    let tag = match (fail, raw) {
        (FailShape::Tagged, Some(value)) => Some(failure_tag(cg, value)?),
        _ => None,
    };
    let result = call_result(cg, raw, result_ty, fail)?;
    if cg.callee_may_throw(callee) {
        match tag {
            // A callee that carries the failure in its return needs no probe:
            // the tag says the same thing, one instruction away, and the
            // optimiser can see it.
            Some(tag) => {
                let raised = cg.ir().int_compare(
                    IntCmp::Ne,
                    tag,
                    cg.ir().const_u64(0),
                    labels::LL_FAIL_GUARD,
                )?;
                exceptions::emit_post_call_unwind_check(cg, effect.unwind_replay(), raised)?;
            }
            // A callee that raises through the runtime slot — foreign, so it
            // cannot honour the transport — keeps the probe.
            None => exceptions::emit_polled_unwind_check(cg, effect.unwind_replay())?,
        }
    }
    Ok(result)
}

/// The emplacement a tagged callee is handed — the caller-owned storage its
/// failure payload goes to.
///
/// Sema classified the site: one whose callee's classes are all caught here,
/// under a single enclosing `try`, hands that `try`'s own slot, which the
/// dispatch chain already owns; one that lets a failure leave this frame forwards the emplacement it
/// was given, and a frame that was given none — the entry point, a frame the
/// runtime drives — keeps one of its own.
fn emplacement<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    effect: &CallEffect,
) -> Result<Pointer<'ctx>, CodegenError> {
    let caught_here = effect
        .site
        .as_ref()
        .is_some_and(|facts| facts.escape.shape == SiteShape::CaughtHere);
    // Only a lone `try` is known to be the one that catches: with several
    // nested, the site's classification names the union of their clauses, not
    // which frame answers, so the innermost slot could belong to the wrong one.
    if caught_here && cg.state.scopes.try_catch_stack.len() == 1 {
        if let Some(scope) = cg.state.scopes.try_catch_stack.last().copied() {
            return Ok(scope.value_slot.ptr());
        }
    }
    match cg.current_fn_emplacement()? {
        Some(slot) => Ok(slot),
        None => cg.failure_scratch(),
    }
}

/// The tag field of a tagged callee's return — the whole value when the callee
/// answers with nothing else.
fn failure_tag<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    raw: Value<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    let tag = match raw.as_struct() {
        Some(pair) => cg.ir().extract_field(pair, 0, labels::LL_FAIL_TAG)?,
        None => raw,
    };
    Ok(downcast::expect_int(
        tag,
        "the failure tag is an integer — the signature declares it i64",
    )?)
}

/// Lower a call through a function value, invoked with the LLVM signature its
/// stamped `FunctionSig` gives.
///
/// That same signature decides the check: a thin value is a bare C code
/// address, which has no frame and no thread-local to leave a pending Axle
/// exception in. A fat (Axle) value may hold a closure that throws, and no
/// callee id exists to classify it by — and a value-called function is one
/// whose address is taken, so its signature never carries the failure
/// transport either.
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
    let fn_ty = cg.mcg.type_mapper.callable_fn_type(
        &sig.return_type,
        &param_refs,
        callee_value.shape(),
        FailShape::None,
    )?;
    let lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    let site = cg
        .ir()
        .call_through(fn_ty, callee_value, &lowered, LL_CALL)?;
    let raw = downcast::call_site_basic(site);
    let result = call_result(cg, raw, result_ty, FailShape::None)?;
    if !sig.abi.is_thin() {
        exceptions::emit_polled_unwind_check(cg, effect.unwind_replay())?;
    }
    Ok(result)
}

/// The value a call site yields, from its LLVM result and the type HIR expects.
///
/// A callee that returns void yields the canonical Unit placeholder (`i8 0`) so
/// the surrounding expression still has a value. A void callee where HIR
/// expected a non-Unit return is a sema bug: reported, rather than papered over
/// with a zero the LLVM verifier may or may not catch downstream.
///
/// A tagged callee's LLVM result is the pair, so the value HIR expects is its
/// second field — `tag == 0` is what makes it a result at all, and the caller
/// has branched on the tag before it reads one.
fn call_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    raw: Option<Value<'ctx>>,
    result_ty: &HirType,
    fail: FailShape,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(raw) = raw else {
        return match result_ty {
            HirType::Unit => Ok(cg.unit_placeholder()),
            _ => Err(internal_err(msg::callee_void_but_non_unit(result_ty))),
        };
    };
    if fail == FailShape::Tagged {
        return match raw.as_struct() {
            Some(pair) => Ok(cg.ir().extract_field(pair, 1, labels::LL_FAIL_VALUE)?),
            // `void ! E`: the return is the tag alone, and HIR expects no value.
            None => match result_ty {
                HirType::Unit => Ok(cg.unit_placeholder()),
                _ => Err(internal_err(msg::TAGGED_RETURN_NOT_A_PAIR)),
            },
        };
    }
    Ok(raw)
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

    fn int_lit(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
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
