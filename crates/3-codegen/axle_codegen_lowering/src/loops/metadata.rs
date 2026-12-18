//! Attach `!llvm.loop` metadata to a loop's latch branch.
//!
//! `@vectorize` / `@vectorize(disable)` annotations parsed at the
//! source level travel through AST → HIR → here as a
//! [`VectorizeHint`]. This module emits the matching metadata node
//! and stamps it onto the latch's `br` instruction so LLVM's loop
//! pipeline picks up the hint.
//!
//! ## Metadata shape
//!
//! LLVM's `!llvm.loop` consumer (`getOptionalIntLoopAttribute`,
//! `LoopVectorizeHints::getLoopAttribute`, …) walks the loop ID's
//! operands with `drop_begin` — the first operand is conventionally
//! a self-reference for loop-identity tracking, so it's skipped.
//! The property nodes (e.g. `!{!"llvm.loop.vectorize.enable", i1 1}`)
//! must therefore live at slot 1+.
//!
//! Concretely, clang emits:
//! ```text
//!   !4 = distinct !{!4, !5}
//!   !5 = !{!"llvm.loop.vectorize.enable", i1 false}
//! ```
//!
//! The self-reference is what makes the node `distinct`, and without it
//! LLVM's `getOptionalIntLoopAttribute` walk skips slot 0 — which would be
//! our property — and the hint silently no-ops. The kernel's
//! `MdNode::distinct_self_referential` owns that shape, identity slot
//! included, so this module hands it properties and nothing else.

use axle_common::abi::loop_hints;
use axle_common::{IntKind, VectorizeHint};

use axle_codegen_llvm_kernel::annotate::{MdBuilder, MdNode, MdOperand};
use axle_codegen_llvm_kernel::ir::Instruction;

use crate::error::CodegenError;
use crate::ProgramCodegen;

/// Attach an `!llvm.loop` metadata node carrying the vectorize hint
/// to `latch_br`. Caller is responsible for passing the actual loop
/// latch — attaching to any other terminator is silently honoured by
/// LLVM but produces no useful effect.
pub(crate) fn attach_loop_metadata<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    latch_br: Instruction<'ctx>,
    hint: VectorizeHint,
) -> Result<(), CodegenError> {
    let md = cg.md();
    // Each variant maps to one or two property nodes. Width pins
    // both `enable=true` and the explicit lane count so LLVM doesn't
    // discard the width when its cost model would otherwise leave
    // vectorization off.
    let properties: Vec<MdNode<'ctx>> = match hint {
        VectorizeHint::Enable => vec![bool_property(
            md,
            loop_hints::VECTORIZE_ENABLE,
            LoopHintSwitch::Enabled,
        )],
        VectorizeHint::Disable => {
            let disabled =
                bool_property(md, loop_hints::VECTORIZE_ENABLE, LoopHintSwitch::Disabled);
            vec![disabled, remainder_property(md, disabled)]
        }
        VectorizeHint::Width(n) => vec![
            bool_property(md, loop_hints::VECTORIZE_ENABLE, LoopHintSwitch::Enabled),
            i32_property(md, loop_hints::VECTORIZE_WIDTH, n),
        ],
        VectorizeHint::Unroll(n) => vec![i32_property(md, loop_hints::UNROLL_COUNT, n)],
        VectorizeHint::UnrollDisable => vec![tag_property(md, loop_hints::UNROLL_DISABLE)],
    };

    // Properties only: the identity slot is the kernel's, reserved and
    // filled there, so the mistake this shape invites — forgetting the
    // placeholder and having the rewrite eat the first real property — is
    // not expressible here.
    let loop_operands: Vec<MdOperand<'ctx>> =
        properties.into_iter().map(MdNode::as_operand).collect();
    let loop_md = MdNode::distinct_self_referential(cg.context, &loop_operands)?;
    md.stamp_node(latch_br, loop_hints::KIND_LLVM_LOOP, loop_md)?;
    Ok(())
}

/// Build a tag-only `!{ !"<name>" }` property node — no value
/// operand. LLVM treats some hints (e.g. `llvm.loop.unroll.disable`)
/// as bool tags whose presence alone carries the meaning.
fn tag_property<'ctx>(md: MdBuilder<'ctx>, name: &str) -> MdNode<'ctx> {
    let operands: [MdOperand<'ctx>; 1] = [md.string(name)];
    md.node(&operands)
}

/// Build `!{ !"llvm.loop.unroll.followup_remainder", !<inherited> }`: the loop
/// that runtime unrolling leaves for the iterations that do not fill a whole
/// unrolled body keeps `inherited`.
fn remainder_property<'ctx>(md: MdBuilder<'ctx>, inherited: MdNode<'ctx>) -> MdNode<'ctx> {
    let operands: [MdOperand<'ctx>; 2] = [
        md.string(loop_hints::UNROLL_FOLLOWUP_REMAINDER),
        inherited.as_operand(),
    ];
    md.node(&operands)
}

/// Whether a boolean loop-hint property switches its behaviour on or off.
#[derive(Clone, Copy)]
enum LoopHintSwitch {
    Disabled,
    Enabled,
}

/// Build a single `!{ !"<name>", i1 <value> }` property node.
fn bool_property<'ctx>(md: MdBuilder<'ctx>, name: &str, switch: LoopHintSwitch) -> MdNode<'ctx> {
    let flag = match switch {
        LoopHintSwitch::Enabled => true,
        LoopHintSwitch::Disabled => false,
    };
    let operands: [MdOperand<'ctx>; 2] = [md.string(name), md.flag(flag)];
    md.node(&operands)
}

/// Build a single `!{ !"<name>", i32 <value> }` property node.
fn i32_property<'ctx>(md: MdBuilder<'ctx>, name: &str, value: u32) -> MdNode<'ctx> {
    let operands: [MdOperand<'ctx>; 2] = [
        md.string(name),
        md.int_operand(IntKind::I32, u64::from(value)),
    ];
    md.node(&operands)
}
