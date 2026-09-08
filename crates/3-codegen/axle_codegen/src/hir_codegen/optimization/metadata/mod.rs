//! Per-instruction LLVM metadata attachers.
//!
//! Every module here stamps an `!xxx` metadata node on a load /
//! store / branch / call instruction once codegen has produced it.
//! No control-flow logic — only attribute application.

pub mod align_md;
pub mod branch_weights;
pub mod dereferenceable_md;
pub mod distinct_md;
pub mod invariant_md;
pub mod nonnull_md;
pub mod noundef_md;
pub mod range_md;
pub mod tbaa;

use inkwell::values::InstructionOpcode;
use inkwell::values::{BasicValueEnum, InstructionValue};

/// `Some(inst)` when `value` is the direct result of an LLVM `load`,
/// else `None`. The single guard shared by every load-metadata
/// attacher in this module: a `!range` / `!tbaa` / `!invariant.load`
/// node is only valid on the load it describes, never on a constant,
/// a GEP, or an already-narrowed value.
///
/// The `match` is exhaustive over `BasicValueEnum`, so a new variant
/// breaks the build here (CONV-003) rather than silently routing a new
/// value shape past the guard.
pub(super) fn underlying_load(value: BasicValueEnum<'_>) -> Option<InstructionValue<'_>> {
    let inst = match value {
        BasicValueEnum::IntValue(v) => v.as_instruction(),
        BasicValueEnum::FloatValue(v) => v.as_instruction(),
        BasicValueEnum::PointerValue(v) => v.as_instruction(),
        BasicValueEnum::StructValue(v) => v.as_instruction(),
        BasicValueEnum::ArrayValue(v) => v.as_instruction(),
        BasicValueEnum::VectorValue(v) => v.as_instruction(),
        BasicValueEnum::ScalableVectorValue(v) => v.as_instruction(),
    }?;
    (inst.get_opcode() == InstructionOpcode::Load).then_some(inst)
}
