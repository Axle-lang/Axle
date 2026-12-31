//! Write doors (CONV-040) for the facts `hir_analyses` and the transforms stamp
//! on a function.
//!
//! Each field stays `pub` so `..Default::default()` literals keep compiling;
//! the door is what names its writer: `git grep set_<fact>` lists every pass
//! that concludes it.

use std::collections::BTreeMap;

use axle_hir_core::ids::ParamId;
use axle_hir_core::stamp::Stamped;
use axle_hir_core::tables::atomics::AtomicLowering;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    ArrayElementCleanup, CalleeWrites, ErrorMask, FrameArrayDrop, FrameFieldDrop, MachineForm,
    PointerNullability, Reach, ReturnPointerClaim, ReturnedStorage, TraitReleaseBody,
    UnconsumedArray, ValueRelease, Wait,
};

use crate::program::model::function::HirFunction;
use crate::program::HirAccessor;
use crate::stmt::HirBlock;

impl HirFunction {
    /// Stamp [`Self::escapes`] — the fact's one write door (CONV-040).
    /// `hir_analyses::may_throw` is the single pass that concludes it.
    pub fn set_escapes(&mut self, escapes: ErrorMask) {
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

    /// Stamp [`Self::returned_storage`] with a verdict read off the return
    /// paths — the fact's concluding door.
    ///
    /// Two writers conclude it, never on the same body: `hir_passes::drop_insertion`
    /// from the return paths of a function with a body (it leaves a native alone),
    /// and the stdlib synthesis that restates the stamp a bodiless declaration's
    /// own compilation proved, through
    /// `axle_hir_exports::schema::HirFunctionExport::returned_storage_stamp`.
    /// Each writes whole and unconditionally. The one writer that revisits a
    /// stamp is [`Self::withdraw_returned_storage`], and it runs after
    /// `drop_insertion` by the schedule.
    pub fn set_returned_storage(&mut self, returned_storage: Stamped<ReturnedStorage>) {
        self.returned_storage = returned_storage;
    }

    /// Take back the proof: the declared return it was about is gone.
    /// `hir_passes::machine_lowering` alone calls it, when the resume function
    /// returns a code in place of the declared type. The stamp left is the
    /// conservative default: `drop_insertion` has already run, and a proof it
    /// made is never made again about a body that no longer returns the object.
    pub fn withdraw_returned_storage(&mut self) {
        self.returned_storage = Stamped::default();
    }

    /// `true` when the function returns an object allocated on every return path,
    /// which nothing else names: what earns the result `noalias`. An array or a
    /// `T | null` is left out, whatever its paths prove.
    pub fn returns_fresh_object(&self) -> bool {
        self.returned_storage.is_fresh_alloc() && matches!(self.return_type, HirType::HeapOwned(_))
    }

    /// Stamp [`Self::atomic_lowering`] — the fact's one write door.
    /// `hir_analyses::atomic_lowering` is the single pass that concludes it.
    pub fn set_atomic_lowering(&mut self, atomic_lowering: Option<AtomicLowering>) {
        self.atomic_lowering = atomic_lowering;
    }

    /// Stamp [`Self::frame_drops`] — the fact's one write door.
    /// `hir_passes::machine_lowering` concludes it from the locals it hoists into
    /// the frame.
    pub fn set_frame_drops(&mut self, frame_drops: Vec<FrameFieldDrop>) {
        self.frame_drops = frame_drops;
    }

    /// Stamp [`Self::frame_array_drops`] — the fact's one write door.
    /// `hir_passes::machine_lowering` concludes it from the array releases it finds
    /// in the frame-rewritten body.
    pub fn set_frame_array_drops(&mut self, frame_array_drops: Vec<FrameArrayDrop>) {
        self.frame_array_drops = frame_array_drops;
    }

    /// Stamp [`Self::machine_result_drop`] — the fact's one write door.
    /// `hir_passes::machine_lowering` concludes it from the logical return type
    /// it replaces with a resume code.
    pub fn set_machine_result_drop(&mut self, machine_result_drop: Option<ValueRelease>) {
        self.machine_result_drop = machine_result_drop;
    }

    /// Stamp [`Self::returned_array_cleanup`] — the fact's one write door.
    /// `drop_insertion` concludes it from the return paths; machine lowering
    /// takes it back from a body that returns a resume code.
    pub fn set_returned_array_cleanup(&mut self, cleanup: Option<ArrayElementCleanup>) {
        self.returned_array_cleanup = cleanup;
    }

    /// The release of the array this function hands its caller, for whoever ends
    /// up holding it alone; `None` when it returns none, or one it may not own.
    pub fn returned_array_release(&self) -> Option<ValueRelease> {
        let element_cleanup = self.returned_array_cleanup.clone()?;
        Some(ValueRelease::Array(Box::new(UnconsumedArray {
            array: self.return_type.peel_nullable().clone(),
            element_cleanup,
        })))
    }

    /// Stamp [`Self::return_nullability`] — the fact's one write door.
    /// `hir_passes::local_nullability` is the single pass that concludes it.
    pub fn set_return_nullability(&mut self, return_nullability: PointerNullability) {
        self.return_nullability = return_nullability;
    }

    /// Stamp [`Self::machine`] — the fact's one write door, for the pass that
    /// cuts a machine and the one that lowers it.
    pub fn set_machine(&mut self, machine: MachineForm) {
        self.machine = machine;
    }

    /// Stamp [`Self::effective_return_type`] outside the `main` promotion rule.
    /// `hir_passes::machine_lowering` is the single caller: the resume function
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
    pub fn set_writes_when_called(&mut self, writes: CalleeWrites) {
        self.writes_when_called = writes;
    }

    /// Stamp [`Self::trait_release_body`] — the fact's one write door.
    /// `hir_passes::dispatch::shared_trait_destroy` is the single pass that concludes it.
    pub fn set_trait_release_body(&mut self, trait_release_body: TraitReleaseBody) {
        self.trait_release_body = trait_release_body;
    }

    /// Stamp [`Self::return_pointer_claim`] — the fact's one write door.
    /// `hir_analyses::return_pointer_claim` is the single pass that concludes it.
    pub fn set_return_pointer_claim(&mut self, claim: ReturnPointerClaim) {
        self.return_pointer_claim = claim;
    }

    /// Stamp [`Self::entry_buffer_counts`] — the fact's one write door.
    /// The pass that moves a loop out into a function of its own is the single
    /// writer, on the function it splits off.
    pub fn set_entry_buffer_counts(&mut self, counts: BTreeMap<ParamId, u64>) {
        self.entry_buffer_counts = counts;
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::TypeId;
    use axle_hir_core::ty::ArraySize;

    use super::*;

    /// Reddens when the withdrawal leaves the proof (or its provenance) on a
    /// body whose declared return is gone: `noalias` would land on a resume code.
    #[test]
    fn test_withdraw_returned_storage_puts_back_the_conservative_stamp() {
        let mut function = HirFunction::default();
        function.set_returned_storage(ReturnedStorage::FreshAlloc.proven_by_return_paths());
        function.withdraw_returned_storage();
        assert_eq!(function.returned_storage, Stamped::default());
    }

    /// `noalias` needs an object made on every path: one handed back, a nullable
    /// one and an array never earn it.
    #[test]
    fn test_returns_fresh_object_asks_the_verdict_and_the_type() {
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let array = HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Dynamic,
        };
        let nullable = HirType::Nullable(Box::new(object.clone()));
        let cases = [
            (&object, ReturnedStorage::FreshAlloc, true),
            (&object, ReturnedStorage::SoleOwner, false),
            (&object, ReturnedStorage::Unproven, false),
            (&nullable, ReturnedStorage::FreshAlloc, false),
            (&array, ReturnedStorage::FreshAlloc, false),
        ];
        for (return_type, storage, fresh) in cases {
            let function = HirFunction {
                return_type: return_type.clone(),
                returned_storage: storage.proven_by_return_paths(),
                ..Default::default()
            };
            assert_eq!(
                function.returns_fresh_object(),
                fresh,
                "{storage:?} of {return_type:?}"
            );
        }
    }
}
