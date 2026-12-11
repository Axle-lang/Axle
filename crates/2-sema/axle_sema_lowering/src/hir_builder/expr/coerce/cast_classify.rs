//! What a cast between two user types, or over a `T | null`, may be.
//!
//! The pairs whose answer needs the program: a class hierarchy, a trait's
//! implementers, the representation a nullable was given. A pair the two types
//! decide alone is [`CastKind::between`]'s.
//!
//! Entry: two resolved `HirType`s and the lowering context. Exit: a kind, a
//! typed refusal for a pair that can never convert, or `None` for a pair this
//! does not classify — [`super::type_ops`] turns each into a node or a
//! diagnostic. Nothing here lowers, reads the expression, or touches the error
//! list, which is what lets the lowering ask before deciding what to build.

use axle_hir_core::ops::CastKind;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirTypeDef;

use crate::hir_builder::ctx::LowerCtx;

pub(super) enum UserCastVerdict {
    Accept(CastKind),
    Reject(UserCastReject),
}

pub(super) enum UserCastReject {
    /// A cast sound only at runtime with a covering `is` proof: a class
    /// downcast (`Parent as Child`) or a trait capability query
    /// (`Mob as Flies`). A proven source already reads as the target
    /// (smart-cast), so the cast classifies as identity there — a
    /// `Downcast` reaching this point is therefore always unproven.
    Downcast,
    /// Two classes with no ancestor relationship — the cast can never
    /// succeed at runtime, so reject statically.
    Unrelated,
}

/// User↔User cast classification. Covers both the class `base` chain
/// (`dog as Animal`) and cross-trait / trait-object capability queries
/// (`mob as Flies`, where `mob : Mob`). Peels pointer / arena
/// wrappers from both sides so `let a : Animal* = dog as Animal*` is
/// accepted (HeapOwned<Dog> → HeapOwned<Animal> when Dog has Animal in
/// its base chain). Returns:
///
/// * `Some(Accept(Reinterpret))` for identity or a **statically-known**
///   upcast (a subclass to an ancestor, a class to a trait it implements,
///   a sub-trait to a super-trait it extends) — the object pointer and
///   its tag are unchanged, only the static view widens.
/// * `Some(Reject(Downcast))` when the cast is sound only at runtime —
///   a class downcast (`Parent as Child`) or a trait capability query
///   (`Mob as Flies`): both require a covering `is` proof, which
///   narrows the source so it re-classifies as the identity Reinterpret
///   above.
/// * `Some(Reject(Unrelated))` when both sides are classes with no
///   ancestor relationship — statically impossible.
/// * `None` if the pair isn't a User↔User shape — the structural
///   classifier handles those.
pub(super) fn classify_user_cast(
    ctx: &LowerCtx,
    from: &HirType,
    to: &HirType,
) -> Option<UserCastVerdict> {
    let from_id = from.peel_class_id()?;
    let to_id = to.peel_class_id()?;
    if from_id == to_id {
        return Some(UserCastVerdict::Accept(CastKind::Reinterpret));
    }
    let from_trait = ctx.program.is_trait(from_id);
    let to_trait = ctx.program.is_trait(to_id);
    // Both sides are classes — the class `base` chain decides.
    if !from_trait && !to_trait {
        // Upcast: `to` is in `from`'s base chain — child as Parent.
        if ctx.is_subclass_or_same(from_id, to_id) {
            return Some(UserCastVerdict::Accept(CastKind::Reinterpret));
        }
        // Downcast: `from` is in `to`'s base chain — Parent as Child.
        if ctx.is_subclass_or_same(to_id, from_id) {
            return Some(UserCastVerdict::Reject(UserCastReject::Downcast));
        }
        return Some(UserCastVerdict::Reject(UserCastReject::Unrelated));
    }
    // A trait sits on at least one side — a capability relationship, not a
    // `base` chain. A statically-known capability (the source provably
    // implements the trait target, or a sub-trait extends the super-trait
    // target) is a safe upcast reinterpret; `is_subclass_or_same` already
    // consults the implements / extends graph for a trait `sup`.
    if to_trait && ctx.is_subclass_or_same(from_id, to_id) {
        return Some(UserCastVerdict::Accept(CastKind::Reinterpret));
    }
    // Otherwise the concrete type is only known at runtime — a capability
    // query (`Mob as Flies`) accepted only once a covering `is` has
    // proven it (the `is`-narrowing then makes this the identity case).
    Some(UserCastVerdict::Reject(UserCastReject::Downcast))
}

/// `true` when either side of a cast is a `T | null` laid out as the tagged
/// `{ i1 present, T }` pair — the payload is a scalar, a struct or an enum.
///
/// Such a nullable is an aggregate: no cast reinterprets it as the bare payload
/// or as an address, so the caller refuses the pair. The caller asks **before**
/// the user-pair classifier, whose identity arm would otherwise accept two
/// `User` ids under the tag and reinterpret the pair as the bare struct
/// (`Entry | null as Entry`). The representation rule is
/// [`axle_hir_core::ty::nullable::is_tagged`], the same one codegen types the nullable
/// by; re-deciding it here would let the two disagree.
///
/// The type-only [`CastKind::between`] cannot answer it: a `User(id)` is a
/// pointer only when the program's type table says the id is a reference, so
/// the answer needs the program.
pub(super) fn nullable_value_cast(ctx: &LowerCtx, from: &HirType, to: &HirType) -> bool {
    is_tagged_nullable(ctx, from) || is_tagged_nullable(ctx, to)
}

/// Whether `ty` is a `Nullable` whose payload `nullable::is_tagged` calls
/// inline-laid-out.
fn is_tagged_nullable(ctx: &LowerCtx, ty: &HirType) -> bool {
    let HirType::Nullable(inner) = ty else {
        return false;
    };
    axle_hir_core::ty::nullable::is_tagged(inner, &ctx.program.tagged_nullable_user_ids())
}

/// `true` when `id` names an `enum` type def.
///
/// `TypeId.0` is the index into `types` (the program upholds the
/// `id == index` invariant), so this is an O(1) bounded lookup; a
/// `.get` keeps it panic-safe — an out-of-range id degrades to
/// `false`, exactly like a miss.
pub(super) fn is_enum_type(ctx: &LowerCtx, id: axle_hir_core::ids::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Enum { .. })
    )
}
