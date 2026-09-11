//! LLVM metadata construction & attachment — the raw inkwell plumbing a
//! back-end repeats to stamp `!range` / `!tbaa` / `!prof` / … onto its
//! instructions, kept out of the lowerers.
//!
//! Mechanism only: the kernel *builds* the metadata tuple a caller
//! describes and *attaches* it to an instruction, surfacing an attach
//! failure as [`IrError::Shape`](crate::ir::IrError::Shape) instead of swallowing it. *Which*
//! metadata a back-end stamps, on which instruction, and why it is sound,
//! stays the back-end's decision — this module names no Axle concept
//! (R-09: the L0 kernel depends only on inkwell).
//!
//! The door is [`MdBuilder`]: it holds the context, builds the operands and
//! the node, resolves the kind and performs the attach in one call. The
//! primitives it is built on — `md_string` / `md_node` / `kind_id` /
//! `set_metadata` / `branch_weights_node` — stay crate-private, because a back
//! end reaching past the door would assemble a node the door never checked and
//! pair it with a kind chosen somewhere else. `set_metadata` also returns the
//! failure the raw `inst.set_metadata(..).ok()` idiom drops, typed so a caller
//! can `?` it.
//! [`MdNode::distinct_self_referential`] (in `distinct.rs`) builds the one
//! node shape LLVM will not unique, for the consumers that key on identity.

mod distinct;
mod writer;

use inkwell::context::Context;
use inkwell::values::{BasicMetadataValueEnum, InstructionValue, MetadataValue};

use crate::ir::{IrError, IrResult};

pub use writer::{MdBuilder, MdOperand};

/// LLVM's canonical discriminator string for a `!prof` branch-weight
/// node. An LLVM-fixed metadata token rather than an Axle concept, so it is
/// the kernel's own: the shared ABI table names Axle's symbols, and this is
/// not one.
const BRANCH_WEIGHTS: &str = "branch_weights";

/// A metadata **node** (`!{ … }`), as distinct from a metadata operand.
///
/// LLVM only attaches node-form metadata to an instruction; a bare
/// [`md_string`] is an *operand*, valid only inside a node. Making the
/// node a distinct type means [`set_metadata`] accepts only a real node
/// — handing it a string is a *compile* error, not a runtime
/// [`IrError::Shape`](crate::ir::IrError::Shape). Build one with [`md_node`] / [`branch_weights_node`];
/// nest it inside another node's operand list with [`Self::as_operand`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MdNode<'ctx>(MetadataValue<'ctx>);

impl<'ctx> MdNode<'ctx> {
    /// This node as an operand for a *parent* node's list (a TBAA tag
    /// references its type node this way).
    pub fn as_operand(self) -> writer::MdOperand<'ctx> {
        writer::MdOperand::of_node(self.0)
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
        match self.0.get_node_values()?.first()? {
            BasicMetadataValueEnum::MetadataValue(base) => Some(MdNode(*base)),
            _ => None,
        }
    }

    /// The raw inkwell node, for reading a node back operand by operand
    /// (`get_node_values`) — the inspection surface the kernel does not
    /// wrap. Building a node is always done through [`md_node`] /
    /// [`Self::distinct_self_referential`], which is what keeps the
    /// operand-rewrite `unsafe` inside this module.
    pub fn into_raw(self) -> MetadataValue<'ctx> {
        self.0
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
    MdNode(ctx.metadata_node(operands))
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
/// [`IrError::Shape`](crate::ir::IrError::Shape) when LLVM refuses the attachment.
pub(crate) fn set_metadata<'ctx>(
    inst: InstructionValue<'ctx>,
    kind_id: u32,
    node: MdNode<'ctx>,
) -> IrResult<()> {
    inst.set_metadata(node.0, kind_id).map_err(|_| {
        IrError::shape("set_metadata: LLVM refused the attachment for this instruction/kind")
    })
}

/// Build the `!prof` branch-weight node
/// `!{ !"branch_weights", i32 taken, i32 not_taken }`.
///
/// The operand order matches `build_conditional_branch`'s `(then, else)`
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
            md_string(ctx, BRANCH_WEIGHTS).into(),
            i32_ty.const_int(taken as u64, false).into(),
            i32_ty.const_int(not_taken as u64, false).into(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    use super::*;

    /// A node built by [`md_node`] attaches to a fresh instruction and
    /// both the kind and the node's string operand round-trip into the
    /// printed IR.
    #[test]
    fn test_set_metadata_attaches_node_and_round_trips_in_ir() {
        let ctx = Context::create();
        let module = ctx.create_module("md_attach");
        let builder = ctx.create_builder();
        let i32_ty = ctx.i32_type();
        let f = module.add_function(
            "add2",
            i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], false),
            None,
        );
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let a = f.get_nth_param(0).expect("p0").into_int_value();
        let b = f.get_nth_param(1).expect("p1").into_int_value();
        let sum = builder.build_int_add(a, b, "sum").expect("add");
        let inst = sum.as_instruction().expect("add lowers to an instruction");

        let node = md_node(&ctx, &[md_string(&ctx, "marker").into()]);
        set_metadata(inst, kind_id(&ctx, "axle.probe"), node)
            .expect("attach must succeed on a fresh instruction");
        builder.build_return(Some(&sum)).expect("ret");

        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("!axle.probe"),
            "instruction must carry the attached kind; got:\n{ir}"
        );
        assert!(
            ir.contains("!\"marker\""),
            "the node's string operand must round-trip; got:\n{ir}"
        );
    }

    // The bug this module removes — attaching a bare `md_string` where a
    // node was meant — is no longer expressible: `set_metadata` takes an
    // `MdNode`, and `md_string` returns a `MetadataValue`, so the misuse is
    // a *compile* error rather than a runtime `IrError::Shape`. There is
    // nothing left to test at runtime; the type system is the guard.

    /// [`branch_weights_node`] prints the fixed `!prof` tuple, and the
    /// module carrying it verifies.
    #[test]
    fn test_branch_weights_node_prints_prof_shape_and_verifies() {
        let ctx = Context::create();
        let module = ctx.create_module("bw");
        let builder = ctx.create_builder();
        let void = ctx.void_type();
        let f = module.add_function("br", void.fn_type(&[ctx.bool_type().into()], false), None);
        let entry = ctx.append_basic_block(f, "entry");
        let then_bb = ctx.append_basic_block(f, "then");
        let else_bb = ctx.append_basic_block(f, "else");
        builder.position_at_end(entry);
        let cond = f.get_nth_param(0).expect("p0").into_int_value();
        let br = builder
            .build_conditional_branch(cond, then_bb, else_bb)
            .expect("conditional branch");
        builder.position_at_end(then_bb);
        builder.build_return(None).expect("ret then");
        builder.position_at_end(else_bb);
        builder.build_return(None).expect("ret else");

        let node = branch_weights_node(&ctx, 10, 20);
        set_metadata(br, kind_id(&ctx, "prof"), node).expect("attach !prof on the branch");

        let ir = module.print_to_string().to_string();
        assert!(ir.contains("!prof"), "branch must carry !prof; got:\n{ir}");
        assert!(
            ir.contains("!\"branch_weights\", i32 10, i32 20"),
            "!prof node must be [branch_weights, i32 taken, i32 not_taken]; got:\n{ir}"
        );
        assert!(
            module.verify().is_ok(),
            "module with !prof must verify:\n{}",
            module.print_to_string().to_string()
        );
    }

    /// The kind id is stable per name and distinct across names — the
    /// contract [`set_metadata`] callers rely on when they resolve a kind
    /// once and reuse it.
    #[test]
    fn test_kind_id_is_stable_per_name_and_distinct_across_names() {
        let ctx = Context::create();
        assert_eq!(
            kind_id(&ctx, "prof"),
            kind_id(&ctx, "prof"),
            "the same metadata kind name must resolve to one stable id"
        );
        assert_ne!(
            kind_id(&ctx, "prof"),
            kind_id(&ctx, "range"),
            "distinct kind names must resolve to distinct ids"
        );
    }
}
