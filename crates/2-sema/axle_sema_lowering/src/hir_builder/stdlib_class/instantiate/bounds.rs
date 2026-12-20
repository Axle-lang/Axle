//! Generic-instantiation bound check: every concrete type argument must
//! satisfy its parameter's declared trait bounds, else E0601 at the
//! instantiation site (`class Cache<K: Hashable, V>` rejects a
//! non-Hashable `K`).
//!
//! The resolved bounds live on `GenericsCtx::param_bounds`, populated by class
//! lowering.
//!
//! "Bounds" here means generic **trait bounds** — NOT the
//! integer-interval index bounds of `hir_builder::bounds` (which drive
//! bounds-check elision). Same word, unrelated concept.

use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming;
use axle_hir_core::ty::{ArraySize, HirType};

use axle_hir::program;
use axle_hir::program::HirTypeDef;

use crate::error::SemanticError;
use crate::hir_builder::ctx::generics::AwaitedElement;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::mem::value_gestures;

/// Underlying class [`TypeId`] of a concrete type argument, unwrapping every
/// memory-tier wrapper through the canonical [`HirType::peel_class_id`]
/// reducer — the same one `mono_dimension_in` uses, so a nested wrapper
/// (`Shared<Point>` = `HeapShared<HeapOwned<User>>`) resolves identically
/// on both paths.
///
/// `None` for a primitive / composite — which satisfies a bound only through
/// the trait's impl blocks, checked separately.
fn arg_class_id(ty: &HirType) -> Option<TypeId> {
    ty.peel_class_id()
}

/// Verify each concrete argument satisfies its parameter's bounds. Pushes
/// E0601 and returns `false` on the first violation; `true` when every
/// bound holds (or the template declares none).
pub(super) fn verify(
    ctx: &mut LowerCtx,
    template_id: TypeId,
    args: &[HirType],
    span: Span,
) -> bool {
    // E0604: an owned / heap class element in a carried-body generic
    // collection is refused. The *teardown* is not why — the instance's
    // destructor is synthesised per instance from its concrete fields, so a
    // `Shared<U>` element's per-slot walk is visible in the emitted IR, and
    // `slot_ownership::classify` already answers `DtorThenFree` for an owned
    // class that owes one. What the element's life still lacks is everything
    // around that teardown: the caller-side sole-ownership guarantee covers only
    // a `string` (`hir_passes::memory::string_acquire`), a reader hands back a slot
    // the collection still owns, and `ArrayList::clear` resets `len` without
    // releasing a slot. Value / primitive elements pass through.
    if let Some(bad) = owned_element_in_carried_collection(ctx, template_id, args) {
        let elem = ctx.pretty_type(bad);
        ctx.errors
            .push(SemanticError::generic_owned_element_unsupported(
                &elem, span,
            ));
        return false;
    }
    if let Some(awaited) = element_awaiting_declaration(ctx, template_id, args) {
        ctx.generics.awaited_elements.push(AwaitedElement {
            ty: awaited.clone(),
            span,
        });
    }

    if let Some(bad) = nullable_value_in_carried_collection(ctx, template_id, args) {
        let elem = ctx.pretty_type(bad);
        let collection = ctx.pretty_type_id(template_id);
        ctx.errors.push(SemanticError::nullable_value_element(
            &elem,
            &collection,
            span,
        ));
        return false;
    }

    if let Some(key) = float_key_in_hashing_collection(ctx, template_id, args) {
        let key_ty = ctx.pretty_type(key);
        let collection = ctx.pretty_type_id(template_id);
        ctx.errors
            .push(SemanticError::float_hash_key(&key_ty, &collection, span));
        return false;
    }

    let Some(param_bounds) = ctx.generics.param_bounds.get(&template_id).cloned() else {
        return true;
    };
    for (i, bounds) in param_bounds.iter().enumerate() {
        let Some(arg) = args.get(i) else { continue };
        for &bound in bounds {
            if !satisfies(ctx, arg, bound) {
                let arg_name = ctx.pretty_type(arg);
                let trait_name = ctx.pretty_type_id(bound);
                ctx.errors.push(SemanticError::trait_bound_not_satisfied(
                    &arg_name,
                    &trait_name,
                    span,
                ));
                return false;
            }
        }
    }
    true
}

/// `Some(elem)` when the template is a carried-body collection and an argument
/// is a `T | null` over a `struct` or `enum` (E0791). A class or a primitive
/// under the nullable has its own refusal or representation.
fn nullable_value_in_carried_collection<'a>(
    ctx: &LowerCtx,
    template_id: TypeId,
    args: &'a [HirType],
) -> Option<&'a HirType> {
    if !template_is_carried_collection(ctx, template_id) {
        return None;
    }
    args.iter()
        .find(|a| matches!(a, HirType::Nullable(_)) && ctx.program.is_bare_value_type(a))
}

/// `Some(key)` when `template_id` is a hashing collection keyed by a float
/// (E0790). The key is the first type argument; a value type argument is not
/// asked.
fn float_key_in_hashing_collection<'a>(
    ctx: &LowerCtx,
    template_id: TypeId,
    args: &'a [HirType],
) -> Option<&'a HirType> {
    // The stdlib's own collections only: a user class that happens to be called
    // `HashMap` has no hashing behind it, so a float key is as good as any there.
    if !template_is_carried_collection(ctx, template_id) {
        return None;
    }
    let name = ctx.pretty_type_id(template_id);
    if !naming::HASHING_COLLECTION_NAMES.contains(&name.as_str()) {
        return None;
    }
    args.first().filter(|key| key.is_float())
}

/// `Some(elem)` when the template is a carried-body generic collection and one
/// concrete type argument `elem` is an owned / heap class with a destructor —
/// the `E0604` leak shape. `None` (no gate) for a value / primitive argument,
/// which carries no per-element cleanup.
fn owned_element_in_carried_collection<'a>(
    ctx: &LowerCtx,
    template_id: TypeId,
    args: &'a [HirType],
) -> Option<&'a HirType> {
    if !template_is_carried_collection(ctx, template_id) {
        return None;
    }
    args.iter().find(|a| element_needs_cleanup(ctx, a))
}

/// `Some(elem)` when the template is a carried-body generic collection and one
/// concrete type argument is still a reservation: its fields are not lowered, so
/// [`element_needs_cleanup`] cannot answer yet.
fn element_awaiting_declaration<'a>(
    ctx: &LowerCtx,
    template_id: TypeId,
    args: &'a [HirType],
) -> Option<&'a HirType> {
    if !template_is_carried_collection(ctx, template_id) {
        return None;
    }
    args.iter().find(|a| awaits_declaration(ctx, a))
}

/// `true` when `ty` names a user type whose declaration has not been lowered.
/// A shared element is never gated, so it never waits.
fn awaits_declaration(ctx: &LowerCtx, ty: &HirType) -> bool {
    if matches!(ty, HirType::HeapShared(_)) {
        return false;
    }
    ty.peel_class_id()
        .is_some_and(|id| ctx.program.resolved_def(id).is_none())
}

/// Judge every owned element recorded while its declaration was still a
/// reservation. Runs after the crate's declarations are lowered, when the
/// fields [`element_needs_cleanup`] reads are in place, and reports the same
/// `E0604` at the instantiation's span that an already-lowered element gets.
pub(crate) fn settle_awaited_elements(ctx: &mut LowerCtx) {
    let awaited = mem::take(&mut ctx.generics.awaited_elements);
    // One instantiation can be verified twice (the abstract instance and the
    // use that mints it), and it owes one diagnostic, not two.
    let mut judged: Vec<(HirType, Span)> = Vec::new();
    for AwaitedElement { ty, span } in awaited {
        let already_judged = judged.iter().any(|(t, s)| *t == ty && *s == span);
        if already_judged || !element_needs_cleanup(ctx, &ty) {
            continue;
        }
        judged.push((ty.clone(), span));
        let elem = ctx.pretty_type(&ty);
        ctx.errors
            .push(SemanticError::generic_owned_element_unsupported(
                &elem, span,
            ));
    }
}

/// `true` when `template_id` is a generic class whose methods were
/// reconstructed from a carried Axle body (`HirFunction::carried_body`) — the
/// stdlib collections (`ArrayList` / `HashMap` / `HashSet`), whose per-element
/// cleanup is not reclassified per instantiation.
fn template_is_carried_collection(ctx: &LowerCtx, template_id: TypeId) -> bool {
    let Some((_, HirTypeDef::Class { methods, .. })) =
        ctx.program.types.get(template_id.0 as usize)
    else {
        return false;
    };
    methods.iter().any(|fid| {
        ctx.program
            .functions
            .get(fid.0 as usize)
            .is_some_and(|f| f.carried_body)
    })
}

/// `true` when `ty` peels to a user class that owns a heap allocation — it
/// declares a destructor or carries an owned heap field (so a destructor is
/// synthesised for it). Mirrors the ownership predicate `synth_destructors` and
/// `ArrayElementCleanup::classify` use to decide per-slot cleanup.
fn element_needs_cleanup(ctx: &LowerCtx, ty: &HirType) -> bool {
    // A `Shared<U>` element is refcount-managed and sound under a carried collection: the
    // per-instance `element_ownership` pass inc's each public-mutator element store and the
    // synthesised destructor decs each live slot, so it is not gated here. A by-value owned
    // class element (`DtorThenFree`) lacks that store-inc and would leak — the shape E0604 rejects.
    if matches!(ty, HirType::HeapShared(_)) {
        return false;
    }
    // A struct that holds a buffer or an object is in the same position as an
    // owned class: the collection runs no teardown over its slots, and a reader
    // hands back a second value naming what the slot still holds. A reservation
    // has no fields yet, so it answers `false` here; `verify` records it and
    // `settle_awaited_elements` judges it once the declarations are lowered.
    if let HirType::User(id) = ty {
        if ctx.program.is_struct_type(*id) {
            return ctx.program.resolved_def(*id).is_some()
                && value_gestures::holds_a_resource(&ctx.program, ty);
        }
    }
    let Some(class_id) = ty.peel_class_id() else {
        return false;
    };
    class_needs_teardown(ctx, class_id)
}

/// `true` when a value of `class_id` owns something its release must run: it
/// declares a destructor, or carries a field that owns a heap allocation.
///
/// The one predicate two callers ask: [`element_needs_cleanup`] gates an
/// instantiation on it, and the per-instance element rewrites ask it to decide
/// what a displaced slot owes. A class that owns a heap field answers `true`
/// before `synth_destructors` has synthesised its destructor — which is what makes the
/// verdict decidable at instantiation time, where `DtorThenFree(class)` is
/// emitted and resolved at codegen.
pub(super) fn class_needs_teardown(ctx: &LowerCtx, class_id: TypeId) -> bool {
    class_declares_dtor(ctx, class_id) || class_owns_heap_field(ctx, class_id)
}

/// `true` when `class_id` has an explicit destructor function.
fn class_declares_dtor(ctx: &LowerCtx, class_id: TypeId) -> bool {
    ctx.program
        .functions
        .iter()
        .any(|f| f.kind.destructor_class() == Some(class_id))
}

/// `true` when `class_id` carries a field that owns a heap allocation (a
/// dynamic array, `Shared<T>`, single-object `HeapOwned<T>`, or `Weak<T>`) —
/// the field shapes `synth_destructors` releases through a synthesised destructor.
fn class_owns_heap_field(ctx: &LowerCtx, class_id: TypeId) -> bool {
    let Some((_, HirTypeDef::Class { fields, .. })) = ctx.program.types.get(class_id.0 as usize)
    else {
        return false;
    };
    fields.iter().any(|f| {
        matches!(
            f.ty,
            HirType::Array {
                size: ArraySize::Dynamic,
                ..
            } | HirType::HeapShared(_)
                | HirType::HeapOwned(_)
                | HirType::HeapWeak(_)
        )
    })
}

/// Does concrete type `arg` satisfy trait `bound`? A type is granted a trait
/// by a declaration, never by the shape of its methods; three declarations
/// count, any of which is enough:
///
/// - **a class header** — a class that lists `: Bound`, directly or through a
///   base or a supertrait.
/// - **a value type's header** — a struct or enum naming `Bound` (transitively)
///   in its `:` list.
/// - **impl block** — `arg` is one of the exact types an `impl Bound for …`
///   block gives the trait; this is how a primitive (`i32`) satisfies a bound.
///
/// Shared by the class-level bound check ([`verify`]) and the conditional
/// `when T is Bound` materialisation gate so both decide bound satisfaction
/// identically.
pub(super) fn satisfies(ctx: &LowerCtx, arg: &HirType, bound: TypeId) -> bool {
    let arg_class = arg_class_id(arg);
    let by_impl = arg_class
        .map(|c| program::class_declares_trait(&ctx.program.types, c, bound))
        .unwrap_or(false);
    let by_header = match arg {
        HirType::User(id) => ctx.program.value_type_trait_closure(*id).contains(&bound),
        _ => false,
    };
    let by_impl_block = ctx
        .generics
        .trait_impl_targets
        .get(&bound)
        .is_some_and(|targets| targets.iter().any(|t| t == arg));
    by_impl || by_header || by_impl_block
}
