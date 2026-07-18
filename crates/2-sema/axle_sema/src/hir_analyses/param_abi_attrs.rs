//! Stamp `HirParameter.abi_attrs` for every function parameter.
//!
//! `ParamAbiAttrs` is the single ABI-attribute surface a parameter
//! carries; codegen reads its booleans and applies the matching LLVM
//! parameter attribute rather than re-inspecting the HIR. The three
//! fields:
//!
//! - `nonnull` — `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` /
//!   `ArenaRef<T>` lower to LLVM pointers Axle's ownership rules
//!   guarantee non-null; every other type is a non-pointer primitive
//!   or an explicitly nullable wrapper, so `nonnull` does not apply.
//! - `noundef` — applies universally: Axle parameters are always fully
//!   initialised by the caller (no `mem::uninitialized` surface).
//! - `noalias` — see the dedicated note below.
//!
//! ## The `noalias` invariant (the only place it is decided)
//!
//! `noalias` promises LLVM that memory reached through the pointer does
//! not alias any *other* pointer the function accesses. Axle does **not**
//! reject mutable aliasing: a caller may hand two parameters the same
//! pointer (`let b = a; f(a, b)` — `a` and `b` alias one buffer). So it
//! is unsound to stamp every `own<T>` pointer — with both stamped
//! `noalias`, LLVM may reorder/merge on a false non-aliasing assumption,
//! a miscompile (`noalias` is the most miscompile-prone attribute).
//!
//! Two sound sources, OR-ed:
//!
//! - the explicit source `@noalias` annotation (the author takes
//!   responsibility), carried into `abi_attrs.noalias` at parameter
//!   lowering;
//! - the **structural** rule: an `own<T>` pointer parameter that is the
//!   **lone pointer parameter** of its function. With no sibling pointer
//!   parameter, there is nothing for it to alias, so `noalias` holds
//!   regardless of what the caller passes. A function with two or more
//!   pointer parameters gets no structural `noalias` (a per-call-site
//!   aliasing analysis could recover it on the non-aliased majority — a
//!   noted optimisation, deliberately omitted here for soundness).
//!
//! The "lone pointer parameter" count is computable in this pass because
//! it has the whole function in hand. The pointer-ness predicate mirrors
//! codegen's `param_abi_type` lowering (`type_mapper`): a parameter
//! lowers to an LLVM pointer when its type is pointer-like / `String` /
//! an `Array` / a raw `Ptr` / a function pointer / a non-handle
//! `User(class)`. Stdlib handle classes lower to `i64`, not a pointer.
//!
//! Centralising every rule here means codegen reads three booleans per
//! parameter and never re-inspects `HirType` — "codegen reads, sema
//! decides".

use axle_common::OwnershipKind;
use axle_hir::{HirProgram, HirType, HirTypeDef, ParamAbiAttrs, TypeId};
use std::collections::HashSet;

/// Stamp `abi_attrs` on every parameter of every function in
/// `program`. `nonnull` / `noundef` are type-derived; `noalias`
/// combines the source `@noalias` annotation with the structural
/// lone-pointer rule (see the module doc).
pub(crate) fn run(program: &mut HirProgram) {
    let handle_ids = program.stdlib_handle_classes.clone();
    let class_ptr_ids = pointer_class_ids(program, &handle_ids);
    for f in program.functions.iter_mut() {
        let pointer_params = f
            .params
            .iter()
            .filter(|p| param_lowers_to_pointer(&p.ty, &class_ptr_ids, &handle_ids))
            .count();
        for p in f.params.iter_mut() {
            let annotated = p.abi_attrs.noalias;
            let structural = pointer_params == 1
                && matches!(p.ownership, OwnershipKind::Owned)
                && param_lowers_to_pointer(&p.ty, &class_ptr_ids, &handle_ids);
            p.abi_attrs = derive(&p.ty, annotated || structural);
        }
    }
}

/// The set of `User(id)` type ids that lower to an LLVM **pointer** at
/// the ABI boundary: declared classes that are not stdlib handle
/// classes (handles lower to `i64`). Mirrors codegen's
/// `is_pointer_class_param`.
pub(crate) fn pointer_class_ids(
    program: &HirProgram,
    handle_ids: &HashSet<TypeId>,
) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            (matches!(def, HirTypeDef::Class { .. } | HirTypeDef::Exception { .. })
                && !handle_ids.contains(id))
            .then_some(*id)
        })
        .collect()
}

/// `true` when a parameter of type `ty` lowers to an LLVM pointer at
/// the ABI boundary — the mirror of codegen's `param_abi_type`. A
/// pointer-like / `String` / `Array` / raw `Ptr` / function-pointer
/// type qualifies, as does a non-handle `User(class)`. A `Heap* /
/// Borrow / ArenaRef / Nullable` wrapper lowers to `i64` only when it
/// wraps a stdlib **handle** class; wrapping a real heap struct it
/// stays a pointer.
pub(crate) fn param_lowers_to_pointer(
    ty: &HirType,
    class_ptr_ids: &HashSet<TypeId>,
    handle_ids: &HashSet<TypeId>,
) -> bool {
    match ty {
        HirType::String | HirType::Ptr(_) | HirType::Function(_) | HirType::Array { .. } => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner) => !wraps_handle_class(inner, handle_ids),
        HirType::ArenaRef(inner, _) => !wraps_handle_class(inner, handle_ids),
        HirType::User(id) => class_ptr_ids.contains(id),
        _ => false,
    }
}

/// `true` when `inner` is a `User(id)` of a stdlib **handle** class —
/// the one shape codegen folds the surrounding `Heap* / Borrow /
/// ArenaRef / Nullable` wrapper to `i64` instead of an opaque pointer.
/// Any other `inner` keeps the wrapper a pointer slot.
fn wraps_handle_class(inner: &HirType, handle_ids: &HashSet<TypeId>) -> bool {
    matches!(inner, HirType::User(id) if handle_ids.contains(id))
}

/// Per-type rule for `nonnull` / `noundef`, with the already-decided
/// `noalias` threaded through. Pulled out as a `pub(super)` fn so unit
/// tests can inspect a single type without rebuilding a `HirProgram`.
pub(super) fn derive(ty: &HirType, noalias: bool) -> ParamAbiAttrs {
    ParamAbiAttrs {
        nonnull: ty.is_nonnull_pointer(),
        // Axle guarantees every parameter is initialised at the
        // call site — `noundef` is safe across the board.
        noundef: true,
        noalias,
        // `readonly` / `nocapture` are decided by the later
        // `param_ref_attrs` analysis; leave them at their `false`
        // default here so this pass does not clobber that stamp.
        ..Default::default()
    }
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
            let attrs = derive(&ty, false);
            assert!(attrs.nonnull, "nonnull must hold for {:?}", ty);
            assert!(attrs.noundef);
        }
    }

    #[test]
    fn nullable_pointer_drops_nonnull() {
        let ty = HirType::Nullable(Box::new(HirType::HeapOwned(Box::new(HirType::I32))));
        let attrs = derive(&ty, false);
        assert!(!attrs.nonnull);
        assert!(attrs.noundef);
    }

    #[test]
    fn primitives_are_noundef_but_not_nonnull() {
        for ty in [HirType::I32, HirType::Bool, HirType::String] {
            let attrs = derive(&ty, false);
            assert!(!attrs.nonnull);
            assert!(attrs.noundef);
        }
    }

    #[test]
    fn noalias_annotation_is_threaded_through() {
        // `noalias` is decided by `run`; `derive` only carries it.
        assert!(derive(&HirType::I32, true).noalias);
        assert!(!derive(&HirType::I32, false).noalias);
    }

    #[test]
    fn user_class_value_is_not_nonnull() {
        // Bare `User(id)` is the i32-handle form for stdlib classes
        // — not a pointer at the LLVM level. `nonnull` doesn't apply.
        let ty = HirType::User(TypeId::new(0));
        assert!(!derive(&ty, false).nonnull);
    }

    fn class_set(ids: &[u32]) -> std::collections::HashSet<TypeId> {
        ids.iter().map(|&i| TypeId::new(i)).collect()
    }

    #[test]
    fn pointer_predicate_covers_abi_pointer_shapes() {
        let classes = class_set(&[7]);
        let handles = class_set(&[9]);
        for ty in [
            HirType::String,
            HirType::Ptr(None),
            HirType::HeapOwned(Box::new(HirType::I32)),
            HirType::Borrow(Box::new(HirType::I32)),
            HirType::User(TypeId::new(7)),
        ] {
            assert!(
                param_lowers_to_pointer(&ty, &classes, &handles),
                "{:?} must be a pointer slot",
                ty
            );
        }
        for ty in [HirType::I32, HirType::Bool, HirType::F64] {
            assert!(
                !param_lowers_to_pointer(&ty, &classes, &handles),
                "{:?} must not be a pointer slot",
                ty
            );
        }
        // A wrapper around a stdlib handle class folds to `i64` — not a
        // pointer slot; the same wrapper around a heap struct stays one.
        assert!(!param_lowers_to_pointer(
            &HirType::HeapOwned(Box::new(HirType::User(TypeId::new(9)))),
            &classes,
            &handles,
        ));
        assert!(param_lowers_to_pointer(
            &HirType::HeapOwned(Box::new(HirType::User(TypeId::new(7)))),
            &classes,
            &handles,
        ));
    }

    /// A lone `own<T>` pointer parameter is provably unique → the
    /// structural `noalias` fires.
    #[test]
    fn lone_owned_pointer_param_gets_noalias() {
        let p = own_ptr_param(0);
        let attrs = stamp_one_function(vec![p]);
        assert!(
            attrs[0].noalias,
            "lone own pointer must get structural noalias"
        );
    }

    /// Two pointer parameters could be handed aliasing arguments by the
    /// caller, so neither `own` pointer is stamped `noalias`.
    #[test]
    fn two_owned_pointer_params_get_no_structural_noalias() {
        let attrs = stamp_one_function(vec![own_ptr_param(0), own_ptr_param(1)]);
        assert!(
            !attrs[0].noalias && !attrs[1].noalias,
            "two pointer params must not get structural noalias (could alias)"
        );
    }

    /// An explicit `@noalias` is preserved even when the structural
    /// rule withholds (two pointer params): the author opted in.
    #[test]
    fn annotated_noalias_survives_multi_pointer_function() {
        let mut a = own_ptr_param(0);
        a.abi_attrs.noalias = true;
        let attrs = stamp_one_function(vec![a, own_ptr_param(1)]);
        assert!(attrs[0].noalias, "explicit @noalias must be preserved");
        assert!(!attrs[1].noalias, "the un-annotated sibling stays plain");
    }

    /// A lone pointer parameter passed by *borrow* (not `own`) gets no
    /// structural `noalias` — the rule is gated on ownership transfer.
    #[test]
    fn lone_borrowed_pointer_param_gets_no_structural_noalias() {
        let mut p = own_ptr_param(0);
        p.ownership = OwnershipKind::Borrowed;
        let attrs = stamp_one_function(vec![p]);
        assert!(!attrs[0].noalias);
    }

    fn own_ptr_param(id: u32) -> axle_hir::HirParameter {
        axle_hir::HirParameter {
            id: axle_hir::ParamId::new(id),
            ownership: OwnershipKind::Owned,
            ty: HirType::HeapOwned(Box::new(HirType::I32)),
            ..Default::default()
        }
    }

    fn stamp_one_function(params: Vec<axle_hir::HirParameter>) -> Vec<ParamAbiAttrs> {
        let mut program = HirProgram::default();
        let f = axle_hir::HirFunction {
            params,
            ..Default::default()
        };
        program.functions.push(f);
        run(&mut program);
        program.functions[0]
            .params
            .iter()
            .map(|p| p.abi_attrs)
            .collect()
    }
}
