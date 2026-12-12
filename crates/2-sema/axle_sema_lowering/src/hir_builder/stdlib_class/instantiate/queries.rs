//! Post-instantiation type queries: a generic instance's substituted
//! method signature, the provenance it inherits from its template, and the
//! canonical pointer wrapping of a resolved class id. All read the
//! already-built naming / type tables; none mutate instantiation state.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ClassOrigin;

use axle_hir::program::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;

/// The provenance an instantiation of `template` inherits.
///
/// One stdlib build froze both layouts and one ABI carries both their
/// instances, so the instance answers exactly as its template does. Left at the
/// `User` default it would claim a layout this build may re-arrange, against
/// the field offsets baked into the embedded stdlib bitcode.
pub(super) fn template_origin(ctx: &LowerCtx, template: TypeId) -> ClassOrigin {
    ctx.program
        .types
        .get(template.0 as usize)
        .and_then(|(_, def)| def.class_facts())
        .map(|f| f.origin.clone())
        .unwrap_or_default()
}

/// Look up a method's substituted signature given the receiver's
/// instantiation TypeId. Used by call-site typecheck.
///
/// Returns `None` if the type isn't a generic instantiation —
/// caller should use the method's raw signature.
///
/// Under full monomorphisation each concrete instantiation is its own
/// instance, so the returned `type_args` are this exact instance's
/// arguments (`ArrayList<Socket>` returns `[Socket]`, not whatever class
/// of the same FFI dimension was seen first).
///
/// `None` as well for an abstract instance: its signatures were substituted
/// when it was cut, in the enclosing class's parameter space, so substituting
/// its `type_args` again would index a parameter space that is not theirs.
pub(crate) fn method_substitution(ctx: &LowerCtx, receiver: TypeId) -> Option<Vec<HirType>> {
    if ctx.program.class_is_abstract_instance(receiver) {
        return None;
    }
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

/// The declared name of `id`, for a class or a struct — the pretty name an
/// instantiation carries (`Pair<i64, i64>`).
///
/// Both shapes answer, because a generic struct is instantiated through the same
/// path as a generic class and its instance is looked up by the same name.
pub(crate) fn type_name(ctx: &LowerCtx, id: TypeId) -> Option<String> {
    match ctx.program.types.get(id.0 as usize).map(|(_, def)| def) {
        Some(HirTypeDef::Class { name, .. }) | Some(HirTypeDef::Struct { name, .. }) => {
            Some(name.clone())
        }
        _ => None,
    }
}
