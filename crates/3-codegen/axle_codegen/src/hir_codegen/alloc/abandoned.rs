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
//! `HirFunction::unwind_owner`); [`AbandonedBlock::owed`] transcribes it.
//! The constructor's *arguments* are not a window: an allocation evaluates them
//! before it obtains the block (see `heap::lower_alloc`), so an argument that
//! raises abandons nothing.
//!
//! Entry: the block pointer and its owner. Exit: the storage released, with no
//! destructor run and no count touched.

use axle_hir::AbandonedBlockRelease;

use axle_codegen_llvm_kernel::ir::Pointer;

use super::refcount;
use super::tier_resolver::emit_buffer_free;
use crate::error::CodegenError;
use crate::hir_codegen::ProgramCodegen;

/// An allocation's block, owed back if its constructor raises.
#[derive(Clone, Copy)]
pub(in crate::hir_codegen) struct AbandonedBlock<'ctx> {
    /// The pointer `allocate_storage` returned.
    block: Pointer<'ctx>,
    /// The release the stamp names: never [`AbandonedBlockRelease::Withheld`],
    /// which [`Self::owed`] answers with no block at all.
    release: AbandonedBlockRelease,
}

impl<'ctx> AbandonedBlock<'ctx> {
    /// The block the stamped `release` says is owed back, or `None` when the
    /// edge withholds it — the case that changes what the unwind arm may share.
    ///
    /// A dropped verdict would leave the unwind arm choosing its own release, so
    /// it is not ignorable.
    #[must_use = "None is the withheld verdict the unwind arm transcribes"]
    pub(in crate::hir_codegen) fn owed(
        block: Pointer<'ctx>,
        release: AbandonedBlockRelease,
    ) -> Option<Self> {
        match release {
            AbandonedBlockRelease::HeapFree | AbandonedBlockRelease::SharedRelease => {
                Some(AbandonedBlock { block, release })
            }
            AbandonedBlockRelease::Withheld => None,
        }
    }

    /// Emit the release of the block on the current path.
    ///
    /// A plain heap block goes back with the `free` its scope exit uses; a
    /// refcounted one through the refcounted release, since its payload carries
    /// a header the plain `free` would not match.
    pub(in crate::hir_codegen) fn release<'hir>(
        self,
        cg: &mut ProgramCodegen<'ctx, 'hir>,
    ) -> Result<(), CodegenError> {
        match self.release {
            AbandonedBlockRelease::HeapFree => emit_buffer_free(cg, self.block, None),
            AbandonedBlockRelease::SharedRelease => {
                refcount::emit_unconstructed_block_release(cg, self.block)
            }
            // `owed` builds no block for a withheld edge, and releasing nothing
            // is what the stamp says for one.
            AbandonedBlockRelease::Withheld => Ok(()),
        }
    }
}
