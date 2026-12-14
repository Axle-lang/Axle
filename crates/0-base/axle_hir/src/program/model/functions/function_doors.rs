//! Write doors (CONV-040) for the facts `hir_analyses` and the transforms stamp
//! on a function.
//!
//! Each field stays `pub` so `..Default::default()` literals keep compiling;
//! the door is what names its writer: `git grep set_<fact>` lists every pass
//! that concludes it.

use std::collections::BTreeMap;

use axle_hir_core::ids::ParamId;
use axle_hir_core::tables::atomics::AtomicLowering;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop, Reach, Wait};

use crate::program::model::function::HirFunction;
use crate::program::HirAccessor;
use crate::stmt::HirBlock;

impl HirFunction {
    /// Stamp [`Self::escapes`] — the fact's one write door (CONV-040).
    /// `hir_analyses::may_throw` is the single pass that concludes it.
    pub fn set_escapes(&mut self, escapes: axle_hir_core::verdict::ErrorMask) {
        self.escapes = escapes;
    }

    /// Stamp [`Self::reach`] — the fact's one write door (CONV-040).
    /// `hir_passes::reach` is the single pass that concludes it.
    ///
    /// An unreached function loses its body and its locals here, in the same
    /// step, so no reader can meet a function stamped unreached that still
    /// carries code a later pass would analyse.
    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = reach;

        if reach == Reach::Unreached {
            self.body = HirBlock::new(Vec::new(), self.body.span);
            self.locals.clear();
        }
    }

    /// Stamp [`Self::accessor`] — the fact's one write door (CONV-040).
    /// `hir_analyses::bounds::relational::interproc::accessor_stamp` is the
    /// single pass that concludes it; `None` records that the body is not one.
    pub fn set_accessor(&mut self, accessor: Option<HirAccessor>) {
        self.accessor = accessor;
    }

    /// Stamp [`Self::returns_fresh_alloc`] with a verdict read off the return
    /// paths — the fact's concluding door.
    ///
    /// Two writers conclude it, never on the same body: `hir_passes::drop_insertion`
    /// from the return paths of a function with a body (it leaves a native alone),
    /// and the stdlib synthesis that restates the stamp a bodiless declaration's
    /// own compilation proved, through
    /// `axle_hir_exports::schema::HirFunctionExport::returns_fresh_alloc_stamp`.
    /// Each writes whole and unconditionally. The one writer that revisits a
    /// stamp is [`Self::withdraw_returns_fresh_alloc`], and it runs after
    /// `drop_insertion` by the schedule.
    pub fn set_returns_fresh_alloc(
        &mut self,
        returns_fresh_alloc: axle_hir_core::stamp::Stamped<bool>,
    ) {
        self.returns_fresh_alloc = returns_fresh_alloc;
    }

    /// Take back the freshness proof: the declared return it was about is gone.
    /// `hir_passes::async_lowering` alone calls it, when the resume function
    /// returns a code in place of the declared type. The stamp left is the
    /// conservative `false`: `drop_insertion` has already run, and a proof it
    /// made is never made again about a body that no longer returns the object.
    pub fn withdraw_returns_fresh_alloc(&mut self) {
        self.returns_fresh_alloc = axle_hir_core::stamp::Stamped::conservative(false);
    }

    /// Stamp [`Self::atomic_lowering`] — the fact's one write door.
    /// `hir_analyses::atomic_lowering` is the single pass that concludes it.
    pub fn set_atomic_lowering(&mut self, atomic_lowering: Option<AtomicLowering>) {
        self.atomic_lowering = atomic_lowering;
    }

    /// Stamp [`Self::async_frame_drops`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the locals it hoists into
    /// the frame.
    pub fn set_async_frame_drops(&mut self, async_frame_drops: Vec<AsyncFrameDrop>) {
        self.async_frame_drops = async_frame_drops;
    }

    /// Stamp [`Self::async_array_drops`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the array releases it finds
    /// in the frame-rewritten body.
    pub fn set_async_array_drops(&mut self, async_array_drops: Vec<AsyncFrameArrayDrop>) {
        self.async_array_drops = async_array_drops;
    }

    /// Stamp [`Self::async_result_drop`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the logical return type
    /// it replaces with a resume code.
    pub fn set_async_result_drop(&mut self, async_result_drop: Option<AsyncDropKind>) {
        self.async_result_drop = async_result_drop;
    }

    /// Stamp [`Self::return_nullability`] — the fact's one write door.
    /// `hir_passes::local_nullability` is the single pass that concludes it.
    pub fn set_return_nullability(
        &mut self,
        return_nullability: axle_hir_core::verdict::PointerNullability,
    ) {
        self.return_nullability = return_nullability;
    }

    /// Stamp [`Self::async_frame`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it when it replaces the body with
    /// the resume state machine over this frame type.
    pub fn set_async_frame(&mut self, async_frame: Option<axle_hir_core::ids::TypeId>) {
        self.async_frame = async_frame;
    }

    /// Stamp [`Self::effective_return_type`] outside the `main` promotion rule.
    /// `hir_passes::async_lowering` is the single caller: the resume function
    /// returns the `i64` resume code, not the logical `T`.
    pub fn set_effective_return_type(&mut self, effective_return_type: HirType) {
        self.effective_return_type = effective_return_type;
    }

    /// Stamp [`Self::wait`] after construction — the one write door once the
    /// function exists. A source function states it in its literal, read off
    /// its own `@wait`; an import synthesised from stdlib metadata states it
    /// here, from the export that carried it.
    pub fn set_wait(&mut self, wait: Wait) {
        self.wait = wait;
    }

    /// Stamp [`Self::writes_when_called`] — the fact's one write door
    /// (CONV-040). `hir_analyses::callee_writes` is the single pass that
    /// concludes it, once per window, overwriting every function.
    pub fn set_writes_when_called(&mut self, writes: axle_hir_core::verdict::CalleeWrites) {
        self.writes_when_called = writes;
    }

    /// Stamp [`Self::trait_release_body`] — the fact's one write door.
    /// `hir_passes::dispatch::shared_trait_destroy` is the single pass that concludes it.
    pub fn set_trait_release_body(
        &mut self,
        trait_release_body: axle_hir_core::verdict::TraitReleaseBody,
    ) {
        self.trait_release_body = trait_release_body;
    }

    /// Stamp [`Self::return_pointer_claim`] — the fact's one write door.
    /// `hir_analyses::return_pointer_claim` is the single pass that concludes it.
    pub fn set_return_pointer_claim(&mut self, claim: axle_hir_core::verdict::ReturnPointerClaim) {
        self.return_pointer_claim = claim;
    }

    /// Stamp [`Self::entry_buffer_counts`] — the fact's one write door.
    /// `hir_passes::loops::simd_multiversion::outline` is the single pass that
    /// concludes it, on the function it splits off.
    pub fn set_entry_buffer_counts(&mut self, counts: BTreeMap<ParamId, u64>) {
        self.entry_buffer_counts = counts;
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::stamp::{PassId, Reason, Stamped};

    use super::*;

    /// Reddens when the withdrawal leaves the proof (or its provenance) on a
    /// body whose declared return is gone: `noalias` would land on a resume code.
    #[test]
    fn test_withdraw_returns_fresh_alloc_puts_back_the_conservative_stamp() {
        let mut function = HirFunction::default();
        function.set_returns_fresh_alloc(Stamped::new(
            true,
            PassId::DropInsertion,
            Reason::EveryReturnPathFreshAlloc,
        ));
        function.withdraw_returns_fresh_alloc();
        assert_eq!(function.returns_fresh_alloc, Stamped::conservative(false));
    }
}
