//! Per-shape assignability rules — pointer-wrapper peel, array element flow,
//! nullable absorption, unit policy, numeric width ordering.
//!
//! [`is_assignable_dyn`] is the entry point, called from
//! [`super::is_assignable_checked`] and recursively from the pointer- and
//! array-compatibility helpers. The recursion goes through a `&dyn Fn` shim so
//! it does not monomorphise through infinitely-nested generic arguments.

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

    // A sema diagnostic already fired upstream; cascading would only restate it.
    if matches!(from, HirType::Error) || matches!(to, HirType::Error) {
        return true;
    }

    if nullable_absorbs(from, to, ctx, class_base) {
        return true;
    }

    if let Some(verdict) = unit_verdict(from, to, ctx) {
        return verdict;
    }

    if numeric_assignable(from, to, ctx) {
        return true;
    }

    // User↔User is the caller's hierarchy walker: production sites plug in
    // `ctx.is_assignable_in`, the bare `is_assignable` test helper (no plumbing)
    // degrades to "accept any User↔User pair".
    if let (HirType::User(a), HirType::User(b)) = (from, to) {
        return class_base(*a, *b);
    }

    // A trait **application** names the contract's arguments, and a call
    // through the value types its result from them: two applications are one
    // type only when they agree on both, or when the hierarchy relates the
    // traits. A *bare* reference is a view of the trait that states no
    // arguments, so it reaches an applied slot only from a class value (below)
    // — never as another trait reference, which would let the callee read a
    // contract nothing bound.
    match (from, to) {
        (
            HirType::TraitObject {
                trait_id: sub,
                args: sub_args,
            },
            HirType::TraitObject {
                trait_id: sup,
                args: sup_args,
            },
        ) => {
            return if sub == sup {
                sub_args == sup_args
            } else {
                class_base(*sub, *sup)
            };
        }
        // Into a bare or super-trait slot: the contract's own slots are the
        // trait's, and a caller that cannot state its arguments reads none.
        (HirType::TraitObject { trait_id, .. }, HirType::User(sup)) => {
            return class_base(*trait_id, *sup);
        }
        _ => {}
    }

    // The rest peels pointer wrappers; Ternary / MatchArm / ArrayElement /
    // Comparison stop here.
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

/// The wrapper flexibility a pointer-peeling context allows: `HeapOwned<T>` and
/// `HeapShared<T>` interchange with a bare `T` either way, and a pair of the same
/// wrapper flows when their inners do. `None` falls through to the later rules.
fn pointer_wrapper_compatible(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> Option<bool> {
    match (from, to) {
        // `HeapOwned<Cls>` / `HeapShared<Cls>` into a **bare** class- or
        // trait-typed slot: the hierarchy walker decides on the inner ids. The
        // target is restricted to a bare `User`, so a same-wrapper target falls
        // through to the arms below — matching the whole wrapper here would
        // wrongly reject a `Cls*` into a `HeapShared<Base>`.
        (HirType::HeapOwned(a), to @ HirType::User(_))
        | (HirType::HeapShared(a), to @ HirType::User(_))
            if a.peel_class_id().is_some() =>
        {
            Some(is_assignable_dyn(a, to, ctx, class_base))
        }
        // A class value into a trait application: the walker decides on ids
        // only. Whether the class bound *those* arguments is asked by
        // `is_assignable_in_program`, which reads the clause these rules
        // cannot reach.
        (HirType::HeapOwned(a), HirType::TraitObject { trait_id, .. })
        | (HirType::HeapShared(a), HirType::TraitObject { trait_id, .. }) => Some(
            a.peel_class_id()
                .is_some_and(|id| class_base(id, *trait_id)),
        ),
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
        // No `HeapOwned<T>` → `T[]` bridge, for any `T`. What it would carry is
        // the population it is not meant for — a headerless `i8[N](v)`
        // constructor result, or the `&x` address of one byte — into a slot
        // whose `Checked` index and `.length` read a `[ capacity | length ]`
        // header those do not have.
        _ => None,
    }
}

/// `ty` with the owning layer a class name resolves to taken off — `Cls*` reads
/// as `Cls` — and any other type as itself. What a `Future<T>` payload is
/// compared under: a class written as a type argument resolves to its owning
/// pointer in a stdlib signature and to the bare class in a program's
/// annotation, and the two name one value. Nothing else is peeled, the payload
/// being what `await` hands back.
fn class_owning_layer_peeled(ty: &HirType) -> &HirType {
    match ty {
        HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)) => inner.as_ref(),
        other => other,
    }
}

/// Array compatibility, `VariableInit` only: an `Array` initialises an `Array`
/// when the element is identical and the extents are compatible, and a
/// `HeapOwned<T>` initialises one as the heap-backed `T[count]` constructor's
/// result.
///
/// Deliberately **init-only**. A `T[]` value is a heap buffer whose
/// `[ capacity | length ]` header (`ptr - 8`) a `Checked` index reads to
/// bounds-guard the access; a static array carries no such header, so
/// reinterpreting one as `T[]` would read a bogus length.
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
            // The element must be identical: an array is shared by pointer, so a
            // wider element has a different GEP stride and indexing the slot
            // would read out of bounds. The extent is held to the same standard
            // one level up.
            Some(a == b && init_extents_compatible(*from_size, *to_size))
        }
        (HirType::HeapOwned(elem_from), HirType::Array { elem: elem_to, .. }) => Some(
            heap_buffer_fits_element(elem_from, elem_to, ctx, class_base),
        ),
        _ => None,
    }
}

/// Whether a heap-backed buffer of `from` elements can sit under a slot of `to`
/// elements. A numeric buffer keeps the stride it was built with, so an `i32`
/// buffer under an `i64[N]` slot would be indexed at the wrong width: numeric
/// elements must be identical, the rest follow value assignability.
fn heap_buffer_fits_element(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> bool {
    if from.is_numeric() {
        from == to
    } else {
        is_assignable_dyn(from, to, ctx, class_base)
    }
}

/// Whether a value of extent `from` may initialise a slot declared `to`.
///
/// Two `Static` extents must agree — the value keeps its `[N x T]` while the
/// slot is sized by the annotation, and a store whose type differs from its
/// address's is not expressible in LLVM.
///
/// `Static → Dynamic` is the interchange this context exists for: the buffer
/// gains the `[capacity | length]` header a `T[]` value is. The reverse is a
/// pointer meeting inline storage, and it reached here only from a **place** —
/// `promote_array_size` widens a declared `T[N]` binding first, so a binding
/// never presents the pair.
fn init_extents_compatible(from: ArraySize, to: ArraySize) -> bool {
    match (from, to) {
        (ArraySize::Static(from), ArraySize::Static(to)) => from == to,
        (ArraySize::Static(_), ArraySize::Dynamic) => true,
        (ArraySize::Dynamic, ArraySize::Static(_)) => false,
        (ArraySize::Dynamic, ArraySize::Dynamic) => true,
    }
}

/// The nullable-flow rules. Three shapes are accepted; everything else falls
/// through and is most likely rejected.
///
/// 1. **Identity** — same `Nullable<T>` on both sides.
/// 2. **Null literal** — `Nullable<Unit>` into any `Nullable<T>`, in every
///    context. Into a non-nullable slot it stays refused: `null` is a type.
/// 3. **Source widening** — a non-null `T` into `Nullable<U>` when `T` reaches
///    the payload `U`. The reverse direction (`Nullable<U>` → `U`) is
///    deliberately refused, which would strip the null guard.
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
        (HirType::Nullable(inner_from), HirType::Nullable(_))
            if matches!(inner_from.as_ref(), HirType::Unit) =>
        {
            true
        }
        (HirType::Nullable(a), HirType::Nullable(b)) if a == b => true,
        // The recursion tests the payload rather than asking `T == U`, so an
        // `Io` reaches an `Exception | null` slot through the class hierarchy —
        // the shape a `cause` field and a base-typed handler parameter are.
        (other, HirType::Nullable(inner_to)) if !matches!(other, HirType::Nullable(_)) => {
            // A numeric payload is stored as it is: the nullable wrap retypes the
            // value without widening it, so `i32` into `i64 | null` would insert a
            // narrow value into a wide field. Only the identical type flows.
            if other.is_numeric() && inner_to.is_numeric() {
                return other == inner_to.as_ref();
            }
            // Two rules, both required. The **binding** one: a tagged nullable
            // holds its value at the payload's width, so an `i64` argument does
            // not reach an `i32 | null` parameter. The outer context's own: a
            // match arm compares rather than stores, and `peels_pointers` stops
            // there on purpose.
            is_assignable_dyn(other, inner_to, AssignContext::VariableInit, class_base)
                && is_assignable_dyn(other, inner_to, ctx, class_base)
        }
        _ => false,
    }
}

/// Per-context Unit policy: `Some(true)` accepts, `Some(false)` rejects, `None`
/// continues with the regular rules.
fn unit_verdict(from: &HirType, to: &HirType, ctx: AssignContext) -> Option<bool> {
    use HirType::Unit;
    match (ctx, from, to) {
        // A `void` source is refused, mirroring the `Return` arm below: without
        // it a `Unit` source was absorbed by any slot at all, and
        // `let s : string = println();` reached codegen as a printf whose
        // declaration disagreed with the call. Error recovery does not need it —
        // `HirType::Error` absorbs unconditionally above, `Unit → Unit` is the
        // `from == to` fast path.
        (AssignContext::VariableInit, Unit, _) => Some(false),

        (AssignContext::CallArgument | AssignContext::MatchArm, Unit, _) => Some(true),
        (AssignContext::CallArgument | AssignContext::MatchArm, _, Unit) => Some(true),

        // Return: a `Unit` source absorbs (already errored), a `Unit` target
        // rejects, so `return 42;` in a void fn is diagnosed.
        (AssignContext::Return, Unit, _) => Some(true),
        (AssignContext::Return, _, Unit) => Some(false),

        // Each ternary branch must be real.
        _ => None,
    }
}

fn numeric_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
    // Implicit numeric widening never crosses signedness, in any context — not
    // even `u32 → i64`, which loses no value. One rule worth more than the
    // largest sound set: it can be relaxed later without breaking a program,
    // where tightening it later would. `u32 → i32` keeps every bit and changes
    // what four billion means.
    if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
        if f.is_signed() != t.is_signed() {
            return false;
        }
    }
    // A float into an integer slot is lossy in every context: the rounding has
    // to be named, and `as` (truncating, saturating) or the `round` /
    // `floorToInt` / … family is where it is.
    if from.is_float() && to.is_integer() {
        return false;
    }
    match ctx {
        AssignContext::VariableInit => {
            if from.is_integer() && to.is_integer() {
                return numeric_rank(from).unwrap_or(0) <= numeric_rank(to).unwrap_or(u8::MAX);
            }
            if from.is_integer() {
                return int_fits_float_exactly(from, to);
            }
            // Only the widening `f32 → f64` remains: the `from == to`
            // short-circuit above settles the identity pairs before here.
            matches!((from, to), (HirType::F32, HirType::F64))
        }
        _ => from.is_numeric() && to.is_numeric(),
    }
}

/// Whether every value of the integer type `from` is representable **exactly**
/// in the float type `to`, so the widening may be implicit.
///
/// The criterion is the significand: 24 bits for an `f32`, 53 for an `f64`. An
/// exact conversion leaves no rounding for the site to have meant, which is why
/// it needs no diagnostic; a wider integer is lossy and waits for an `as`.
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
