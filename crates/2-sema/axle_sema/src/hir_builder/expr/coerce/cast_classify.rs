//! Which [`CastKind`] a `(source, target)` pair names.
//!
//! Entry: two resolved `HirType`s. Exit: the kind codegen emits an
//! instruction for, a typed refusal for a pair that can never convert, or
//! `None` for a shape this does not classify — [`super::type_ops`] turns
//! each into a node or a diagnostic. Nothing here lowers, reads the
//! expression, or touches the error list: a classification asked twice
//! gives the same answer, which is what lets the lowering ask it before
//! deciding what to build.

use std::cmp::Ordering;

use axle_hir::HirTypeDef;
use axle_hir::{CastKind, HirType};

use crate::hir_builder::ctx::LowerCtx;

pub(super) enum UserCastVerdict {
    Accept(CastKind),
    Reject(UserCastReject),
}

pub(super) enum UserCastReject {
    /// A cast sound only at runtime with a covering `is` proof: a class
    /// downcast (`Parent as Child`) or a trait capability query
    /// (`dyn Mob as Flies`). A proven source already reads as the target
    /// (smart-cast), so the cast classifies as identity there — a
    /// `Downcast` reaching this point is therefore always unproven.
    Downcast,
    /// Two classes with no ancestor relationship — the cast can never
    /// succeed at runtime, so reject statically.
    Unrelated,
}

/// User↔User cast classification. Covers both the class `base` chain
/// (`dog as Animal`) and cross-trait / trait-object capability queries
/// (`mob as Flies`, where `mob : dyn Mob`). Peels pointer / arena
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
///   (`dyn Mob as Flies`): both require a covering `is` proof, which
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
    let from_trait = is_trait_type(ctx, from_id);
    let to_trait = is_trait_type(ctx, to_id);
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
    // query (`dyn Mob as Flies`) accepted only once a covering `is` has
    // proven it (the `is`-narrowing then makes this the identity case).
    Some(UserCastVerdict::Reject(UserCastReject::Downcast))
}

/// `true` when `id` names a `trait` type def. Bounds-safe: an
/// out-of-range id (malformed / minimal program) degrades to `false`
/// rather than panicking.
fn is_trait_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Trait { .. })
    )
}

/// Decide which [`CastKind`] lowers `from → to`, or `None` if the
/// pair isn't a supported cast. Only genuine reinterpret candidates
/// (same-shape identity, pointer ↔ pointer) get `Reinterpret`;
/// everything else yields `None` so the caller can diagnose.
pub(super) fn classify_cast(from: &HirType, to: &HirType) -> Option<CastKind> {
    use HirType::*;
    // Exact match is a no-op reinterpret — keeps `x as T` a trivial
    // pass-through when `x: T`.
    if from == to {
        return Some(CastKind::Reinterpret);
    }
    // Integer → integer, derived from the two widths rather than enumerated.
    // Eight integer types make fifty-six ordered pairs, and a table of that
    // size is not read, it is trusted — a missing pair reads to the user as
    // "cannot cast u32 to u64", which is not a rule anyone could have meant.
    //
    // Equal widths differing only in signedness are a `Reinterpret`: the bits
    // do not move, only the reading of them does, which is precisely what the
    // user wrote the cast to say.
    if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
        return Some(match f.bits().cmp(&t.bits()) {
            Ordering::Less => CastKind::IntWidening,
            Ordering::Greater => CastKind::IntTruncation,
            Ordering::Equal => CastKind::Reinterpret,
        });
    }
    let kind = match (from, to) {
        // int→float is accepted for every pair, including the lossy ones
        // (`i64 → f32` / `i64 → f64` / `i32 → f32` lose precision past the
        // mantissa). This is tolerated by design — the conversion is total
        // and never traps (unlike float→int, whose out-of-range / rounding
        // is undefined and so must be named by the user). C accepts the
        // same implicit widening; naming it would be noise.
        // Every integer to every float, and back — the instruction each
        // direction needs (`sitofp`/`uitofp`, `fptosi`/`fptoui`) is chosen
        // from the `signedness` stamp, not from the pair named here.
        _ if from.is_integer() && to.is_float() => CastKind::IntToFloat,
        _ if from.is_float() && to.is_integer() => CastKind::FloatToInt,
        (F32, F64) => CastKind::FloatWidening,
        (F64, F32) => CastKind::FloatTruncation,
        // A dynamic array decays to the raw user-data pointer of its
        // heap buffer — the FFI seam, handed to a C binding under
        // `unsafe`. ONLY `array → ptr`: never `array → array` (which
        // would reinterpret the element type and defeat the bounds
        // check) nor `array → i64` (which would fabricate an address),
        // because `is_reinterpretable_ptr` deliberately excludes arrays.
        // The `to`-is-`ptr` shape means the `unsafe`-cast gate in
        // `cast()` always fires on it.
        _ if from.is_dynamic_array() && matches!(to, HirType::Ptr(_)) => CastKind::Reinterpret,
        // Pointer ↔ pointer is still a Reinterpret — the user is
        // explicitly saying "treat this address as a different
        // pointee type". User↔User shapes have already been classified
        // via the hierarchy-aware path in `cast()`.
        _ if is_reinterpretable_ptr(from) && is_reinterpretable_ptr(to) => CastKind::Reinterpret,
        // Pointer ↔ i64 — needed by user `unsafe` code that does
        // explicit pointer arithmetic (`(p as i64 + i * 4) as ptr<T>`).
        // Codegen lowers via LLVM `ptrtoint` / `inttoptr`. Only `i64`
        // is accepted as the integer side so a portable pointer width
        // is the only knob — `i32 as ptr` would silently truncate on
        // a 64-bit host.
        _ if is_reinterpretable_ptr(from) && matches!(to, I64) => CastKind::Reinterpret,
        _ if matches!(from, I64) && is_reinterpretable_ptr(to) => CastKind::Reinterpret,
        _ => return None,
    };
    Some(kind)
}

/// Cast-side superset of [`HirType::is_pointer_like`] — adds
/// `Nullable<T>` because a nullable carries a raw pointer payload and
/// can therefore be reinterpreted to any other pointer-shaped type
/// at the LLVM level. The canonical predicate on `HirType` excludes
/// `Nullable` (it's a value-level option, not a memory wrapper).
///
/// Dynamic arrays are deliberately NOT included: a `T[]` carries a
/// `[capacity|length]` header, so reinterpreting it to another array
/// (`i8[] as i32[]`) or to `i64` would silently defeat the bounds
/// check — a memory-safety hole. The only legitimate `array → raw`
/// decay is the FFI seam, taken as an explicit `unsafe`-gated cast on
/// the malloc result, which is already typed `HeapOwned<T>` (a member
/// of `is_pointer_like`), so it never needs the array form.
fn is_reinterpretable_ptr(ty: &HirType) -> bool {
    ty.is_pointer_like() || matches!(ty, HirType::Nullable(_) | HirType::Ptr(_))
}

/// `true` when `id` names an `enum` type def.
///
/// `TypeId.0` is the index into `types` (the program upholds the
/// `id == index` invariant), so this is an O(1) bounded lookup; a
/// `.get` keeps it panic-safe — an out-of-range id degrades to
/// `false`, exactly like a miss.
pub(super) fn is_enum_type(ctx: &LowerCtx, id: axle_hir::TypeId) -> bool {
    matches!(
        ctx.program.types.get(id.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Enum { .. })
    )
}
