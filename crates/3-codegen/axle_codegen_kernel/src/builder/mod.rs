//! [`FnBuilder`] — the HIR-agnostic IR-assembly carrier.
//!
//! Holds the LLVM `Context` and `Builder`. It borrows the builder immutably,
//! so a lowerer acquires one for a burst of plumbing (`let fb = cg.ir();
//! fb.append(…); fb.cond_br(…)`) and re-acquires it after any `&mut cg` step
//! (e.g. lowering a sub-expression). It never reads the HIR — the decision
//! *what* to emit is the caller's.
//!
//! # What the carrier holds, and what goes elsewhere
//!
//! It holds what a lowerer asks for **while it is emitting**: the instructions
//! it writes, and the representations and constants those instructions take as
//! operands. A door goes elsewhere only when its caller holds no builder — a
//! metadata stamp, a module-level definition, a target machine — and it then
//! goes on the carrier that caller already holds, never on a second one
//! invented for it.
//!
//! # One crossing, two verbs
//!
//! Everything the carrier answers with is in the kernel's own vocabulary —
//! [`Value`], [`Int`], [`Repr`] and their siblings — and the crossing to LLVM
//! is [`sealed::Wraps`]: `wrap` in, `llvm` out, both crate-private. A door goes
//! through [`FnBuilder::emit`], [`FnBuilder::emit_named`] or
//! [`FnBuilder::emit_at`], so the crossing is written once rather than at each
//! of them — and so is the block guard all three carry. Three ops stay outside,
//! each for a reason that is not "it was easier": a φ, emitted at a block's
//! start and carrying its own three refusals; the raw `alloca`, reachable only
//! through the entry-block door; and `insert_field`, whose LLVM answer is an
//! `AggregateValueEnum` no `Wraps` stands for, so it states the guard itself.
//! A type that claims more than a kind — [`Cond`], [`Addr`] — carries a public
//! `assume` beside it, which asks a different question and says so.

use std::cell::Cell;

use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::values::BasicValueEnum;

use sealed::Wraps;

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
    ctx: &'ctx Context,
    builder: &'a Builder<'ctx>,
    insertion: Cell<Insertion>,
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

mod abi64;
mod addr;
mod aggregate;
mod aligned;
mod arith;
mod assume_range;
mod atomics;
mod bitwise;
mod block;
mod block_ops;
mod bounds;
mod call_args;
mod callable;
mod calls_emit;
mod casts;
mod compare;
mod cond;
pub(crate) mod consts;
mod downcast;
mod error;
mod fat_ptr;
mod flags;
mod fp_flags;
mod gep;
mod instruction;
mod memory;
mod operand_guard;
mod ops;
mod overflow;
mod phi_seal;
mod position;
mod prefetch;
mod refusal;
mod repr;
mod repr_kinds;
pub(crate) mod sealed;
mod signature;
mod sizes;
mod symbol;
mod tagged;
mod type_family;
mod typed;
mod value;
mod vector;
mod window;
mod word;

pub use abi64::Abi64Encoding;
pub use addr::{Addr, ElemGep};
pub use assume_range::{IntBounds, RangeAssumeLabels};
pub use atomics::{CmpxchgOutcome, Ordering, RmwOp, SyncScope};
pub use block::Block;
pub use bounds::{
    GuardAbort, GuardEmission, GuardLabels, GuardSplit, InBounds, IndexProof, ProofOrigin,
    SplitLabels,
};
pub use call_args::{ArgMismatch, CallArgs, FnParams};
pub use callable::{code_fn_type, CallShape, Callee};
pub use compare::{FloatCmp, IntCmp, OrderRel, Signedness};
pub use cond::Cond;
pub use consts::SignFill;
pub use downcast::{
    call_site_basic, expect_array_type, expect_float, expect_float_type, expect_int,
    expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type, expect_vector,
    expect_vector_type, instruction_of,
};
pub(crate) use downcast::{expect_aggregate_struct, operand_value};
pub use error::{IrError, IrResult};
pub use fat_ptr::fat_pointer_type;
pub use flags::{FlaggedOp, IntWrapFlags};
pub use fp_flags::FastMath;
pub use instruction::{CallSite, Instruction};
pub use phi_seal::PhiSeal;
pub use prefetch::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
pub(crate) use refusal::{
    PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH, TERMINATED_GEP, TERMINATED_INSTRUCTION,
    TERMINATED_RET, TERMINATED_SWITCH,
};
pub(crate) use repr::int_type_of;
pub use repr::{
    ArrayRepr, FloatBits, FloatRepr, FnRepr, IntRepr, Packing, PointerRepr, Repr, StructRepr,
    VectorRepr,
};
pub use signature::{abi_fn_type, array_type_of, nth_param, AbiParam, AbiReturn, ShapedReturn};
pub use symbol::{Function, Global};
pub use tagged::tag_first_constant;
pub use type_family::Types;
pub use typed::TypedAs;
pub use value::{
    Array, Float, FloatOperand, FromValue, Int, IntOperand, Pointer, Struct, Value, Vector,
};
pub use window::{IntWindow, WindowGuard, WindowGuardLabels};
pub use word::{ByteSwap, WordLoad, WordShape, WordSpan};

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
    /// representation comes back an [`Int`], a cast to a float one a [`Float`].
    /// Without it each of those doors re-states in its body the narrowing it
    /// already stated in its signature.
    pub(crate) fn emit_at<T: TypedAs<'ctx>>(
        &self,
        instruction: impl FnOnce(&'a Builder<'ctx>) -> Result<BasicValueEnum<'ctx>, BuilderError>,
    ) -> IrResult<T::Value> {
        self.require_open_block(TERMINATED_INSTRUCTION)?;
        typed::at::<T>(sealed::Wraps::wrap(instruction(self.builder)?))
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
    /// written as an `emit` and states the guard itself.
    pub(in crate::builder) fn require_open_block(&self, invariant: &'static str) -> IrResult<()> {
        if self.insertion.get() == Insertion::Interior {
            return Ok(());
        }
        if self.is_terminated() {
            return Err(IrError::shape(invariant));
        }
        Ok(())
    }

    /// The guard of `Self::require_open_block` for a region door that must know
    /// it can end its first block *before* it appends blocks of its own: a door
    /// that appends and then meets the refusal leaves unterminated blocks in
    /// the function, and a refusal has to change nothing. `refused` names the
    /// door.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block already has a terminator.
    pub fn require_open_block_for(&self, refused: &'static str) -> IrResult<()> {
        self.require_open_block(refused)
    }
}

/// A `void(ptr)` definition, positioned at its entry block, with a [`FnBuilder`]
/// over it and the incoming pointer param as the base address. Everything an
/// address test needs; the body receives `(fb, base)`.
///
/// Defined once here rather than in each module that addresses memory: two
/// copies of a harness are two definitions of what "a base pointer" is, and a
/// test that passes against a different one proves less than it reads.
#[cfg(test)]
macro_rules! with_fn_builder {
    ($ctx:ident, $module:ident, $builder:ident, $fb:ident, $base:ident, $body:block) => {{
        let $ctx = $crate::ir::Context::new();
        let $module = $ctx.open_module("t");
        let $builder = $ctx.open_builder();
        let signature = $crate::calls::FnParams::new()
            .and($ctx.types().pointer())
            .fn_type_void($ctx.types());
        let f = $module.declare_function("f", signature, None);
        let $fb = $builder.ir();
        $fb.position($fb.append_in(f, "entry"));
        let $base = f
            .param(0)
            .and_then($crate::ir::Value::as_pointer)
            .expect("f has one pointer param");
        $body
    }};
}

#[cfg(test)]
pub(crate) use with_fn_builder;
