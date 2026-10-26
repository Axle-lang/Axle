//! Direct hardware-atomic lowering for the stdlib atomic-cell methods.
//!
//! Sema's `hir_analyses::atomic_lowering` stamps [`axle_hir::AtomicLowering`] on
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
//! name. A flag cell is one byte: LLVM has no atomic `i1`, so it is widened on
//! the way in and narrowed on the way out.

use axle_common::IntBits;
use axle_hir::{AtomicCell, AtomicLowering, AtomicOperation, AtomicOrdering, HirExpr};

use axle_codegen_kernel::atomics::{Ordering, RmwOp};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Int, Pointer, Value};
use axle_codegen_kernel::regions::{NullGuard, NullGuardLabels};
use axle_codegen_kernel::types::IntRepr;

use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;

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
pub(in crate::hir_codegen) fn lower<'ctx, 'hir>(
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
    use super::*;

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
}
