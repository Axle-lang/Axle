//! `!nonnull` on **load instructions** that materialise pointer values.
//!
//! Codegen reads a sema-stamped summary — `HirFieldExpr.load_attrs` for
//! field loads, `HirLocal.load_nonnull` for local loads — and attaches
//! `!nonnull` when the loaded pointer is statically non-null
//! (`HeapOwned` / `HeapShared` / `Borrow` / `ArenaRef`, never
//! `Nullable<T>`). The predicate itself lives on
//! [`HirType::is_nonnull_pointer`] and is evaluated once, in sema's
//! `hir_analyses::load_abi_attrs` / `param_abi_attrs` — never re-derived here
//! (CONV-001: sema decides, codegen reads).
//!
//! The `!noundef` and `!dereferenceable` siblings are deferred — they
//! require pointee size data the load site does not always carry today,
//! and are tracked separately.

use axle_hir::LoadAbiAttrs;
use inkwell::context::Context;
use inkwell::values::BasicValueEnum;

const KIND_NONNULL: &str = "nonnull";

/// Stamp `!nonnull` on a freshly-loaded pointer from its sema-stamped
/// [`LoadAbiAttrs`]. No-op when the summary says nullable, when `value`
/// is not a pointer, or when it is not a `Load` instruction.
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
    use axle_hir::HirType;

    /// The non-null predicate sema stamps with: owning / borrowing
    /// wrappers are non-null; `Nullable<_>` and primitives are not.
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
