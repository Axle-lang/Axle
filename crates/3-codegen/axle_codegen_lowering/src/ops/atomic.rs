//! Direct hardware-atomic lowering for the stdlib atomic-cell methods.
//!
//! Sema's `hir_analyses::atomic_lowering` stamps [`axle_hir_core::tables::atomics::AtomicLowering`] on
//! the `extern "C"` stub of `AtomicI32` / `AtomicI64` / `AtomicBoolean` methods.
//! When the call lowerer resolves such a callee it routes here instead of
//! emitting `call @<shim>`: the handle the receiver carries is the address of
//! the cell, so the method is one `atomicrmw` / `cmpxchg` / atomic access on it.
//!
//! Three facts of the native shim are kept, because a program may observe them:
//!
//! * every access carries the ordering sema stamped on the callee: sequentially
//!   consistent unless the method's name states a weaker one;
//! * a counter wraps, and the new value handed back is derived from the old one
//!   by a plain add or sub;
//! * a null handle (a default-constructed object) answers `0` / `false` and a
//!   store does nothing, so the access sits behind a null guard.
//!
//! Codegen reads the stamped fact off the callee and never inspects a symbol
//! name.
//!
//! A flag cell is one byte: LLVM has no atomic `i1`, so it is widened on
//! the way in and narrowed on the way out.

use axle_common::IntBits;
use axle_hir_core::tables::atomics::{AtomicCell, AtomicLowering, AtomicOperation, AtomicOrdering};

use axle_hir::expr::HirExpr;

use axle_codegen_llvm_kernel::atomics::{Ordering, RmwOp};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Int, Pointer, Value};
use axle_codegen_llvm_kernel::regions::{NullGuard, NullGuardLabels};
use axle_codegen_llvm_kernel::types::IntRepr;

use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::ProgramCodegen;

/// The two integer shapes of one cell: how it is stored, and how the program
/// sees it. They differ for a flag only.
#[derive(Clone, Copy)]
struct CellShape<'ctx> {
    /// What the atomic instruction operates on.
    storage: IntRepr<'ctx>,
    /// What the method's parameters and result are.
    value: IntRepr<'ctx>,
}

/// Everything a cell operation needs once the receiver is an address.
struct CellAccess<'ctx> {
    ptr: Pointer<'ctx>,
    shape: CellShape<'ctx>,
    /// The operands after the receiver, already at the program's width.
    operands: Vec<Int<'ctx>>,
}

/// Emits the atomic operation `atomic` names on the call's arguments, behind a
/// null guard.
///
/// `args` holds the receiver handle followed by the operands. Sema typed and
/// arity-checked the call, so a count or width that disagrees is sema↔codegen
/// drift, a typed internal error rather than a coercion.
pub(crate) fn lower<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    atomic: AtomicLowering,
    args: &[HirExpr],
) -> Result<Value<'ctx>, CodegenError> {
    let expected = 1 + atomic.operation.operand_count();
    if args.len() != expected {
        return Err(internal_err(msg::atomic_arity(
            atomic,
            expected,
            args.len(),
        )));
    }
    let shape = cell_shape(cg, atomic.cell);
    let mut lowered = Vec::with_capacity(args.len());
    for arg in args {
        let value = cg.lower_expr(arg)?;
        lowered.push(downcast::expect_int(value, msg::ATOMIC_OPERAND_NOT_INT)?);
    }
    let handle = lowered.remove(0);
    let word = cg.ir().int_type(IntBits::B64);
    if handle.repr() != word {
        return Err(internal_err(msg::atomic_handle_not_word(atomic)));
    }
    if lowered.iter().any(|operand| operand.repr() != shape.value) {
        return Err(internal_err(msg::atomic_operand_width(atomic)));
    }
    let ptr_ty = cg.pointer_type();
    let ptr = cg
        .ir()
        .int_to_ptr(handle, ptr_ty, labels::LL_ATOMIC_CELL_PTR)?;
    let guard = NullGuard::open(
        &cg.ir(),
        ptr,
        NullGuardLabels {
            compare: labels::LL_ATOMIC_IS_NULL,
            work: labels::LL_ATOMIC_CELL_BB,
            join: labels::LL_ATOMIC_DONE_BB,
        },
    )?;
    let access = CellAccess {
        ptr,
        shape,
        operands: lowered,
    };
    match emit_operation(cg, atomic, &access)? {
        Some(answer) => {
            // A compare-exchange answers a boolean whatever the cell holds.
            let answer_ty = match atomic.operation {
                AtomicOperation::CompareExchange => cg.ir().bool_type(),
                AtomicOperation::Load
                | AtomicOperation::Store
                | AtomicOperation::Increment
                | AtomicOperation::Decrement
                | AtomicOperation::AddDelta
                | AtomicOperation::Exchange => shape.value,
            };
            let none = cg.ir().const_exact(answer_ty, 0)?;
            Ok(guard.seal(
                &cg.ir(),
                answer_ty.into(),
                answer.into(),
                none.into(),
                labels::LL_ATOMIC_PHI,
            )?)
        }
        None => {
            guard.close(&cg.ir())?;
            Ok(cg.unit_placeholder())
        }
    }
}

/// The integer shapes `cell` is stored and seen as.
fn cell_shape<'ctx>(cg: &ProgramCodegen<'ctx, '_>, cell: AtomicCell) -> CellShape<'ctx> {
    let ir = cg.ir();
    match cell {
        AtomicCell::I32 => CellShape {
            storage: ir.int_type(IntBits::B32),
            value: ir.int_type(IntBits::B32),
        },
        AtomicCell::I64 => CellShape {
            storage: ir.int_type(IntBits::B64),
            value: ir.int_type(IntBits::B64),
        },
        AtomicCell::Flag => CellShape {
            storage: ir.int_type(IntBits::B8),
            value: ir.bool_type(),
        },
    }
}

/// Emits the instruction for `atomic` inside the guarded block; `None` is a
/// store, which answers nothing.
fn emit_operation<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    atomic: AtomicLowering,
    access: &CellAccess<'ctx>,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    let ir = cg.ir();
    let order = kernel_ordering(atomic.ordering);
    let CellAccess {
        ptr,
        shape,
        operands,
    } = access;
    let (ptr, shape) = (*ptr, *shape);
    match (atomic.cell, atomic.operation) {
        (_, AtomicOperation::Load) => {
            let stored = ir.atomic_load(shape.storage, ptr, order, labels::LL_ATOMIC_LOAD)?;
            Ok(Some(to_value(cg, shape, stored)?))
        }
        (_, AtomicOperation::Store) => {
            let stored = to_storage(cg, shape, operands[0])?;
            ir.atomic_store(ptr, stored, order)?;
            Ok(None)
        }
        (_, AtomicOperation::CompareExchange) => {
            let expected = to_storage(cg, shape, operands[0])?;
            let replacement = to_storage(cg, shape, operands[1])?;
            let outcome = ir.cmpxchg(ptr, expected, replacement, order, labels::LL_ATOMIC_CAS)?;
            Ok(Some(outcome.swapped.as_int()))
        }
        (AtomicCell::I32 | AtomicCell::I64, AtomicOperation::Exchange) => Ok(Some(ir.atomicrmw(
            RmwOp::Xchg,
            ptr,
            operands[0],
            order,
            labels::LL_ATOMIC_OLD,
        )?)),
        (AtomicCell::I32 | AtomicCell::I64, AtomicOperation::Increment) => {
            let one = ir.const_exact(shape.value, 1)?;
            let step = CounterStep {
                ptr,
                op: RmwOp::Add,
                amount: one,
                order,
            };
            counter_step(cg, step)
        }
        (AtomicCell::I32 | AtomicCell::I64, AtomicOperation::Decrement) => {
            let one = ir.const_exact(shape.value, 1)?;
            let step = CounterStep {
                ptr,
                op: RmwOp::Sub,
                amount: one,
                order,
            };
            counter_step(cg, step)
        }
        (AtomicCell::I32 | AtomicCell::I64, AtomicOperation::AddDelta) => {
            let step = CounterStep {
                ptr,
                op: RmwOp::Add,
                amount: operands[0],
                order,
            };
            counter_step(cg, step)
        }
        (
            AtomicCell::Flag,
            AtomicOperation::Exchange
            | AtomicOperation::Increment
            | AtomicOperation::Decrement
            | AtomicOperation::AddDelta,
        ) => Err(internal_err(msg::atomic_pairing_unsupported(atomic))),
    }
}

/// One `atomicrmw add|sub` on a counter cell.
struct CounterStep<'ctx> {
    ptr: Pointer<'ctx>,
    op: RmwOp,
    amount: Int<'ctx>,
    order: Ordering,
}

/// `atomicrmw add|sub` answering the **new** value: the instruction yields the
/// old one, so the step is applied to it again with the shim's wrapping add or sub.
fn counter_step<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    step: CounterStep<'ctx>,
) -> Result<Option<Int<'ctx>>, CodegenError> {
    let CounterStep {
        ptr,
        op,
        amount,
        order,
    } = step;
    let ir = cg.ir();
    let old = ir.atomicrmw(op, ptr, amount, order, labels::LL_ATOMIC_OLD)?;
    let new = match op {
        RmwOp::Sub => ir.int_sub(old, amount, labels::LL_ATOMIC_NEW)?,
        RmwOp::Add | RmwOp::Xchg => ir.int_add(old, amount, labels::LL_ATOMIC_NEW)?,
    };
    Ok(Some(new))
}

/// The back end's spelling of the ordering sema stamped.
fn kernel_ordering(stamped: AtomicOrdering) -> Ordering {
    match stamped {
        AtomicOrdering::SequentiallyConsistent => Ordering::SequentiallyConsistent,
        AtomicOrdering::Acquire => Ordering::Acquire,
        AtomicOrdering::Release => Ordering::Release,
        AtomicOrdering::AcquireRelease => Ordering::AcquireRelease,
    }
}

/// A program-width operand at the width the cell stores.
fn to_storage<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    shape: CellShape<'ctx>,
    value: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    if shape.storage == shape.value {
        return Ok(value);
    }
    Ok(cg
        .ir()
        .int_z_extend(value, shape.storage, labels::LL_ATOMIC_FLAG_WIDE)?)
}

/// A stored cell value at the width the program sees.
fn to_value<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    shape: CellShape<'ctx>,
    stored: Int<'ctx>,
) -> Result<Int<'ctx>, CodegenError> {
    if shape.storage == shape.value {
        return Ok(stored);
    }
    Ok(cg
        .ir()
        .int_truncate(stored, shape.value, labels::LL_ATOMIC_FLAG)?)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{HirStmt, HirStmtKind};

    use axle_codegen_llvm_kernel::ir::Context;

    use super::*;
    use crate::compile_hir_to_module;
    use crate::test_support::fn_from_stmts;

    #[test]
    fn test_kernel_ordering_maps_each_stamped_ordering_to_its_own() {
        assert_eq!(
            kernel_ordering(AtomicOrdering::SequentiallyConsistent),
            Ordering::SequentiallyConsistent
        );
        assert_eq!(kernel_ordering(AtomicOrdering::Acquire), Ordering::Acquire);
        assert_eq!(kernel_ordering(AtomicOrdering::Release), Ordering::Release);
        assert_eq!(
            kernel_ordering(AtomicOrdering::AcquireRelease),
            Ordering::AcquireRelease
        );
    }

    /// The native stub the probe calls. Declared, never defined: the lowering replaces
    /// the call, so the stub has no body to emit.
    const STUB_NAME: &str = "cell_op";

    fn lowering(
        cell: AtomicCell,
        operation: AtomicOperation,
        ordering: AtomicOrdering,
    ) -> AtomicLowering {
        AtomicLowering {
            cell,
            operation,
            ordering,
        }
    }

    fn arg(ty: &HirType, index: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            ty.clone(),
            HirExprKind::Param(ParamId::new(index)),
        )
    }

    fn add_params(f: &mut HirFunction, tys: &[HirType]) {
        for (i, ty) in tys.iter().enumerate() {
            f.params.push(HirParameter {
                id: ParamId::new(i as u32),
                name: format!("p{i}"),
                ty: ty.clone(),
                ..Default::default()
            });
        }
    }

    /// `fn probe(p0 : …) { cell_op(p0, …); }`, where `cell_op` is stamped with
    /// `lowering` and answers `answer_ty`. The receiver handle is the first argument.
    /// Answers the verified IR text, or the refusal.
    fn probe_atomic(
        lowering: AtomicLowering,
        arg_tys: &[HirType],
        answer_ty: HirType,
    ) -> Result<String, Vec<CodegenError>> {
        let mut stub = fn_from_stmts(STUB_NAME, answer_ty.clone(), vec![]);
        stub.is_native = true;
        stub.set_atomic_lowering(Some(lowering));
        add_params(&mut stub, arg_tys);
        let mut hir = HirProgram::new();
        let stub_id = hir.push_function(stub);

        let args = arg_tys
            .iter()
            .enumerate()
            .map(|(i, ty)| arg(ty, i as u32))
            .collect();
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            answer_ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(stub_id),
                args,
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let mut probe = fn_from_stmts(
            "probe",
            HirType::Unit,
            vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
        );
        add_params(&mut probe, arg_tys);
        hir.push_function(probe);

        let ctx = Context::new();
        let module = compile_hir_to_module(&hir, &ctx, "t")?;
        module.verify().unwrap();
        Ok(module.ir_text())
    }

    fn atomic_ir(lowering: AtomicLowering, arg_tys: &[HirType], answer_ty: HirType) -> String {
        probe_atomic(lowering, arg_tys, answer_ty).expect("the atomic access compiles")
    }

    #[test]
    fn test_atomic_load_i64_is_a_sequentially_consistent_atomic_load() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Load,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64],
            HirType::I64,
        );
        assert!(ir.contains("load atomic i64"), "IR was:\n{ir}");
        assert!(ir.contains("seq_cst"), "IR was:\n{ir}");
    }

    #[test]
    fn test_atomic_load_acquire_orders_the_load_acquire() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Load,
                AtomicOrdering::Acquire,
            ),
            &[HirType::I64],
            HirType::I64,
        );
        assert!(ir.contains("load atomic i64"), "IR was:\n{ir}");
        assert!(ir.contains("acquire"), "IR was:\n{ir}");
        assert!(
            !ir.contains("seq_cst"),
            "a weaker stamp must not be widened to seq_cst:\n{ir}"
        );
    }

    #[test]
    fn test_atomic_store_release_orders_the_store_release() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Store,
                AtomicOrdering::Release,
            ),
            &[HirType::I64, HirType::I64],
            HirType::Unit,
        );
        assert!(ir.contains("store atomic i64"), "IR was:\n{ir}");
        assert!(ir.contains("release"), "IR was:\n{ir}");
    }

    /// `incrementAndGet` is an `atomicrmw add` of one, and its answer is the old value
    /// plus one, computed in the cell's width.
    #[test]
    fn test_atomic_increment_i64_adds_one_to_the_old_value() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Increment,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64],
            HirType::I64,
        );
        assert!(ir.contains("atomicrmw add ptr"), "IR was:\n{ir}");
        assert!(ir.contains(" add i64 "), "IR was:\n{ir}");
        assert!(!ir.contains("atomicrmw sub"), "IR was:\n{ir}");
    }

    /// `decrementAndGet` is an `atomicrmw sub`, answered as the old value minus one.
    #[test]
    fn test_atomic_decrement_i64_subtracts_one_from_the_old_value() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Decrement,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64],
            HirType::I64,
        );
        assert!(ir.contains("atomicrmw sub ptr"), "IR was:\n{ir}");
        assert!(ir.contains(" sub i64 "), "IR was:\n{ir}");
        assert!(!ir.contains("atomicrmw add"), "IR was:\n{ir}");
    }

    #[test]
    fn test_atomic_add_delta_i32_adds_the_operand_to_the_old_value() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I32,
                AtomicOperation::AddDelta,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::I32],
            HirType::I32,
        );
        assert!(ir.contains("atomicrmw add ptr"), "IR was:\n{ir}");
        assert!(ir.contains(" add i32 "), "IR was:\n{ir}");
        assert!(!ir.contains("atomicrmw sub"), "IR was:\n{ir}");
    }

    /// `compareAndSet` answers a boolean, so the `cmpxchg` outcome is narrowed to `i1`
    /// whatever the cell's width.
    #[test]
    fn test_atomic_compare_exchange_i64_answers_a_bool_from_cmpxchg() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::CompareExchange,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::I64, HirType::I64],
            HirType::Bool,
        );
        assert!(ir.contains("cmpxchg ptr"), "IR was:\n{ir}");
        assert!(ir.contains("phi i1"), "IR was:\n{ir}");
    }

    #[test]
    fn test_atomic_exchange_i32_is_an_atomic_xchg() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I32,
                AtomicOperation::Exchange,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::I32],
            HirType::I32,
        );
        assert!(ir.contains("atomicrmw xchg ptr"), "IR was:\n{ir}");
    }

    /// LLVM has no atomic `i1`, so a flag is read as a byte and narrowed to a bool.
    #[test]
    fn test_atomic_flag_load_narrows_the_byte_to_a_bool() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::Flag,
                AtomicOperation::Load,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64],
            HirType::Bool,
        );
        assert!(ir.contains("load atomic i8"), "IR was:\n{ir}");
        assert!(ir.contains("trunc i8"), "IR was:\n{ir}");
    }

    /// The bool operand is widened to the byte the flag cell stores.
    #[test]
    fn test_atomic_flag_store_widens_the_bool_to_a_byte() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::Flag,
                AtomicOperation::Store,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::Bool],
            HirType::Unit,
        );
        assert!(ir.contains("zext i1"), "IR was:\n{ir}");
        assert!(ir.contains("store atomic i8"), "IR was:\n{ir}");
    }

    /// A null handle answers zero, so a load joins the access and the zero answer
    /// through a phi of the answer's width.
    #[test]
    fn test_atomic_load_guards_a_null_handle_with_a_zero_answer() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Load,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64],
            HirType::I64,
        );
        assert!(
            ir.contains("phi i64"),
            "a null-guarded load must join its zero answer:\n{ir}"
        );
    }

    /// A store answers nothing, so the null guard has no value to join.
    #[test]
    fn test_atomic_store_guards_a_null_handle_and_answers_nothing() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Store,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::I64],
            HirType::Unit,
        );
        assert!(
            !ir.contains("phi"),
            "a store must not join an answer:\n{ir}"
        );
    }

    #[test]
    fn test_atomic_increment_i32_stays_thirty_two_bits_wide() {
        let ir = atomic_ir(
            lowering(
                AtomicCell::I32,
                AtomicOperation::Increment,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64],
            HirType::I32,
        );
        assert!(ir.contains(" add i32 "), "IR was:\n{ir}");
        assert!(
            !ir.contains(" add i64 "),
            "an i32 cell must not compute in 64 bits:\n{ir}"
        );
    }

    /// A load takes only the handle, so a second operand is sema↔codegen drift and is
    /// refused rather than ignored.
    #[test]
    fn test_atomic_load_with_an_extra_operand_is_refused() {
        let result = probe_atomic(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Load,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::I64],
            HirType::I64,
        );
        assert!(result.is_err(), "a load with two arguments must be refused");
    }

    /// The handle must be a machine word: a narrower one cannot address the cell.
    #[test]
    fn test_atomic_load_with_a_narrow_handle_is_refused() {
        let result = probe_atomic(
            lowering(
                AtomicCell::I64,
                AtomicOperation::Load,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I32],
            HirType::I64,
        );
        assert!(result.is_err(), "a 32-bit handle must be refused");
    }

    #[test]
    fn test_atomic_store_operand_of_the_wrong_width_is_refused() {
        let result = probe_atomic(
            lowering(
                AtomicCell::I32,
                AtomicOperation::Store,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::I64],
            HirType::Unit,
        );
        assert!(
            result.is_err(),
            "a 64-bit operand into a 32-bit cell must be refused"
        );
    }

    /// A flag has no atomic exchange in the stdlib surface, so a pairing codegen cannot
    /// lower is refused as an internal error.
    #[test]
    fn test_atomic_flag_exchange_is_refused_as_unpaired() {
        let result = probe_atomic(
            lowering(
                AtomicCell::Flag,
                AtomicOperation::Exchange,
                AtomicOrdering::SequentiallyConsistent,
            ),
            &[HirType::I64, HirType::Bool],
            HirType::Bool,
        );
        assert!(result.is_err(), "a flag exchange must be refused");
    }
}
