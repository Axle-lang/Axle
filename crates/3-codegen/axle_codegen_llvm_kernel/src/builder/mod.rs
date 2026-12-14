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

mod blocks;
mod calls;
mod error;
mod fn_builder;
mod guards;
mod mem;
mod operand_guard;
mod operators;
mod position;
mod refusal;
pub(crate) mod sealed;
mod types;
pub(crate) mod values;

pub use blocks::block::Block;
pub use blocks::cond::Cond;
pub use blocks::phi_seal::PhiSeal;
pub use calls::call_args::{ArgMismatch, CallArgs, FnParams};
pub use calls::callable::{code_fn_type, CallShape, Callee};
pub use calls::signature::{
    abi_fn_type, array_type_of, nth_param, AbiParam, AbiReturn, ShapedReturn,
};
pub use error::{IrError, IrResult};
pub use fn_builder::FnBuilder;
pub(crate) use fn_builder::Insertion;
pub use guards::assume_range::{IntBounds, RangeAssumeLabels};
pub use guards::bounds::{
    GuardAbort, GuardEmission, GuardLabels, GuardSplit, InBounds, IndexProof, ProofOrigin,
    SplitLabels,
};
pub use guards::window::{IntWindow, WindowGuard, WindowGuardLabels};
pub use mem::addr::{Addr, ElemGep};
pub use mem::atomics::{CmpxchgOutcome, Ordering, RmwOp, SyncScope};
pub use mem::prefetch::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
pub use mem::word::{ByteSwap, WordLoad, WordShape, WordSpan};
pub use operators::abi64::Abi64Encoding;
pub use operators::compare::{FloatCmp, IntCmp, OrderRel, Signedness};
pub use operators::flags::{FlaggedOp, IntWrapFlags};
pub use operators::fp_flags::FastMath;
pub use operators::horizontal::LaneFold;
pub(crate) use refusal::{
    PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH, TERMINATED_GEP, TERMINATED_INSTRUCTION,
    TERMINATED_RET, TERMINATED_SWITCH,
};
pub use types::fat_ptr::fat_pointer_type;
pub(crate) use types::repr::int_type_of;
pub use types::repr::{
    ArrayRepr, FloatBits, FloatRepr, FnRepr, IntRepr, Packing, PointerRepr, Repr, StructRepr,
    VectorRepr,
};
pub use types::tagged::tag_first_constant;
pub use types::type_family::Types;
pub use types::typed::TypedAs;
pub use values::consts::SignFill;
pub use values::downcast::{
    call_site_basic, expect_array_type, expect_float, expect_float_type, expect_int,
    expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type, expect_vector,
    expect_vector_type, instruction_of,
};
pub(crate) use values::downcast::{expect_aggregate_struct, operand_value};
pub use values::instruction::{CallSite, Instruction};
pub use values::symbol::{Function, Global};
pub use values::value::{
    Array, Float, FloatOperand, FromValue, Int, IntOperand, Pointer, Struct, Value, Vector,
};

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
