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
use inkwell::values::{BasicValue, BasicValueEnum, FunctionValue, InstructionValue, IntValue};

/// An IR-assembly failure. Either an inkwell builder error (bad
/// positioning, malformed instruction) or a structural violation the
/// caller must surface (a diamond branch that yielded a value with no
/// live exit block). Mapped back to `CodegenError` by one `From` on the
/// codegen side.
#[derive(Debug)]
pub enum IrError {
    /// An underlying inkwell builder error.
    Builder(BuilderError),
    /// A structural invariant the assembly relies on was violated; the
    /// `&'static str` names it for the codegen-side diagnostic.
    Shape(&'static str),
}

impl From<BuilderError> for IrError {
    fn from(e: BuilderError) -> Self {
        IrError::Builder(e)
    }
}

/// Result of an IR-assembly operation.
pub type IrResult<T> = Result<T, IrError>;

/// Carrier over the LLVM context + builder for one function's IR
/// assembly. The "current function" is derived from the builder's
/// insert block, so acquiring a `FnBuilder` is cheap and infallible;
/// only the operations that need a function (e.g. [`FnBuilder::append`])
/// can fail when no block is positioned.
pub struct FnBuilder<'ctx, 'a> {
    ctx: &'ctx Context,
    builder: &'a Builder<'ctx>,
}

mod arith;
mod downcast;
mod fat_ptr;
mod gep;
mod ops;
mod overflow;
mod phi_seal;
mod vector;

pub use downcast::{
    call_site_basic, expect_aggregate_struct, expect_array_type, expect_float, expect_float_type,
    expect_int, expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type,
    expect_vector, expect_vector_type,
};
pub use fat_ptr::fat_pointer_type;
pub use gep::ElemGep;
pub use phi_seal::PhiSeal;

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
            .ok_or(IrError::Shape("no enclosing function is positioned"))
    }

    /// The block the builder is currently positioned at, if any.
    pub fn insert_block(&self) -> Option<BasicBlock<'ctx>> {
        self.builder.get_insert_block()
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
            return Err(IrError::Shape(invariant));
        }
        Ok(())
    }

    /// Append a fresh basic block named `label` to the current function
    /// (derived from the insert block). Use [`Self::append_in`] when the
    /// builder may not be positioned at the target function yet.
    ///
    /// # Errors
    /// [`IrError::Shape`] when no function is positioned.
    pub fn append(&self, label: &str) -> IrResult<BasicBlock<'ctx>> {
        let f = self.current_function()?;
        Ok(self.ctx.append_basic_block(f, label))
    }

    /// Append a fresh basic block named `label` to `function`. Infallible
    /// — the function is explicit, so it needs no positioned insert block
    /// (the direct analogue of inkwell's `context.append_basic_block`).
    pub fn append_in(&self, function: FunctionValue<'ctx>, label: &str) -> BasicBlock<'ctx> {
        self.ctx.append_basic_block(function, label)
    }

    /// Position the builder at the end of `bb`.
    pub fn position(&self, bb: BasicBlock<'ctx>) {
        self.builder.position_at_end(bb);
    }

    /// Emit an unconditional branch to `dst`. Returns the branch
    /// instruction (callers that annotate it — e.g. loop branch weights —
    /// keep it; others discard with `?;`).
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`].
    pub fn br(&self, dst: BasicBlock<'ctx>) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block("br on an already-terminated block")?;
        Ok(self.builder.build_unconditional_branch(dst)?)
    }

    /// Emit a conditional branch on `cond` to `then_bb` / `else_bb`.
    /// Returns the branch instruction (see [`Self::br`]).
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated;
    /// otherwise propagates an inkwell [`BuilderError`].
    pub fn cond_br(
        &self,
        cond: IntValue<'ctx>,
        then_bb: BasicBlock<'ctx>,
        else_bb: BasicBlock<'ctx>,
    ) -> IrResult<InstructionValue<'ctx>> {
        self.require_open_block("cond_br on an already-terminated block")?;
        Ok(self
            .builder
            .build_conditional_branch(cond, then_bb, else_bb)?)
    }

    /// Cap the current (unreachable) block with `unreachable`.
    ///
    /// # Errors
    /// [`IrError::Shape`] when the current block is already terminated;
    /// otherwise propagates an inkwell [`BuilderError`].
    pub fn unreachable(&self) -> IrResult<()> {
        self.require_open_block("unreachable on an already-terminated block")?;
        self.builder.build_unreachable()?;
        Ok(())
    }

    /// Build a φ-node of type `ty` with the given `(value, block)`
    /// incomings, named `label`.
    ///
    /// `incomings` must be non-empty: a zero-incoming φ is invalid IR that
    /// only `module.verify()` would reject downstream. The precondition is
    /// caller-supplied at runtime, so it is enforced as a returned
    /// [`IrError::Shape`] in **every** build profile — a `debug_assert!` would
    /// compile out in release and let an invalid φ ship. Use
    /// [`Self::phi_seal`] for the two-phase loop-header case where incomings
    /// are added after the back-edge exists.
    ///
    /// # Errors
    /// [`IrError::Shape`] when `incomings` is empty or an incoming
    /// value's type differs from `ty` (both are invalid IR that only
    /// `module.verify()` would reject downstream); otherwise propagates
    /// an inkwell [`BuilderError`].
    pub fn phi(
        &self,
        ty: BasicTypeEnum<'ctx>,
        incomings: &[(BasicValueEnum<'ctx>, BasicBlock<'ctx>)],
        label: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        if incomings.is_empty() {
            return Err(IrError::Shape(
                "phi(): a φ-node needs at least one incoming edge (empty φ is invalid IR)",
            ));
        }
        if incomings.iter().any(|(v, _)| v.get_type() != ty) {
            return Err(IrError::Shape(
                "phi(): an incoming value's type differs from the φ type",
            ));
        }
        let phi = self.builder.build_phi(ty, label)?;
        let refs: Vec<(&dyn BasicValue<'ctx>, BasicBlock<'ctx>)> = incomings
            .iter()
            .map(|(v, bb)| (v as &dyn BasicValue<'ctx>, *bb))
            .collect();
        phi.add_incoming(&refs);
        Ok(phi.as_basic_value())
    }
}
