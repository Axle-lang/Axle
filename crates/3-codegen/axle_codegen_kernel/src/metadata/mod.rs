//! LLVM metadata construction & attachment — the raw inkwell plumbing a
//! back-end repeats to stamp `!range` / `!tbaa` / `!prof` / … onto its
//! instructions, kept out of the lowerers.
//!
//! Mechanism only: the kernel *builds* the metadata tuple a caller
//! describes and *attaches* it to an instruction, surfacing an attach
//! failure as [`IrError::Shape`] instead of swallowing it. *Which*
//! metadata a back-end stamps, on which instruction, and why it is sound,
//! stays the back-end's decision — this module names no Axle concept
//! (R-09: the L0 kernel depends only on inkwell).
//!
//! The door is [`MdBuilder`]: it holds the context, builds the operands and the
//! node, resolves the kind and performs the attach in one call. The primitives
//! it is built on — [`md_string`] / [`md_node`] / [`kind_id`] /
//! [`set_metadata`] / [`branch_weights_node`] — stay crate-private, because a
//! back end reaching past the door would assemble a node the door never checked
//! and pair it with a kind chosen somewhere else. `set_metadata` also returns
//! the failure the raw `inst.set_metadata(..).ok()` idiom drops, typed so a
//! caller can `?` it.
//!
//! [`MdNode::distinct_self_referential`] (in `distinct.rs`) builds the one
//! node shape LLVM will not unique, for the consumers that key on identity.
//!
//! `Module::overwrite_named_metadata_strings` (in `rewrite.rs`) changes the
//! text a named metadata carries, the one edit to it LLVM's C API allows.

mod distinct;
mod labels;
mod rewrite;
mod writer;

pub use writer::{MdBuilder, MdOperand};

use inkwell::context::Context;
use inkwell::values::{BasicMetadataValueEnum, InstructionValue, MetadataValue};

use self::labels::LL_BRANCH_WEIGHTS;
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
    llvm: MetadataValue<'ctx>,
}

impl<'ctx> MdNode<'ctx> {
    /// This node as an operand for a *parent* node's list (a TBAA tag
    /// references its type node this way).
    pub fn as_operand(self) -> writer::MdOperand<'ctx> {
        writer::MdOperand::of_node(self.llvm)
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

#[cfg(test)]
mod tests {
    /// The instruction behind the handle. These tests drive `set_metadata`,
    /// which is the crate's own plumbing and takes LLVM's own instruction —
    /// the one crossing a test makes, written once here rather than at each
    /// call.
    fn inst_llvm<'ctx>(inst: crate::ir::Instruction<'ctx>) -> InstructionValue<'ctx> {
        use crate::builder::sealed::Wraps;
        inst.llvm()
    }

    use axle_common::IntBits;

    use super::*;
    use crate::calls::FnParams;
    use crate::ir::{Cond, Context, Value};

    /// A node built by [`md_node`] attaches to a fresh instruction and
    /// both the kind and the node's string operand round-trip into the
    /// printed IR.
    #[test]
    fn test_set_metadata_attaches_node_and_round_trips_in_ir() {
        let ctx = Context::new();
        let module = ctx.open_module("md_attach");
        let builder = ctx.open_builder();
        let i32_ty = ctx.types().int(IntBits::B32);
        let signature = FnParams::new().and(i32_ty).and(i32_ty).fn_type(i32_ty);
        let f = module.declare_function("add2", signature, None);
        let ir = builder.ir();
        ir.position(ir.append_in(f, "entry"));
        let a = f.param(0).and_then(Value::as_int).expect("p0");
        let b = f.param(1).and_then(Value::as_int).expect("p1");
        let sum = ir.int_add(a, b, "sum").expect("add");
        let inst = sum.instruction().expect("add lowers to an instruction");

        let node = md_node(ctx.llvm(), &[md_string(ctx.llvm(), "marker").into()]);
        set_metadata(inst_llvm(inst), kind_id(ctx.llvm(), "axle.probe"), node)
            .expect("attach must succeed on a fresh instruction");
        ir.ret(Some(sum.into())).expect("ret");

        let ir = module.ir_text();
        assert!(
            ir.contains("!axle.probe"),
            "instruction must carry the attached kind; got:\n{ir}"
        );
        assert!(
            ir.contains("!\"marker\""),
            "the node's string operand must round-trip; got:\n{ir}"
        );
    }

    // Attaching a bare `md_string` where a node was meant cannot be expressed:
    // `set_metadata` takes an `MdNode` and `md_string` returns a `MetadataValue`,
    // so the misuse is a *compile* error rather than a runtime `IrError::Shape`.

    /// [`branch_weights_node`] prints the fixed `!prof` tuple, and the
    /// module carrying it verifies.
    #[test]
    fn test_branch_weights_node_prints_prof_shape_and_verifies() {
        let ctx = Context::new();
        let module = ctx.open_module("bw");
        let builder = ctx.open_builder();
        let signature = FnParams::new()
            .and(ctx.types().bool())
            .fn_type_void(ctx.types());
        let f = module.declare_function("br", signature, None);
        let ir = builder.ir();
        let entry = ir.append_in(f, "entry");
        let then_bb = ir.append_in(f, "then");
        let else_bb = ir.append_in(f, "else");
        ir.position(entry);
        let cond = Cond::assume(f.param(0).and_then(Value::as_int).expect("p0"));
        let br = ir
            .cond_br(cond, then_bb, else_bb)
            .expect("conditional branch");
        ir.position(then_bb);
        ir.ret(None).expect("ret then");
        ir.position(else_bb);
        ir.ret(None).expect("ret else");

        let node = branch_weights_node(ctx.llvm(), 10, 20);
        set_metadata(inst_llvm(br), kind_id(ctx.llvm(), "prof"), node)
            .expect("attach !prof on the branch");

        let ir = module.ir_text();
        assert!(ir.contains("!prof"), "branch must carry !prof; got:\n{ir}");
        assert!(
            ir.contains("!\"branch_weights\", i32 10, i32 20"),
            "!prof node must be [branch_weights, i32 taken, i32 not_taken]; got:\n{ir}"
        );
        assert!(
            module.verify().is_ok(),
            "module with !prof must verify:\n{}",
            module.ir_text()
        );
    }

    /// The kind id is stable per name and distinct across names — the
    /// contract [`set_metadata`] callers rely on when they resolve a kind
    /// once and reuse it.
    #[test]
    fn test_kind_id_is_stable_per_name_and_distinct_across_names() {
        let ctx = Context::new();
        assert_eq!(
            kind_id(ctx.llvm(), "prof"),
            kind_id(ctx.llvm(), "prof"),
            "the same metadata kind name must resolve to one stable id"
        );
        assert_ne!(
            kind_id(ctx.llvm(), "prof"),
            kind_id(ctx.llvm(), "range"),
            "distinct kind names must resolve to distinct ids"
        );
    }

    /// The metadata spellings are a table with no duplicates: two constants
    /// holding one word would resolve to one kind id, so the layer would attach
    /// two differently-named nodes under one name and no caller could tell.
    #[test]
    fn test_metadata_spellings_are_pairwise_distinct() {
        assert_ne!(
            super::labels::LL_IDENT_METADATA,
            super::labels::LL_BRANCH_WEIGHTS,
            "distinct metadata spellings must not share a word"
        );
    }
}
