//! Canonical HIR type assignability.
//!
//! [`is_assignable_checked`] is the single rule set every HIR builder call site
//! goes through, parameterised on [`AssignContext`] so `return` semantics differ
//! from `==` without duplicating the walk. [`numeric_rank`] is shared with
//! `binary::arith::check` so widening and assignability agree on the rank table.
//!
//! The first check is always `from == to`, an O(1) yes for most call sites.
//! [`rules`] holds the per-shape helpers (pointer-wrapper peel, nullable
//! absorption, unit policy, numeric width, array flow) and is crate-private.

mod rules;

use axle_common::IntBits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::{Conversion, HirType};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};

/// The class a plain `new T(...)` (a `HeapAlloc`) allocates when it flows into
/// a refcounted `HeapShared` slot, else `None`.
///
/// A plain `new` has no `{strong, weak}` header, so the runtime would read one
/// off unrelated memory and corrupt the heap. The rule set peels pointer
/// wrappers and would accept it when the slot keeps a redundant owning layer
/// (`Shared<T*>`), so the construction sites reject it with E0034 and point to
/// `share new T(...)` / `share x`. Those, and aliasing an existing
/// `Shared`, are not a `HeapAlloc` and pass.
pub fn plain_new_into_shared(value: &HirExpr, target: &HirType) -> Option<TypeId> {
    if !matches!(target, HirType::HeapShared(_)) {
        return None;
    }
    match &value.kind {
        HirExprKind::HeapAlloc(alloc) => Some(alloc.ty),
        _ => None,
    }
}

/// The canonical trait-implements walker from `axle_hir`, so `assignability` and
/// `HirProgram` share one implementation and one depth cap.
pub use axle_hir::program::class_implements;
use axle_hir::program::{base_chain_of, trait_chain_reaches};

/// Whether `from` reaches a slot of type `to` as far as the **arguments of a
/// trait application** go; `true` for every pair this does not settle.
///
/// The hierarchy walker answers "does this class implement this trait", the whole
/// question for a bare slot. An applied one (`Source<i32>`) is a *contract* the
/// callee types `pull()` from, so a class that bound other arguments would be
/// typed from a contract it does not satisfy; a `trait`-typed value carries its
/// own arguments, which must be the slot's.
///
/// The walker compares two `TypeId`s and cannot see the arguments a class bound
/// in its clause. A value with no user id, a bare reference and a struct are left
/// to the rules, which already answer them.
fn reaches_trait_application(program: &HirProgram, from: &HirType, to: &HirType) -> bool {
    // The nullable layer is peeled: a value reaching `Source<i32> | null` is
    // reaching the same contract, and the rules absorb the layer themselves.
    let HirType::TraitObject { trait_id, args } = to.peel_nullable() else {
        return true;
    };
    // A trait-typed value carries its own arguments — the ones its own
    // application wrote, whatever trait the slot names.
    if let HirType::TraitObject {
        trait_id: source,
        args: source_args,
    } = from
    {
        return source == trait_id && source_args == args;
    }
    let Some(class) = from.peel_class_id() else {
        return true;
    };
    program.serves_trait_application(class, *trait_id, args)
}

/// Assignability against a whole program: the class hierarchy walk plus the
/// trait-application check the walker cannot answer. Every caller holding a
/// `HirProgram` goes through here, so no door can forget the arguments.
pub fn is_assignable_in_program(
    program: &HirProgram,
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
) -> bool {
    reaches_trait_application(program, from, to)
        && is_assignable_checked(from, to, ctx, |sub, sup| {
            is_subclass_of(&program.types, sub, sup)
        })
}

/// The *subtype* relation: identity, a transitive subclass of a class `sup`, or
/// — when `sup` is a trait — a class implementing it. Other user types accept
/// only identity. Bails after [`MAX_INHERITANCE_DEPTH`] on a cyclic chain.
///
/// A trait target has two legs: a class flows into a trait it implements
/// (`class_implements`), and a sub-trait into a super-trait it transitively
/// `extends` (`trait_chain_reaches`), so a `Reader` passes where a `Closeable`
/// is expected when `trait Reader : Closeable`.
///
/// A free function so `LowerCtx::is_subclass_or_same`
/// and the late `ReturnTypeChecker`, which holds only the type table, share it.
pub fn is_subclass_of(types: &[(TypeId, HirTypeDef)], sub: TypeId, sup: TypeId) -> bool {
    if sub == sup {
        return true;
    }
    // The receiver stays a plain object pointer: trait assignability is
    // RTTI-backed (see `HirCallTarget::TraitMethod`).
    if matches!(
        types.get(sup.0 as usize).map(|(_, d)| d),
        Some(HirTypeDef::Trait { .. })
    ) {
        // Shares `trait_chain_reaches` with conformance and vtable-build so
        // the three never disagree about the `extends` graph.
        if matches!(
            types.get(sub.0 as usize).map(|(_, d)| d),
            Some(HirTypeDef::Trait { .. })
        ) {
            return trait_chain_reaches(types, sub, sup);
        }
        return class_implements(types, sub, sup);
    }
    // `skip(1)` because the chain starts at `sub`, and `sub == sup` was
    // answered above: what remains is whether an *ancestor* is `sup`.
    base_chain_of(types, sub)
        .into_iter()
        .skip(1)
        .any(|ancestor| ancestor == sup)
}

/// The language-level situation in which two types must line up.
///
/// Each variant names the subset of rules that situation applies. One variant
/// serves several call sites when they share a rule set — `MatchArm` is also
/// the question an array element and an equality operand ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssignContext {
    /// `let x : T = init` — a numeric value flows only when
    /// [`HirType::conversion`] is lossless (the rule every context
    /// shares), pointer wrappers peel,
    /// `Array<Static>` flows into `Array<Dynamic>` when elements are
    /// assignable, `Nullable` flows into any slot; a `Unit` source is
    /// refused, since a `void` call initialises nothing.
    VariableInit,

    /// Function / method call argument. Lossless numeric flow,
    /// pointer-wrapper peel, User↔User, `Unit` absorbs both dirs.
    CallArgument,

    /// `return e` where the function returns `T`. Lossless numeric flow,
    /// pointer-wrapper peel, User↔User, `Nullable` into `Nullable` only (the
    /// reverse would strip the null guard), `Unit`-source absorbs but
    /// `Unit`-target rejects (so
    /// `fn f(): void { return 42; }` still diagnoses).
    Return,

    /// `cond ? a : b` — exact / lossless-numeric / User↔User only. No
    /// pointer peel, no `Unit` absorb.
    TernaryBranch,

    /// `match e { p => body, … }` arm body unification, `[a, b, c]`
    /// element unification, and equality / ordering operand checks — the
    /// same rules for all three: exact / lossless-numeric / User↔User / `Unit`
    /// both dirs.
    MatchArm,
}

/// Whether `from` flows into a slot of type `to` under `ctx`; emits no
/// diagnostic.
///
/// `User(a) ↔ User(b)` accepts identity only. Production sema calls
/// `LowerCtx::is_assignable_in`,
/// which walks the `base` chain; fixtures with no hierarchy call this.
#[cfg(test)]
pub fn is_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
    is_assignable_checked(from, to, ctx, |sub, sup| sub == sup)
}

/// [`is_assignable`] with a caller-supplied hierarchy walker: `class_base(sub,
/// sup)` is true iff `sub` is `sup` or a transitive subclass (identity for a
/// non-class user type). Consulted only on the `User ↔ User` arm.
pub fn is_assignable_checked<F>(
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
    class_base: F,
) -> bool
where
    F: Fn(TypeId, TypeId) -> bool,
{
    // A bounded slot accepts what its base accepts: the window is held by the
    // store check (`coerce::window_store`), not by assignability, and a window
    // only ever types the slot, so peeling the top level is the whole of it.
    //
    // The `&dyn Fn` inner keeps recursion through the wrapper helpers from
    // re-monomorphising `is_assignable_checked::<&&&…&F>` at every layer.
    rules::is_assignable_dyn(from.peel_bounds(), to.peel_bounds(), ctx, &class_base)
}

/// The type two numeric branches of a ternary or a `match` both reach without
/// loss, or `None` when neither reaches the other.
///
/// The wider of the pair under [`HirType::conversion`], not the first branch's
/// type: `c ? 1 : x` with `x : i64` is an `i64`, and `i32` against `u32` has no
/// join, the same refusal a `let` gives.
pub fn join_branch_types(a: &HirType, b: &HirType) -> Option<HirType> {
    if a == b {
        return Some(a.clone());
    }
    if !(a.is_numeric() && b.is_numeric()) {
        return None;
    }
    match (a.conversion(b), b.conversion(a)) {
        (Conversion::Lossless, _) => Some(b.clone()),
        (_, Conversion::Lossless) => Some(a.clone()),
        _ => None,
    }
}

/// Numeric promotion rank — shared with [`promote_numeric`] and the
/// `VariableInit` numeric rule so widening and assignability stay
/// synchronised. `None` on a non-numeric type, so a caller ranking both
/// operands fails closed.
pub fn numeric_rank(ty: &HirType) -> Option<u8> {
    // Integers rank by width, off the one mapping that knows what an integer type
    // is. A second table would be a second answer, and its `_ => None` would
    // quietly rank a new integer as non-numeric — read as "not assignable",
    // losing a widening rather than reporting anything.
    if let Some(kind) = ty.int_kind() {
        return Some(match kind.width() {
            IntBits::B8 => 1,
            IntBits::B16 => 2,
            IntBits::B32 => 3,
            IntBits::B64 => 4,
        });
    }
    match ty {
        HirType::F32 => Some(5),
        HirType::F64 => Some(6),
        _ => None,
    }
}

/// The verdict on joining two numeric operands into one result type.
///
/// Three answers, not two, because "there is no join" hides two situations a
/// caller must report differently. A `string * 2` is a type error about what
/// the operands *are*; a `u32 + i32` is two perfectly good integers whose join
/// would have to invent a reading of the bits. Collapsing them onto `None`
/// forces the caller to guess which happened, and the guess it made before
/// there was anything to guess about was "fall back to `lhs.ty`" — which
/// answers a signedness mix by silently taking the left operand's.
pub enum NumericJoin {
    /// The promoted type both operands coerce to.
    Ok(HirType),
    /// Both are integers, and one is signed while the other is not.
    SignednessMismatch,
    /// At least one side is not numeric, or two vector shapes disagree.
    NotNumeric,
}

/// Join two numeric types, naming a signedness mix as its own verdict.
///
/// The refusal is the point: `i32` and `u32` have the same rank, so a join by
/// width has no reason to prefer either, and whichever it picked would decide
/// whether `-1 < 1` is true. Rust refuses this pair for that reason and Axle
/// follows — the cast the user then writes says which reading they meant.
///
/// Mixing an integer with a float is untouched: `u32 + f64` is `f64`, exactly
/// as `i32 + f64` is. The rule is about two integers.
pub fn join_numeric(a: &HirType, b: &HirType) -> NumericJoin {
    if let (Some(ka), Some(kb)) = (a.int_kind(), b.int_kind()) {
        if ka.is_signed() != kb.is_signed() {
            return NumericJoin::SignednessMismatch;
        }
    }
    match promote_numeric(a, b) {
        Some(t) => NumericJoin::Ok(t),
        None => NumericJoin::NotNumeric,
    }
}

/// Pick the wider of two numeric HIR types, returning it as the
/// result type of a mixed arithmetic / comparison expression.
///
/// Order: `F64 > F32 > I64 > I32 > I16 > I8`. Returns `None` when
/// either operand is non-numeric — callers handle that case
/// explicitly (usually by emitting a diagnostic or falling back to
/// `lhs.ty`).
///
/// Blind to signedness by construction: `i32` and `u32` share a rank, so this
/// returns one of them arbitrarily. Every caller that types a *user*
/// expression must go through [`join_numeric`] instead and report the mix;
/// this remains for the callers asking only "how wide does this get".
pub fn promote_numeric(a: &HirType, b: &HirType) -> Option<HirType> {
    // SIMD vectors keep their shape — no widening between lane shapes
    // and no scalar broadcasting. `a` and `b` must agree on element
    // kind + lane count; the result is that same vector type.
    if let (
        HirType::Vec {
            elem: ea,
            lanes: la,
        },
        HirType::Vec {
            elem: eb,
            lanes: lb,
        },
    ) = (a, b)
    {
        // The lane type carries signedness, so equality on it is the whole
        // shape test — `u32x4` and `i32x4` differ here because `U32` and `I32`
        // do, with no second field to compare and forget.
        if la == lb && ea == eb {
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
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::verdict::HirAllocStrategy;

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

    // ── HeapOwned never reaches an array slot across a call ───────────

    /// A `new T[n]` buffer reaches a `T[]` parameter by identity — it
    /// *is* a `T[]` — so no pointer-to-array bridge is needed for the byte
    /// case.
    #[test]
    fn test_is_assignable_byte_buffer_into_byte_array_is_identity() {
        use axle_hir_core::ty::ArraySize;
        let buf = Array {
            elem: Box::new(I8),
            size: ArraySize::Dynamic,
        };
        let arr = Array {
            elem: Box::new(I8),
            size: ArraySize::Dynamic,
        };
        assert!(is_assignable(&buf, &arr, AssignContext::CallArgument));
        assert!(is_assignable(&buf, &arr, AssignContext::Return));
    }

    /// Memory-safety guard, for every element type including
    /// `i8`: a `HeapOwned<T>` is a pointer to **one** `T` — a single
    /// `new T()`, a headerless `T[N](v)` buffer, an `&x` — and a `T[]`
    /// slot reads a `[capacity|length]` header none of them has. Indexing
    /// or measuring one through an array slot reads past the value.
    #[test]
    fn test_is_assignable_heap_owned_into_array_slot_is_refused() {
        use axle_hir_core::ty::ArraySize;
        let i32buf = HeapOwned(Box::new(I32));
        let i32arr = Array {
            elem: Box::new(I32),
            size: ArraySize::Dynamic,
        };
        assert!(!is_assignable(
            &i32buf,
            &i32arr,
            AssignContext::CallArgument
        ));
        assert!(!is_assignable(&i32buf, &i32arr, AssignContext::Return));
        // The byte element carries no exception any more.
        let i8buf = HeapOwned(Box::new(I8));
        let i8arr = Array {
            elem: Box::new(I8),
            size: ArraySize::Dynamic,
        };
        assert!(!is_assignable(&i8buf, &i8arr, AssignContext::CallArgument));
        assert!(!is_assignable(&i8buf, &i8arr, AssignContext::Return));
        // And a mismatched array element stays rejected.
        assert!(!is_assignable(&i8buf, &i32arr, AssignContext::CallArgument));
    }

    /// A heap-owned constructor buffer keeps the stride of its element: an
    /// `i32` buffer does not initialise an `i64[N]` slot, though `i32` widens
    /// to `i64` as a value.
    #[test]
    fn test_is_assignable_heap_owned_numeric_into_wider_array_init_is_refused() {
        use axle_hir_core::ty::ArraySize;
        let i32buf = HeapOwned(Box::new(I32));
        let i64arr = Array {
            elem: Box::new(I64),
            size: ArraySize::Static(8),
        };
        let i32arr = Array {
            elem: Box::new(I32),
            size: ArraySize::Static(8),
        };
        assert!(!is_assignable(
            &i32buf,
            &i64arr,
            AssignContext::VariableInit
        ));
        assert!(is_assignable(&i32buf, &i32arr, AssignContext::VariableInit));
    }

    // ── Array → Array flow (element identity, no widening) ────────────

    /// A `T[]` flows into a `T[]` slot on init; `Static`↔`Dynamic`
    /// sizes are interchangeable because only the element governs the
    /// GEP stride.
    #[test]
    fn array_to_array_same_elem_flows() {
        use axle_hir_core::ty::ArraySize;
        let from = Array {
            elem: Box::new(I32),
            size: ArraySize::Static(4),
        };
        let to = Array {
            elem: Box::new(I32),
            size: ArraySize::Dynamic,
        };
        assert!(is_assignable(&from, &to, AssignContext::VariableInit));
    }

    /// Memory-safety regression: an element-widening array flow
    /// (`i8[] → i64[]`) must be rejected. The wider element has a
    /// different stride, so indexing the `i64[]` slot over an `i8[]`
    /// backing store would read out of bounds.
    #[test]
    fn array_to_array_widening_elem_rejected() {
        use axle_hir_core::ty::ArraySize;
        let from = Array {
            elem: Box::new(I8),
            size: ArraySize::Dynamic,
        };
        let to = Array {
            elem: Box::new(I64),
            size: ArraySize::Dynamic,
        };
        assert!(!is_assignable(&from, &to, AssignContext::VariableInit));
    }

    // ── Ternary / MatchArm: loose numeric ─────────────────────────────

    #[test]
    fn test_ternary_branch_accepts_only_lossless_numeric_flow() {
        assert!(is_assignable(&I32, &I64, AssignContext::TernaryBranch));
        assert!(is_assignable(&I32, &F64, AssignContext::TernaryBranch));
        assert!(is_assignable(&U32, &I64, AssignContext::TernaryBranch));
        assert!(!is_assignable(&I64, &I32, AssignContext::TernaryBranch));
        assert!(!is_assignable(&I32, &F32, AssignContext::TernaryBranch));
    }

    /// A lossy flow is refused in every context, a call argument and a
    /// `return` included: the narrowing has to be spelled.
    #[test]
    fn test_lossy_numeric_flow_is_refused_in_every_context() {
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::CallArgument,
            AssignContext::Return,
            AssignContext::TernaryBranch,
            AssignContext::MatchArm,
        ] {
            assert!(!is_assignable(&I64, &I32, ctx), "{ctx:?}");
            assert!(!is_assignable(&F64, &F32, ctx), "{ctx:?}");
            assert!(!is_assignable(&U32, &I32, ctx), "{ctx:?}");
            assert!(is_assignable(&U32, &I64, ctx), "{ctx:?}");
        }
    }

    #[test]
    fn test_join_branch_types_picks_the_type_both_sides_widen_to() {
        assert_eq!(join_branch_types(&I32, &I64), Some(I64));
        assert_eq!(join_branch_types(&I64, &I32), Some(I64));
        assert_eq!(join_branch_types(&U8, &I16), Some(I16));
        assert_eq!(join_branch_types(&I32, &U32), None);
        assert_eq!(join_branch_types(&Bool, &I32), None);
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
    fn test_return_void_source_into_value_slot_is_refused() {
        assert!(!is_assignable(&Unit, &I32, AssignContext::Return));
        assert!(is_assignable(&Unit, &Unit, AssignContext::Return));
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
        let a = User(TypeId::new(1));
        let b = User(TypeId::new(2));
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
        let animal = User(TypeId::new(1));
        let cat = User(TypeId::new(2));
        let sub_walk = |sub: axle_hir_core::ids::TypeId, sup: axle_hir_core::ids::TypeId| -> bool {
            if sub == sup {
                return true;
            }
            // Cat → Animal is the only real edge.
            sub == TypeId::new(2) && sup == TypeId::new(1)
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

    /// A numeric payload flows only as itself: the nullable wrap retypes the
    /// value without widening it.
    #[test]
    fn test_nullable_target_refuses_a_widened_numeric_payload() {
        let nullable_i64 = Nullable(Box::new(I64));
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::Return,
            AssignContext::CallArgument,
        ] {
            assert!(!is_assignable_checked(&I32, &nullable_i64, ctx, |a, b| a == b));
            assert!(is_assignable_checked(&I64, &nullable_i64, ctx, |a, b| a == b));
        }
    }

    /// A subclass reaches the **payload** of a `T | null` target: the
    /// widening branch recurses on the inner type, so the class-base walker
    /// decides it exactly as it does for a non-nullable target. An equality
    /// test on the payload would refuse every subclass, which is the shape a
    /// nullable target is written for (a `cause` field, a handler's base-typed
    /// parameter).
    #[test]
    fn test_nullable_target_accepts_a_subclass_of_its_payload() {
        let base = User(TypeId::new(1));
        let sub = User(TypeId::new(2));
        let unrelated = User(TypeId::new(3));
        let sub_walk = |s: TypeId, p: TypeId| -> bool {
            s == p || (s == TypeId::new(2) && p == TypeId::new(1))
        };
        // Wrapped the way a class name resolves, so the pointer peel is in
        // play and the walker runs through `HeapOwned`.
        let owned_sub = HeapOwned(Box::new(sub));
        let nullable_base = Nullable(Box::new(HeapOwned(Box::new(base))));
        // The widening branch *recurses on the payload*, under the binding rule
        // **and** under the outer context's own: it fires where a value is
        // stored into the slot, and a match arm — a comparison, where
        // `peels_pointers` stops on purpose — keeps refusing the subclass in
        // the three contexts above and in its own.
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::Return,
            AssignContext::CallArgument,
        ] {
            assert!(
                is_assignable_checked(&owned_sub, &nullable_base, ctx, sub_walk),
                "a subclass must reach the payload of its base's nullable slot in {ctx:?}"
            );
        }
        // And the boundary is pinned rather than left silent: widening the
        // peeling gate to a match arm is a language decision, so this test
        // should be the thing that makes somebody take it deliberately.
        assert!(
            !is_assignable_checked(
                &owned_sub,
                &nullable_base,
                AssignContext::MatchArm,
                sub_walk,
            ),
            "a match arm compares values; it does not store into the slot"
        );
        // And the payload test is the whole rule: an unrelated class stays
        // refused, so the recursion widens rather than accepting anything.
        let nullable_unrelated = Nullable(Box::new(HeapOwned(Box::new(unrelated))));
        assert!(!is_assignable_checked(
            &owned_sub,
            &nullable_unrelated,
            AssignContext::VariableInit,
            sub_walk,
        ));
    }

    /// Unrelated user types are rejected both under the hierarchy
    /// walker (no edge between them) and under bare `is_assignable`
    /// (identity-only fallback).
    #[test]
    fn user_unrelated_rejected_with_or_without_hierarchy() {
        let cat = User(TypeId::new(1));
        let plane = User(TypeId::new(2));
        let no_base = |_: axle_hir_core::ids::TypeId, _: axle_hir_core::ids::TypeId| false;
        assert!(!is_assignable_checked(
            &cat,
            &plane,
            AssignContext::Return,
            no_base,
        ));
        assert!(!is_assignable(&cat, &plane, AssignContext::Return));
    }

    /// The class-base callback is threaded through pointer wrappers:
    /// `HeapOwned<Cat> → HeapOwned<Animal>` flows under the hierarchy
    /// walker, but `HeapOwned<Cat> → HeapOwned<Plane>` is rejected. A
    /// recursive call that dropped the callback would accept any inner
    /// User↔User pair.
    #[test]
    fn class_base_threaded_through_pointer_wrappers() {
        let animal = User(TypeId::new(1));
        let cat = User(TypeId::new(2));
        let plane = User(TypeId::new(3));
        let owned_cat = HirType::HeapOwned(Box::new(cat));
        let owned_animal = HirType::HeapOwned(Box::new(animal));
        let owned_plane = HirType::HeapOwned(Box::new(plane));
        let sub_walk = |sub: axle_hir_core::ids::TypeId, sup: axle_hir_core::ids::TypeId| -> bool {
            sub == sup || (sub == TypeId::new(2) && sup == TypeId::new(1))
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

    // ── Future payload ────────────────────────────────────────────────

    /// A class's owning layer is not part of a future's type: the
    /// `Future<Socket*>` a stdlib signature resolves to and the
    /// `Future<Socket>` a binding writes are one type, in either direction.
    #[test]
    fn test_is_assignable_future_of_a_class_ignores_the_owning_layer() {
        let class = User(TypeId::new(4));
        let owned = Future(Box::new(HeapOwned(Box::new(class.clone()))));
        let bare = Future(Box::new(class));
        for ctx in [
            AssignContext::VariableInit,
            AssignContext::CallArgument,
            AssignContext::Return,
        ] {
            assert!(is_assignable(&owned, &bare, ctx), "{ctx:?}");
            assert!(is_assignable(&bare, &owned, ctx), "{ctx:?}");
        }
    }

    /// Only that layer: a future's payload is what `await` hands back, so a
    /// payload of another width or another class stays refused.
    #[test]
    fn test_is_assignable_future_payload_is_otherwise_exact() {
        let narrow = Future(Box::new(I32));
        let wide = Future(Box::new(I64));
        assert!(!is_assignable(&narrow, &wide, AssignContext::VariableInit));
        let socket = Future(Box::new(HeapOwned(Box::new(User(TypeId::new(4))))));
        let other = Future(Box::new(User(TypeId::new(5))));
        assert!(!is_assignable(&socket, &other, AssignContext::VariableInit));
    }

    // ── Numeric rank ──────────────────────────────────────────────────

    #[test]
    fn numeric_rank_orders_primitives() {
        assert!(numeric_rank(&I8).unwrap() < numeric_rank(&I32).unwrap());
        assert!(numeric_rank(&I64).unwrap() < numeric_rank(&F32).unwrap());
        assert!(numeric_rank(&F32).unwrap() < numeric_rank(&F64).unwrap());
        assert!(numeric_rank(&Bool).is_none());
    }

    /// An exact signed widening into a float slot is implicit — the
    /// significand is the whole criterion, so `i32 → f64` passes and `i32 →
    /// f32` (24 bits) does not, although both are `i32`.
    #[test]
    fn test_int_to_float_is_implicit_only_where_the_significand_holds_it() {
        for (from, to, expected) in [
            (I8, F32, true),
            (I16, F32, true),
            (I32, F32, false),
            (I8, F64, true),
            (I32, F64, true),
            (I64, F64, false),
        ] {
            assert_eq!(
                is_assignable(&from, &to, AssignContext::VariableInit),
                expected,
                "{from:?} into {to:?}"
            );
        }
    }

    /// Signedness does not enter the criterion: the test is on the width an
    /// integer type occupies, so an unsigned source answers exactly as its
    /// signed twin does — `u32 → f64` is implicit and `u64 → f64` is not. The
    /// reading (`sitofp` / `uitofp`) is codegen's, off the source type.
    #[test]
    fn test_unsigned_to_float_is_implicit_exactly_where_signed_is() {
        for (from, to, expected) in [
            (U8, F32, true),
            (U16, F32, true),
            (U32, F32, false),
            (U32, F64, true),
            (U64, F64, false),
        ] {
            assert_eq!(
                is_assignable(&from, &to, AssignContext::VariableInit),
                expected,
                "{from:?} into {to:?}"
            );
        }
    }

    // ── plain_new_into_shared ─────────────────────────────────────────

    fn heap_alloc_expr(class: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HeapOwned(Box::new(User(class))),
            HirExprKind::HeapAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: class,
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        )
    }

    /// A plain `HeapAlloc` (`new T`) flowing into a `HeapShared` slot is
    /// flagged and yields the allocated class id — both the single-wrap
    /// (`Shared<T>`) and the redundant owning-layer (`Shared<T*>`) slot
    /// shapes match, so the check fires whatever the annotation resolved to.
    #[test]
    fn plain_new_into_shared_flags_heap_alloc_into_shared() {
        let class = TypeId::new(5);
        let value = heap_alloc_expr(class);
        let single = HeapShared(Box::new(User(class)));
        let double = HeapShared(Box::new(HeapOwned(Box::new(User(class)))));
        assert_eq!(plain_new_into_shared(&value, &single), Some(class));
        assert_eq!(plain_new_into_shared(&value, &double), Some(class));
    }

    /// A `SharedAlloc` (`share new T`) is the valid shared form — even
    /// into a `HeapShared` slot it is not flagged. Nor is a plain `new`
    /// flowing into a non-shared (`HeapOwned`) slot.
    #[test]
    fn plain_new_into_shared_ignores_valid_shapes() {
        let class = TypeId::new(5);
        let shared_alloc = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HeapShared(Box::new(User(class))),
            HirExprKind::SharedAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: class,
                args: vec![],
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        let shared_slot = HeapShared(Box::new(User(class)));
        assert_eq!(plain_new_into_shared(&shared_alloc, &shared_slot), None);

        // Plain `new T` into an owned `T*` slot is a normal owning move.
        let plain = heap_alloc_expr(class);
        let owned_slot = HeapOwned(Box::new(User(class)));
        assert_eq!(plain_new_into_shared(&plain, &owned_slot), None);
    }
}
