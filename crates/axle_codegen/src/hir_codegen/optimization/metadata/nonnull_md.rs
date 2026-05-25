//! `!nonnull` on **load instructions** that materialise pointer values.
//!
//! Mirror of `param_attrs::nullness` but applied to memory reads:
//! when codegen loads a `HeapOwned` / `HeapShared` / `Borrow` /
//! `ArenaRef` field the result is known non-null by Axle's
//! ownership system. Loading a `Nullable<T>` skips the marker.
//!
//! The `!noundef` and `!dereferenceable` siblings are deferred —
//! they require pointee size data the load site does not always
//! carry today, and are tracked separately.

use axle_hir::{HirType, LoadAbiAttrs};
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

const KIND_NONNULL: &str = "nonnull";

/// Stamp `!nonnull !{}` on `inst` when the HIR pointer type guarantees
/// non-null. No-op for `Nullable<T>` and primitives. The predicate
/// itself lives on `HirType::is_nonnull_pointer`; sema's
/// `analysis::param_abi_attrs` reads the same method, so the two
/// sites stay in lockstep.
pub(in crate::hir_codegen) fn attach<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
    ty: &HirType,
) {
    if !ty.is_nonnull_pointer() {
        return;
    }
    let kind = context.get_kind_id(KIND_NONNULL);
    let node = context.metadata_node(&[]);
    inst.set_metadata(node, kind).ok();
}

/// Convenience: when `value` is a freshly-loaded pointer, attach
/// `!nonnull` if the originating HIR type guarantees non-null. No-op
/// for non-Load instructions, non-pointer values, and Nullable types.
pub(in crate::hir_codegen) fn attach_to_load_value<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    ty: &HirType,
) {
    let BasicValueEnum::PointerValue(pv) = value else {
        return;
    };
    let Some(inst) = pv.as_instruction() else {
        return;
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    attach(context, inst, ty);
}

/// Stamp `!nonnull` from a sema-stamped [`LoadAbiAttrs`] — codegen
/// reads the field's pre-decided attribute summary instead of
/// re-running `HirType::is_nonnull_pointer` on the result type.
/// Sibling of [`attach_to_load_value`] for sites that have a
/// `HirFieldExpr.load_attrs` to consult.
pub(in crate::hir_codegen) fn attach_from_stamp<'ctx>(
    context: &'ctx Context,
    value: BasicValueEnum<'ctx>,
    load_attrs: LoadAbiAttrs,
) {
    if !load_attrs.nonnull {
        return;
    }
    let BasicValueEnum::PointerValue(pv) = value else {
        return;
    };
    let Some(inst) = pv.as_instruction() else {
        return;
    };
    if inst.get_opcode() != inkwell::values::InstructionOpcode::Load {
        return;
    }
    let kind = context.get_kind_id(KIND_NONNULL);
    let node = context.metadata_node(&[]);
    inst.set_metadata(node, kind).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicate_matches_param_side() {
        assert!(HirType::HeapOwned(Box::new(HirType::I32)).is_nonnull_pointer());
        assert!(HirType::Borrow(Box::new(HirType::I32)).is_nonnull_pointer());
        assert!(
            !HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))))
                .is_nonnull_pointer()
        );
        assert!(!HirType::I32.is_nonnull_pointer());
        assert!(!HirType::String.is_nonnull_pointer());
    }
}
