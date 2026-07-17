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
//! Entry points: [`md_string`] / [`md_node`] assemble the operands,
//! [`kind_id`] resolves the numeric kind, and [`set_metadata`] performs
//! the attach — the failure the raw `set_metadata(..).ok()` idiom drops
//! comes back typed so a caller can `?` it. [`branch_weights_node`] is the
//! one LLVM-fixed shape the kernel spells out, since a back-end has no
//! freedom in how a `!prof` profile is laid out.

use inkwell::context::Context;
use inkwell::values::{BasicMetadataValueEnum, InstructionValue, MetadataValue};

use crate::{IrError, IrResult};

/// LLVM's canonical discriminator string for a `!prof` branch-weight
/// node. This is an LLVM-fixed metadata token, not an Axle concept, so
/// the kernel owns it (R-09 keeps this crate off `axle_common`).
const BRANCH_WEIGHTS: &str = "branch_weights";

/// Intern a metadata string `!"text"` in `ctx`.
///
/// The string form is an *operand* — LLVM only attaches node-form
/// metadata, so a bare string handed to [`set_metadata`] is refused
/// (see its error contract). Use this to build the operands of an
/// [`md_node`].
pub fn md_string<'ctx>(ctx: &'ctx Context, text: &str) -> MetadataValue<'ctx> {
    ctx.metadata_string(text)
}

/// Build a uniqued metadata tuple node `!{ operands… }`.
///
/// An empty slice yields `!{}` — the operand-free presence marker
/// (`!noundef` / `!nonnull` / `!invariant.load` are attached as one).
/// The node is *uniqued*: two structurally identical calls fold to one
/// instance. A node whose identity must survive uniquing (LLVM's
/// self-referential `distinct !{…}` shape) is not built here — that
/// needs an operand rewrite the `#![deny(unsafe_code)]` kernel does not
/// carry (see the crate summary).
pub fn md_node<'ctx>(
    ctx: &'ctx Context,
    operands: &[BasicMetadataValueEnum<'ctx>],
) -> MetadataValue<'ctx> {
    ctx.metadata_node(operands)
}

/// Resolve the numeric metadata kind id `name` maps to in `ctx`.
///
/// The id is stable per context per name (the same name always resolves
/// to the same id, distinct names to distinct ids), so a caller passes
/// the result straight to [`set_metadata`].
pub fn kind_id(ctx: &Context, name: &str) -> u32 {
    ctx.get_kind_id(name)
}

/// Attach `node` under `kind_id` to `inst`.
///
/// This is the pointed replacement for the raw
/// `inst.set_metadata(node, kind).ok()` idiom: the failure LLVM reports
/// (notably: `node` is not a metadata *node* — an [`md_string`] passed
/// where an [`md_node`] was meant) comes back typed instead of being
/// dropped on the floor, so a caller can `?` it up rather than shipping a
/// silently-unannotated instruction.
///
/// # Errors
/// [`IrError::Shape`] when LLVM refuses the attachment — carrying LLVM's
/// own reason string (e.g. the value is a string, not a node).
pub fn set_metadata<'ctx>(
    inst: InstructionValue<'ctx>,
    kind_id: u32,
    node: MetadataValue<'ctx>,
) -> IrResult<()> {
    inst.set_metadata(node, kind_id).map_err(|_| {
        IrError::Shape("set_metadata: LLVM refused the attachment (a metadata string passed where a node was required?)")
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
pub fn branch_weights_node<'ctx>(
    ctx: &'ctx Context,
    taken: u32,
    not_taken: u32,
) -> MetadataValue<'ctx> {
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
    use super::*;
    use inkwell::context::Context;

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

    /// The bug this module removes: an [`md_string`] is an operand, not a
    /// node, so LLVM refuses the attach. The wrapper must surface that as
    /// [`IrError::Shape`] instead of the `.ok()` silent-swallow.
    #[test]
    fn test_set_metadata_non_node_surfaces_shape_error() {
        let ctx = Context::create();
        let module = ctx.create_module("md_err");
        let builder = ctx.create_builder();
        let i32_ty = ctx.i32_type();
        let f = module.add_function("id", i32_ty.fn_type(&[i32_ty.into()], false), None);
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let a = f.get_nth_param(0).expect("p0").into_int_value();
        let sum = builder.build_int_add(a, a, "sum").expect("add");
        let inst = sum.as_instruction().expect("add lowers to an instruction");

        let non_node = md_string(&ctx, "not-a-node");
        let err = set_metadata(inst, kind_id(&ctx, "axle.probe"), non_node)
            .expect_err("attaching a non-node must fail");
        assert!(
            matches!(err, IrError::Shape(_)),
            "inkwell's refusal must map to IrError::Shape, not be swallowed"
        );
    }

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
