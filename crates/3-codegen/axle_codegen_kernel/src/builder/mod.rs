//! [`FnBuilder`] — the HIR-agnostic IR-assembly carrier.
//!
//! Holds the LLVM `Context` and `Builder` and exposes the raw block /
//! branch / φ / memory operations a lowerer needs, named for intent.
//! It borrows the builder immutably, so a lowerer acquires one for a
//! burst of plumbing (`let fb = cg.ir(); fb.append(…); fb.cond_br(…)`)
//! and re-acquires it after any `&mut cg` step (e.g. lowering a
//! sub-expression). It never reads the HIR — the decision *what* to emit
//! is the caller's.

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::values::FunctionValue;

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
mod consts;
mod downcast;
mod error;
mod fat_ptr;
mod flags;
mod fp_flags;
mod gep;
mod memory;
mod ops;
mod overflow;
mod phi_seal;
mod position;
mod prefetch;
mod signature;
mod sizes;
mod tagged;
mod typed;
mod vector;
mod window;

pub use abi64::Abi64Encoding;
pub use addr::{Addr, ElemGep};
pub use atomics::SyncScope;
pub use block::Block;
pub use bounds::{
    GuardAbort, GuardEmission, GuardLabels, GuardSplit, InBounds, IndexProof, SplitLabels,
};
pub use call_args::{ArgMismatch, CallArgs, FnParams};
pub use callable::{code_fn_type, CallShape};
pub use compare::{FloatCmp, IntCmp, OrderRel, Signedness};
pub use cond::Cond;
pub use consts::{int_type_of, opaque_ptr_type};
pub use downcast::{
    call_site_basic, expect_aggregate_struct, expect_array_type, expect_float, expect_float_type,
    expect_int, expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type,
    expect_vector, expect_vector_type, instruction_of, operand_value,
};
pub use error::{IrError, IrResult};
pub(crate) use error::{
    PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH, TERMINATED_GEP, TERMINATED_RET,
    TERMINATED_SWITCH,
};
pub use fat_ptr::fat_pointer_type;
pub use flags::IntWrapFlags;
pub use fp_flags::{stamp_fast_math, stamp_fast_math_on_value, FastMath};
pub use phi_seal::PhiSeal;
pub use prefetch::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
pub use signature::{abi_fn_type, array_type_of, nth_param, AbiParam, AbiReturn, ShapedReturn};
pub use tagged::tag_first_constant;
pub use typed::TypedAs;
pub use window::{IntWindow, WindowGuard, WindowGuardLabels};

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Wrap a context + builder for IR assembly.
    pub fn new(ctx: &'ctx Context, builder: &'a Builder<'ctx>) -> Self {
        Self { ctx, builder }
    }

    /// The function currently being built, from the insert block's
    /// parent.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when no block is positioned.
    pub fn current_function(&self) -> IrResult<FunctionValue<'ctx>> {
        self.builder
            .get_insert_block()
            .and_then(|b| b.get_parent())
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
        let $ctx = inkwell::context::Context::create();
        let $module = $ctx.create_module("t");
        let $builder = $ctx.create_builder();
        let ptr = $ctx.ptr_type(inkwell::AddressSpace::default());
        let f = $module.add_function("f", $ctx.void_type().fn_type(&[ptr.into()], false), None);
        let entry = $ctx.append_basic_block(f, "entry");
        $builder.position_at_end(entry);
        let $fb = $crate::builder::FnBuilder::new(&$ctx, &$builder);
        let $base = f
            .get_nth_param(0)
            .expect("f has one pointer param")
            .into_pointer_value();
        $body
    }};
}

#[cfg(test)]
pub(crate) use with_fn_builder;
