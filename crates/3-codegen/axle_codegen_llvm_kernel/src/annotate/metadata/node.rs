//! [`MdNode`] and the crate-private primitives the [`MdBuilder`](super::MdBuilder)
//! door is built on: operands, uniqued tuples, kind ids, the typed attach and
//! the branch-weight node.
//!
//! Entry: an LLVM context and the operands a caller describes. Exit: a node that
//! only an instruction attach accepts, or the typed refusal LLVM reported.

use inkwell::context::Context;
use inkwell::values::{BasicMetadataValueEnum, InstructionValue, MetadataValue};

use super::labels::LL_BRANCH_WEIGHTS;
use crate::ir::{IrError, IrResult};

/// A metadata **node** (`!{ … }`), as distinct from a metadata operand.
///
/// LLVM only attaches node-form metadata to an instruction; a bare `md_string`
/// is an *operand*, valid only inside a node. Making the node a distinct type
/// means `set_metadata` accepts only a real node — handing it a string is a
/// *compile* error, not a runtime [`IrError::Shape`].
///
/// Build one with `md_node` / `branch_weights_node`; nest it inside another
/// node's operand list with [`Self::as_operand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MdNode<'ctx> {
    pub(super) llvm: MetadataValue<'ctx>,
}

impl<'ctx> MdNode<'ctx> {
    /// This node as an operand for a *parent* node's list (a TBAA tag
    /// references its type node this way).
    pub fn as_operand(self) -> super::writer::MdOperand<'ctx> {
        super::writer::MdOperand::of_node(self.llvm)
    }

    /// The node this one names as its first operand, when that operand is a
    /// node at all.
    ///
    /// The one question a back end asks *of* a built node: LLVM's struct-path
    /// alias analysis reads a field tag's leading operand as the type it is
    /// contained in, so a caller checking containment is asking exactly this.
    /// Answering it here keeps the operand-by-operand walk — and the
    /// argument-position enum it comes back in — inside this crate.
    #[must_use]
    pub fn base_node(self) -> Option<MdNode<'ctx>> {
        match self.llvm.get_node_values()?.first()? {
            // A string operand is a metadata value too, but names no node: it
            // states no containment.
            BasicMetadataValueEnum::MetadataValue(base) if base.is_node() => {
                Some(MdNode { llvm: *base })
            }
            _ => None,
        }
    }

    /// The raw inkwell node, for reading it back operand by operand
    /// (`get_node_values`).
    ///
    /// Test-only: [`Self::base_node`] is the one question production asks of a
    /// built node, and a walk that named every operand would put LLVM's
    /// argument-position enum back in a caller's hands.
    #[cfg(test)]
    pub(crate) fn into_raw(self) -> MetadataValue<'ctx> {
        self.llvm
    }
}

/// Intern a metadata string `!"text"` in `ctx`.
///
/// The string form is an *operand* — LLVM only attaches node-form
/// metadata. It has no way *into* [`set_metadata`], which takes an
/// [`MdNode`]: use this to build the operands of an [`md_node`].
pub(crate) fn md_string<'ctx>(ctx: &'ctx Context, text: &str) -> MetadataValue<'ctx> {
    ctx.metadata_string(text)
}

/// Build a uniqued metadata tuple node `!{ operands… }`.
///
/// An empty slice yields `!{}` — the operand-free presence marker
/// (`!noundef` / `!nonnull` / `!invariant.load` are attached as one).
/// The node is *uniqued*: two structurally identical calls fold to one
/// instance. A node whose identity must survive uniquing is built by
/// [`MdNode::distinct_self_referential`] instead.
pub(crate) fn md_node<'ctx>(
    ctx: &'ctx Context,
    operands: &[BasicMetadataValueEnum<'ctx>],
) -> MdNode<'ctx> {
    MdNode {
        llvm: ctx.metadata_node(operands),
    }
}

/// Resolve the numeric metadata kind id `name` maps to in `ctx`.
///
/// The id is stable per context per name (the same name always resolves
/// to the same id, distinct names to distinct ids), so a caller passes
/// the result straight to [`set_metadata`].
pub(crate) fn kind_id(ctx: &Context, name: &str) -> u32 {
    ctx.get_kind_id(name)
}

/// Attach `node` under `kind_id` to `inst`.
///
/// This is the pointed replacement for the raw
/// `inst.set_metadata(node, kind).ok()` idiom: the failure LLVM reports
/// comes back typed instead of being dropped on the floor, so a caller
/// can `?` it up rather than shipping a silently-unannotated instruction.
///
/// The [`MdNode`] type already rules out the commonest misuse — attaching
/// a bare [`md_string`] — at compile time; this `Result` still catches the
/// residual runtime refusals (a kind LLVM rejects for the instruction).
///
/// # Errors
/// [`IrError::Shape`] when LLVM refuses the attachment.
pub(crate) fn set_metadata<'ctx>(
    inst: InstructionValue<'ctx>,
    kind_id: u32,
    node: MdNode<'ctx>,
) -> IrResult<()> {
    inst.set_metadata(node.llvm, kind_id).map_err(|_| {
        IrError::shape("set_metadata: LLVM refused the attachment for this instruction/kind")
    })
}

/// Build the `!prof` branch-weight node
/// `!{ !"branch_weights", i32 taken, i32 not_taken }`.
///
/// The leading discriminator is [`LL_BRANCH_WEIGHTS`], the word LLVM's profile
/// reader resolves by name; the operand order matches
/// `build_conditional_branch`'s `(then, else)`
/// edges: `taken` weights the true edge, `not_taken` the false one. LLVM
/// reads the ratio to lay cold blocks out of the hot path. The back-end
/// decides the weights and which edge is cold; the kernel only lays out
/// the fixed tuple LLVM's profile reader expects.
pub(crate) fn branch_weights_node<'ctx>(
    ctx: &'ctx Context,
    taken: u32,
    not_taken: u32,
) -> MdNode<'ctx> {
    let i32_ty = ctx.i32_type();
    md_node(
        ctx,
        &[
            md_string(ctx, LL_BRANCH_WEIGHTS).into(),
            i32_ty.const_int(taken as u64, false).into(),
            i32_ty.const_int(not_taken as u64, false).into(),
        ],
    )
}
