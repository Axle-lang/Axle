//! Stamp `HirParameter.abi_attrs` for every function parameter.
//!
//! The rule was previously open-coded in
//! `axle_codegen::hir_codegen::optimization::param_attrs::nullness`:
//!
//! - `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` /
//!   `ArenaRef<T>` lower to LLVM pointers that Axle's ownership
//!   rules guarantee non-null.
//! - Every other type is either a non-pointer primitive or an
//!   explicitly nullable wrapper — `nonnull` does not apply.
//! - `noundef` applies universally: Axle parameters are always
//!   fully initialised by the caller (no `mem::uninitialized`
//!   surface in the language).
//!
//! Centralising the rule in sema means codegen reads two booleans
//! per parameter and never re-inspects `HirType` — "codegen
//! reads, sema decides".

use axle_hir::{HirProgram, HirType, ParamAbiAttrs};

/// Stamp `abi_attrs` on every parameter of every function in
/// `program`.
pub(in crate::hir_builder) fn run(program: &mut HirProgram) {
    for f in program.functions.iter_mut() {
        for p in f.params.iter_mut() {
            p.abi_attrs = derive(&p.ty);
        }
    }
}

/// Per-type rule. Pulled out as a `pub fn` so unit tests (and any
/// future caller that needs to inspect a single type) can reuse it
/// without rebuilding a `HirProgram`.
pub(super) fn derive(ty: &HirType) -> ParamAbiAttrs {
    ParamAbiAttrs {
        nonnull: is_nonnull_pointer(ty),
        // Axle guarantees every parameter is initialised at the
        // call site — `noundef` is safe across the board.
        noundef: true,
    }
}

/// `true` when `ty` lowers to an LLVM pointer that Axle rules out
/// a null value on. The four owning / borrowing pointer variants
/// qualify; `Nullable<T>` and primitives do not.
fn is_nonnull_pointer(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_)
            | HirType::HeapShared(_)
            | HirType::Borrow(_)
            | HirType::ArenaRef(_, _)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::{ArenaId, HirType, TypeId};

    #[test]
    fn nonnull_for_owning_pointers() {
        for ty in [
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::HeapShared(Box::new(HirType::I32)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::ArenaRef(Box::new(HirType::I32), ArenaId::new(0)),
        ] {
            let attrs = derive(&ty);
            assert!(attrs.nonnull, "nonnull must hold for {:?}", ty);
            assert!(attrs.noundef);
        }
    }

    #[test]
    fn nullable_pointer_drops_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        let attrs = derive(&ty);
        assert!(!attrs.nonnull);
        assert!(attrs.noundef);
    }

    #[test]
    fn primitives_are_noundef_but_not_nonnull() {
        for ty in [HirType::I32, HirType::Bool, HirType::String] {
            let attrs = derive(&ty);
            assert!(!attrs.nonnull);
            assert!(attrs.noundef);
        }
    }

    #[test]
    fn user_class_value_is_not_nonnull() {
        // Bare `User(id)` is the i32-handle form for stdlib classes
        // — not a pointer at the LLVM level. `nonnull` doesn't apply.
        let ty = HirType::User(TypeId::new(0));
        assert!(!derive(&ty).nonnull);
    }
}
