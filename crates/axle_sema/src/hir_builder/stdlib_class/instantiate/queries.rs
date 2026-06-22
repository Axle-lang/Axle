//! Post-instantiation type queries: a generic instance's substituted
//! method signature, and the canonical pointer wrapping of a resolved
//! class id. Both read the already-built naming / type tables; neither
//! mutates instantiation state.

use crate::hir_builder::ctx::LowerCtx;
use axle_hir::{HirType, HirTypeDef, TypeId};

/// Look up a method's substituted signature given the receiver's
/// instantiation TypeId. Used by call-site typecheck.
///
/// Returns `None` if the type isn't a generic instantiation —
/// caller should use the method's raw signature.
///
/// The returned `type_args` are the ones frozen at the *first*
/// instantiation site of this ABI dimension (see the module-level
/// "Dimension erasure" note): two classes of the same dimension share
/// one instance, so the method return is typed on whichever class was
/// seen first. Sound at the binary level (both are `i64`).
pub(crate) fn method_substitution(ctx: &LowerCtx, receiver: TypeId) -> Option<Vec<HirType>> {
    let def = ctx
        .program
        .types
        .get(receiver.0 as usize)
        .map(|(_, def)| def)?;
    match def {
        HirTypeDef::Class { type_args, .. } if !type_args.is_empty() => Some(type_args.clone()),
        _ => None,
    }
}

/// Mirror [`crate::hir_builder::tables::resolve_user_type_in`]: when the
/// resolved id is a class type (recorded in `sigs.class_type_ids` — both
/// user-declared classes and stdlib non-handle classes go there), wrap
/// the bare `User(id)` in `HeapOwned` so callers downstream (variable-decl
/// typing, method dispatch, escape analysis) treat the generic instance
/// the same way a non-generic class would. Stdlib handle classes
/// (`stdlib_handle_classes`) stay bare — they lower to an `i64` value at
/// the ABI layer and aren't reference types.
pub(super) fn wrap_class_or_handle(ctx: &LowerCtx, id: TypeId) -> HirType {
    if ctx.naming.sigs.class_type_ids.contains(&id) {
        HirType::HeapOwned(Box::new(HirType::User(id)))
    } else {
        HirType::User(id)
    }
}
