//! `!nonnull` on **load instructions** that materialise pointer values.
//!
//! Mirror of `param_attrs::nullness` but applied to memory reads:
//! when codegen loads a `HeapOwned` / `HeapShared` / `Borrow` /
//! `ArenaRef` field the result is known non-null by Axle's
//! ownership system. Loading a `Nullable<T>` skips the marker.
//!
//! Audit items 3.1.30, 3.1.31, 3.1.32, 3.1.35. The `!noundef` and
//! `!dereferenceable` siblings are deferred — they require pointee
//! size data the load site does not always carry today, and the
//! audit tracks them separately.

use axle_hir::HirType;
use inkwell::context::Context;
use inkwell::values::{BasicValueEnum, InstructionValue};

const KIND_NONNULL: &str = "nonnull";

/// `true` when the loaded HIR pointer type is statically non-null.
/// Same predicate as `param_attrs::nullness::pointer_is_nonnull`,
/// duplicated here to keep the optimisation modules independent
/// (the param-side helper is private to its module).
fn pointer_is_nonnull(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
    )
}

/// Stamp `!nonnull !{}` on `inst` when the HIR pointer type guarantees
/// non-null. No-op for `Nullable<T>` and primitives.
pub(crate) fn attach<'ctx>(
    context: &'ctx Context,
    inst: InstructionValue<'ctx>,
    ty: &HirType,
) {
    if !pointer_is_nonnull(ty) {
        return;
    }
    let kind = context.get_kind_id(KIND_NONNULL);
    let node = context.metadata_node(&[]);
    inst.set_metadata(node, kind).ok();
}

/// Convenience: when `value` is a freshly-loaded pointer, attach
/// `!nonnull` if the originating HIR type guarantees non-null. No-op
/// for non-Load instructions, non-pointer values, and Nullable types.
pub(crate) fn attach_to_load_value<'ctx>(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicate_matches_param_side() {
        assert!(pointer_is_nonnull(&HirType::HeapOwned(Box::new(
            HirType::I32
        ))));
        assert!(pointer_is_nonnull(&HirType::Borrow(Box::new(HirType::I32))));
        assert!(!pointer_is_nonnull(&HirType::Nullable(Box::new(
            HirType::HeapOwned(Box::new(HirType::I32))
        ))));
        assert!(!pointer_is_nonnull(&HirType::I32));
        assert!(!pointer_is_nonnull(&HirType::String));
    }
}
