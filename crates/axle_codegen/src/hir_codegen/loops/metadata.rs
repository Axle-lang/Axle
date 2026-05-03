//! Attach `!llvm.loop` metadata to a loop's latch branch.
//!
//! `@vectorize` / `@vectorize(disable)` annotations parsed at the
//! source level travel through AST → HIR → here as a
//! [`VectorizeHint`]. This module emits the matching metadata node
//! and stamps it onto the latch's `br` instruction so LLVM's loop
//! pipeline picks up the hint.
//!
//! The emitted metadata mirrors the shape clang produces for
//! `#pragma clang loop vectorize(enable)`:
//! ```text
//!     !{ !"llvm.loop.vectorize.enable", i1 true }
//! ```
//! wrapped one level deeper so the `!llvm.loop` kind handler sees a
//! list of properties:
//! ```text
//!     !{ !{ !"llvm.loop.vectorize.enable", i1 true } }
//! ```
//!
//! The canonical LLVM form has the loop metadata's first operand
//! self-reference back into itself (used by passes that need a
//! stable loop identity). inkwell 0.6 doesn't expose the
//! temporary-MD + replace-all-uses pattern needed to construct that
//! shape from the safe API, so this MVP omits the self-ref. LLVM's
//! `LoopVectorize` pass still reads the property strings out of the
//! operand list either way; the only thing missing is loop-identity
//! tracking across some transformation passes. A follow-up will
//! switch to the LLVM-C `LLVMMDNodeInContext2` + `LLVMReplaceMDNodeOperandWith`
//! primitives once they're available in inkwell.

use super::super::ProgramCodegen;
use crate::error::{internal_err, CodegenError};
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
    // Property `(name, i1)` pair. Both `Enable` and `Disable` use
    // the same property name (`llvm.loop.vectorize.enable`); the
    // boolean second operand decides which way the toggle goes.
    let name_md = ctx.metadata_string(loop_hints::VECTORIZE_ENABLE);
    let bool_val = match hint {
        VectorizeHint::Enable => ctx.bool_type().const_int(1, false),
        VectorizeHint::Disable => ctx.bool_type().const_int(0, false),
    };
    let property_operands: [BasicMetadataValueEnum<'ctx>; 2] =
        [name_md.into(), bool_val.into()];
    let property = ctx.metadata_node(&property_operands);
    let loop_operands: [BasicMetadataValueEnum<'ctx>; 1] = [property.into()];
    let loop_md = ctx.metadata_node(&loop_operands);
    let kind = ctx.get_kind_id(loop_hints::KIND_LLVM_LOOP);
    latch_br
        .set_metadata(loop_md, kind)
        .map_err(|e| internal_err(format!("set_metadata for !llvm.loop failed: {}", e)))?;
    Ok(())
}
