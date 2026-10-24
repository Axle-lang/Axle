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

    // Already diagnosed upstream.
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

    // User↔User is the caller's hierarchy walker; the bare test helper accepts any pair.
    if let (HirType::User(a), HirType::User(b)) = (from, to) {
        return class_base(*a, *b);
    }

    // A trait **application** names the contract's arguments, and a call types its
    // result from them: two applications are one type only when they agree or the
    // hierarchy relates the traits. A *bare* reference states no arguments, so it
    // reaches an applied slot only from a class value (below), never as another
    // trait reference, which would let the callee read a contract nothing bound.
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
        // A bare or super-trait slot reads the trait's own slots; a caller stating no arguments reads none.
        (HirType::TraitObject { trait_id, .. }, HirType::User(sup)) => {
            return class_base(*trait_id, *sup);
        }
        _ => {}
    }

    // Ternary, match-arm, element and comparison contexts stop here.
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

/// The wrapper flexibility of a pointer-peeling context: `HeapOwned<T>` and
/// `HeapShared<T>` interchange with a bare `T`, and a same-wrapper pair flows when
/// its inners do. `None` falls through.
fn pointer_wrapper_compatible(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: &dyn Fn(TypeId, TypeId) -> bool,
) -> Option<bool> {
    match (from, to) {
        // Into a **bare** class or trait slot the walker decides on the inner ids;
        // a same-wrapper target falls through, or `Cls*` into `HeapShared<Base>`
        // would be wrongly rejected.
        (HirType::HeapOwned(a), to @ HirType::User(_))
        | (HirType::HeapShared(a), to @ HirType::User(_))
            if a.peel_class_id().is_some() =>
        {
            Some(is_assignable_dyn(a, to, ctx, class_base))
        }
        // Ids only; whether the class bound *those* arguments is `is_assignable_in_program`'s question.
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
        // No `HeapOwned<T>` → `T[]` bridge: it would carry a headerless buffer into
        // a slot whose `Checked` index and `.length` read a `[ capacity | length ]` header.
        _ => None,
    }
}

/// `ty` with a class's owning layer taken off (`Cls*` reads as `Cls`); what a
/// `Future<T>` payload is compared under, since a class type argument is the
/// owning pointer in a stdlib signature and the bare class in an annotation. Nothing
/// else is peeled.
fn class_owning_layer_peeled(ty: &HirType) -> &HirType {
    match ty {
        HirType::HeapOwned(inner) if matches!(inner.as_ref(), HirType::User(_)) => inner.as_ref(),
        other => other,
    }
}

/// Array compatibility, `VariableInit` only: an `Array` initialises an `Array`
/// with an identical element and compatible extents, and a `HeapOwned<T>`
/// initialises one as the `T[count]` constructor's result.
///
/// **Init-only**: a `T[]` is a heap buffer whose `[ capacity | length ]` header a
/// `Checked` index reads; a static array has none, so reinterpreting one would
/// read a bogus length.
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
            // Identical element: a wider one has another GEP stride and would index out of bounds.
            Some(a == b && init_extents_compatible(*from_size, *to_size))
        }
        (HirType::HeapOwned(elem_from), HirType::Array { elem: elem_to, .. }) => Some(
            heap_buffer_fits_element(elem_from, elem_to, ctx, class_base),
        ),
        _ => None,
    }
}

/// Whether a heap buffer of `from` elements can sit under a slot of `to`. A
/// numeric buffer keeps its build stride, so numeric elements must be identical;
/// the rest follow value assignability.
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
/// Two `Static` extents must agree: the value keeps its `[N x T]` while the slot
/// is sized by the annotation, and LLVM cannot store through a differing type.
///
/// `Static → Dynamic` is the interchange this context exists for (the buffer gains
/// the `[capacity | length]` header). The reverse is a pointer meeting inline
/// storage and arrives only from a **place**, since `promote_array_size` widens a
/// declared `T[N]` binding first.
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
        // Testing the payload, not `T == U`, lets an `Io` reach an `Exception | null` slot.
        (other, HirType::Nullable(inner_to)) if !matches!(other, HirType::Nullable(_)) => {
            // The nullable wrap retypes without widening: only the identical numeric type flows.
            if other.is_numeric() && inner_to.is_numeric() {
                return other == inner_to.as_ref();
            }
            // Both required: the **binding** rule (a tagged nullable holds the payload's
            // width) and the outer context's own (a match arm compares, so
            // `peels_pointers` stops there on purpose).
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
        // A `void` source is refused, or `let s : string = println();` reaches codegen
        // as a printf whose declaration disagrees with the call. Error recovery does
        // not need the absorb: `HirType::Error` absorbs above.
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
    // Implicit widening never crosses signedness, even `u32 → i64`: a rule that can
    // be relaxed later without breaking programs, where tightening could not.
    if let (Some(f), Some(t)) = (from.int_kind(), to.int_kind()) {
        if f.is_signed() != t.is_signed() {
            return false;
        }
    }
    // A float into an integer slot is lossy everywhere: the rounding must be named (`as`, `round`, …).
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
            // Only `f32 → f64` remains; identity pairs were settled above.
            matches!((from, to), (HirType::F32, HirType::F64))
        }
        AssignContext::CallArgument
        | AssignContext::Return
        | AssignContext::TernaryBranch
        | AssignContext::MatchArm => from.is_numeric() && to.is_numeric(),
    }
}

/// Whether every value of the integer type `from` is representable **exactly**
/// in the float type `to`, so the widening may be implicit.
///
/// The criterion is the significand (24 bits for `f32`, 53 for `f64`): an exact
/// conversion leaves no rounding to have meant; a wider integer waits for an `as`.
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
