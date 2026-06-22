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
//!
//! ## Module layout
//!
//! * [`rules`] — per-shape rule helpers (pointer-wrapper peel,
//!   nullable absorption, unit policy, numeric width, array flow).
//!   Crate-private; the public API is everything re-exported below.

mod rules;

use axle_hir::{HirType, HirTypeDef, TypeId};

/// Re-export of [`axle_common::limits::MAX_INHERITANCE_DEPTH`] so call
/// sites that import `crate::assignability::MAX_INHERITANCE_DEPTH`
/// resolve. New code should reach for the canonical home.
pub use axle_common::limits::MAX_INHERITANCE_DEPTH;

/// Is `sub` the same type as `sup`, a (transitive) subclass of it, or
/// — when `sup` names an interface — a class that implements it? Walks
/// the `base` chain on `types[sub]`; on a `sup` interface it also
/// consults the implements/extends graph via [`class_implements`].
/// Non-class user types accept only the identity case otherwise. Bails
/// after [`MAX_INHERITANCE_DEPTH`] on a cyclic chain.
///
/// Free-function form so both
/// [`LowerCtx::is_subclass_or_same`](crate::hir_builder::ctx::LowerCtx::is_subclass_or_same)
/// and the late `ReturnTypeChecker` (which holds only a
/// `&[(TypeId, HirTypeDef)]`) share one implementation.
pub fn is_subclass_of(types: &[(TypeId, HirTypeDef)], sub: TypeId, sup: TypeId) -> bool {
    if sub == sup {
        return true;
    }
    // Interface target: a class flows into an interface-typed slot when
    // it (or a base) implements that interface. The receiver stays a
    // plain object pointer — interface assignability is RTTI-backed, no
    // ABI change (see `HirCallTarget::InterfaceMethod`).
    if matches!(
        types.get(sup.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Interface { .. })
    ) {
        return class_implements(types, sub, sup);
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

/// `true` iff `class_id` (or any of its base classes) implements the
/// interface `iface`, walking transitively through `interface … extends
/// …` chains. Mirrors [`axle_hir::HirProgram::class_implements`] but
/// over the bare `&[(TypeId, HirTypeDef)]` table the late checkers hold.
/// A non-class `class_id` or a non-interface `iface` yields `false`.
pub fn class_implements(types: &[(TypeId, HirTypeDef)], class_id: TypeId, iface: TypeId) -> bool {
    let def = |id: TypeId| types.get(id.0 as usize).map(|(_, d)| d);
    // Walk the class base chain; at each class, check its `interfaces`
    // list against `iface` through the interface `extends` graph.
    let mut cur = Some(class_id);
    for _ in 0..MAX_INHERITANCE_DEPTH {
        let Some(class) = cur else { return false };
        let Some(HirTypeDef::Class {
            interfaces, base, ..
        }) = def(class)
        else {
            return false;
        };
        if interfaces
            .iter()
            .any(|&i| interface_chain_reaches(types, i, iface))
        {
            return true;
        }
        cur = *base;
    }
    false
}

/// `true` iff walking `extends` from interface `start` reaches
/// `target` (reflexive). Depth-capped against a malformed cyclic
/// interface graph.
fn interface_chain_reaches(types: &[(TypeId, HirTypeDef)], start: TypeId, target: TypeId) -> bool {
    let mut stack = vec![start];
    let mut depth = 0;
    while let Some(i) = stack.pop() {
        if i == target {
            return true;
        }
        if depth > MAX_INHERITANCE_DEPTH {
            return false;
        }
        depth += 1;
        if let Some(HirTypeDef::Interface { extends, .. }) = types.get(i.0 as usize).map(|(_, d)| d)
        {
            stack.extend_from_slice(extends);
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
/// [`is_assignable_checked`] and accepts real
/// subclass relationships. Test fixtures with no class hierarchy in
/// scope can still call this directly.
pub fn is_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
    is_assignable_checked(from, to, ctx, |sub, sup| sub == sup)
}

/// Same shape as [`is_assignable`] but lets the caller plug in a
/// hierarchy walker. `class_base(sub, sup)` must return `true` iff
/// `sub` is `sup` or a (transitive) subclass of `sup`. Non-class
/// user types should yield `sub == sup` — there's no chain to walk.
///
/// The `class_base` closure is only consulted on the `User ↔ User`
/// arm; every other rule is identical to [`is_assignable`].
pub fn is_assignable_checked<F>(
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
    // `&` layers on the closure type and re-monomorphising
    // `is_assignable_checked::<&&&…&F>` — the trait-object shim
    // erases the closure shape after one hop, so every inner call
    // re-enters through the same instantiation.
    rules::is_assignable_dyn(from, to, ctx, &class_base)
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
    // SIMD vectors keep their shape — no widening between lane shapes
    // and no scalar broadcasting. `a` and `b` must agree on element
    // kind + lane count; the result is that same vector type.
    if let (
        HirType::Vec {
            elem: ea,
            lanes: la,
            signed: sa,
        },
        HirType::Vec {
            elem: eb,
            lanes: lb,
            signed: sb,
        },
    ) = (a, b)
    {
        if la == lb && ea == eb && sa == sb {
            return Some(a.clone());
        }
        return None;
    }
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
        // Ties resolve to `a` so callers passing `(lhs.ty, rhs.ty)`
        // get the lhs type on a tie — keeps the result type stable
        // for `x op x` where both operands have identical rank.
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

    // ── HeapOwned byte-buffer → byte-array (the safe FFI-bridge rule) ──

    /// A heap **byte** buffer (`malloc<i8>` → `HeapOwned<i8>`) flows into
    /// an `i8[]` slot as a call argument / return — this is what lets the
    /// safe byte→string bridges (`text::bytesToString`) take an `i8[]`.
    #[test]
    fn heapowned_byte_buffer_flows_into_byte_array() {
        use axle_hir::ArraySize;
        let buf = HeapOwned(Box::new(I8));
        let arr = Array {
            elem: Box::new(I8),
            size: ArraySize::Dynamic,
        };
        assert!(is_assignable(&buf, &arr, AssignContext::CallArgument));
        assert!(is_assignable(&buf, &arr, AssignContext::Return));
    }

    /// Memory-safety regression: a NON-byte heap pointer must NOT flow
    /// into an array slot. A single `new T()` (typed `HeapOwned<T>`)
    /// passed where a `T[]` is expected, then indexed, would read past
    /// the single instance — so the rule is restricted to `i8`.
    #[test]
    fn heapowned_nonbyte_does_not_flow_into_array() {
        use axle_hir::ArraySize;
        let i32buf = HeapOwned(Box::new(I32));
        let i32arr = Array {
            elem: Box::new(I32),
            size: ArraySize::Dynamic,
        };
        // Non-byte element → rejected in every pointer-peeling context.
        assert!(!is_assignable(
            &i32buf,
            &i32arr,
            AssignContext::CallArgument
        ));
        assert!(!is_assignable(&i32buf, &i32arr, AssignContext::Return));
        // Byte source but mismatched array element → rejected too.
        let i8buf = HeapOwned(Box::new(I8));
        assert!(!is_assignable(&i8buf, &i32arr, AssignContext::CallArgument));
    }

    // ── Ternary / MatchArm: loose numeric ─────────────────────────────

    #[test]
    fn ternary_accepts_loose_numeric_either_direction() {
        assert!(is_assignable(&I64, &I32, AssignContext::TernaryBranch));
        assert!(is_assignable(&I32, &F64, AssignContext::TernaryBranch));
    }

    /// A lossy `float → int` flow is rejected in EVERY context — the
    /// implicit-coercion path mirrors the surface `as` cast, which also
    /// forbids it.
    #[test]
    fn float_to_int_rejected_in_every_context() {
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::CallArgument,
            AssignContext::Return,
            AssignContext::TernaryBranch,
            AssignContext::MatchArm,
        ] {
            assert!(
                !is_assignable(&F64, &I32, ctx),
                "f64 → i32 must be rejected in {:?}",
                ctx
            );
            assert!(
                !is_assignable(&F32, &I64, ctx),
                "f32 → i64 must be rejected in {:?}",
                ctx
            );
        }
    }

    /// The lossless reverse direction (`int → float`) stays accepted in
    /// the loose contexts that allow numeric coercion (`VariableInit`
    /// keeps its strict same-kind rule and is intentionally excluded).
    #[test]
    fn int_to_float_accepted_in_loose_contexts() {
        for ctx in [
            AssignContext::CallArgument,
            AssignContext::Return,
            AssignContext::TernaryBranch,
            AssignContext::MatchArm,
        ] {
            assert!(
                is_assignable(&I32, &F64, ctx),
                "i32 → f64 must stay accepted in {:?}",
                ctx
            );
        }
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
        assert!(is_assignable_checked(
            &cat,
            &animal,
            AssignContext::Return,
            sub_walk,
        ));
        assert!(!is_assignable_checked(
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
        assert!(!is_assignable_checked(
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
        assert!(is_assignable_checked(
            &owned_cat,
            &owned_animal,
            AssignContext::VariableInit,
            sub_walk,
        ));
        assert!(!is_assignable_checked(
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
