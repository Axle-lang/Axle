//! The block an allocation obtained and a constructor that raises abandons.
//!
//! An allocation takes its storage before the constructor runs, so when the
//! constructor raises no local names the block and no stamped cleanup can reach
//! it. [`AbandonedBlock`] is the one value that says which block that is and who
//! owns it, and [`AbandonedBlock::release`] is the one door that gives it back,
//! so the unwind arm of a raising constructor transcribes a verdict instead of
//! choosing a release.
//!
//! Whether the block is released, and through which door, is the
//! [`AbandonedBlockRelease`] sema stamped on the allocation's unwind edge
//! (`hir_analyses::abandoned_release`, from the tier and the constructor's
//! `HirFunction::unwind_owner`); [`BlockOwner::of`] transcribes it.
//! The constructor's *arguments* are not a window: an allocation evaluates them
//! before it obtains the block (see `heap::lower_alloc`), so an argument that
//! raises abandons nothing.
//!
//! Entry: the block pointer and its owner. Exit: the storage released, with no
//! destructor run and no count touched.

use axle_hir::AbandonedBlockRelease;

use axle_codegen_kernel::ir::Pointer;

use super::refcount;
use super::tier_resolver::emit_buffer_free;
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// Who owns an abandoned block, and so which release returns it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::hir_codegen) enum BlockOwner {
    /// A plain heap block, returned with the `free` its scope exit uses.
    Heap,
    /// A refcounted block: its payload carries a header the plain `free` would
    /// not match.
    Shared,
}

impl BlockOwner {
    /// The owner the stamped release names, or `None` when the edge releases
    /// nothing.
    pub(in crate::hir_codegen) fn of(release: AbandonedBlockRelease) -> Option<Self> {
        match release {
            AbandonedBlockRelease::HeapFree => Some(BlockOwner::Heap),
            AbandonedBlockRelease::SharedRelease => Some(BlockOwner::Shared),
            AbandonedBlockRelease::Withheld => None,
        }
    }
}

/// An allocation's block, owed back if its constructor raises.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct AbandonedBlock<'ctx> {
    /// The pointer `allocate_storage` returned.
    pub block: Pointer<'ctx>,
    /// The release that matches the allocator that produced it.
    pub owner: BlockOwner,
}

impl<'ctx> AbandonedBlock<'ctx> {
    /// Emit the release of the block on the current path.
    pub(in crate::hir_codegen) fn release<'hir>(
        self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
    ) -> Result<(), CodegenError> {
        match self.owner {
            BlockOwner::Heap => emit_buffer_free(cg, self.block, None),
            BlockOwner::Shared => refcount::emit_unconstructed_block_release(cg, self.block),
        }
    }
}
