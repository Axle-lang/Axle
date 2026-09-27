//! HIR-shape extraction helpers for the relational CFG builder ([`crate::hir_analyses::relational::cfg`]).
//!
//! The pure "read a shape off an expression" side of the walk, split from the
//! CFG assembly: the affine form of an index (`a[i + 2]` → `(i, 2)`), the bare
//! binding a store target names, and the set of bindings an expression writes
//! (which invalidate every relation naming them). No CFG state — just structural
//! recognition, so it stays testable in isolation.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, ExprWrite, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirStmt,
    HirStmtKind,
};

use axle_sema_kernel::dataflow::propagate;

use crate::hir_analyses::relational::decompose::{
    is_self, operand_term, peel_widening_int_cast, place_of, term_binding,
};
use crate::hir_analyses::relational::terms::{Place, Term};

/// The `LocalId`s (as `u32`) that may alias `self` — a local bound
/// (transitively) to `self` via `let r = self` / `r = self`, and any local
/// bound to such a local (`let s = r`). Over-approximated: a local assigned
/// `self` on *any* path is included, because the consumer uses the set only to
/// *add* a field barrier, and an extra barrier only ever keeps a bounds check.
///
/// This closes the gap [`contains_field_barrier`] would otherwise leave: a call
/// that receives a self alias — `f(r)`, `r.method()` — can rebind `self`'s
/// fields, but the argument is a bare `Local`, not the syntactic `self` that
/// [`is_self`] recognises.
pub(super) fn self_alias_locals(body: &HirBlock) -> HashSet<u32> {
    // (destination local, RHS-if-a-bare-local, RHS-is-self).
    struct Collect(Vec<(u32, Option<u32>, bool)>);
    impl Collect {
        fn record(&mut self, dst: u32, rhs: &HirExpr) {
            let rhs_local = match &rhs.kind {
                HirExprKind::Local(id) => Some(id.0),
                _ => None,
            };
            self.0.push((dst, rhs_local, is_self(rhs)));
        }
    }
    impl HirVisit for Collect {
        fn visit_stmt(&mut self, s: &HirStmt) {
            if let HirStmtKind::VariableDecl(d) = &s.kind {
                if let Some(init) = &d.init {
                    self.record(d.local.0, init);
                }
            }
            walk_hir_stmt(self, s);
        }
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Local(id) = &a.target {
                    self.record(id.0, &a.value);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut c = Collect(Vec::new());
    walk_hir_block(&mut c, body);
    let seeds = c.0.iter().filter(|(_, _, s)| *s).map(|(d, _, _)| *d);
    // The local → local bindings (`let s = r`) as an edge relation: an alias at
    // `src` flows to every `dst` bound from it.
    let mut edges: HashMap<u32, Vec<u32>> = HashMap::new();
    for (dst, rhs_local, _) in &c.0 {
        if let Some(src) = rhs_local {
            edges.entry(*src).or_default().push(*dst);
        }
    }
    // Transitive closure, run by the kernel's reachability engine. It has no
    // budget to exhaust — every node is enqueued at most once — so there is no
    // truncated answer to react to.
    //
    // The empty successor list is **not** a fallback for a lookup that could
    // have answered: `edges` is built from the same `c.0` the walk enumerates,
    // so a local with no entry is a local no binding names, and "no outgoing
    // edge" is the true answer rather than a defaulted one. That matters here
    // because the safe direction runs the *unusual* way — a **missing** alias
    // is a missing field barrier, hence a discharge that keeps a relation a
    // rebound field should have killed. Only an over-approximation is free.
    propagate(seeds, |n| edges.get(&n).cloned().unwrap_or_default())
}

/// `true` when `e` is a bare `Local` in the self-alias set — a value that may
/// point at `self`, so a call receiving it (or a field store through it) affects
/// `self`'s fields just as if it were `self` syntactically.
pub(super) fn is_self_alias(e: &HirExpr, aliases: &HashSet<u32>) -> bool {
    matches!(&e.kind, HirExprKind::Local(id) if aliases.contains(&id.0))
}

/// `true` when `e` is `self`, a `Param(0)`, or a proven self-alias — the receiver
/// of a store that genuinely writes `self`'s field (safe to *seed* a relation on).
pub(super) fn is_self_or_alias(e: &HirExpr, aliases: &HashSet<u32>) -> bool {
    is_self(e) || is_self_alias(e, aliases)
}

/// `true` when `e` is a bare `Local`/`Param` — a receiver that could alias `self`
/// (an unseen alias) or be *another instance of the same class*. A field store
/// through one must be treated as a **kill** of that field's relation even when
/// it is not a proven self-alias: the class invariant is assumed for every
/// instance, so a store that breaks it on any instance makes it untrustworthy.
pub(super) fn is_bare_binding(e: &HirExpr) -> bool {
    matches!(&e.kind, HirExprKind::Local(_) | HirExprKind::Param(_))
}

/// The bare-binding terms (`Local` / `Param`) that appear as a mutation target
/// (`=`, `op=`, `++` / `--`) **or whose address is taken** (`&q`) anywhere in
/// `body`. A guard `q > self.f` is only trustworthy at a *later* call `M(q)` when
/// `q` is **not** in this set: Axle permits reassigning a non-`mut` param, and
/// once `&q` escapes to a pointer `p`, a later `*p = …` can change `q` between
/// the guard and the call — either way breaking the `q`-value identity a guarded
/// discharge relies on. Used by both the positivity and grow-precondition
/// Pattern-B discharges.
pub(super) fn reassigned_terms(body: &HirBlock) -> HashSet<Term> {
    struct W(HashSet<Term>);
    impl W {
        fn note(&mut self, lv: &HirLValue) {
            match lv {
                HirLValue::Local(id) => {
                    self.0.insert(Term::Local(id.0));
                }
                HirLValue::Param(id) => {
                    self.0.insert(Term::Param(id.0));
                }
                _ => {}
            }
        }
        fn note_expr(&mut self, e: &HirExpr) {
            match &e.kind {
                HirExprKind::Local(id) => {
                    self.0.insert(Term::Local(id.0));
                }
                HirExprKind::Param(id) => {
                    self.0.insert(Term::Param(id.0));
                }
                _ => {}
            }
        }
    }
    impl HirVisit for W {
        fn visit_expr(&mut self, e: &HirExpr) {
            match &e.kind {
                HirExprKind::Assign(a) => self.note(&a.target),
                HirExprKind::Compound(c) => self.note(&c.target),
                HirExprKind::IncDec(d) => self.note(&d.target),
                // `&q`: `q`'s value can change through the resulting pointer.
                HirExprKind::AddrOf(inner) => self.note_expr(inner),
                _ => {}
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W(HashSet::new());
    walk_hir_block(&mut w, body);
    w.0
}

/// The affine form `base + off` of an index expression, over a bare binding
/// base (`a[i]` → `(i, 0)`, `a[i + 2]` → `(i, 2)`, `a[i - 1]` → `(i, -1)`), or
/// `None` for any other shape (a call, a nested index, `k * i`). Mirrors
/// `bounds_redundancy::access::affine_of` — an unmodelled index is untracked.
pub(super) fn affine_index(idx: &HirExpr) -> Option<(Term, i128)> {
    if let Some(t) = base_term(idx) {
        return Some((t, 0));
    }
    let HirExprKind::ArithBinary(b) = &peel_widening_int_cast(idx).kind else {
        return None;
    };
    match b.op {
        ArithOp::Add => {
            if let (Some(t), Some(k)) = (base_term(&b.lhs), int_lit(&b.rhs)) {
                return Some((t, k));
            }
            if let (Some(k), Some(t)) = (int_lit(&b.lhs), base_term(&b.rhs)) {
                return Some((t, k));
            }
            None
        }
        // `base - k`; a `- i64::MIN` offset overflows on negation and is dropped.
        ArithOp::Sub => {
            let (Some(t), Some(k)) = (base_term(&b.lhs), int_lit(&b.rhs)) else {
                return None;
            };
            k.checked_neg().map(|neg| (t, neg))
        }
        // A product / quotient / remainder is not an affine `base + off`.
        ArithOp::Mul | ArithOp::Div | ArithOp::Mod => None,
    }
}

/// The **shifted** form `base + shift (+ off)` of an index, where `shift` is a
/// second *tracked term* rather than a constant — `meta[slot + self.cap]`.
///
/// [`affine_index`] deliberately refuses this shape: `base + shift < len` is a
/// three-variable constraint, and a difference-bound domain states only
/// `x − y ≤ c`. Refusing left the access **unrecorded**, which reads from the
/// outside exactly like an access that could not be proved.
///
/// It is provable anyway when the *length carries the same shift* — the SwissTable
/// meta array is `cap + 16` bytes and the mirror write is `meta[slot + cap]`, so
/// `slot + cap < meta.length` reduces by cancelling `cap` to `slot < 16`, which
/// is the guard already wrapping it. The cancellation itself is the consumer's
/// (`relational::solve`); this only recognises the shape and hands back both
/// terms.
///
/// Returns `(base, shift, off)`. Order is not normalised — the consumer must
/// hold for *either* assignment, since `a[i + n]` and `a[n + i]` are one shape.
pub(super) fn shifted_index(idx: &HirExpr) -> Option<(Term, Term, i128)> {
    let HirExprKind::ArithBinary(b) = &peel_widening_int_cast(idx).kind else {
        return None;
    };
    if !matches!(b.op, ArithOp::Add) {
        return None;
    }
    // `x + y` with both sides tracked. A constant on either side is already
    // `affine_index`'s job, and `base_term` never matches one.
    if let (Some(base), Some(shift)) = (base_term(&b.lhs), base_term(&b.rhs)) {
        return Some((base, shift, 0));
    }
    // `(x + y) + k` / `k + (x + y)` — the same shape carrying a constant too.
    if let (Some((base, shift, off)), Some(k)) = (shifted_index(&b.lhs), int_lit(&b.rhs)) {
        return off.checked_add(k).map(|o| (base, shift, o));
    }
    if let (Some(k), Some((base, shift, off))) = (int_lit(&b.lhs), shifted_index(&b.rhs)) {
        return off.checked_add(k).map(|o| (base, shift, o));
    }
    None
}

/// A bare `Local`/`Param` read as an index-base term.
/// The term an index expression names.
///
/// A **field** counts, not only a binding: `self.data[self.len]` is the shape
/// every container's append has, and rejecting it made that access invisible to
/// the engine — not unprovable, unrecorded, which reads identically from the
/// outside and is why it went unnoticed. The field terms here are the ones
/// `decompose` already produces for a *guard*, so an index and a guard now speak
/// the same vocabulary.
///
/// Recording an access proves nothing on its own — the bound still has to be
/// queried — and a field term is coarse-stable: `KeyMap::kill_keys` drops it on a
/// write to the field, and a call barrier drops every field relation.
fn base_term(e: &HirExpr) -> Option<Term> {
    match &peel_widening_int_cast(e).kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        HirExprKind::Field(f) if is_self(&f.receiver) => Some(Term::Field(f.index)),
        HirExprKind::Field(f) => place_of(&f.receiver).map(|p| Term::PlaceField(p, f.index)),
        _ => None,
    }
}

/// The integer literal value of `e`, if it is one.
fn int_lit(e: &HirExpr) -> Option<i128> {
    match &e.kind {
        HirExprKind::IntLiteral(k) => Some(*k),
        _ => None,
    }
}

/// The term an assignment target names, for a seed on `target = rhs`: a bare
/// binding, or a self-rooted scalar/buffer field (`self.cap = …`,
/// `self.keys = malloc(…)`). A store through an index/deref place binds no term.
pub(super) fn lvalue_term(lv: &HirLValue, aliases: &HashSet<u32>) -> Option<Term> {
    match lv {
        HirLValue::Local(id) => Some(Term::Local(id.0)),
        HirLValue::Param(id) => Some(Term::Param(id.0)),
        // Seed a self-field relation only for a store that genuinely writes
        // `self`'s field — `self.f` or `alias.f` (alias == self). A store to
        // *another* instance's field must NOT seed `self.f == rhs` (it is false);
        // the kill path handles it separately.
        HirLValue::Field {
            receiver, index, ..
        } if is_self_or_alias(receiver, aliases) => Some(Term::Field(*index)),
        HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
    }
}

/// The length term of an assignment target — `FieldLen(idx)` for a self buffer
/// field, `Len(place)` for a bare buffer binding — for the malloc-length
/// equality `length(target) == count`.
pub(super) fn len_of_target(t: Term) -> Option<Term> {
    match t {
        Term::Field(idx) => Some(Term::FieldLen(idx)),
        Term::PlaceField(p, idx) => Some(Term::PlaceFieldLen(p, idx)),
        Term::Local(id) => Some(Term::Len(Place::Local(id))),
        Term::Param(id) => Some(Term::Len(Place::Param(id))),
        Term::Zero
        | Term::Len(_)
        | Term::FieldLen(_)
        | Term::ContainerSize(_)
        | Term::PlaceFieldLen(_, _) => None,
    }
}

/// `true` when an expression subtree contains a construct that could rebind a
/// `self` scalar / buffer-length field behind the analysis's back, invalidating
/// a class invariant (`keys.length == cap`, `mask == cap - 1`).
///
/// A call can only change `cap` / `mask` / a buffer's `.length` by **rebinding**
/// it (`self.cap = …`, `self.keys = malloc(…)`), which requires the callee to
/// receive `self` itself — as the method receiver (lowered to `args[0]`) or a
/// direct argument. A call handed only *field values* (`i8x16.load(self.meta,
/// pos)` — `self.meta` is a pointer, not `self`) cannot rebind a scalar field or
/// resize a buffer, so it is **not** a field barrier: this is what lets a
/// read-only probe loop (`get`, `containsKey`) keep its `probed < cap` guard
/// across its SIMD calls. An `Indirect` (closure) call is opaque — conservatively
/// a barrier. So are closure/lambda captures, spawn/async, and an escaping `&x`.
pub(super) fn contains_field_barrier(expr: &HirExpr, self_aliases: &HashSet<u32>) -> bool {
    struct Barrier<'a>(bool, &'a HashSet<u32>);
    impl HirVisit for Barrier<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            let hit = match &e.kind {
                HirExprKind::Call(c) => {
                    matches!(c.target, HirCallTarget::Indirect(_))
                        || c.args
                            .iter()
                            .any(|a| is_self(a) || is_self_alias(a, self.1))
                }
                HirExprKind::Spawn(_)
                | HirExprKind::AsyncBlock(_)
                | HirExprKind::JoinCreate(_)
                | HirExprKind::Lambda(_)
                | HirExprKind::Closure(_)
                | HirExprKind::AddrOf(_) => true,
                _ => false,
            };
            if hit {
                self.0 = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut b = Barrier(false, self_aliases);
    b.visit_expr(expr);
    b.0
}

/// `true` when `body` (statements + tail) contains a field barrier — a call /
/// closure / spawn / `&x` that could rebind a `self` field behind a direct-store
/// scan. A grow helper whose body has one cannot be trusted to have a *complete*
/// `rebound` set (a sub-call could resize a buffer the direct scan never sees),
/// so its capacity-doubling exclusion set would be unsound — it is not validated.
pub(super) fn body_has_field_barrier(body: &HirBlock) -> bool {
    let aliases = self_alias_locals(body);
    struct W<'a>(bool, &'a HashSet<u32>);
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if !self.0 && contains_field_barrier(e, self.1) {
                self.0 = true;
            }
            // `contains_field_barrier` already recurses; do not descend again.
        }
    }
    let mut w = W(false, &aliases);
    for s in &body.stmts {
        walk_hir_stmt(&mut w, s);
    }
    if let Some(r) = &body.result {
        w.visit_expr(r);
    }
    w.0
}

/// Collect every written binding (`=`, `op=`, `++`/`--`, `&x`) in an expression
/// subtree, descending through the exhaustive [`HirVisit`] walk so a nested
/// write (a call argument, a value block) is still caught.
///
/// *Which* expressions write is [`axle_hir::HirExprKind::write`]'s answer — the
/// same exhaustive enumeration `axle_hir_facts::place::writes` reads. A kill set that
/// misses a write keeps a stale relation alive, which is how a proven bound
/// outlives the fact it rested on, so the enumeration is deliberately somewhere
/// a new expression kind cannot slip past it.
pub(super) fn collect_writes(expr: &HirExpr, out: &mut Vec<Term>, aliases: &HashSet<u32>) {
    struct WriteWalk<'a>(&'a mut Vec<Term>, &'a HashSet<u32>);
    impl HirVisit for WriteWalk<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match expr.kind.write() {
                Some(ExprWrite::Place(lv)) => lvalue_binding(lv, self.0, self.1),
                Some(ExprWrite::AddrOf(inner)) => {
                    if let Some(t) = operand_term(inner).and_then(term_binding) {
                        self.0.push(t);
                    }
                }
                None => {}
            }
            walk_hir_expr(self, expr);
        }
    }
    WriteWalk(out, aliases).visit_expr(expr);
}

/// The bare binding an lvalue target names (a `Local`/`Param` store, or a
/// binding written through an index/field/deref place), pushed to `out`.
fn lvalue_binding(lv: &HirLValue, out: &mut Vec<Term>, aliases: &HashSet<u32>) {
    match lv {
        HirLValue::Local(id) => out.push(Term::Local(id.0)),
        HirLValue::Param(id) => out.push(Term::Param(id.0)),
        // A store to a field through `self`, a self-alias (`let r = self; r.cap =
        // …`), or any bare local/param receiver (a possible unseen alias or
        // another instance of the class) invalidates that field's term (and, for
        // a buffer, its length). Killing conservatively is sound — over-killing a
        // field only keeps a check; **under**-killing an aliased store lets a
        // false invariant survive (a reproduced OOB).
        HirLValue::Field {
            receiver, index, ..
        } if is_self_or_alias(receiver, aliases) || is_bare_binding(receiver) => {
            out.push(Term::Field(*index))
        }
        // A store through a complex (non-bare) field/index/deref receiver rebinds
        // no tracked self term.
        HirLValue::Index { .. } | HirLValue::Field { .. } | HirLValue::Deref(_) => {}
        HirLValue::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use axle_ast::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{HirArithBinary, HirNodeId, HirType, LocalId, ScalarSignedness};

    use super::*;

    fn node(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I64, kind)
    }

    fn local(id: u32) -> HirExpr {
        node(HirExprKind::Local(LocalId::new(id)))
    }

    fn lit(k: i128) -> HirExpr {
        node(HirExprKind::IntLiteral(k))
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(HirExprKind::ArithBinary(HirArithBinary {
            div: Default::default(),
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            unified_ty: HirType::I64,
            signedness: ScalarSignedness::Signed,
            exactness: Default::default(),
        }))
    }

    #[test]
    fn test_affine_index_bare_local_is_offset_zero() {
        assert_eq!(affine_index(&local(3)), Some((Term::Local(3), 0)));
    }

    #[test]
    fn test_affine_index_local_plus_and_literal_plus_local() {
        assert_eq!(
            affine_index(&arith(ArithOp::Add, local(1), lit(2))),
            Some((Term::Local(1), 2))
        );
        assert_eq!(
            affine_index(&arith(ArithOp::Add, lit(2), local(1))),
            Some((Term::Local(1), 2)),
            "literal + local commutes"
        );
    }

    #[test]
    fn test_affine_index_local_minus_literal_is_negative_offset() {
        assert_eq!(
            affine_index(&arith(ArithOp::Sub, local(1), lit(1))),
            Some((Term::Local(1), -1))
        );
    }

    #[test]
    fn test_affine_index_non_affine_shapes_are_untracked() {
        // `5 * i` and `lit - local` are not affine offsets over a base binding.
        assert_eq!(affine_index(&arith(ArithOp::Mul, lit(5), local(1))), None);
        assert_eq!(affine_index(&arith(ArithOp::Sub, lit(4), local(1))), None);
    }

    fn self_alias_call(arg: HirExpr) -> HirExpr {
        use axle_hir::{CallEffect, FunctionId, HirCallExpr};
        node(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![arg],
            callee_span: Span::dummy(),
            effect: CallEffect::default(),
        }))
    }

    /// `let r = self; f(r)` — the call must be a field barrier even though its
    /// argument is a bare `Local`, not the syntactic `self`. Without the alias
    /// set (the pre-fix state) the barrier is missed, so a call that can rebind
    /// `self`'s fields leaves the field relations alive — a silent OOB. The two
    /// assertions pin the fix: alias-aware = barrier, alias-blind = not.
    #[test]
    fn test_self_alias_call_is_a_field_barrier_but_only_when_alias_tracked() {
        use axle_hir::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(7),
                name: "r".into(),
                ty: HirType::I64,
                init: Some(node(HirExprKind::SelfExpr)),
                mutability: Mutability::Const,
            }),
            Span::dummy(),
        );
        let body = HirBlock::new(vec![decl], Span::dummy());
        let aliases = self_alias_locals(&body);
        assert!(
            aliases.contains(&7),
            "`let r = self` must mark `r` a self alias"
        );

        let call = self_alias_call(local(7));
        assert!(
            contains_field_barrier(&call, &aliases),
            "a call passing a self alias must be a field barrier"
        );
        assert!(
            !contains_field_barrier(&call, &HashSet::new()),
            "alias-blind detection misses it — proves the alias set is load-bearing"
        );
    }

    /// Transitive: `let r = self; let s = r;` — `s` aliases `self` too, so a
    /// call passing `s` is a barrier.
    #[test]
    fn test_self_alias_is_transitive_through_a_second_binding() {
        use axle_hir::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

        let mk = |dst: u32, init: HirExpr| {
            HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local: LocalId::new(dst),
                    name: format!("v{dst}"),
                    ty: HirType::I64,
                    init: Some(init),
                    mutability: Mutability::Const,
                }),
                Span::dummy(),
            )
        };
        let body = HirBlock::new(
            vec![mk(7, node(HirExprKind::SelfExpr)), mk(8, local(7))],
            Span::dummy(),
        );
        let aliases = self_alias_locals(&body);
        assert!(
            aliases.contains(&8),
            "`let s = r` inherits `r`'s self-alias"
        );
        assert!(contains_field_barrier(&self_alias_call(local(8)), &aliases));
    }
}
