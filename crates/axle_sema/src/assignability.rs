//! Canonical HIR type assignability.
//!
//! [`is_assignable`] is the single rule set every HIR builder call
//! site goes through — parameterised on [`AssignContext`] so e.g.
//! `return` semantics differ from `==` without duplicating the
//! walk. [`numeric_rank`] is shared with `arith_binary::check` so
//! widening and assignability agree on the rank table.
//!
//! ## Fast path
//!
//! The first check is always `from == to`. That covers >80 % of real
//! call sites — every HIR builder that already unified two operands
//! before calling us gets an O(1) yes.

use axle_hir::{HirType, HirTypeDef, TypeId};

/// Depth limit for walking the class `base` chain before bailing
/// on a cyclic / malformed HIR. 64 is an arbitrary-but-generous
/// cap — no real inheritance chain will reach it, but a poisoned
/// HIR won't spin forever either.
pub const MAX_INHERITANCE_DEPTH: usize = 64;

/// Is `sub` the same type as `sup`, or a (transitive) subclass of
/// it? Walks the `base` chain on `types[sub]`. Non-class user types
/// (struct / interface / enum / alias) accept only the identity
/// case. Bails after [`MAX_INHERITANCE_DEPTH`] on a cyclic chain.
///
/// Free-function form so both
/// [`LowerCtx::is_subclass_or_same`](crate::hir_builder::ctx::LowerCtx::is_subclass_or_same)
/// and the late `ReturnTypeChecker` (which holds only a
/// `&[(TypeId, HirTypeDef)]`) share one implementation.
pub fn walk_class_base(types: &[(TypeId, HirTypeDef)], sub: TypeId, sup: TypeId) -> bool {
    if sub == sup {
        return true;
    }
    let mut cur = sub;
    for _ in 0..MAX_INHERITANCE_DEPTH {
        // TypeId is the index into `types`, so a direct `[i].1` is
        // O(1) — no need for the linear `find` that would cost
        // O(N × D) on a chain of depth D.
        let Some(def) = types.get(cur.0 as usize).map(|(_, d)| d) else {
            return false;
        };
        match def {
            HirTypeDef::Class {
                base: Some(base), ..
            } => {
                if *base == sup {
                    return true;
                }
                cur = *base;
            }
            _ => return false,
        }
    }
    false
}

/// The language-level situation in which two types must line up.
///
/// Each variant picks the subset of rules the original helper used.
/// Reuse of a variant across call sites is intentional when those
/// sites had the same rule set (e.g. `MatchArm` / `ArrayElement` /
/// `Comparison` were identical helpers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignContext {
    /// `let x : T = init` — strict integer widening (source width
    /// must be ≤ target), f32 → f64 accepted, pointer wrappers peel,
    /// `Array<Static>` flows into `Array<Dynamic>` when elements are
    /// assignable, `Nullable` flows into any slot, `Unit`-as-source
    /// absorbs (already-errored guard). Matches former
    /// `stmt::var_decl::hir_assignable`.
    VariableInit,

    /// Function / method call argument. Loose numeric↔numeric,
    /// pointer-wrapper peel, User↔User, `Unit` absorbs both dirs.
    /// Matches former `expr::calls::hir_types_assignable`.
    CallArgument,

    /// `return e` where the function returns `T`. Loose numeric,
    /// pointer-wrapper peel, User↔User, `Nullable` both dirs,
    /// `Unit`-source absorbs but `Unit`-target rejects (so
    /// `fn f(): void { return 42; }` still diagnoses). Matches former
    /// `type_check::return_compatible`.
    Return,

    /// `cond ? a : b` — exact / both-numeric / User↔User only. No
    /// pointer peel, no `Unit` absorb. Matches former
    /// `expr::control::types_compatible`.
    TernaryBranch,

    /// `match e { p => body, … }` arm body unification, `[a, b, c]`
    /// element unification, and equality / ordering operand checks —
    /// these three helpers shared the same rules: exact /
    /// both-numeric / User↔User / `Unit` both dirs. Matches former
    /// `match_expr::arm_types_compatible`, `collections::elems_compatible`,
    /// `cmp_binary::cmp_compatible`.
    MatchArm,
}

/// `true` iff `from` can flow into a slot of type `to` under the
/// rules of `ctx`. The function never emits diagnostics — callers
/// own that decision.
///
/// On `User(a) ↔ User(b)` this conservative variant only accepts
/// identity (`a == b`). Production sema must call
/// [`LowerCtx::is_assignable_in`](crate::hir_builder::ctx::LowerCtx::is_assignable_in)
/// instead — it walks the class `base` chain via
/// [`is_assignable_with_class_base`] and accepts real
/// subclass relationships. Test fixtures with no class hierarchy in
/// scope can still call this directly.
pub fn is_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
    is_assignable_with_class_base(from, to, ctx, |sub, sup| sub == sup)
}

/// Same shape as [`is_assignable`] but lets the caller plug in a
/// hierarchy walker. `class_base(sub, sup)` must return `true` iff
/// `sub` is `sup` or a (transitive) subclass of `sup`. Non-class
/// user types should yield `sub == sup` — there's no chain to walk.
///
/// The `class_base` closure is only consulted on the `User ↔ User`
/// arm; every other rule is identical to [`is_assignable`].
pub fn is_assignable_with_class_base<F>(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: F,
) -> bool
where
    F: Fn(TypeId, TypeId) -> bool,
{
    // Funnel into the `&dyn Fn`-typed inner so recursive calls
    // through pointer-wrapper / array helpers don't keep stacking
    // `&` layers on the closure type — that path used to monomorphise
    // `is_assignable_with_class_base::<&&&&…&F>` and hit the recursion
    // limit. The dyn-trait shim erases the closure shape after one
    // hop, so all inner calls re-enter through the same instantiation.
    is_assignable_dyn(from, to, ctx, &class_base)
}

fn is_assignable_dyn(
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

    // Nullable absorption: `null` (typed `Nullable(Unit)` in HIR) only
    // flows into a `Nullable<T>` slot, and a `Nullable<T>` value only
    // flows back into another `Nullable<T>`. No more loose
    // `null → non-nullable` coercion — that contradicted the
    // language's non-null-by-default invariant.
    if nullable_absorbs(from, to, ctx) {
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

    // User↔User: either the caller-supplied hierarchy walker says
    // `from` is a subclass of `to`, or the caller didn't pass one
    // (bare `is_assignable`) and we accept anything — the looser
    // behaviour is only used in tests and in legacy call sites that
    // haven't been migrated to `ctx.is_assignable_in`.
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
        _ => None,
    }
}

/// Array compatibility, only in `VariableInit` context. Two
/// shapes:
///
/// - `Array{a, _}` → `Array{b, _}` flows when `a` is assignable
///   to `b` (Static and Dynamic sizes interchange freely on
///   init).
/// - `HeapOwned<T>` → `Array{elem, _}` for the heap-backed array
///   constructor `T[count]` / `T[count](value)` whose result type
///   is `HeapOwned<T>`. Lets `let arr : T[N] = T[N]` promote the
///   local to the heap form.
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
        (HirType::Array { elem: a, .. }, HirType::Array { elem: b, .. }) => {
            Some(is_assignable_dyn(a, b, ctx, class_base))
        }
        (HirType::HeapOwned(elem_from), HirType::Array { elem: elem_to, .. }) => {
            Some(is_assignable_dyn(elem_from, elem_to, ctx, class_base))
        }
        _ => None,
    }
}

/// Nullable-flow rules — the strict policy. Three shapes are
/// accepted; everything else falls through to the rest of the
/// assignability cascade and is most likely rejected.
///
/// 1. **Identity** — `Nullable<T>` ↔ `Nullable<T>` flows in any
///    storage / comparison context. The early `from == to` guard
///    already covers exact identity; this rule additionally accepts
///    inner-type subtyping (handled by recursing through
///    `is_assignable_dyn` on the inner types in storage contexts —
///    callers go through `pointer_wrapper_compatible` for the
///    pointer case).
///
/// 2. **Null literal** — `Nullable<Unit>` (the AST `null` literal)
///    flows into any `Nullable<T>` slot in storage / comparison /
///    match-arm / call-arg contexts. This is what makes `let p :
///    Box | null = null;`, `return null;` from `T | null`, and
///    `q == null` typecheck. Flowing into a non-`Nullable<_>`
///    slot is still rejected — `null` is a distinct type.
///
/// 3. **Source widening** — non-null `T` flows into `Nullable<T>`
///    in any storage / call-arg / match-arm / return context. Lets
///    `let q : Box | null = new Box();` and `q == nonNullValue`
///    typecheck without a manual `as Box?`. The reverse direction
///    (`Nullable<T>` → `T`) is intentionally **not** accepted —
///    that would silently strip the null guard.
fn nullable_absorbs(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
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
        // T → Nullable<T> widening. Do NOT widen the reverse
        // direction (would lose the null guard).
        (other, HirType::Nullable(inner_to))
            if !matches!(other, HirType::Nullable(_)) && other == inner_to.as_ref() =>
        {
            true
        }
        _ => false,
    }
}

/// Dedicated per-context Unit policy. Returns `Some(true)` to accept,
/// `Some(false)` to reject, `None` to continue with the regular rules.
fn unit_verdict(from: &HirType, to: &HirType, ctx: AssignContext) -> Option<bool> {
    use HirType::Unit;
    match (ctx, from, to) {
        // VariableInit: Unit-source absorbs, Unit-target is left to
        // exact-match path (handled by the early `from == to` guard).
        (AssignContext::VariableInit, Unit, _) => Some(true),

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
    match ctx {
        AssignContext::VariableInit => {
            if from.is_integer() && to.is_integer() {
                return numeric_rank(from).unwrap_or(0) <= numeric_rank(to).unwrap_or(u8::MAX);
            }
            matches!(
                (from, to),
                (HirType::F32, HirType::F64)
                    | (HirType::F32, HirType::F32)
                    | (HirType::F64, HirType::F64)
            )
        }
        _ => from.is_numeric() && to.is_numeric(),
    }
}

fn peels_pointers(ctx: AssignContext) -> bool {
    matches!(
        ctx,
        AssignContext::VariableInit | AssignContext::CallArgument | AssignContext::Return
    )
}

/// Numeric promotion rank — shared with [`promote_numeric`] and the
/// `VariableInit` numeric rule so widening and assignability stay
/// synchronised. `None` on non-numeric types so `rank_a <= rank_b`
/// short-circuits to false when either side isn't numeric.
pub fn numeric_rank(ty: &HirType) -> Option<u8> {
    Some(match ty {
        HirType::I8 => 1,
        HirType::I16 => 2,
        HirType::I32 => 3,
        HirType::I64 => 4,
        HirType::F32 => 5,
        HirType::F64 => 6,
        _ => return None,
    })
}

/// Pick the wider of two numeric HIR types, returning it as the
/// result type of a mixed arithmetic / comparison expression.
///
/// Order: `F64 > F32 > I64 > I32 > I16 > I8`. Returns `None` when
/// either operand is non-numeric — callers handle that case
/// explicitly (usually by emitting a diagnostic or falling back to
/// `lhs.ty`).
pub fn promote_numeric(a: &HirType, b: &HirType) -> Option<HirType> {
    let ra = numeric_rank(a)?;
    let rb = numeric_rank(b)?;
    Some(if ra >= rb { a.clone() } else { b.clone() })
}

#[cfg(test)]
mod promote_tests {
    use super::*;
    use HirType::*;

    #[test]
    fn wider_wins_for_ints() {
        assert_eq!(promote_numeric(&I8, &I64), Some(I64));
        assert_eq!(promote_numeric(&I32, &I16), Some(I32));
    }

    #[test]
    fn float_wins_over_int() {
        assert_eq!(promote_numeric(&I32, &F32), Some(F32));
        assert_eq!(promote_numeric(&F64, &I64), Some(F64));
        assert_eq!(promote_numeric(&I32, &F64), Some(F64));
    }

    #[test]
    fn f64_is_widest() {
        assert_eq!(promote_numeric(&F32, &F64), Some(F64));
    }

    #[test]
    fn none_when_non_numeric() {
        assert_eq!(promote_numeric(&Bool, &I32), None);
        assert_eq!(promote_numeric(&I32, &String), None);
    }

    #[test]
    fn equal_ranks_pick_left() {
        // Stable behaviour: ties resolve to `a` so callers passing
        // `(lhs.ty, rhs.ty)` get the lhs type on a tie (matches the
        // pre-refactor behaviour of `ty = lhs.ty.clone()`).
        assert_eq!(promote_numeric(&I32, &I32), Some(I32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HirType::*;

    // ── Identity ─────────────────────────────────────────────────────

    #[test]
    fn identical_types_assign_in_every_context() {
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::CallArgument,
            AssignContext::Return,
            AssignContext::TernaryBranch,
            AssignContext::MatchArm,
        ] {
            assert!(is_assignable(&I32, &I32, ctx));
            assert!(is_assignable(&String, &String, ctx));
        }
    }

    // ── VariableInit: strict integer width ────────────────────────────

    #[test]
    fn variable_init_accepts_integer_widening() {
        assert!(is_assignable(&I8, &I16, AssignContext::VariableInit));
        assert!(is_assignable(&I8, &I64, AssignContext::VariableInit));
        assert!(is_assignable(&I32, &I64, AssignContext::VariableInit));
    }

    #[test]
    fn variable_init_rejects_integer_narrowing() {
        assert!(!is_assignable(&I64, &I32, AssignContext::VariableInit));
        assert!(!is_assignable(&I16, &I8, AssignContext::VariableInit));
    }

    #[test]
    fn variable_init_accepts_f32_to_f64_only() {
        assert!(is_assignable(&F32, &F64, AssignContext::VariableInit));
        assert!(!is_assignable(&F64, &F32, AssignContext::VariableInit));
    }

    // ── Ternary / MatchArm: loose numeric ─────────────────────────────

    #[test]
    fn ternary_accepts_loose_numeric_either_direction() {
        assert!(is_assignable(&I64, &I32, AssignContext::TernaryBranch));
        assert!(is_assignable(&I32, &F64, AssignContext::TernaryBranch));
    }

    // ── Return: Unit-target rejected ──────────────────────────────────

    #[test]
    fn return_rejects_concrete_into_void() {
        assert!(!is_assignable(&I32, &Unit, AssignContext::Return));
        assert!(!is_assignable(&String, &Unit, AssignContext::Return));
    }

    #[test]
    fn return_accepts_unit_source() {
        // `return <already-errored>` flows through.
        assert!(is_assignable(&Unit, &I32, AssignContext::Return));
    }

    // ── Pointer peel on call / init / return ──────────────────────────

    #[test]
    fn call_and_init_and_return_peel_heap_owned() {
        let ptr_i32 = HeapOwned(Box::new(I32));
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::CallArgument,
            AssignContext::Return,
        ] {
            assert!(is_assignable(&ptr_i32, &I32, ctx));
            assert!(is_assignable(&I32, &ptr_i32, ctx));
        }
    }

    #[test]
    fn ternary_does_not_peel_heap_owned() {
        let ptr_i32 = HeapOwned(Box::new(I32));
        assert!(!is_assignable(&ptr_i32, &I32, AssignContext::TernaryBranch));
    }

    // ── User ↔ User ───────────────────────────────────────────────────

    /// Bare `is_assignable` (no class hierarchy in scope) only
    /// accepts identical user types. Production sema must call
    /// `LowerCtx::is_assignable_in` for real subclass checks.
    #[test]
    fn user_types_only_identity_without_hierarchy() {
        let a = User(axle_hir::TypeId::new(1));
        let b = User(axle_hir::TypeId::new(2));
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::CallArgument,
            AssignContext::Return,
            AssignContext::TernaryBranch,
            AssignContext::MatchArm,
        ] {
            assert!(is_assignable(&a, &a, ctx));
            assert!(!is_assignable(&a, &b, ctx));
        }
    }

    // ── User subclass walk ─────────────────────────────────────────────

    /// With a hierarchy lookup that says `Cat` extends `Animal`,
    /// `Cat → Animal` is assignable but `Animal → Cat` is not.
    #[test]
    fn user_subclass_walk_accepts_only_downcast() {
        let animal = User(axle_hir::TypeId::new(1));
        let cat = User(axle_hir::TypeId::new(2));
        let sub_walk = |sub: axle_hir::TypeId, sup: axle_hir::TypeId| -> bool {
            if sub == sup {
                return true;
            }
            // Cat → Animal is the only real edge.
            sub == axle_hir::TypeId::new(2) && sup == axle_hir::TypeId::new(1)
        };
        assert!(is_assignable_with_class_base(
            &cat,
            &animal,
            AssignContext::Return,
            sub_walk,
        ));
        assert!(!is_assignable_with_class_base(
            &animal,
            &cat,
            AssignContext::Return,
            sub_walk,
        ));
    }

    /// Unrelated user types are rejected both under the hierarchy
    /// walker (no edge between them) and under bare `is_assignable`
    /// (identity-only fallback).
    #[test]
    fn user_unrelated_rejected_with_or_without_hierarchy() {
        let cat = User(axle_hir::TypeId::new(1));
        let plane = User(axle_hir::TypeId::new(2));
        let no_base = |_: axle_hir::TypeId, _: axle_hir::TypeId| false;
        assert!(!is_assignable_with_class_base(
            &cat,
            &plane,
            AssignContext::Return,
            no_base,
        ));
        assert!(!is_assignable(&cat, &plane, AssignContext::Return));
    }

    /// The class-base callback now fires through pointer wrappers as
    /// well — `HeapOwned<Cat> → HeapOwned<Animal>` flows under the
    /// hierarchy walker, but `HeapOwned<Cat> → HeapOwned<Plane>` is
    /// rejected. Previously the recursive call dropped the callback
    /// and silently accepted any inner User↔User pair.
    #[test]
    fn class_base_threaded_through_pointer_wrappers() {
        let animal = User(axle_hir::TypeId::new(1));
        let cat = User(axle_hir::TypeId::new(2));
        let plane = User(axle_hir::TypeId::new(3));
        let owned_cat = HirType::HeapOwned(Box::new(cat));
        let owned_animal = HirType::HeapOwned(Box::new(animal));
        let owned_plane = HirType::HeapOwned(Box::new(plane));
        let sub_walk = |sub: axle_hir::TypeId, sup: axle_hir::TypeId| -> bool {
            sub == sup || (sub == axle_hir::TypeId::new(2) && sup == axle_hir::TypeId::new(1))
        };
        assert!(is_assignable_with_class_base(
            &owned_cat,
            &owned_animal,
            AssignContext::VariableInit,
            sub_walk,
        ));
        assert!(!is_assignable_with_class_base(
            &owned_cat,
            &owned_plane,
            AssignContext::VariableInit,
            sub_walk,
        ));
    }

    // ── Numeric rank ──────────────────────────────────────────────────

    #[test]
    fn numeric_rank_orders_primitives() {
        assert!(numeric_rank(&I8).unwrap() < numeric_rank(&I32).unwrap());
        assert!(numeric_rank(&I64).unwrap() < numeric_rank(&F32).unwrap());
        assert!(numeric_rank(&F32).unwrap() < numeric_rank(&F64).unwrap());
        assert!(numeric_rank(&Bool).is_none());
    }
}
