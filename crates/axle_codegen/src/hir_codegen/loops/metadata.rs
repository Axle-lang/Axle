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
//! inkwell's `metadata_node(values)` builds a non-distinct,
//! non-self-ref `MDNode`. We patch the self-reference in via the
//! `llvm-sys` raw API (`LLVMReplaceMDNodeOperandWith`) — re-exported
//! through `inkwell::llvm_sys` since 0.9 so we don't need a separate
//! dependency. Without the self-ref, LLVM's `drop_begin` walk would
//! skip our property at slot 0 and the hint would silently no-op.

use super::super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use axle_common::abi::loop_hints;
use axle_common::VectorizeHint;
use inkwell::values::{BasicMetadataValueEnum, InstructionValue};

/// Attach an `!llvm.loop` metadata node carrying the vectorize hint
/// to `latch_br`. Caller is responsible for passing the actual loop
/// latch — attaching to any other terminator is silently honoured by
/// LLVM but produces no useful effect.
pub(in crate::hir_codegen) fn attach_loop_metadata<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    latch_br: InstructionValue<'ctx>,
    hint: VectorizeHint,
) -> Result<(), CodegenError> {
    let ctx = cg.context;
    // Each variant maps to one or two property nodes. Width pins
    // both `enable=true` and the explicit lane count so LLVM doesn't
    // discard the width when its cost model would otherwise leave
    // vectorization off.
    let properties: Vec<inkwell::values::MetadataValue<'ctx>> = match hint {
        VectorizeHint::Enable => vec![bool_property(cg, loop_hints::VECTORIZE_ENABLE, true)],
        VectorizeHint::Disable => vec![bool_property(cg, loop_hints::VECTORIZE_ENABLE, false)],
        VectorizeHint::Width(n) => vec![
            bool_property(cg, loop_hints::VECTORIZE_ENABLE, true),
            i32_property(cg, loop_hints::VECTORIZE_WIDTH, n),
        ],
        VectorizeHint::Unroll(n) => vec![i32_property(cg, loop_hints::UNROLL_COUNT, n)],
        VectorizeHint::UnrollDisable => vec![tag_property(cg, loop_hints::UNROLL_DISABLE)],
    };

    // Slot 0 is a placeholder we patch into a self-reference below
    // — see the module-level doc for why. Use any non-property value
    // so `inkwell::metadata_node` builds an MDTuple with the right
    // shape; the actual contents of slot 0 get overwritten by
    // `LLVMReplaceMDNodeOperandWith`.
    let placeholder = ctx.metadata_string("axle.loop.id");
    let mut loop_operands: Vec<BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(1 + properties.len());
    loop_operands.push(placeholder.into());
    for p in properties {
        loop_operands.push(p.into());
    }
    let loop_md = ctx.metadata_node(&loop_operands);

    // Patch slot 0 to point at the loop ID itself, matching the
    // canonical `distinct !{!N, ...}` shape clang emits. Without
    // this, LLVM's `getOptionalIntLoopAttribute` walk skips slot 0
    // — which would be our property — and the hint silently no-ops.
    // SAFETY: `loop_md` is a freshly-constructed MDNode-as-value we
    // own. `LLVMValueAsMetadata` returns a non-null `LLVMMetadataRef`
    // for a Value-form metadata. `LLVMReplaceMDNodeOperandWith` on a
    // non-distinct MDNode in LLVM 18 mutates the operand in place;
    // since we only call it once per node and the node is otherwise
    // unaliased at this point, no other reader sees a torn write.
    unsafe {
        use inkwell::llvm_sys::core::{LLVMReplaceMDNodeOperandWith, LLVMValueAsMetadata};
        use inkwell::values::AsValueRef;
        let loop_md_ref = loop_md.as_value_ref();
        let self_md = LLVMValueAsMetadata(loop_md_ref);
        LLVMReplaceMDNodeOperandWith(loop_md_ref, 0, self_md);
    }

    let kind = ctx.get_kind_id(loop_hints::KIND_LLVM_LOOP);
    latch_br
        .set_metadata(loop_md, kind)
        .map_err(|e| internal_err(msg::set_metadata_loop_failed(e)))?;
    Ok(())
}

/// Build a tag-only `!{ !"<name>" }` property node — no value
/// operand. LLVM treats some hints (e.g. `llvm.loop.unroll.disable`)
/// as boolean tags whose presence alone carries the meaning.
fn tag_property<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    name: &str,
) -> inkwell::values::MetadataValue<'ctx> {
    let ctx = cg.context;
    let name_md = ctx.metadata_string(name);
    let operands: [inkwell::values::BasicMetadataValueEnum<'ctx>; 1] = [name_md.into()];
    ctx.metadata_node(&operands)
}

/// Build a single `!{ !"<name>", i1 <value> }` property node.
fn bool_property<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    name: &str,
    value: bool,
) -> inkwell::values::MetadataValue<'ctx> {
    let ctx = cg.context;
    let name_md = ctx.metadata_string(name);
    let bool_val = ctx.bool_type().const_int(value as u64, false);
    let operands: [BasicMetadataValueEnum<'ctx>; 2] = [name_md.into(), bool_val.into()];
    ctx.metadata_node(&operands)
}

/// Build a single `!{ !"<name>", i32 <value> }` property node.
fn i32_property<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    name: &str,
    value: u32,
) -> inkwell::values::MetadataValue<'ctx> {
    let ctx = cg.context;
    let name_md = ctx.metadata_string(name);
    let int_val = ctx.i32_type().const_int(value as u64, false);
    let operands: [BasicMetadataValueEnum<'ctx>; 2] = [name_md.into(), int_val.into()];
    ctx.metadata_node(&operands)
}
