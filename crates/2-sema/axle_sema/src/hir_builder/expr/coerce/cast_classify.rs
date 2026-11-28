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

use axle_hir::{CastKind, HirType, HirTypeDef};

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

/// Decide which [`CastKind`] lowers `from → to`, or `None` if the
/// pair isn't a supported cast. Only genuine reinterpret candidates
/// (same-shape identity, pointer ↔ pointer) get `Reinterpret`;
/// everything else yields `None` so the caller can diagnose.
pub(crate) fn classify_cast(from: &HirType, to: &HirType) -> Option<CastKind> {
    use HirType::*;
    // Exact match is a no-op reinterpret — keeps `x as T` a trivial
    // pass-through when `x: T`.
    if from == to {
        return Some(CastKind::Reinterpret);
    }
    // Integer → integer, derived from the two widths rather than enumerated: a
    // table of fifty-six ordered pairs is not read, it is trusted, and a missing
    // pair reads as "cannot cast u32 to u64", a rule nobody could have meant.
    // Equal widths differing only in signedness are a `Reinterpret` — the bits
    // do not move, only the reading, which is what the cast says.
    if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
        return Some(match f.bits().cmp(&t.bits()) {
            Ordering::Less => CastKind::IntWidening,
            Ordering::Greater => CastKind::IntTruncation,
            Ordering::Equal => CastKind::Reinterpret,
        });
    }
    if let Some(kind) = char_integer_cast(from, to) {
        return Some(kind);
    }
    let kind = match (from, to) {
        // int→float for every pair, lossy ones included: the conversion is total
        // and never traps, unlike float→int whose out-of-range is undefined and so
        // must be named by the user. The instruction each direction needs comes
        // from the `signedness` stamp, not the pair.
        _ if from.is_integer() && to.is_float() => CastKind::IntToFloat,
        _ if from.is_float() && to.is_integer() => CastKind::FloatToInt,
        (F32, F64) => CastKind::FloatWidening,
        (F64, F32) => CastKind::FloatTruncation,
        // A dynamic array decays to its heap buffer's user-data pointer, the FFI
        // seam under `unsafe`. ONLY `array → ptr`: `array → array` would reinterpret
        // the element type and defeat the bounds check, `array → i64` would
        // fabricate an address; `is_reinterpretable_ptr` excludes arrays.
        _ if from.is_dynamic_array() && matches!(to, HirType::Ptr(_)) => CastKind::Reinterpret,
        // Pointer ↔ pointer is still a Reinterpret — the user is
        // explicitly saying "treat this address as a different
        // pointee type". User↔User shapes have already been classified
        // via the hierarchy-aware path in `cast()`.
        _ if is_reinterpretable_ptr(from) && is_reinterpretable_ptr(to) => CastKind::Reinterpret,
        // Pointer ↔ i64, for `unsafe` pointer arithmetic
        // (`(p as i64 + i * 4) as ptr<T>`). Only `i64` is accepted as the
        // integer side: `i32 as ptr` would silently truncate on a 64-bit host.
        _ if is_reinterpretable_ptr(from) && matches!(to, I64) => CastKind::Reinterpret,
        _ if matches!(from, I64) && is_reinterpretable_ptr(to) => CastKind::Reinterpret,
        _ => return None,
    };
    Some(kind)
}

/// Width of a `char`: a Unicode codepoint held in 32 bits.
const CHAR_BITS: u32 = 32;

/// The cast between a `char` and an integer, read off the two widths like every
/// integer cast: a codepoint is a 32-bit unsigned number, so `'a' as i32` is the
/// same bits, `'a' as u8` keeps the low byte and `'a' as i64` extends it.
///
/// `as` forces the conversion and checks nothing, so `n as char` may name no
/// codepoint; `char.from(n)` is the spelling that refuses one.
fn char_integer_cast(from: &HirType, to: &HirType) -> Option<CastKind> {
    let ordering = match (from, to) {
        (HirType::Char, other) => CHAR_BITS.cmp(&other.int_kind()?.bits()),
        (other, HirType::Char) => other.int_kind()?.bits().cmp(&CHAR_BITS),
        _ => return None,
    };
    Some(match ordering {
        Ordering::Less => CastKind::IntWidening,
        Ordering::Greater => CastKind::IntTruncation,
        Ordering::Equal => CastKind::Reinterpret,
    })
}

/// Cast-side superset of [`HirType::is_pointer_like`] — adds
/// `Nullable<T>` when `T` is not a value primitive, because such a nullable
/// spends a null sentinel on its payload and is therefore the payload's own
/// representation. The canonical predicate on `HirType` excludes `Nullable`
/// (it's a value-level option, not a memory wrapper).
///
/// A `Nullable<value-primitive>` is **not** a pointer: it lowers to the tagged
/// `{ i1 present, T }` pair, so reinterpreting it as one would reach codegen as
/// a struct where a pointer is expected. A `Nullable<User(id)>` is undecidable
/// from the pair alone and stays on this path; [`nullable_value_cast`] refuses
/// the ones the program's type table says are tagged.
///
/// Dynamic arrays are deliberately NOT included: a `T[]` carries a
/// `[capacity|length]` header, so reinterpreting it to another array
/// (`i8[] as i32[]`) or to `i64` would silently defeat the bounds
/// check — a memory-safety hole. The only legitimate `array → raw`
/// decay is the FFI seam, taken as an explicit `unsafe`-gated cast on
/// the malloc result, which is already typed `HeapOwned<T>` (a member
/// of `is_pointer_like`), so it never needs the array form.
fn is_reinterpretable_ptr(ty: &HirType) -> bool {
    if matches!(ty, HirType::Ptr(_)) {
        return true;
    }
    if let HirType::Nullable(inner) = ty {
        return !inner.is_tagged_nullable_inner();
    }
    ty.is_pointer_like()
}

/// `true` when either side of a cast is a `T | null` laid out as the tagged
/// `{ i1 present, T }` pair — the payload is a scalar, a struct or an enum.
///
/// Such a nullable is an aggregate: no cast reinterprets it as the bare payload
/// or as an address, so the caller refuses the pair. The caller asks **before**
/// the user-pair classifier, whose identity arm would otherwise accept two
/// `User` ids under the tag and reinterpret the pair as the bare struct
/// (`Entry | null as Entry`). The representation rule is
/// [`axle_hir::nullable::is_tagged`], the same one codegen types the nullable
/// by; re-deciding it here would let the two disagree.
///
/// The type-only [`is_reinterpretable_ptr`] cannot answer it: a `User(id)` is a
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
    axle_hir::nullable::is_tagged(inner, &ctx.program.tagged_nullable_user_ids())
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
