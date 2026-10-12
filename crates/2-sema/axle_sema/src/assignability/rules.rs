//! Per-shape assignability rule dispatchers — pointer-wrapper peel,
//! array element flow, nullable absorption, unit policy, numeric
//! width ordering.
//!
//! All helpers here are crate-private; the entry point
//! [`is_assignable_dyn`] is called from
//! [`super::is_assignable_checked`] and recursively from the
//! pointer- / array-compatibility helpers (via a `&dyn Fn`-typed
//! closure shim so the recursion doesn't monomorphise through
//! infinitely-nested generic arguments).

use axle_common::IntBits;
use axle_hir::{ArraySize, HirType, TypeId};

use super::{numeric_rank, AssignContext};

pub(super) fn is_assignable_dyn(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> bool {
    if from == to {
        return true;
    }

    // Error absorbs unconditionally in every context — a sema
    // diagnostic already fired upstream, no point cascading.
    if matches!(from, HirType::Error) || matches!(to, HirType::Error) {
        return true;
    }

    // Nullable absorption: `null` (typed `Nullable(Unit)` in HIR) flows only into
    // a `Nullable<T>` slot, and a `Nullable<T>` value only into another
    // `Nullable<T>`. A `null → non-nullable` coercion would contradict the
    // language's non-null-by-default invariant.
    if nullable_absorbs(from, to, ctx, class_base) {
        return true;
    }

    // Unit absorption semantics differ per context.
    if let Some(verdict) = unit_verdict(from, to, ctx) {
        return verdict;
    }

    // Numeric rules: `VariableInit` wants strict width ordering;
    // every other context accepts any numeric↔numeric pair (codegen
    // widening will reconcile the representation).
    if numeric_assignable(from, to, ctx) {
        return true;
    }

    // User↔User: the caller-supplied hierarchy walker decides `from` is a subclass
    // of `to`, or the bare `is_assignable` test helper (no plumbing) degrades to
    // "accept any User↔User pair". Production sites all go through
    // `ctx.is_assignable_in`, which plugs in the walker.
    if let (HirType::User(a), HirType::User(b)) = (from, to) {
        return class_base(*a, *b);
    }

    // Remaining rules only apply to contexts that peel pointer
    // wrappers. Ternary / MatchArm / ArrayElement / Comparison stop
    // here.
    if !peels_pointers(ctx) {
        return false;
    }

    if let Some(verdict) = pointer_wrapper_compatible(from, to, ctx, class_base) {
        return verdict;
    }
    if let (HirType::Future(a), HirType::Future(b)) = (from, to) {
        return class_owning_layer_peeled(a) == class_owning_layer_peeled(b);
    }
    if let Some(verdict) = array_compatible_for_init(from, to, ctx, class_base) {
        return verdict;
    }

    false
}

/// Pointer-wrapper flexibility for contexts that peel pointers
/// (variable init, return type, call argument). Accepts:
///
/// - `HeapOwned<T>` ↔ `T` either direction (the pointer carries
///   the same logical value).
/// - `HeapShared<T>` ↔ `T` either direction (refcount transparent
///   to assignability).
/// - Pairs of same-wrapper types (`HeapOwned`/`HeapOwned`,
///   `HeapShared`/`HeapShared`, `Borrow`/`Borrow`) when the
///   inner types are assignable.
///
/// Returns `Some(true/false)` when the rule fires, `None` to fall
/// through to subsequent checks.
fn pointer_wrapper_compatible(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> Option<bool> {
    match (from, to) {
        // `HeapOwned<Cls>` / `HeapShared<Cls>` into a **bare** class- or
        // trait-typed slot `User(_)`: defer to the hierarchy walker on the inner
        // ids, so a class pointer flows into a base- or trait-typed slot. The
        // target is restricted to a bare `User`, so a same-wrapper target falls
        // through to the arms below — matching the whole wrapper here would
        // wrongly reject a `Cls*` into a `HeapShared<Base>`.
        (HirType::HeapOwned(a), to @ HirType::User(_))
        | (HirType::HeapShared(a), to @ HirType::User(_))
            if a.peel_class_id().is_some() =>
        {
            Some(is_assignable_dyn(a, to, ctx, class_base))
        }
        (HirType::HeapOwned(a), b) if a.as_ref() == b => Some(true),
        (a, HirType::HeapOwned(b)) if a == b.as_ref() => Some(true),
        (HirType::HeapShared(a), b) if a.as_ref() == b => Some(true),
        (a, HirType::HeapShared(b)) if a == b.as_ref() => Some(true),
        (HirType::HeapOwned(a), HirType::HeapOwned(b)) => {
            Some(is_assignable_dyn(a, b, ctx, class_base))
        }
        (HirType::HeapShared(a), HirType::HeapShared(b)) => {
            Some(is_assignable_dyn(a, b, ctx, class_base))
        }
        (HirType::Borrow(a), HirType::Borrow(b)) => Some(is_assignable_dyn(a, b, ctx, class_base)),
        // No `HeapOwned<T>` → `T[]` bridge, for any `T` including `i8`. A
        // `malloc<T>(n)` buffer *is* a `T[]`, so the byte case reaches an `i8[]`
        // parameter by identity and needs no exception. What a bridge would
        // carry is the population it is not meant for — a headerless
        // `i8[N](v)` constructor result, or the `&x` address of one byte — into
        // a slot whose `Checked` index and `.length` read a
        // `[ capacity | length ]` header those do not have.
        _ => None,
    }
}

/// `ty` with the owning layer a class name resolves to taken off — `Cls*`
/// reads as `Cls` — and any other type as itself.
///
/// What a `Future<T>` payload is compared under. A class written as a type
/// argument resolves to its owning pointer in a stdlib signature and to the
/// bare class in a program's annotation, and the two name one value: the
/// `Future<Socket>` `acceptAsync` declares is the `Future<Socket>` a binding
/// writes. Nothing else is peeled, the payload being what `await` hands back:
/// a widened payload would hand back a value of another width, and a subclass
/// one a value the future's producer never promised.
fn class_owning_layer_peeled(ty: &HirType) -> &HirType {
    match ty {
        HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)) => inner.as_ref(),
        other => other,
    }
}

/// Array compatibility, only in `VariableInit` context. Two
/// shapes:
///
/// - `Array{a, from}` → `Array{b, to}` flows when `a` is identical to
///   `b` and `from` may initialise `to`: a `Dynamic` on either side
///   interchanges freely, two `Static` extents must match.
/// - `HeapOwned<T>` → `Array{elem, _}` for the heap-backed array
///   constructor `T[count]` / `T[count](value)` whose result type
///   is `HeapOwned<T>`. Lets `let arr : T[N] = T[N]` promote the
///   local to the heap form.
///
/// It is deliberately **init-only**: a static array cannot flow into a
/// `T[]` argument / return slot. A `T[]` value is a heap buffer whose
/// `[ capacity | length ]` header (`ptr - 8`) a `Checked` index reads
/// to bounds-guard the access (see `hir_codegen::mem::index::gep`); a
/// static array carries no such header, so reinterpreting one as `T[]`
/// would read a bogus length. Passing an array across a call requires a
/// real heap dynamic array, not a headerless inline one.
fn array_compatible_for_init(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> Option<bool> {
    if !matches!(ctx, AssignContext::VariableInit) {
        return None;
    }
    match (from, to) {
        (
            HirType::Array {
                elem: a,
                size: from_size,
            },
            HirType::Array {
                elem: b,
                size: to_size,
            },
        ) => {
            // The element must be identical. An array is shared by
            // pointer, so no element widening is representable: a wider
            // element has a different GEP stride and indexing the slot
            // would read out of bounds (the same hazard the byte-buffer
            // rule guards against). The extent is held to the same
            // standard one level up: `init_extents_compatible`.
            Some(a == b && init_extents_compatible(*from_size, *to_size))
        }
        (HirType::HeapOwned(elem_from), HirType::Array { elem: elem_to, .. }) => {
            Some(is_assignable_dyn(elem_from, elem_to, ctx, class_base))
        }
        _ => None,
    }
}

/// Whether a value of extent `from` may initialise a slot declared `to`.
///
/// A `Dynamic` on either side is the interchange this context exists for: a
/// `T[]` slot holds a heap buffer's `[ capacity | length ]` header, a `T[N]`
/// value is inline storage, and either may become the local. Two `Static`
/// extents must agree instead, because the slot is sized by the annotation
/// while the value keeps its own `[N x T]`: initialising a `T[N]` slot from a
/// `T[M]` value with `M != N` leaves the store's type differing from the
/// address's, which no LLVM store can express.
fn init_extents_compatible(from: ArraySize, to: ArraySize) -> bool {
    match (from, to) {
        (ArraySize::Static(from), ArraySize::Static(to)) => from == to,
        (ArraySize::Static(_), ArraySize::Dynamic) => true,
        (ArraySize::Dynamic, ArraySize::Static(_)) => true,
        (ArraySize::Dynamic, ArraySize::Dynamic) => true,
    }
}

/// Nullable-flow rules — the strict policy. Three shapes are
/// accepted; everything else falls through to the rest of the
/// assignability cascade and is most likely rejected.
///
/// 1. **Identity** — `Nullable<T>` ↔ `Nullable<T>` flows in any
///    storage / comparison context. Exact identity alone: the early
///    `from == to` guard already covers the case both sides name the
///    same `Nullable`, and a payload difference (`Nullable<Io>` into
///    `Exception | null`) is refused here.
///
/// 2. **Null literal** — `Nullable<Unit>` (the AST `null` literal)
///    flows into any `Nullable<T>` slot in storage / comparison /
///    match-arm / call-arg contexts. This is what makes `let p :
///    Box | null = null;`, `return null;` from `T | null`, and
///    `q == null` typecheck. Flowing into a non-`Nullable<_>`
///    slot is still rejected — `null` is a distinct type.
///
/// 3. **Source widening** — a non-null `T` flows into `Nullable<U>`
///    when `T` reaches `U` under the ordinary rules, judged in the
///    **storage** context: a tagged nullable holds its value at the
///    payload's width, so a loose-numeric pairing (an `i64` argument
///    into an `i32 | null` parameter) would reach codegen a value the
///    slot cannot hold. A match arm is a comparison context, and
///    `peels_pointers` stops there by design — a wrapped payload
///    reaches the slot only where a value is stored. The test
///    **recurses** on the payload rather than asking `T == U`:
///    `Exception | null`'s payload is `Exception`, and an `Io` reaches
///    it only through the class-hierarchy arm — an equality test would
///    refuse every subclass, which is the shape a nullable target
///    exists for (a
///    `cause` field, a handler's base-typed parameter). Lets
///    `let q : Box | null = new Box();`, `return new Io();` from
///    `Exception | null`, and `q == nonNullValue` typecheck without a
///    manual `as Box?`. The reverse direction (`Nullable<U>` → `U`) is
///    intentionally **not** accepted — that would silently strip the
///    null guard.
fn nullable_absorbs(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> bool {
    let storage = matches!(
        ctx,
        AssignContext::VariableInit
            | AssignContext::Return
            | AssignContext::CallArgument
            | AssignContext::MatchArm
    );
    if !storage {
        return false;
    }
    match (from, to) {
        // Null literal flows into any nullable slot — same shape
        // whether the slot's inner type is a class, a primitive, or
        // a pointer wrapper.
        (HirType::Nullable(inner_from), HirType::Nullable(_))
            if matches!(inner_from.as_ref(), HirType::Unit) =>
        {
            true
        }
        // Same-shape Nullable on both sides.
        (HirType::Nullable(a), HirType::Nullable(b)) if a == b => true,
        // `T → Nullable<U>` widening: `T` must reach the payload `U` under
        // the ordinary rules (item 3 of the doc). Do NOT widen the reverse
        // direction (`Nullable<U> → U`), which would lose the null guard.
        //
        // The recursion carries `ctx` through, so this branch inherits the
        // pointer-peeling gate below: it fires where a value is **stored**
        // into the slot. The two branches above do not peek inside, so a
        // `null` or an identical payload still flows in a comparison context
        // — a match arm is one, and `peels_pointers` stops there on purpose.
        (other, HirType::Nullable(inner_to)) if !matches!(other, HirType::Nullable(_)) => {
            // The payload is a **storage** position whatever the outer
            // context is: a tagged nullable holds its value at the payload's
            // width, so a loose-numeric pairing — an `i64` argument into an
            // `i32 | null` parameter — hands codegen a value the slot cannot
            // hold. The binding rule is the strict one (same width, or a
            // widening), so the payload is judged there.
            is_assignable_dyn(other, inner_to, AssignContext::VariableInit, class_base)
        }
        _ => false,
    }
}

/// Dedicated per-context Unit policy. Returns `Some(true)` to accept,
/// `Some(false)` to reject, `None` to continue with the regular rules.
fn unit_verdict(from: &HirType, to: &HirType, ctx: AssignContext) -> Option<bool> {
    use HirType::Unit;
    match (ctx, from, to) {
        // VariableInit: a `void` source is refused, the mirror of the `Return`
        // rule below. `let n : i32 = println("x");` built, and
        // `let s : string = println();` escaped into a codegen internal error
        // (`axle_printf_s already declared as "i32 (ptr, i8)"`) — because a
        // `Unit` *source* was absorbed by any slot at all. Error recovery does
        // not need it: `HirType::Error` has its own unconditional absorption
        // above, and `Unit → Unit` is settled by the `from == to` fast path.
        (AssignContext::VariableInit, Unit, _) => Some(false),

        // CallArgument / MatchArm: Unit both directions absorbs.
        (AssignContext::CallArgument | AssignContext::MatchArm, Unit, _) => Some(true),
        (AssignContext::CallArgument | AssignContext::MatchArm, _, Unit) => Some(true),

        // Return: Unit-source absorbs (already errored), Unit-target
        // rejects concrete values so void fns with `return 42;` get
        // diagnosed.
        (AssignContext::Return, Unit, _) => Some(true),
        (AssignContext::Return, _, Unit) => Some(false),

        // Ternary: no Unit absorb — each branch must be real.
        _ => None,
    }
}

fn numeric_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
    // Implicit numeric widening never crosses signedness, in any context —
    // not even `u32 → i64`, which loses no value. One rule, stated in one
    // sentence, is worth more here than the largest sound set: it can be
    // relaxed later without breaking a program, where tightening it later
    // would. And the pairs it would have to carve out are the ones that read
    // as safe and are not: `u32 → i32` keeps every bit and changes what four
    // billion means.
    if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
        if f.is_signed() != t.is_signed() {
            return false;
        }
    }
    // A float flowing into an integer slot is a lossy conversion in EVERY
    // context: the rounding has to be named. `as` names it (truncation toward
    // zero, saturating), and `Math::round` / `floorToInt` / `…` name the other
    // three — so the implicit path refuses the pair everywhere, and
    // `g(3.9)` / `return 3.9;` into an `i32` cannot silently truncate where
    // `3.9 as i32` had to be written out.
    if from.is_float() && to.is_integer() {
        return false;
    }
    match ctx {
        AssignContext::VariableInit => {
            if from.is_integer() && to.is_integer() {
                return numeric_rank(from).unwrap_or(0) <= numeric_rank(to).unwrap_or(u8::MAX);
            }
            // An integer into a float slot, when the widening is exact — the
            // rule the loose contexts below apply to every numeric pair. See
            // [`int_fits_float_exactly`] for why only an exact one qualifies.
            if from.is_integer() {
                return int_fits_float_exactly(from, to);
            }
            // Only the widening `f32 → f64` remains: `is_assignable_dyn`
            // short-circuits on `from == to` before reaching here, so the
            // identity `f32 → f32` / `f64 → f64` pairs are unreachable.
            matches!((from, to), (HirType::F32, HirType::F64))
        }
        _ => from.is_numeric() && to.is_numeric(),
    }
}

/// Whether every value of the integer type `from` is representable **exactly**
/// in the float type `to`, so the widening may be implicit.
///
/// The criterion is the significand: an `f32` holds 24 bits of it (23 stored
/// plus the implicit leading one) and an `f64` holds 53, so a 32-bit integer is
/// exact in `f64` and not in `f32`. Exactness is the whole reason this
/// conversion needs no diagnostic and no `as`: nothing at the site can read a
/// rounding that did not happen. An integer too wide for the significand is a
/// *lossy* conversion — `as` is where the author says they know.
///
/// Signedness does not enter it: the test is on the bit width an integer type
/// occupies, so `i32` and `u32` answer alike. That is the one place in this
/// module where a signedness difference is genuinely irrelevant — every value
/// of either fits the same 53 bits, and codegen reads the reading off the
/// source type the coercion is handed.
fn int_fits_float_exactly(from: &HirType, to: &HirType) -> bool {
    let Some(kind) = from.int_kind() else {
        return false;
    };
    let significand_bits = match to {
        HirType::F32 => 24,
        HirType::F64 => 53,
        _ => return false,
    };
    let width = match kind.width() {
        IntBits::B8 => 8,
        IntBits::B16 => 16,
        IntBits::B32 => 32,
        IntBits::B64 => 64,
    };
    width <= significand_bits
}

fn peels_pointers(ctx: AssignContext) -> bool {
    matches!(
        ctx,
        AssignContext::VariableInit | AssignContext::CallArgument | AssignContext::Return
    )
}
