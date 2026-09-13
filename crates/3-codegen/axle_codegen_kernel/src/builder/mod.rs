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
//! is [`sealed::Wraps`]: `wrap` in, `llvm` out, both crate-private. Every door
//! below is [`FnBuilder::emit`] or [`FnBuilder::emit_at`] over one LLVM call,
//! so the crossing is written once rather than at each of them. A type that
//! claims more than a kind — [`Cond`], [`Addr`] — carries a public `assume`
//! beside it, which asks a different question and says so.

use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::values::BasicValueEnum;

use sealed::Wraps;

/// Carrier over the LLVM context + builder for one function's IR
/// assembly. The "current function" is derived from the builder's
/// insert block, so acquiring a `FnBuilder` is cheap and infallible;
/// only the operations that need a function (e.g. [`FnBuilder::append`])
/// can fail when no block is positioned.
pub struct FnBuilder<'ctx, 'a> {
    ctx: &'ctx Context,
    builder: &'a Builder<'ctx>,
}

mod abi64;
mod addr;
mod aggregate;
mod arith;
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
mod ops;
mod overflow;
mod phi_seal;
mod position;
mod prefetch;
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

pub use abi64::Abi64Encoding;
pub use addr::{Addr, ElemGep};
pub use atomics::{Ordering, RmwOp, SyncScope};
pub use block::Block;
pub use bounds::{
    GuardAbort, GuardEmission, GuardLabels, GuardSplit, InBounds, IndexProof, SplitLabels,
};
pub use call_args::{ArgMismatch, CallArgs, FnParams};
pub use callable::{code_fn_type, CallShape};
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
pub(crate) use error::{
    PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH, TERMINATED_GEP, TERMINATED_RET,
    TERMINATED_SWITCH,
};
pub use fat_ptr::fat_pointer_type;
pub use flags::IntWrapFlags;
pub use fp_flags::{stamp_fast_math, stamp_fast_math_on_value, FastMath};
pub use gep::global_byte_offset;
pub use instruction::{CallSite, Instruction};
pub use phi_seal::PhiSeal;
pub use prefetch::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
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

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Emit through LLVM and answer in the kernel's vocabulary.
    ///
    /// The one place an LLVM answer becomes a kernel value. Every door below
    /// is `self.emit(|b| b.build_…(…))` and nothing else, so the crossing is
    /// written once rather than at each of them — and a door that forgot to
    /// make it would not compile.
    pub(crate) fn emit<R: sealed::Wraps<'ctx>>(
        &self,
        instruction: impl FnOnce(&'a Builder<'ctx>) -> Result<R::Llvm, BuilderError>,
    ) -> IrResult<R> {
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
        typed::at::<T>(sealed::Wraps::wrap(instruction(self.builder)?))
    }

    /// Wrap a context + builder for IR assembly.
    ///
    /// Crate-private: a back end reaches a carrier through
    /// [`Builder::ir`](crate::ir::Builder::ir), so the LLVM pair it is built
    /// over never crosses the crate boundary.
    pub(crate) fn new(ctx: &'ctx Context, builder: &'a Builder<'ctx>) -> Self {
        Self { ctx, builder }
    }

    /// The function currently being built, from the insert block's
    /// parent.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when no block is positioned.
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

    /// `true` when the current block already has a terminator (so a
    /// fall-through branch would be rejected by LLVM). Also `false` when
    /// no block is positioned at all — "nothing to terminate" and "not
    /// yet terminated" read the same to a caller deciding whether to
    /// bridge; an emission on an unpositioned builder still fails with
    /// its own `UnsetPosition` error.
    pub fn is_terminated(&self) -> bool {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_terminator())
            .is_some()
    }

    /// Guard for the terminator-emitting ops: emitting a second
    /// terminator produces invalid IR that only `module.verify()` would
    /// reject downstream, so it is refused here as a typed error in
    /// every build profile. `invariant` names the refused op.
    fn require_open_block(&self, invariant: &'static str) -> IrResult<()> {
        if self.is_terminated() {
            return Err(IrError::shape(invariant));
        }
        Ok(())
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
