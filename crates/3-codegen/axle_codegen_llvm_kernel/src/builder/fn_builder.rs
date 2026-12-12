//! The [`FnBuilder`] carrier itself: the context + builder pair, where in its
//! block it writes, and the three emission doors every other door goes through.
//!
//! The doc of the module above says what the carrier holds and what goes
//! elsewhere; this file is the one place an LLVM answer becomes a kernel value.

use std::cell::Cell;

use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::values::BasicValueEnum;

use super::sealed::{self, Wraps};
use super::{Block, Function, IrError, IrResult, TypedAs, TERMINATED_INSTRUCTION};

/// Carrier over the LLVM context + builder for one function's IR
/// assembly. The "current function" is derived from the builder's
/// insert block, so acquiring a `FnBuilder` is cheap and infallible;
/// only the operations that need a function (e.g. [`FnBuilder::append`])
/// can fail when no block is positioned.
///
/// Every door answers [`IrResult`], and what can refuse belongs to the family
/// rather than to the door: a write into a terminated block, or a door that
/// needs the enclosing function where none is positioned; and LLVM's own
/// refusal, bridged once by `FnBuilder::emit`.
///
/// [`IrError`] names these and says why they share a type, so a door's own doc
/// is left for a refusal that is its alone.
pub struct FnBuilder<'ctx, 'a> {
    pub(super) ctx: &'ctx Context,
    pub(super) builder: &'a Builder<'ctx>,
    pub(super) insertion: Cell<Insertion>,
}

/// Where in its block a carrier writes.
///
/// The hazard the block guard exists for is emitting *after* a terminator, not
/// *into* a block that has one — the two coincide only at a block's end. A
/// hoist writing before the first instruction is sound however the block ends,
/// and the entry block it targets is terminated for the life of a built
/// function.
///
/// Held in a [`Cell`] because the placement is not fixed for a carrier's life:
/// the moves take `&self`, so each of them restates the answer rather than
/// leaving the field describing a position the builder has left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Insertion {
    /// Appending at the end of the insert block.
    AtEnd,
    /// Writing before an instruction inside it, on a detached builder.
    Interior,
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Emit through LLVM and answer in the kernel's vocabulary.
    ///
    /// The one place an LLVM answer becomes a kernel value. A door is
    /// `self.emit(|b| b.build_…(…))` or one of the two variants below, so the
    /// crossing is written once rather than at each door — and a door that
    /// forgot to make it would not compile.
    pub(crate) fn emit<R: sealed::Wraps<'ctx>>(
        &self,
        instruction: impl FnOnce(&'a Builder<'ctx>) -> Result<R::Llvm, BuilderError>,
    ) -> IrResult<R> {
        self.emit_named(TERMINATED_INSTRUCTION, instruction)
    }

    /// [`Self::emit`] for a door that can name itself in the refusal.
    ///
    /// The ops whose own spelling is the useful half of the message — a `br`,
    /// a `ret`, a `gep`. The guard is the same one and runs in the same place;
    /// what `invariant` buys is a reader who learns *which* op was refused
    /// without reading the backtrace.
    pub(crate) fn emit_named<R: sealed::Wraps<'ctx>>(
        &self,
        invariant: &'static str,
        instruction: impl FnOnce(&'a Builder<'ctx>) -> Result<R::Llvm, BuilderError>,
    ) -> IrResult<R> {
        self.require_open_block(invariant)?;
        Ok(R::wrap(instruction(self.builder)?))
    }

    /// Emit, and answer at the representation the operation was given.
    ///
    /// [`Self::emit`] answers at a kind the caller names; this one reads it off
    /// the type argument the instruction already took — a load at an integer
    /// representation comes back an [`Int`](super::Int), a cast to a float one a
    /// [`Float`](super::Float).
    /// Without it each of those doors re-states in its body the narrowing it
    /// already stated in its signature.
    pub(crate) fn emit_at<T: TypedAs<'ctx>>(
        &self,
        instruction: impl FnOnce(&'a Builder<'ctx>) -> Result<BasicValueEnum<'ctx>, BuilderError>,
    ) -> IrResult<T::Value> {
        self.require_open_block(TERMINATED_INSTRUCTION)?;
        super::types::typed::at::<T>(sealed::Wraps::wrap(instruction(self.builder)?))
    }

    /// Wrap a context + builder for IR assembly.
    ///
    /// Crate-private: a back end reaches a carrier through
    /// [`Builder::ir`](crate::ir::Builder::ir), so the LLVM pair it is built
    /// over never crosses the crate boundary.
    pub(crate) fn new(ctx: &'ctx Context, builder: &'a Builder<'ctx>) -> Self {
        Self {
            ctx,
            builder,
            insertion: Cell::new(Insertion::AtEnd),
        }
    }

    /// The same pair for a scratch builder whose placement the caller knows.
    /// Only the detached path in `position` mints one, and it passes the
    /// placement's own answer rather than a blanket exemption.
    pub(crate) fn placed(
        ctx: &'ctx Context,
        builder: &'a Builder<'ctx>,
        insertion: Insertion,
    ) -> Self {
        Self {
            ctx,
            builder,
            insertion: Cell::new(insertion),
        }
    }

    /// Record where the carrier now writes. The moves in `block_ops` and
    /// `position` call it, so the guard reads the builder's current placement
    /// rather than the one it was minted with.
    pub(crate) fn note_insertion(&self, insertion: Insertion) {
        self.insertion.set(insertion);
    }

    /// The function currently being built, from the insert block's
    /// parent.
    ///
    /// # Errors
    /// [`IrError::Shape`] when no block is positioned.
    pub fn current_function(&self) -> IrResult<Function<'ctx>> {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_parent())
            .map(Function::wrap)
            .ok_or_else(|| IrError::shape("no enclosing function is positioned"))
    }

    /// The block the builder is currently positioned at, if any.
    pub fn insert_block(&self) -> Option<Block<'ctx>> {
        self.builder.get_insert_block().map(Block::wrap)
    }

    /// `true` when the current block already has a terminator, so a
    /// fall-through branch would be rejected by LLVM. Also `false` when no
    /// block is positioned at all: "nothing to terminate" and "not yet
    /// terminated" read the same to a caller deciding whether to bridge, and an
    /// emission on an unpositioned builder fails with its own error.
    pub fn is_terminated(&self) -> bool {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }

    /// Guard for everything written at the end of a block: a second terminator,
    /// and equally an ordinary instruction inkwell would append *after* the
    /// terminator. Both are invalid IR that still links, so both are refused
    /// here as a typed error in every build profile. `invariant` names the
    /// refused op, or [`TERMINATED_INSTRUCTION`] when the emission door answers
    /// for a family. An [`Insertion::Interior`] carrier is exempt.
    ///
    /// Reachable outside the emission doors for the one op whose LLVM answer is
    /// not a kernel type — `insert_field`, which comes back an
    /// `AggregateValueEnum` no [`sealed::Wraps`] stands for, so it cannot be
    /// written as an `emit` and states the guard itself — and for a region door
    /// that must know it can end its first block *before* it appends blocks of
    /// its own: a door that appends and then meets the refusal leaves
    /// unterminated blocks in the function, and a refusal has to change nothing.
    pub(crate) fn require_open_block(&self, invariant: &'static str) -> IrResult<()> {
        if self.insertion.get() == Insertion::Interior {
            return Ok(());
        }
        if self.is_terminated() {
            return Err(IrError::shape(invariant));
        }
        Ok(())
    }
}
