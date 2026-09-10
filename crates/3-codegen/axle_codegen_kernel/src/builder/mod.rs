//! [`FnBuilder`] — the HIR-agnostic IR-assembly carrier.
//!
//! Holds the LLVM `Context` and `Builder` and exposes the raw block /
//! branch / φ / memory operations a lowerer needs, named for intent.
//! It borrows the builder immutably, so a lowerer acquires one for a
//! burst of plumbing (`let fb = cg.ir(); fb.append(…); fb.cond_br(…)`)
//! and re-acquires it after any `&mut cg` step (e.g. lowering a
//! sub-expression). It never reads the HIR — the decision *what* to emit
//! is the caller's.

use inkwell::basic_block::BasicBlock;
use inkwell::builder::{Builder, BuilderError};
use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValue, BasicValueEnum, FunctionValue, InstructionValue};

/// An IR-assembly failure. Either an inkwell builder error (bad
/// positioning, malformed instruction) or a structural violation the
/// caller must surface (a diamond branch that yielded a value with no
/// live exit block). Mapped back to `CodegenError` by one `From` on the
/// codegen side.
#[derive(Debug)]
pub enum IrError {
    /// An underlying inkwell builder error.
    Builder(BuilderError),
    /// A structural invariant the assembly relies on was violated.
    Shape {
        /// The invariant, worded once as a `&'static str` so a matcher can
        /// compare against the same constant the refusal was built from and
        /// the wording stays a single source (CONV-008).
        invariant: &'static str,
        /// The datum only the kernel held at the refusal — *which* symbol
        /// drifted, *which* slot exceeded the arity, *which* predecessor
        /// carried the conflicting φ value. `None` when the invariant is the
        /// whole story. The back-end owns how (and whether) this is rendered;
        /// the kernel only refuses to throw it away.
        detail: Option<String>,
    },
    /// The **caller** handed an argument the operation is not defined on.
    ///
    /// Distinct from [`Self::Shape`], and the distinction is the point: a
    /// `Shape` says the assembled IR came out other than expected — something
    /// about LLVM, or about a value that travelled from elsewhere. This says the
    /// call itself was wrong before any IR existed, so the fix is at the call
    /// site and nowhere else. Collapsing the two sends a reader looking at the
    /// emitted module for a mistake that is in the line above it.
    IllegalArgument {
        /// The operation and the parameter it refused, worded once as a
        /// `&'static str` so a matcher compares against the same constant.
        what: &'static str,
        /// What the caller actually passed — the value that makes the refusal
        /// actionable rather than a category.
        got: String,
    },
}

impl IrError {
    /// An argument the operation is not defined on. `got` is rendered by the
    /// caller because only it knows how to name the value it passed.
    pub fn illegal_argument(what: &'static str, got: impl Into<String>) -> Self {
        IrError::IllegalArgument {
            what,
            got: got.into(),
        }
    }

    /// A structural refusal whose invariant is the whole story.
    pub fn shape(invariant: &'static str) -> Self {
        IrError::Shape {
            invariant,
            detail: None,
        }
    }

    /// A structural refusal carrying the dynamic datum the kernel held at
    /// the refusal site — the one place it is still known.
    ///
    /// These are the failures that happen while the *compiler* is being
    /// developed, where "a signature drifted somewhere" costs a bisect and
    /// "`llvm.assume` was declared `void(i1)` and requested `void(i32)`"
    /// costs nothing.
    pub fn shape_detail(invariant: &'static str, detail: impl Into<String>) -> Self {
        IrError::Shape {
            invariant,
            detail: Some(detail.into()),
        }
    }
}

impl From<BuilderError> for IrError {
    fn from(e: BuilderError) -> Self {
        IrError::Builder(e)
    }
}

/// Result of an IR-assembly operation.
pub type IrResult<T> = Result<T, IrError>;

/// A function declared with no body has no entry block to anchor an
/// allocation or a hoisted call at.
const NO_ENTRY_BLOCK: &str = "the function has no entry block";

/// The refusal each terminator-emitting op returns when the current block
/// already has a terminator. One `&'static str` per op — [`IrError::Shape`]
/// carries a static message, so the op name cannot be composed at the site;
/// spelling them here keeps the wording identical across the family instead
/// of drifting one literal at a time.
pub(crate) const TERMINATED_BR: &str = "br on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_COND_BR: &str = "cond_br on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_UNREACHABLE: &str = "unreachable on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_RET: &str = "ret on an already-terminated block";
/// See [`TERMINATED_BR`].
pub(crate) const TERMINATED_SWITCH: &str = "switch on an already-terminated block";
/// See [`TERMINATED_BR`]. Shared by the whole `getelementptr` family, whose
/// members are one op to a reader of the refusal.
pub(crate) const TERMINATED_GEP: &str = "gep on an already-terminated block";

/// The three ways a φ-node is malformed, worded once for both φ builders:
/// the one-shot [`FnBuilder::phi`] and the two-phase
/// [`PhiSeal`](phi_seal::PhiSeal). Each is invalid IR that still links, so
/// each is a returned error in every build profile — and each is the *same*
/// violation whichever builder hit it, so it reads the same in a diagnostic.
pub(crate) const PHI_EMPTY: &str =
    "phi: a φ-node needs at least one incoming edge (an empty φ is invalid IR)";
/// See [`PHI_EMPTY`].
pub(crate) const PHI_TYPE_MISMATCH: &str = "phi: an incoming value's type differs from the φ type";
/// See [`PHI_EMPTY`]. LLVM rejects a φ that names one predecessor twice with
/// two different values (the edge would have no defined value), so the pair
/// is refused here rather than at a downstream `verify()`.
pub(crate) const PHI_DUPLICATE_PRED: &str =
    "phi: two incoming edges from the same predecessor block carry different values";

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
mod arith;
mod block;
mod bounds;
mod call_args;
mod callable;
mod compare;
mod cond;
mod consts;
mod downcast;
mod fat_ptr;
mod flags;
mod fp_flags;
mod gep;
mod header_fields;
mod memory;
mod ops;
mod overflow;
mod phi_seal;
mod position;
mod prefetch;
mod signature;
mod sizes;
mod tagged;
mod vector;
mod window;

pub use abi64::Abi64Encoding;
pub use addr::{Addr, ElemGep};
pub use block::Block;
pub use bounds::{GuardAbort, GuardLabels, GuardSplit, InBounds, IndexProof, SplitLabels};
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
pub use fat_ptr::fat_pointer_type;
pub use flags::IntWrapFlags;
pub use fp_flags::{stamp_fast_math, stamp_fast_math_on_value, FastMath};
pub use ops::SyncScope;
pub use phi_seal::PhiSeal;
pub use prefetch::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
pub use signature::{abi_fn_type, array_type_of, nth_param, ShapedReturn};
pub use tagged::tag_first_constant;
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
    /// [`IrError::Shape`] when no block is positioned.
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

    /// Append a fresh basic block named `label` to the current function
    /// (derived from the insert block). Use [`Self::append_in`] when the
    /// builder may not be positioned at the target function yet.
    ///
    /// # Errors
    /// [`IrError::Shape`] when no function is positioned.
    pub fn append(&self, label: &str) -> IrResult<Block<'ctx>> {
        let f = self.current_function()?;
        Ok(Block::wrap(self.ctx.append_basic_block(f, label)))
    }

    /// Append a fresh basic block named `label` to `function`. Infallible
    /// — the function is explicit, so it needs no positioned insert block
    /// (the direct analogue of inkwell's `context.append_basic_block`).
    pub fn append_in(&self, function: FunctionValue<'ctx>, label: &str) -> Block<'ctx> {
        Block::wrap(self.ctx.append_basic_block(function, label))
    }

    /// `function`'s entry block — where every alloca belongs, and the anchor a
    /// hoisted call is placed at.
    ///
    /// One of the four places a [`Block`] comes into existence, the others
    /// being [`Self::append_in`], [`Self::insert_block`] and
    /// [`Self::block_of`]. A caller reaching past them for LLVM's own
    /// accessor is the hole this closes.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the function has no body to have an entry to.
    pub fn entry_block(&self, function: FunctionValue<'ctx>) -> IrResult<Block<'ctx>> {
        function
            .get_first_basic_block()
            .map(Block::wrap)
            .ok_or_else(|| IrError::shape(NO_ENTRY_BLOCK))
    }

    /// The block an instruction sits in.
    ///
    /// The one source that starts from a value rather than from a function or
    /// the builder's own position.
    pub fn block_of(&self, inst: InstructionValue<'ctx>) -> Option<Block<'ctx>> {
        inst.get_parent().map(Block::wrap)
    }

    /// Position the builder at the end of `bb`.
    pub fn position(&self, bb: Block<'ctx>) {
        self.builder.position_at_end(bb.raw());
    }

    /// Emit an unconditional branch to `dst`. Returns the branch
    /// instruction (callers that annotate it — e.g. loop branch weights —
    /// keep it; others discard with `?;`).
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`].
    pub fn br(&self, dst: Block<'ctx>) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block(TERMINATED_BR)?;
        Ok(self.builder.build_unconditional_branch(dst.raw())?)
    }

    /// Emit a conditional branch on `cond` to `then_bb` / `else_bb`.
    /// Returns the branch instruction (see [`Self::br`]).
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated;
    /// otherwise propagates an inkwell [`BuilderError`].
    pub fn cond_br(
        &self,
        cond: Cond<'ctx>,
        then_bb: Block<'ctx>,
        else_bb: Block<'ctx>,
    ) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block(TERMINATED_COND_BR)?;
        Ok(self
            .builder
            .build_conditional_branch(cond.as_int(), then_bb.raw(), else_bb.raw())?)
    }

    /// Cap the current (unreachable) block with `unreachable`.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated;
    /// otherwise propagates an inkwell [`BuilderError`].
    pub fn unreachable(&self) -> IrResult<()> {
        self.require_open_block(TERMINATED_UNREACHABLE)?;
        self.builder.build_unreachable()?;
        Ok(())
    }

    /// Build a φ-node of type `ty` with the given `(value, block)`
    /// incomings, named `label`.
    ///
    /// `incomings` must be non-empty, uniformly typed, and name no
    /// predecessor twice with two different values: each of those three is
    /// invalid IR that only `module.verify()` would reject downstream. The
    /// preconditions are caller-supplied at runtime, so they are enforced as
    /// returned [`IrError::Shape`]s in **every** build profile — a
    /// `debug_assert!` would compile out in release and let an invalid φ ship.
    /// Use [`Self::phi_seal`] for the two-phase loop-header case where
    /// incomings are added after the back-edge exists.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `incomings` is empty, an incoming value's type
    /// differs from `ty`, or two edges from the same block carry different
    /// values; otherwise propagates an inkwell [`BuilderError`].
    pub fn phi(
        &self,
        ty: BasicTypeEnum<'ctx>,
        incomings: &[(BasicValueEnum<'ctx>, Block<'ctx>)],
        label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        if incomings.is_empty() {
            return Err(IrError::shape(PHI_EMPTY));
        }
        if let Some((i, (v, _))) = incomings
            .iter()
            .enumerate()
            .find(|(_, (v, _))| v.get_type() != ty)
        {
            return Err(IrError::shape_detail(
                PHI_TYPE_MISMATCH,
                format!("edge {i} carries {}, the φ is {ty}", v.get_type()),
            ));
        }
        // Quadratic on purpose: a φ carries a handful of edges (two for a
        // diamond, three for a loop with a guard), so the pairwise scan costs
        // less than the set it would take to avoid it. Repeating a block with
        // the *same* value is legal — LLVM requires one entry per predecessor
        // edge — so only a conflicting pair is refused.
        if let Some(bb) = incomings.iter().enumerate().find_map(|(i, (v, bb))| {
            incomings[..i]
                .iter()
                .any(|(prev_v, prev_bb)| prev_bb == bb && prev_v != v)
                .then_some(bb)
        }) {
            return Err(IrError::shape_detail(
                PHI_DUPLICATE_PRED,
                format!("predecessor `{}`", bb.name()),
            ));
        }
        let phi = self.builder.build_phi(ty, label)?;
        let refs: Vec<(&dyn BasicValue<'ctx>, BasicBlock<'ctx>)> = incomings
            .iter()
            .map(|(v, bb)| (v as &dyn BasicValue<'ctx>, bb.raw()))
            .collect();
        phi.add_incoming(&refs);
        Ok(phi.as_basic_value())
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
