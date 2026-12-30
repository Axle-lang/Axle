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

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{CallerBuffers, TailPosition};

use axle_hir::expr::{CallEffect, HirCallTarget, HirExpr};

use axle_codegen_llvm_kernel::calls::Callee;
use axle_codegen_llvm_kernel::compare::IntCmp;
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{CallSite, Function, Int, Value};

use super::{allocation, args, builtins, exceptions, trait_dispatch, ProgramCodegen};
use crate::alloc::arena_inline;
use crate::ctx::cache::block_cache_state::FailureSource;
use crate::error::{internal_err, msg, unsupported, CodegenError};
use crate::labels;
use crate::labels::{LL_CALL, LL_FNVAL_CODE, LL_FNVAL_ENV};
use crate::optimization::attrs::call_conv;
use crate::read::function;
use crate::types::{AbiParam, FailShape};
use crate::{ops, vector_builtins};

/// What every call lowering reads off the call node besides its target.
#[derive(Clone, Copy)]
pub(crate) struct CallOperands<'a> {
    /// The argument expressions, receiver first for a method.
    pub args: &'a [HirExpr],
    /// The type HIR expects the call to yield.
    pub result_ty: &'a HirType,
    /// The facts sema stamped on the call node.
    pub effect: &'a CallEffect,
}

/// Lowers a call to the lowerer its [`HirCallTarget`] names.
pub(crate) fn lower_call<'ctx, 'hir>(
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
            } else if let Some(routine) = ops::offered_vector_math(cg, effect) {
                // Sema stamped the routine this method call computes; where the
                // function allows its kernels the call goes to the routine
                // itself, so the loop vectoriser can widen it.
                ops::lower_vector_math(cg, routine, operands)
            } else if let Some(kind) = function::atomic(cg, *id) {
                // A stdlib atomic cell reached as a plain call.
                ops::lower_atomic(cg, kind, operands.args)
            } else {
                let fn_val = cg.resolve_function(*id)?;
                lower_llvm_call(cg, fn_val, *id, operands)
            }
        }
        HirCallTarget::Builtin(id) => builtins::lower_builtin_call(cg, *id, operands.args),
        HirCallTarget::VectorBuiltin { shape, op } => vector_builtins::lower(
            cg,
            *shape,
            *op,
            operands.args,
            vector_builtins::LaneBuffer {
                bytes: effect.buffer_bytes,
                len_source: effect.buffer_len(),
            },
        ),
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
        match effect.caller_buffers() {
            CallerBuffers::Stay => cg.invalidate_loads_through_buffer(),
            CallerBuffers::MayMove => cg.clear_local_load_cache(),
        }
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
/// A failure record handed to the callee points into this frame, and the unwind
/// check that follows reads its replay state: either keeps the frame in use.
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

    // The callee's own stamps say how each argument crosses: the declaration and
    // this site read the same parameters. A callee the program does not carry
    // stamps nothing, and every argument then crosses as a value.
    let params = function::definition(cg, callee)
        .map(|f| f.params.as_slice())
        .unwrap_or(&[]);
    let mut lowered = args::lower_args_to(cg, args, args::ArgProofs::Stamped(effect), params)?;

    if fail == FailShape::Tagged {
        lowered.push(cg.failure_record()?);
    }

    // The callee marks the arena cursor at its entry, so the fast path's bump
    // slot must reach the global first; the callee may then swap the active chunk
    // or rewind, so the slots are refilled after.
    arena_inline::sync_arena_cursor(cg)?;
    let site = cg.ir().call(fn_val, &lowered, LL_CALL)?;
    arena_inline::refill_chunk_slots(cg)?;
    allow_tail_call(site, effect);

    // The declaration (`functions::declare`) and this site read the same
    // `is_fastcc_eligible` predicate, so their conventions agree.
    call_conv::apply_to_call_site(cg, site, callee);
    let raw = downcast::call_site_basic(site);
    let tag = match (fail, raw) {
        (FailShape::Tagged, Some(value)) => Some(failure_tag(cg, value)?),
        _ => None,
    };

    let result = call_result(cg, CallReturn { raw, fail }, result_ty)?;
    if cg.callee_may_throw(callee) {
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

/// Marks `site` with LLVM's `tail` when sema proved nothing needs this frame once
/// the callee has started.
///
/// The qualifier permits the jump without forcing it; `musttail` would need a
/// proof that both ABIs match.
fn allow_tail_call(site: CallSite<'_>, effect: &CallEffect) {
    match effect.tail_position {
        TailPosition::Tail => site.mark_tail_call(),
        TailPosition::No => {}
    }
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
    allow_tail_call(site, effect);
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
    use axle_hir_core::ids::{FunctionId, HirNodeId, ImportId, LocalId, MethodId, ParamId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::{FnAbi, FunctionSig, HirType};
    use axle_hir_core::verdict::{CallReturn, HirAllocStrategy, TailPosition};

    use axle_hir::expr::{
        CallEffect, HirAllocation, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFieldExpr,
    };
    use axle_hir::program::{
        HirField, HirFunction, HirLocal, HirParameter, HirProgram, HirTypeDef,
    };
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use crate::error::{msg, CodegenError};
    use crate::expr::compile_hir_to_module;
    use crate::test_support::fn_from_stmts as mk;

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
            HirExprKind::Call(axle_hir::expr::HirCallExpr {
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
                    index: FieldIndex::new(0),
                    origin: class,
                    load_attrs: Default::default(),
                    bytes: Default::default(),
                    receiver_storage: Default::default(),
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
                strategy: HirAllocStrategy::LibcUnzeroed,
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
                        HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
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

    /// `fn stop() : i32 { return 0; }`, the callee the probes below reach.
    fn returns_zero_fn(name: &str) -> HirFunction {
        mk(
            name,
            HirType::I32,
            vec![HirStmt::new(
                HirStmtKind::Return(Some(int_lit(0))),
                Span::dummy(),
            )],
        )
    }

    /// `fn probe() : i32 { return <callee>(); }`, the call carrying `effect`.
    fn probe_returning_call(target: HirCallTarget, effect: CallEffect) -> HirFunction {
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target,
                args: vec![],
                callee_span: Span::dummy(),
                effect,
            }),
        );
        mk(
            "probe",
            HirType::I32,
            vec![HirStmt::new(HirStmtKind::Return(Some(call)), Span::dummy())],
        )
    }

    /// The IR of `probe` calling `stop` under `effect`.
    fn probe_calling_stop_ir(effect: CallEffect) -> String {
        let mut hir = HirProgram::new();
        hir.push_function(returns_zero_fn("stop"));
        hir.push_function(probe_returning_call(
            HirCallTarget::Function(FunctionId::new(0)),
            effect,
        ));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        module.ir_text()
    }

    /// The `ret` instructions of a module, its callees' included.
    fn ret_count(ir: &str) -> usize {
        ir.lines()
            .filter(|line| line.trim_start().starts_with("ret "))
            .count()
    }

    /// A callee that never returns seals the block at the call, so the return
    /// the probe would emit after it is never written.
    #[test]
    fn test_call_to_a_never_returning_callee_drops_the_return_after_it() {
        let mut effect = CallEffect::default();
        effect.set_returns(CallReturn::NeverReturns);
        let ir = probe_calling_stop_ir(effect);
        assert_eq!(
            ret_count(&ir),
            1,
            "only the callee's own return may remain — IR was:\n{ir}",
        );
    }

    /// The control: a call that returns leaves the probe's return in place, so
    /// the count above is the sealing and not a miscount.
    #[test]
    fn test_call_to_a_returning_callee_keeps_the_return_after_it() {
        let ir = probe_calling_stop_ir(CallEffect::default());
        assert_eq!(
            ret_count(&ir),
            2,
            "the probe's return must follow its call — IR was:\n{ir}",
        );
    }

    /// A call sema stamped as a tail position carries the LLVM `tail` marker.
    #[test]
    fn test_tail_position_call_to_a_plain_callee_is_marked_tail() {
        let effect = CallEffect {
            tail_position: TailPosition::Tail,
            ..Default::default()
        };
        let ir = probe_calling_stop_ir(effect);
        assert!(ir.contains("tail call"), "IR was:\n{ir}");
    }

    /// The control: an unstamped call is not marked, so the marker comes from
    /// the stamp alone.
    #[test]
    fn test_non_tail_call_to_a_plain_callee_is_not_marked_tail() {
        let ir = probe_calling_stop_ir(CallEffect::default());
        assert!(!ir.contains("tail call"), "IR was:\n{ir}");
    }

    /// The IR of `probe` calling `stop` through a function value of this ABI, from
    /// a position sema stamped as a tail.
    fn probe_calling_stop_by_value_ir(abi: FnAbi) -> String {
        let sig = FunctionSig {
            params: vec![],
            return_type: Box::new(HirType::I32),
            is_variadic: false,
            abi,
        };
        let stop_as_value = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Function(sig),
            HirExprKind::FnValue(FunctionId::new(0)),
        );
        let effect = CallEffect {
            tail_position: TailPosition::Tail,
            ..Default::default()
        };
        let mut hir = HirProgram::new();
        hir.push_function(returns_zero_fn("stop"));
        hir.push_function(probe_returning_call(
            HirCallTarget::Indirect(Box::new(stop_as_value)),
            effect,
        ));
        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t").expect("must compile");
        module.verify().expect("valid IR");
        module.ir_text()
    }

    /// A bare C address leaves nothing to check after it, so its call in tail
    /// position may give the frame up like a direct one.
    #[test]
    fn test_tail_position_call_through_a_c_address_is_marked_tail() {
        let ir = probe_calling_stop_by_value_ir(FnAbi::C);
        assert!(ir.contains("tail call"), "IR was:\n{ir}");
    }

    /// A callee returning `void` cannot yield the `i32` the call site expects:
    /// that is a sema disagreement, refused with the type named.
    #[test]
    fn test_void_callee_where_a_value_is_expected_is_refused_naming_the_type() {
        let mut hir = HirProgram::new();
        hir.push_function(mk("hush", HirType::Unit, vec![]));
        hir.push_function(probe_returning_call(
            HirCallTarget::Function(FunctionId::new(0)),
            CallEffect::default(),
        ));
        let ctx = Context::new();
        let errors = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("a void callee cannot produce an i32 value");
        let expected = msg::callee_void_but_non_unit(&HirType::I32);
        assert!(
            errors.iter().any(|e| matches!(
                e,
                CodegenError::Internal { message } if *message == expected
            )),
            "got {errors:?}",
        );
    }

    /// An import has no body in this crate; it is refused as unsupported rather
    /// than lowered to a call that cannot link.
    #[test]
    fn test_import_call_target_is_refused_as_unsupported() {
        let mut hir = HirProgram::new();
        hir.push_function(probe_returning_call(
            HirCallTarget::Import(ImportId::new(0)),
            CallEffect::default(),
        ));
        let ctx = Context::new();
        let errors = compile_hir_to_module(&hir, &ctx, "t")
            .expect_err("an import target has no body to call");
        assert!(
            errors
                .iter()
                .any(|e| matches!(e, CodegenError::Unsupported { .. })),
            "got {errors:?}",
        );
    }
}
