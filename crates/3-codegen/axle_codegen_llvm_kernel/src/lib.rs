#![deny(unsafe_code)]
#![deny(unreachable_pub)]
//! Layer: L3 — Infrastructure — language-agnostic back-end mechanism, below the lowering that drives it.
//! Depends on: axle_common (L0).
//!
//! LLVM IR construction kernel — the HIR-agnostic **mechanism** `axle_codegen`
//! builds its lowerers on. It owns the LLVM plumbing a back end would otherwise
//! repeat, and it names no Axle type: deciding *what* to emit stays with the
//! caller that reads the HIR, and this crate assembles what it is told to
//! (R-09).
//!
//! # The surface
//!
//! The root publishes namespaces, not names. Every item below reaches a caller
//! through exactly one of them — the implementation modules are private, so a
//! namespace is the only way in, and `deny(unreachable_pub)` makes an item no
//! namespace publishes a compile error rather than a door somebody meant to
//! open. Each namespace below documents what it answers.
//!
//! The namespaces exist so a call site can answer *where does this come from*.
//! A free function keeps its namespace the way `mem::take` does —
//! `downcast::expect_int(v)`, `types::array_type_of(elem, n)`,
//! `module::get_or_declare_fn(m, name, ty)` — while a type carries its own
//! domain and is written bare. A namespace groups by **job**, and a caller
//! asks *how do I name a type*, not *which file holds the type family*.
//!
//! The tree follows the surface. [`ir`], [`regions`], [`heap`], [`annotate`],
//! [`module`] and [`machine`] are folders whose `mod.rs` is the namespace. The
//! builder's files stay under `builder/`, because they reach the private state
//! of the carrier, and the namespaces they feed are published below. The surface and
//! the reasoning behind it are in `docs/internal/overview/kernels.md`.

mod builder;

pub mod annotate;
pub mod heap;
pub mod ir;
pub mod machine;
pub mod module;
pub mod regions;

#[cfg(test)]
mod tests;

/// The guard skeleton, and the proof it mints.
///
/// A compare, a cold block that calls and never returns, and an ok block
/// execution resumes in. [`InBounds`](bounds::InBounds) is the claim minted by
/// one guard and spent by one address computation, so an `inbounds` cannot rest
/// on a compare about another index.
pub mod bounds {
    pub use crate::builder::{
        GuardAbort, GuardEmission, GuardLabels, GuardSplit, InBounds, IndexProof, IntBounds,
        ProofOrigin, RangeAssumeLabels, SplitLabels, WindowGuard, WindowGuardLabels,
    };
}

/// Calls, and the signatures they imply.
///
/// [`CallArgs`](calls::CallArgs) holds a call's operands and derives the
/// parameter types from them, so the two cannot be stated apart;
/// [`FnParams`](calls::FnParams) is the same builder where there are no values
/// yet.
///
/// [`Callee`](calls::Callee) is the resolved function value a call goes
/// through — a variant per shape, the fat one carrying its environment, so the
/// call and the signature derived from it cannot disagree.
pub mod calls {
    pub use crate::builder::{
        abi_fn_type, code_fn_type, nth_param, AbiParam, AbiReturn, ArgMismatch, CallArgs,
        CallShape, Callee, FnParams, ShapedReturn,
    };
}

/// Reading a value, or an instruction, back — fallibly.
///
/// The [`IrResult`](ir::IrResult) alternative to inkwell's panicking
/// `into_*_value()`: the caller states the operand-kind invariant it holds, and
/// a mismatch surfaces as a named refusal instead of a panic.
pub mod downcast {
    pub use crate::builder::{
        call_site_basic, expect_array_type, expect_float, expect_float_type, expect_int,
        expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type,
        expect_vector, expect_vector_type, instruction_of,
    };
}

/// The LLVM types a back end names.
///
/// [`Types`](types::Types) is the family, reached from a
/// [`Context`](ir::Context) or from the carrier, and a width comes out of it as
/// an [`IntBits`](axle_common::IntBits) rather than a spelling — that is the
/// difference between the two that can be checked.
///
/// The free doors beside it settle a decision the site would otherwise re-make:
/// a fat pointer's field order, the refusal on a count past LLVM's `u32`, and
/// the constant an enum's tag-only case is.
pub mod types {
    pub use crate::builder::{
        array_type_of, fat_pointer_type, tag_first_constant, ArrayRepr, FloatBits, FloatRepr,
        FnRepr, IntRepr, Packing, PointerRepr, Repr, StructRepr, TypedAs, Types, VectorRepr,
    };
}

/// The relation, and how the operands are read.
///
/// A comparison names what it means in the language rather than LLVM's token,
/// and [`Signedness`](compare::Signedness) is what decides the answer where the
/// bits alone cannot.
pub mod compare {
    pub use crate::builder::{FloatCmp, IntCmp, OrderRel, Signedness};
}

/// Reconciling two widths that have to meet, and the flags that ride along.
///
/// Both halves of a widening are invisible once wrong: a site that moves the
/// wrong operand still type-checks and computes at the narrow width, and a `u32`
/// sign-extended sets thirty-two high bits an `and` then keeps.
pub mod widths {
    pub use crate::builder::{Abi64Encoding, FlaggedOp, IntWindow, IntWrapFlags, SignFill};
}

/// How far an operation synchronises.
///
/// A narrowing of LLVM's vocabulary to the scopes a back end has a use for.
pub mod atomics {
    pub use crate::builder::{CmpxchgOutcome, Ordering, RmwOp, SyncScope};
}

/// The fast-math bundle, and its stamping.
///
/// The layout, the opcode guard, and the refusal that guard licenses discarding.
/// *Which* bundle a source-level floating-point mode has earned stays with the
/// back end, because that names a type only the language has.
pub mod fp {
    pub use crate::builder::FastMath;
}

/// The horizontal reduction of a float lane bundle: the fixed halving tree
/// the language defines a float `sum` / `max` / `min` by, and the pairwise
/// step it folds with.
pub mod horizontal {
    pub use crate::builder::LaneFold;
}

/// Word accesses into a byte buffer: the span guard, the unaligned load and
/// store, and the byte swap an order other than the target's needs.
pub mod word {
    pub use crate::builder::{ByteSwap, WordLoad, WordShape, WordSpan};
}

/// The prefetch hint, spelled as three independent axes.
///
/// Read or write, which cache, how local — three positional integers in LLVM's
/// intrinsic, and three named values here.
pub mod prefetch {
    pub use crate::builder::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
}
