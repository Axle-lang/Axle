//! The strong-count slot itself and the four shapes that move it. It transcribes
//! [`RefcountAtomicity`] and nothing else (no null guard, overflow abort or drop
//! diamond), so the atomic and plain spelling of one operation sit side by side
//! to be checked against `axle_runtime/src/mem/shared/refcount.rs` in one pass.
//!
//! Entry: a `shared<T>` **user** pointer, not the header base. Exit: the count's
//! pre-operation value, so the caller tests what the operation observed rather
//! than re-reading a slot another thread may have moved.

use axle_common::limits;
use axle_hir::RefcountAtomicity;

use axle_codegen_llvm_kernel::atomics::{Ordering, RmwOp};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Addr, Int, Pointer};
use axle_codegen_llvm_kernel::types::IntRepr;

use crate::error::CodegenError;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// The pre-decrement value that means the caller held the **last** strong
/// reference. Shared with the runtime's `axle_refcount_decrement` return, so the
/// sentinel cannot drift between the two.
pub(super) const REFCOUNT_LAST_DROP: u64 = limits::REFCOUNT_LAST_DROP as u64;

/// The invariant the strong-count slot's width is read under.
const COUNT_IS_AN_INT: &str = "the shared strong count is an integer field";

/// The strong-count slot of a `shared<T>` header and its integer width, resolved
/// once from the header layout rather than named a second time here.
pub(super) struct StrongCount<'ctx> {
    /// Address of the `strong` field (`user_ptr - SHARED_HEADER_SIZE`). Private,
    /// since the guards compare values, never addresses.
    slot: Addr<'ctx>,
    /// The slot's integer type, for the constants the guards compare against.
    pub(super) repr: IntRepr<'ctx>,
}

impl<'ctx> StrongCount<'ctx> {
    /// The slot behind `user_ptr`, through [`ObjectHeaders::shared_strong_field`],
    /// the one door onto the header offsets.
    pub(super) fn of(
        cg: &mut ProgramCodegen<'ctx, '_>,
        user_ptr: Pointer<'ctx>,
    ) -> Result<Self, CodegenError> {
        let slot = cg
            .ir()
            .shared_strong_field(user_ptr, labels::LL_REFCOUNT_STRONG_GEP)?;
        let repr = downcast::expect_int_type(slot.holds(), COUNT_IS_AN_INT)?;
        Ok(Self { slot, repr })
    }

    /// `+1`, returning the value the increment observed.
    pub(super) fn increment(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        atomicity: RefcountAtomicity,
    ) -> Result<Int<'ctx>, CodegenError> {
        let one = cg.ir().const_exact(self.repr, 1)?;
        match atomicity {
            RefcountAtomicity::Atomic => self.inc_atomic(cg, one),
            RefcountAtomicity::Plain => self.inc_plain(cg, one),
        }
    }

    /// `-1`, returning the value the decrement observed: the operand of both the
    /// underflow guard and the last-drop test.
    pub(super) fn decrement(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        atomicity: RefcountAtomicity,
    ) -> Result<Int<'ctx>, CodegenError> {
        let one = cg.ir().const_exact(self.repr, 1)?;
        match atomicity {
            RefcountAtomicity::Atomic => self.dec_atomic(cg, one),
            RefcountAtomicity::Plain => self.dec_plain(cg, one),
        }
    }

    /// `atomicrmw add … monotonic`, mirroring the runtime's
    /// `axle_refcount_increment` (`Relaxed`). A bump needs no ordering of its
    /// own: the caller already holds a strong reference, and happens-before is
    /// carried by the decrement's `Release` and the last-drop `Acquire` fence.
    fn inc_atomic(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        one: Int<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        Ok(cg.ir().atomicrmw(
            RmwOp::Add,
            self.slot.ptr(),
            one,
            Ordering::Relaxed,
            labels::LL_REFCOUNT_INC,
        )?)
    }

    /// Plain `load` + `add` + `store`; sound only for [`RefcountAtomicity::Plain`]
    /// (a class proven never to cross a `spawn`).
    fn inc_plain(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        one: Int<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let cur = cg.ir().load_int_at(self.slot, labels::LL_REFCOUNT_INC)?;
        let next = cg.ir().int_add(cur, one, labels::LL_REFCOUNT_INC)?;
        cg.ir().store_at(self.slot, next)?;
        Ok(cur)
    }

    /// `atomicrmw sub … release`, mirroring the runtime's
    /// `axle_refcount_decrement`. `Release` publishes prior writes; the matching
    /// `Acquire` fence is the caller's, on the last-drop edge.
    fn dec_atomic(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        one: Int<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        Ok(cg.ir().atomicrmw(
            RmwOp::Sub,
            self.slot.ptr(),
            one,
            Ordering::Release,
            labels::LL_REFCOUNT_DEC,
        )?)
    }

    /// Plain `load` + `sub` + `store`; sound only for [`RefcountAtomicity::Plain`].
    fn dec_plain(
        &self,
        cg: &mut ProgramCodegen<'ctx, '_>,
        one: Int<'ctx>,
    ) -> Result<Int<'ctx>, CodegenError> {
        let cur = cg.ir().load_int_at(self.slot, labels::LL_REFCOUNT_DEC)?;
        let next = cg.ir().int_sub(cur, one, labels::LL_REFCOUNT_DEC)?;
        cg.ir().store_at(self.slot, next)?;
        Ok(cur)
    }
}

#[cfg(test)]
#[path = "count_tests.rs"]
mod tests;
