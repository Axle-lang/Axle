//! Blocks and the terminators that leave them — the control-flow half of
//! [`FnBuilder`](super::FnBuilder).
//!
//! Every op here either makes a block, moves the builder into one, or ends
//! one. The guard they share is the second half of that: an already-terminated
//! block refuses a second terminator here, where the refusal names the op,
//! rather than at a `module.verify()` that names only the function.
//!
//! The engines in the crate root — `CondBranch`, `CountedLoop`, `TagSwitch`
//! and the rest — are built on these and are what a back end normally reaches
//! for. These stay public for the shapes no engine covers.

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::values::{BasicValue, BasicValueEnum};

use super::block::Block;
use super::error::{
    IrError, IrResult, NO_ENTRY_BLOCK, PHI_DUPLICATE_PRED, PHI_EMPTY, PHI_TYPE_MISMATCH,
    TERMINATED_BR, TERMINATED_COND_BR, TERMINATED_UNREACHABLE,
};
use super::sealed::Wraps;
use super::{Cond, FnBuilder, Function, Insertion, Instruction, Repr, Value};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Append a fresh basic block named `label` to the current function
    /// (derived from the insert block). Use [`Self::append_in`] when the
    /// builder may not be positioned at the target function yet.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when no function is positioned.
    pub fn append(&self, label: &str) -> IrResult<Block<'ctx>> {
        let f = self.current_function()?;
        Ok(Block::wrap(self.ctx.append_basic_block(f.llvm(), label)))
    }

    /// Append a fresh basic block named `label` to `function`. Infallible
    /// — the function is explicit, so it needs no positioned insert block
    /// (the direct analogue of inkwell's `context.append_basic_block`).
    pub fn append_in(&self, function: Function<'ctx>, label: &str) -> Block<'ctx> {
        Block::wrap(self.ctx.append_basic_block(function.llvm(), label))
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
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the function has no body to have an entry to.
    pub fn entry_block(&self, function: Function<'ctx>) -> IrResult<Block<'ctx>> {
        function
            .llvm()
            .get_first_basic_block()
            .map(Block::wrap)
            .ok_or_else(|| IrError::shape(NO_ENTRY_BLOCK))
    }

    /// The block an instruction sits in.
    ///
    /// The one source that starts from a value rather than from a function or
    /// the builder's own position.
    pub fn block_of(&self, inst: Instruction<'ctx>) -> Option<Block<'ctx>> {
        inst.llvm().get_parent().map(Block::wrap)
    }

    /// Position the builder at the end of `bb`.
    pub fn position(&self, bb: Block<'ctx>) {
        self.builder.position_at_end(bb.llvm());
        self.note_insertion(Insertion::AtEnd);
    }

    /// Emit an unconditional branch to `dst`. Returns the branch
    /// instruction (callers that annotate it — e.g. loop branch weights —
    /// keep it; others discard with `?;`).
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the current block is already terminated
    /// (a second terminator is invalid IR); otherwise propagates an
    /// inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn br(&self, dst: Block<'ctx>) -> IrResult<Instruction<'ctx>> {
        self.emit_named(TERMINATED_BR, |b| b.build_unconditional_branch(dst.llvm()))
    }

    /// Emit a conditional branch on `cond` to `then_bb` / `else_bb`.
    /// Returns the branch instruction (see [`Self::br`]).
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the current block is already terminated;
    /// otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn cond_br(
        &self,
        cond: Cond<'ctx>,
        then_bb: Block<'ctx>,
        else_bb: Block<'ctx>,
    ) -> IrResult<Instruction<'ctx>> {
        self.emit_named(TERMINATED_COND_BR, |b| {
            b.build_conditional_branch(cond.as_int().llvm(), then_bb.llvm(), else_bb.llvm())
        })
    }

    /// Cap the current (unreachable) block with `unreachable`.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the current block is already terminated;
    /// otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn unreachable(&self) -> IrResult<()> {
        let _: Instruction<'ctx> =
            self.emit_named(TERMINATED_UNREACHABLE, Builder::build_unreachable)?;
        Ok(())
    }

    /// Build a φ-node of type `ty` with the given `(value, block)`
    /// incomings, named `label`.
    ///
    /// `incomings` must be non-empty, uniformly typed, and name no
    /// predecessor twice with two different values: each of those three is
    /// invalid IR that only `module.verify()` would reject downstream. The
    /// preconditions are caller-supplied at runtime, so they are enforced as
    /// returned [`IrError::Shape`](crate::ir::IrError::Shape)s in **every** build profile — a
    /// `debug_assert!` would compile out in release and let an invalid φ ship.
    /// Use [`Self::phi_seal`] for the two-phase loop-header case where
    /// incomings are added after the back-edge exists.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when `incomings` is empty, an incoming value's type
    /// differs from `ty`, or two edges from the same block carry different
    /// values; otherwise propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn phi(
        &self,
        ty: impl Into<Repr<'ctx>>,
        incomings: &[(Value<'ctx>, Block<'ctx>)],
        label: &str,
    ) -> IrResult<Value<'ctx>> {
        let ty = ty.into();
        if incomings.is_empty() {
            return Err(IrError::shape(PHI_EMPTY));
        }
        if let Some((i, (v, _))) = incomings
            .iter()
            .enumerate()
            .find(|(_, (v, _))| v.repr() != ty)
        {
            return Err(IrError::shape_detail(
                PHI_TYPE_MISMATCH,
                format!(
                    "edge {i} carries {}, the φ is {}",
                    v.repr().llvm(),
                    ty.llvm()
                ),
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
        let phi = self.builder.build_phi(ty.llvm(), label)?;
        let edges: Vec<(BasicValueEnum<'ctx>, BasicBlock<'ctx>)> = incomings
            .iter()
            .map(|(v, bb)| (v.llvm(), bb.llvm()))
            .collect();
        let refs: Vec<(&dyn BasicValue<'ctx>, BasicBlock<'ctx>)> = edges
            .iter()
            .map(|(v, bb)| (v as &dyn BasicValue<'ctx>, *bb))
            .collect();
        phi.add_incoming(&refs);
        Ok(Value::wrap(phi.as_basic_value()))
    }
}
