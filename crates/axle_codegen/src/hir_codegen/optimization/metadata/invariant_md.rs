//! `!invariant.load` metadata.
//!
//! Tells LLVM the contents of the loaded memory location are
//! immutable for the lifetime of the program — LLVM may then hoist
//! the load out of loops, CSE it across basic blocks, or fold
//! downstream uses into constants once it discovers the pointed-to
//! global.
//!
//! Sites wired today:
//!
//!   * **String global derefs** — every `read_string_byte_ptr`-style
//!     load of an `@.str.N` symbol carries `!invariant.load`. Axle
//!     string literals are emitted as `private unnamed_addr constant`
//!     globals so the contract holds trivially.
//!
//! Sites with no caller in the codegen:
//!
//!   * Vtable lookups — virtual dispatch is not wired; the hook
//!     attaches unchanged wherever the load is emitted.
//!   * `final` struct fields — depend on a HirField mutability flag
//!     that does not exist; the attacher takes the load instruction
//!     so wiring the call is a one-liner.
//!
//! `@llvm.invariant.start` / `@llvm.invariant.end` ride the same
//! module — left as a follow-up because they require an explicit
//! lifetime tracker similar to `lifetime.rs`.

use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

/// Canonical metadata kind name LLVM looks up for the
/// `!invariant.load` stream. Empty metadata node — the kind id is
/// the only signal LLVM consumes.
const KIND_INVARIANT_LOAD: &str = "invariant.load";

/// Stamp `!invariant.load !{}` onto `inst`. Caller must guarantee
/// the loaded location never observes a write after the load
/// becomes reachable. Today's wiring uses this on the RTTI tag
/// load (`__type_id` is written exactly once at allocation, never
/// re-stored) so LLVM may CSE / hoist the tag fetch across
/// repeated `is T` checks.
#[allow(dead_code)]
pub(in crate::hir_codegen) fn attach<'ctx>(context: &'ctx Context, inst: InstructionValue<'ctx>) {
    let kind = context.get_kind_id(KIND_INVARIANT_LOAD);
    let node = context.metadata_node(&[]);
    inst.set_metadata(node, kind).ok();
}

/// Convenience: when `value` is the result of an LLVM `load`, stamp
/// `!invariant.load` on the underlying instruction. No-op for
/// constants, GEPs, or anything that didn't come straight out of a
/// `load`. Mirrors the safety pattern used by `range_md::attach_*`.
pub(in crate::hir_codegen) fn attach_to_load_value<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
) {
    let inst = match value {
        BasicValueEnum::IntValue(v) => v.as_instruction(),
        BasicValueEnum::FloatValue(v) => v.as_instruction(),
        BasicValueEnum::PointerValue(v) => v.as_instruction(),
        BasicValueEnum::StructValue(v) => v.as_instruction(),
        BasicValueEnum::ArrayValue(v) => v.as_instruction(),
        BasicValueEnum::VectorValue(v) => v.as_instruction(),
        BasicValueEnum::ScalableVectorValue(v) => v.as_instruction(),
    };
    let Some(inst) = inst else { return };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    let kind = context.get_kind_id(KIND_INVARIANT_LOAD);
    let node = context.metadata_node(&[]);
    inst.set_metadata(node, kind).ok();
}
