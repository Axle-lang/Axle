//! [`Block`] — a basic block, as an emitter names one.
//!
//! An opaque handle: codegen holds it, hands it back to a builder op or a
//! region, and cannot reach LLVM's block API through it. That is the whole
//! point — a block is somewhere to emit *into*, and every question worth
//! asking about one is a question for the builder that owns it.
//!
//! # Why a newtype and not the inkwell type
//!
//! `BasicBlock` carries a dozen operations — erase it, move it, walk its
//! instructions, re-parent it — of which an emitter needs none, and each of
//! which is a way to invalidate state the builder and the caches are holding.
//! Wrapping it removes them from reach rather than asking every reader to know
//! which are safe here.
//!
//! Every public accessor below is a *read*, and each exists because a real
//! caller asked that question — none is offered on the chance someone might.
//! The one op that *changes* anything is crate-private: re-ordering, for the
//! region that sinks its cold blocks behind the hot ones so a dump reads in
//! the order control takes.

use inkwell::basic_block::BasicBlock;

use crate::builder::sealed::Wraps;
use crate::builder::{Function, Instruction};

/// A basic block in the function being emitted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Block<'ctx> {
    llvm: BasicBlock<'ctx>,
}

impl<'ctx> Block<'ctx> {
    /// Adopt an LLVM block. Crate-private: a `Block` exists because a builder
    /// op made one, so there is no way to name a block the emitter did not
    /// obtain from the kernel.
    pub(crate) fn wrap(block: BasicBlock<'ctx>) -> Self {
        Self { llvm: block }
    }

    /// The block behind the handle, for the kernel's own emission.
    pub(crate) fn llvm(self) -> BasicBlock<'ctx> {
        self.llvm
    }

    /// The function this block belongs to, or `None` for a block that has been
    /// detached from one.
    pub fn parent(self) -> Option<Function<'ctx>> {
        self.llvm.get_parent().map(Function::wrap)
    }

    /// The first instruction, or `None` for an empty block.
    ///
    /// The anchor an attribution walk starts from: a debug location is
    /// attached to instructions, so a block with none has nothing to carry it.
    pub fn first_instruction(self) -> Option<Instruction<'ctx>> {
        self.llvm.get_first_instruction().map(Instruction::wrap)
    }

    /// The last instruction, or `None` for an empty block.
    ///
    /// The other end of the pair an attribution walk brackets with.
    pub fn last_instruction(self) -> Option<Instruction<'ctx>> {
        self.llvm.get_last_instruction().map(Instruction::wrap)
    }

    /// The block's terminator, or `None` while it is still open.
    ///
    /// Asked of a block the caller is *not* positioned in — for the one it is,
    /// the builder answers with `is_terminated`.
    pub fn terminator(self) -> Option<Instruction<'ctx>> {
        self.llvm.get_terminator().map(Instruction::wrap)
    }

    /// `true` when no branch names this block.
    ///
    /// A merge nothing reaches is a block to drop rather than to seal: LLVM
    /// would keep it, and a reader of the dump would look for the path that
    /// leads there.
    pub fn is_unreferenced(self) -> bool {
        self.llvm.get_first_use().is_none()
    }

    /// Move this block to sit immediately after `other`.
    ///
    /// Crate-private: re-ordering is a presentation choice a region makes
    /// about blocks it owns, never something an emitter does to a block it was
    /// handed. `Err` when the two belong to different functions.
    pub(crate) fn move_after(self, other: Block<'ctx>) -> Result<(), ()> {
        self.llvm.move_after(other.llvm)
    }

    /// The block's label, as LLVM holds it.
    ///
    /// LLVM renames on collision, so this is what the printed IR says rather
    /// than what the caller asked for — which is the point at a site that
    /// reports a location back to a reader of that IR.
    pub fn name(self) -> String {
        self.llvm.get_name().to_string_lossy().into_owned()
    }
}
