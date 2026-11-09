//! Call-site lowering: one arm per [`HirCallTarget`], each routing to the
//! lowerer that owns the shape.
//!
//! Two stamped facts gate [`exceptions::emit_post_call_unwind_check`]: the
//! **callee id**, for a target that resolves to a declaration, and the callee's
//! **ABI**, for a function value. A callee `may_throw` proved clean carries no
//! check, and neither does a bare C address, which cannot leave an Axle
//! exception.
//!
//! What the check *tests* is the other stamped fact: a callee whose signature
//! carries the failure returns a tag and the site branches on it, while a site
//! whose callee raises through the runtime slot (a foreign declaration, the one
//! shape that cannot honour the transport) probes that slot. The site also hands
//! the callee the frame's own failure record to write to (see
//! `ProgramCodegen::failure_record`).
//!
//! One call, one cache window: [`lower_call`] discharges what the callee owes
//! the block caches at the end of the arm — after it lowered its arguments,
//! never before them, or the loads that lowering recorded (`o.counter` read on
//! the way into `o.bump(o.counter)`) would outlive the callee that rewrote them.

use std::mem;

use axle_hir::{CallEffect, FunctionId, HirCallTarget, HirExpr, HirType, TailPosition};

use axle_codegen_kernel::calls::Callee;
use axle_codegen_kernel::compare::IntCmp;
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Function, Int, Value};

use super::{allocation, args, builtins, exceptions, trait_dispatch, ProgramCodegen};
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::hir_codegen::alloc::arena_inline;
use crate::hir_codegen::ctx::cache::block_cache_state::FailureSource;
use crate::hir_codegen::optimization::attrs::call_conv;
use crate::hir_codegen::read::function;
use crate::hir_codegen::types::{AbiParam, FailShape};
use crate::hir_codegen::{ops, vector_builtins};
use crate::labels;
use crate::labels::{LL_CALL, LL_FNVAL_CODE, LL_FNVAL_ENV};

/// What every call lowering reads off the call node besides its target.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct CallOperands<'a> {
    /// The argument expressions, receiver first for a method.
    pub args: &'a [HirExpr],
    /// The type HIR expects the call to yield.
    pub result_ty: &'a HirType,
    /// The facts sema stamped on the call node.
    pub effect: &'a CallEffect,
}

/// Lowers a call to the lowerer its [`HirCallTarget`] names.
pub(in crate::hir_codegen) fn lower_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    target: &HirCallTarget,
    operands: CallOperands<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let CallOperands { effect, .. } = operands;
    let result = match target {
        HirCallTarget::Function(id) => {
            // Sema's `intrinsic_lowering` stamps a faithful libm binding, which
            // lowers to the `@llvm.<op>.f64` intrinsic instead of a `call @<sym>`.
            if let Some(kind) = function::intrinsic(cg, *id) {
                ops::lower_float_intrinsic(cg, kind, operands.args)
            } else if let Some(kind) = function::atomic(cg, *id) {
                // A stdlib atomic cell reached as a plain call.
                ops::lower_atomic(cg, kind, operands.args)
            } else {
                let fn_val = cg.resolve_function(*id)?;
                lower_llvm_call(cg, fn_val, *id, operands)
            }
        }
        HirCallTarget::Builtin(id) => builtins::lower_builtin_call(cg, *id, operands.args),
        HirCallTarget::VectorBuiltin { shape, op } => {
            vector_builtins::lower(cg, *shape, *op, operands.args, effect.buffer_bytes)
        }
        HirCallTarget::Method { class, method } => {
            // The class's positional dispatch table names the body, and the
            // returned `FunctionId` gates the poll as for a free function.
            let (fn_val, fid) = cg.resolve_method_with_id(*class, *method)?;
            // A stdlib atomic-cell method is a class method, so it arrives here
            // and not through `Function`.
            if let Some(kind) = function::atomic(cg, fid) {
                ops::lower_atomic(cg, kind, operands.args)
            } else {
                lower_llvm_call(cg, fn_val, fid, operands)
            }
        }
        // Sema typed the receiver as a trait and resolved the contract slot; the
        // concrete body is selected at runtime by the receiver's `__type_id`.
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => trait_dispatch::lower(cg, *trait_id, *method_index, operands),
        HirCallTarget::Constructor(ty) => {
            // `Foo(args)` as a call means `new Foo(args)`. It always heap-allocates:
            // a stack-promoted construction arrives as `StackAlloc`, so the
            // receiver here genuinely escapes.
            let site =
                allocation::AllocSite::invoked(*ty, operands.args, effect.unwind_replay(), None);
            allocation::heap_alloc(cg, site)
        }
        HirCallTarget::Indirect(callee) => lower_indirect_call(cg, callee, operands),
        // An import is resolved at link time against another crate's symbol
        // table; there is no body here to call.
        HirCallTarget::Import(_) => Err(unsupported(msg::call_target_not_implemented(
            mem::discriminant(target),
        ))),
    }?;
    // After the arms, which lower the arguments: see the module doc.
    if !effect.preserves_caller_locals {
        cg.clear_local_load_cache();
    }
    // The stamp says control never comes back: sealing the block here makes every
    // store and branch a surrounding lowerer would emit on this path a skipped
    // one, whatever type the dead value was meant to have.
    if effect.never_returns() {
        cg.ir().unreachable()?;
    }
    Ok(result)
}

/// Emit a call to a resolved declaration, with the failure record a fallible
/// callee takes and the check that follows it.
///
/// The LLVM `tail` qualifier is stamped only on a site sema proved eligible
/// (tail-position `Return`, by-value-scalar arguments) — it permits TCO without
/// forcing it; `musttail` would need an ABI-match proof — and only when the
/// callee takes no failure record (the record points into this frame) and
/// cannot throw (the post-call unwind arm reads this frame's replay state,
/// which a tail call promises is gone).
fn lower_llvm_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    fn_val: Function<'ctx>,
    callee: FunctionId,
    operands: CallOperands<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let CallOperands {
        args,
        result_ty,
        effect,
    } = operands;
    let fail = function::fail_shape_of(cg, callee);
    let mut lowered = args::lower_args(cg, args, args::ArgProofs::Stamped(effect))?;
    if fail == FailShape::Tagged {
        lowered.push(cg.failure_record()?);
    }
    // The callee marks the arena cursor at its entry, so the fast path's bump
    // slot must reach the global first; the callee may then swap the active chunk
    // or rewind, so the slots are refilled after.
    arena_inline::sync_arena_cursor(cg)?;
    let site = cg.ir().call(fn_val, &lowered, LL_CALL)?;
    arena_inline::refill_chunk_slots(cg)?;
    let may_throw = cg.callee_may_throw(callee);
    if matches!(effect.tail_position, TailPosition::Tail) && fail == FailShape::None && !may_throw {
        site.mark_tail_call();
    }
    // The declaration (`functions::declare`) and this site read the same
    // `is_fastcc_eligible` predicate, so their conventions agree.
    call_conv::apply_to_call_site(cg, site, callee);
    let raw = downcast::call_site_basic(site);
    let tag = match (fail, raw) {
        (FailShape::Tagged, Some(value)) => Some(failure_tag(cg, value)?),
        _ => None,
    };
    let result = call_result(cg, CallReturn { raw, fail }, result_ty)?;
    if may_throw {
        match tag {
            // The tag says what a probe would, one instruction away and visible to
            // the optimiser.
            Some(tag) => {
                let raised = cg.ir().int_compare(
                    IntCmp::Ne,
                    tag,
                    cg.ir().const_u64(0),
                    labels::LL_FAIL_GUARD,
                )?;
                let failure = exceptions::RaisedFailure {
                    raised,
                    source: FailureSource::Record,
                };
                exceptions::emit_post_call_unwind_check(cg, effect.unwind_replay(), failure)?;
            }
            // A foreign callee cannot honour the transport and keeps the probe.
            None => exceptions::emit_polled_unwind_check(cg, effect.unwind_replay())?,
        }
    }
    Ok(result)
}

/// The tag field of a tagged callee's return, the whole value when the callee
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

/// Lowers a call through a function value, with the LLVM signature its stamped
/// `FunctionSig` gives.
///
/// That signature also decides the check: a thin value is a bare C code address
/// that cannot leave a pending Axle exception. A fat (Axle) value may hold a
/// closure that throws, and no callee id exists to classify it by; a
/// value-called function has its address taken, so its signature never carries
/// the failure transport either.
fn lower_indirect_call<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    callee: &HirExpr,
    operands: CallOperands<'_>,
) -> Result<Value<'ctx>, CodegenError> {
    let CallOperands {
        args,
        result_ty,
        effect,
    } = operands;
    let HirType::Function(sig) = &callee.ty else {
        return Err(internal_err(msg::INDIRECT_CALLEE_NOT_FUNCTION));
    };
    let param_refs: Vec<AbiParam<'_>> =
        sig.params.iter().map(AbiParam::of_function_value).collect();
    let callee_val = cg.lower_expr(callee)?;
    // The ABI sema stamped on the type says which shape this is; thin and fat
    // look alike in a register. A thin value *is* the code pointer; a fat one has
    // it in field 0 and the environment in field 1.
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
    let result = call_result(
        cg,
        CallReturn {
            raw,
            fail: FailShape::None,
        },
        result_ty,
    )?;
    if !sig.abi.is_thin() {
        exceptions::emit_polled_unwind_check(cg, effect.unwind_replay())?;
    }
    Ok(result)
}

/// What a call instruction returned and how its callee transports a failure.
struct CallReturn<'ctx> {
    /// The LLVM result, absent for a `void` callee.
    raw: Option<Value<'ctx>>,
    fail: FailShape,
}

/// The value a call site yields, from its LLVM result and the type HIR expects.
///
/// A void callee yields the Unit placeholder (`i8 0`) so the surrounding
/// expression still has a value; one where HIR expected a non-Unit return is a
/// sema bug, reported rather than papered over with a zero.
///
/// A tagged callee's LLVM result is the pair, so the expected value is its
/// second field; `tag == 0` makes it a result at all, and the caller has already
/// branched on the tag.
fn call_result<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    returned: CallReturn<'ctx>,
    result_ty: &HirType,
) -> Result<Value<'ctx>, CodegenError> {
    let CallReturn { raw, fail } = returned;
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
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirAllocStrategy, HirAllocation, HirBlock, HirCallExpr, HirCallTarget, HirExpr,
        HirExprKind, HirField, HirFieldExpr, HirFunction, HirLocal, HirNodeId, HirParameter,
        HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, LocalId, MethodId, ParamId,
        Visibility,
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

    /// How the single argument of the `o.bump(..)` call is written.
    #[derive(Debug, Clone, Copy)]
    enum BumpArgument {
        /// `o.counter` — a field read lowered as part of the call's arguments.
        Counter,
        /// `0` — no memory read on the way in.
        Zero,
    }

    /// `class C { counter : i32 }` plus `fn C::bump(self, x)` with an empty
    /// body. `main` binds `o : C = new C()`, calls `o.bump(<argument>)`, then
    /// reads `o.counter` once more, and returns it.
    fn method_call_ir(argument: BumpArgument) -> String {
        let mut hir = HirProgram::new();
        let class = hir.add_type(HirTypeDef::Class {
            name: "C".into(),
            base: None,
            traits: vec![],
            fields: vec![HirField {
                name: "counter".into(),
                ty: HirType::I32,
                span: Span::dummy(),
                visibility: Visibility::Public,
            }],
            methods: vec![FunctionId::new(0)],
            type_params: vec![],
            type_args: vec![],
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        });
        let handle_ty = HirType::HeapOwned(Box::new(HirType::User(class)));
        hir.push_function(HirFunction {
            name: "C::bump".into(),
            params: vec![
                HirParameter {
                    id: ParamId::new(0),
                    name: "self".into(),
                    ty: handle_ty.clone(),
                    ..Default::default()
                },
                HirParameter {
                    id: ParamId::new(1),
                    name: "x".into(),
                    ty: HirType::I32,
                    ..Default::default()
                },
            ],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![], Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        });

        let o = LocalId::new(0);
        let receiver = || {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                handle_ty.clone(),
                HirExprKind::Local(o),
            )
        };
        let counter = || {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::Field(HirFieldExpr {
                    receiver: Box::new(receiver()),
                    index: 0,
                    origin: class,
                    load_attrs: Default::default(),
                    bytes: Default::default(),
                }),
            )
        };
        let argument = match argument {
            BumpArgument::Counter => counter(),
            BumpArgument::Zero => int_lit(0),
        };
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            handle_ty.clone(),
            HirExprKind::HeapAlloc(HirAllocation {
                ty: class,
                args: vec![],
                strategy: HirAllocStrategy::LibcMalloc,
                ctor: Default::default(),
                escape: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            }),
        );
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Method {
                    class,
                    method: MethodId::new(0),
                },
                args: vec![receiver(), argument],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let main = HirFunction {
            name: "main".into(),
            locals: vec![HirLocal {
                id: o,
                name: "o".into(),
                ty: handle_ty.clone(),
                ..Default::default()
            }],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![
                    HirStmt::new(
                        HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                            local: o,
                            name: "o".into(),
                            ty: handle_ty.clone(),
                            init: Some(alloc),
                            mutability: Mutability::Mutable,
                        }),
                        Span::dummy(),
                    ),
                    HirStmt::new(HirStmtKind::Expression(call), Span::dummy()),
                    HirStmt::new(HirStmtKind::Return(Some(counter())), Span::dummy()),
                ],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        };
        hir.push_function(main);

        let ctx = Context::new();
        let m = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        m.verify().unwrap();
        m.ir_text()
    }

    /// How many `obj.field` loads the IR defines.
    fn field_load_count(ir: &str) -> usize {
        ir.lines()
            .filter(|line| line.contains("%f.load") && line.contains("= load "))
            .count()
    }

    /// `o.bump(o.counter)`: lowering the arguments records a load of
    /// `o.counter`, and the callee may rewrite it. The flush must follow the
    /// argument lowering — a flush placed before it leaves exactly that load
    /// live across the call, and the read after it answers with the pre-call
    /// value.
    #[test]
    fn test_method_call_invalidates_a_load_recorded_while_lowering_its_args() {
        let ir = method_call_ir(BumpArgument::Counter);
        assert!(
            ir.contains("C::bump"),
            "the method call must be emitted — IR was:\n{ir}",
        );
        assert_eq!(
            field_load_count(&ir),
            2,
            "the `o.counter` read after the call must reload, not forward the \
             value recorded while lowering the argument — IR was:\n{ir}",
        );
    }

    /// The control: `o.bump(0)` reads no field on the way in, so the read
    /// after the call is the only one — and it must be a real load.
    #[test]
    fn test_method_call_with_a_scalar_argument_keeps_one_field_load() {
        let ir = method_call_ir(BumpArgument::Zero);
        assert!(
            ir.contains("C::bump"),
            "the method call must be emitted — IR was:\n{ir}",
        );
        assert_eq!(
            field_load_count(&ir),
            1,
            "with no field read on the way in, the read after the call is the \
             only one and must be emitted — IR was:\n{ir}",
        );
    }
}
