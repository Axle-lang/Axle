//! The strong-count slot itself: where it is, and the four shapes that move it.
//!
//! Split from the inc / dec paths because this is the half that transcribes
//! [`RefcountAtomicity`] and nothing else — no null guard, no overflow abort,
//! no drop diamond. Keeping it alone is what makes the atomic and the plain
//! spelling of one operation sit side by side, where a reader checks them
//! against `axle_runtime/src/mem/shared/refcount.rs` in one pass instead of finding one of
//! them inlined in a guard.
//!
//! Entry: a `shared<T>` **user** pointer — the address `axle_shared_alloc`
//! handed back, not the header base. Exit: the count's pre-operation value, so
//! the caller tests the value the operation observed rather than re-reading a
//! slot another thread may already have moved.

use axle_common::limits;
use axle_hir::RefcountAtomicity;

use axle_codegen_kernel::atomics::{Ordering, RmwOp};
use axle_codegen_kernel::downcast;
use axle_codegen_kernel::ir::{Addr, Int, Pointer};
use axle_codegen_kernel::types::IntRepr;

use crate::error::CodegenError;
use crate::hir_codegen::mem::ObjectHeaders;
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Strong count the last-drop compares against — i.e. the **pre-decrement**
/// value when the caller held the **last** strong reference and now owns the
/// drop (the subtraction returns the value before it ran, so `1` means the
/// count just reached zero). Sourced from the cross-crate protocol constant
/// (`axle_common::limits`) the runtime's `axle_refcount_decrement` return
/// encodes, so the drop sentinel cannot drift between the two.
pub(super) const REFCOUNT_LAST_DROP: u64 = limits::REFCOUNT_LAST_DROP as u64;

/// The invariant the strong-count slot's width is read under.
const COUNT_IS_AN_INT: &str = "the shared strong count is an integer field";

/// The strong-count slot of a `shared<T>` header, and the integer width it
/// holds — the pair every operation below needs, resolved once.
///
/// The width comes from the slot the constants are written to, not from a
/// second naming of it here: `axle_common::limits` states it once, beside the
/// offset it also decides, and the address carries it from there.
pub(super) struct StrongCount<'ctx> {
    /// Address of the `strong` field (`user_ptr - SHARED_HEADER_SIZE`). Private
    /// to this module: the guards outside it compare values, never addresses,
    /// so nothing out there has a reason to hold the slot.
    slot: Addr<'ctx>,
    /// The slot's integer type, for the `1` / `0` / `u32::MAX` constants the
    /// guards compare against.
    pub(super) repr: IntRepr<'ctx>,
}

impl<'ctx> StrongCount<'ctx> {
    /// Resolve the slot behind `user_ptr`. Delegates the address to
    /// [`ObjectHeaders::shared_strong_field`], the one door onto the
    /// refcount-header field offsets — this family never hand-writes the header
    /// arithmetic.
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

    /// `-1`, returning the value the decrement observed — the operand of both
    /// the underflow guard and the last-drop test.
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

    /// `atomicrmw add … monotonic` — the cross-thread-safe increment, a
    /// faithful transcription of the runtime `axle_refcount_increment`.
    /// `monotonic` is LLVM's spelling of the runtime's `Relaxed`: a
    /// strong-count bump needs no ordering of its own — the caller already
    /// holds a live strong reference, and the cross-thread happens-before is
    /// carried by the decrement's `Release` + the last-drop `Acquire` fence.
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

    /// Plain `load` + `add` + `store` — sound only for
    /// [`RefcountAtomicity::Plain`] (a class proven to never cross a `spawn`).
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

    /// `atomicrmw sub … release` — the cross-thread-safe decrement, a
    /// faithful transcription of the runtime `axle_refcount_decrement`.
    /// `Release` publishes any writes prior to the drop; the matching
    /// `Acquire` fence is emitted by the caller on the last-drop edge.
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

    /// Plain `load` + `sub` + `store` — sound only for
    /// [`RefcountAtomicity::Plain`].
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
