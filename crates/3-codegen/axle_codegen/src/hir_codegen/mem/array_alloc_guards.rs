//! The runtime guards an array allocation carries — the checks that stand
//! between a request and the header write that follows it.
//!
//! Three of them, and they answer three different questions about one request:
//! the count is not negative ([`emit_count_guard`]), the byte size it implies
//! does not wrap ([`super::array_size::array_total_bytes`], which owns its own
//! emission), and the allocator actually served it.
//!
//! The third is **not** a function here, and that is the point. A
//! `emit_null_guard(cg, ptr)` a caller has to remember to call is a guard that
//! holds until someone adds an allocator tier or a second emitter — and it did
//! not hold: it stood in front of one of the two heap-array emitters while the
//! other stored through the pointer with nothing between.
//!
//! So allocating is now [`ProgramCodegen::emit_checked_alloc`], which returns
//! the pointer *after* branching on null. There is no call that yields an
//! unchecked one, so there is nothing left to forget.
//!
//! Each aborts rather than continues, because every one of them stands in front
//! of a write through the returned pointer: a wrapped size under-allocates a
//! buffer whose header still records the full count, and a null return turns
//! the header store into a store to address zero. Both are heap-corruption
//! primitives, so neither may be allowed to proceed.
//!
//! All three route through [`emit_runtime_guard`], which owns the panic block,
//! the continuation, and the `RuntimeErrorGuard` branch-weight profile — so an
//! abort path is laid out off the hot path and every guard site here reads the
//! same way.

use axle_common::abi;

use axle_codegen_kernel::annotate::ProvenAlignment;
use axle_codegen_kernel::bounds::{GuardAbort, SplitLabels};
use axle_codegen_kernel::calls::CallArgs;
use axle_codegen_kernel::compare::{IntCmp, OrderRel};
use axle_codegen_kernel::heap::{self, AllocLabels, AllocRequest};
use axle_codegen_kernel::ir::{Function, Int, Pointer};

use crate::error::CodegenError;
use crate::hir_codegen::runtime_call::{emit_runtime_guard, GuardLabels};
use crate::hir_codegen::ProgramCodegen;
use crate::labels;

/// Abort when the requested element count is negative.
///
/// A zero count is *not* rejected: it is a valid empty allocation
/// (`header + 0` bytes, a header-only buffer). Only a negative count traps —
/// it underflows the unsigned byte-size product to a huge value.
pub(super) fn emit_count_guard<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    count_v: Int<'ctx>,
) -> Result<(), CodegenError> {
    let zero = count_v.repr().const_zero();
    let bad = cg.ir().int_compare(
        IntCmp::signed(OrderRel::Lt),
        count_v,
        zero,
        labels::LL_ARR_SIZE_CMP,
    )?;
    emit_runtime_guard(
        cg,
        bad,
        GuardLabels {
            panic: labels::LL_ARR_SIZE_PANIC,
            ok: labels::LL_ARR_SIZE_OK,
            abort: labels::LL_ARR_SIZE_ABORT,
        },
        abi::ARRAY_ALLOC_COUNT_NEGATIVE_MSG,
    )
}

impl<'ctx> ProgramCodegen<'ctx, '_> {
    /// Call an allocator and get back a pointer already known non-null.
    ///
    /// The refusal check is not a step after this one, it is inside it — the
    /// kernel emits the call, its attributes, the branch and the aborting
    /// block, and only then yields a pointer. There is no call that hands back
    /// an unchecked one.
    ///
    /// `resolve_tier` routes an array request to libc `malloc`, to `realloc` or
    /// to `__axle_runtime_huge_alloc`; all three answer null on refusal, so one
    /// entry point serves every tier. The message is its own: the other two
    /// guards name a request the program should not have made, this one a
    /// request the machine could not honour.
    ///
    /// `align` is the alignment the caller *proved* for the returned address —
    /// a [`ProvenAlignment`], so a value LLVM cannot encode, and one above what
    /// an allocator on these targets returns, are already unrepresentable by the
    /// time it arrives. The door transcribes the proof into the call's return
    /// attribute and re-proves nothing.
    pub(in crate::hir_codegen) fn emit_checked_alloc(
        &mut self,
        allocator: Function<'ctx>,
        args: &CallArgs<'ctx>,
        align: ProvenAlignment,
        dereferenceable: Option<u64>,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        self.emit_refusable_alloc(
            AllocRequest {
                allocator,
                args,
                align,
                dereferenceable,
            },
            &ARRAY_REFUSAL,
        )
    }

    /// The checked-allocation door with the refusal named by the caller.
    ///
    /// Every allocator this compiler calls answers null when the machine
    /// refuses, and every caller writes through the pointer next; the tiers
    /// differ only in which message the abort prints and which labels the
    /// guard carries.
    ///
    /// The arena's slow path is the other caller — it hands back null on a
    /// refused chunk, and the constructor stores that follow would otherwise
    /// run on address zero.
    pub(in crate::hir_codegen) fn emit_refusable_alloc(
        &mut self,
        req: AllocRequest<'ctx, '_>,
        refusal: &Refusal,
    ) -> Result<Pointer<'ctx>, CodegenError> {
        let msg_ptr = self.panic_message_ptr(refusal.message)?;
        let panic_fn = self.declare_runtime(abi::symbol::PANIC_MSG)?;
        Ok(heap::emit_checked_alloc(
            &self.ir(),
            req,
            refusal.labels(),
            GuardAbort {
                panic_fn,
                args: &CallArgs::new().and(msg_ptr.as_c_arg()),
            },
        )?)
    }
}

/// What a refused allocation prints, and the names its guard carries.
pub(in crate::hir_codegen) struct Refusal {
    /// The abort message, from `axle_common::abi`.
    pub message: &'static str,
    /// Names the allocator call.
    pub call: &'static str,
    /// Names the `icmp eq ptr … null`.
    pub compare: &'static str,
    /// The aborting block.
    pub abort_block: &'static str,
    /// The block execution continues in.
    pub ok_block: &'static str,
    /// Names the `axle_panic_msg` call inside the aborting block.
    pub abort_call: &'static str,
}

impl Refusal {
    fn labels(&self) -> AllocLabels<'static> {
        AllocLabels {
            call: self.call,
            compare: self.compare,
            split: SplitLabels {
                abort_block: self.abort_block,
                ok_block: self.ok_block,
            },
            abort_call: self.abort_call,
        }
    }
}

/// The array tiers' refusal: `malloc`, `calloc`, `realloc` and the huge tier.
const ARRAY_REFUSAL: Refusal = Refusal {
    message: abi::ARRAY_ALLOC_OUT_OF_MEMORY_MSG,
    call: labels::LL_NEW_ARRAY,
    compare: labels::LL_ARR_ALLOC_NULL,
    abort_block: labels::LL_ARR_ALLOC_NULL_PANIC,
    ok_block: labels::LL_ARR_ALLOC_NULL_OK,
    abort_call: labels::LL_ARR_ALLOC_NULL_ABORT,
};

#[cfg(test)]
#[path = "array_alloc_guards_tests.rs"]
mod tests;
