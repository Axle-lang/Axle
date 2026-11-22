//! HIR-shape extraction helpers for the relational CFG builder ([`super::cfg`]).
//!
//! The pure "read a shape off an expression" side of the walk, split from the
//! CFG assembly: the affine form of an index (`a[i + 2]` → `(i, 2)`), the bare
//! binding a store target names, and the set of bindings an expression writes
//! (which invalidate every relation naming them). No CFG state — just structural
//! recognition, so it stays testable in isolation.
//!
//! Every `_ =>` arm here is a shape recogniser answering "not this form"; none
//! dispatches over all expression kinds, so none can hide a new one.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, ExprWrite, FieldSlot, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind,
    ParamId,
};

use axle_sema_kernel::dataflow::propagate;

use crate::hir_analyses::relational::domain::decompose::{
    is_self, operand_term, place_of, term_binding,
};
use crate::hir_analyses::relational::domain::terms::{Overwrite, Place, Term};

/// The `LocalId`s (as `u32`) that may alias `self` — a local bound
/// (transitively) to `self` via `let r = self` / `r = self`, and any local
/// bound to such a local (`let s = r`). Over-approximated: a local assigned
/// `self` on *any* path is included, because the consumer uses the set only to
/// *add* a field barrier, and an extra barrier only ever keeps a bounds check.
///
/// This closes the gap [`contains_field_barrier`](super::field_barrier::contains_field_barrier)
/// would otherwise leave: a call
/// that receives a self alias — `f(r)`, `r.method()` — can rebind `self`'s
/// fields, but the argument is a bare `Local`, not the syntactic `self` that
/// [`is_self`] recognises.
pub(crate) fn self_alias_locals(body: &HirBlock, recv: Option<ParamId>) -> HashSet<u32> {
    let mut bindings = LocalBindings {
        recv,
        ..LocalBindings::default()
    };
    walk_hir_block(&mut bindings, body);
    let seeds = bindings
        .found
        .iter()
        .filter(|binding| binding.from_self)
        .map(|binding| binding.local);
    // The local → local bindings (`let s = r`) as an edge relation: an alias at
    // `src` flows to every `dst` bound from it.
    let mut edges: HashMap<u32, Vec<u32>> = HashMap::new();
    for binding in &bindings.found {
        if let Some(source) = binding.from_local {
            edges.entry(source).or_default().push(binding.local);
        }
    }
    // Transitive closure, run by the kernel's reachability engine. It has no
    // budget to exhaust — every node is enqueued at most once — so there is no
    // truncated answer to react to.
    //
    // The empty successor list is **not** a default: `edges` is built from the
    // same bindings the walk enumerates, so "no outgoing edge" is the true answer.
    // That matters because the safe direction runs the *unusual* way — a missing
    // alias is a missing field barrier, hence a kept relation a rebound field
    // should have killed; only an over-approximation is free.
    propagate(seeds, |n| edges.get(&n).cloned().unwrap_or_default())
}

/// One `local = value` / `let local = value` a body makes.
struct LocalBinding {
    local: u32,
    /// The right-hand side when it is itself a bare local.
    from_local: Option<u32>,
    from_self: bool,
}

/// Every local binding in a body, in walk order.
#[derive(Default)]
struct LocalBindings {
    /// The enclosing function's receiver — a binding from `self` aliases it.
    recv: Option<ParamId>,
    found: Vec<LocalBinding>,
}

impl LocalBindings {
    fn record(&mut self, local: u32, value: &HirExpr) {
        let from_local = match &value.kind {
            HirExprKind::Local(id) => Some(id.0),
            _ => None,
        };
        self.found.push(LocalBinding {
            local,
            from_local,
            from_self: is_self(value, self.recv),
        });
    }
}

impl HirVisit for LocalBindings {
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

/// `true` when `e` is a bare `Local` in the self-alias set — a value that may
/// point at `self`, so a call receiving it (or a field store through it) affects
/// `self`'s fields just as if it were `self` syntactically.
pub(crate) fn is_self_alias(e: &HirExpr, aliases: &HashSet<u32>) -> bool {
    matches!(&e.kind, HirExprKind::Local(id) if aliases.contains(&id.0))
}

/// `true` when `e` is `self`, the receiver parameter, or a proven self-alias —
/// the receiver of a store that genuinely writes `self`'s field (safe to *seed*
/// a relation on).
pub(crate) fn is_self_or_alias(e: &HirExpr, aliases: &HashSet<u32>, recv: Option<ParamId>) -> bool {
    is_self(e, recv) || is_self_alias(e, aliases)
}

/// `true` when `e` is a bare `Local`/`Param` — a receiver that could alias `self`
/// (an unseen alias) or be *another instance of the same class*. A field store
/// through one must be treated as a **kill** of that field's relation even when
/// it is not a proven self-alias: the class invariant is assumed for every
/// instance, so a store that breaks it on any instance makes it untrustworthy.
pub(crate) fn is_bare_binding(e: &HirExpr) -> bool {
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
pub(crate) fn reassigned_terms(body: &HirBlock) -> HashSet<Term> {
    let mut walk = ReassignedTerms::default();
    walk_hir_block(&mut walk, body);
    walk.terms
}

#[derive(Default)]
struct ReassignedTerms {
    terms: HashSet<Term>,
}

impl ReassignedTerms {
    fn note_target(&mut self, target: &HirLValue) {
        match target {
            HirLValue::Local(id) => {
                self.terms.insert(Term::Local(id.0));
            }
            HirLValue::Param(id) => {
                self.terms.insert(Term::Param(id.0));
            }
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        }
    }

    fn note_operand(&mut self, operand: &HirExpr) {
        match &operand.kind {
            HirExprKind::Local(id) => {
                self.terms.insert(Term::Local(id.0));
            }
            HirExprKind::Param(id) => {
                self.terms.insert(Term::Param(id.0));
            }
            _ => {}
        }
    }
}

impl HirVisit for ReassignedTerms {
    fn visit_expr(&mut self, e: &HirExpr) {
        match e.kind.write() {
            Some(ExprWrite::Place(target)) => self.note_target(target),
            // `&q`: `q`'s value can change through the resulting pointer.
            Some(ExprWrite::AddrOf(operand)) => self.note_operand(operand),
            None => {}
        }
        walk_hir_expr(self, e);
    }
}

/// The affine form `base + off` of an index expression, over a bare binding
/// base (`a[i]` → `(i, 0)`, `a[i + 2]` → `(i, 2)`, `a[i - 1]` → `(i, -1)`), or
/// `None` for any other shape (a call, a nested index, `k * i`). Mirrors
/// `bounds_redundancy::access::affine_of` — an unmodelled index is untracked.
///
/// A literal index `a[7]` is `κ0 + 7`: its upper half is a fact about the
/// length alone, which a caller can supply when the buffer is a parameter.
pub(crate) fn affine_index(idx: &HirExpr, recv: Option<ParamId>) -> Option<(Term, i128)> {
    if let Some(t) = base_term(idx, recv) {
        return Some((t, 0));
    }
    if let Some(k) = int_lit(idx.peel_widening_int_casts()) {
        return Some((Term::Zero, k));
    }
    let HirExprKind::ArithBinary(b) = &idx.peel_widening_int_casts().kind else {
        return None;
    };
    match b.op {
        ArithOp::Add => {
            if let (Some(t), Some(k)) = (base_term(&b.lhs, recv), int_lit(&b.rhs)) {
                return Some((t, k));
            }
            if let (Some(k), Some(t)) = (int_lit(&b.lhs), base_term(&b.rhs, recv)) {
                return Some((t, k));
            }
            None
        }
        // `base - k`; a `- i64::MIN` offset overflows on negation and is dropped.
        ArithOp::Sub => {
            let (Some(t), Some(k)) = (base_term(&b.lhs, recv), int_lit(&b.rhs)) else {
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
/// (`relational::run`); this only recognises the shape and hands back both
/// terms.
///
/// Returns `(base, shift, off)`. Order is not normalised — the consumer must
/// hold for *either* assignment, since `a[i + n]` and `a[n + i]` are one shape.
pub(crate) fn shifted_index(idx: &HirExpr, recv: Option<ParamId>) -> Option<(Term, Term, i128)> {
    let HirExprKind::ArithBinary(b) = &idx.peel_widening_int_casts().kind else {
        return None;
    };
    if !matches!(b.op, ArithOp::Add) {
        return None;
    }
    // `x + y` with both sides tracked. A constant on either side is already
    // `affine_index`'s job, and `base_term` never matches one.
    if let (Some(base), Some(shift)) = (base_term(&b.lhs, recv), base_term(&b.rhs, recv)) {
        return Some((base, shift, 0));
    }
    // `(x + y) + k` / `k + (x + y)` — the same shape carrying a constant too.
    if let (Some((base, shift, off)), Some(k)) = (shifted_index(&b.lhs, recv), int_lit(&b.rhs)) {
        return off.checked_add(k).map(|o| (base, shift, o));
    }
    if let (Some(k), Some((base, shift, off))) = (int_lit(&b.lhs), shifted_index(&b.rhs, recv)) {
        return off.checked_add(k).map(|o| (base, shift, o));
    }
    None
}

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
fn base_term(e: &HirExpr, recv: Option<ParamId>) -> Option<Term> {
    match &e.peel_widening_int_casts().kind {
        HirExprKind::Local(id) => Some(Term::Local(id.0)),
        HirExprKind::Param(id) => Some(Term::Param(id.0)),
        HirExprKind::Field(f) if is_self(&f.receiver, recv) => Some(Term::Field(f.index)),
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
pub(crate) fn lvalue_term(
    lv: &HirLValue,
    aliases: &HashSet<u32>,
    recv: Option<ParamId>,
) -> Option<Term> {
    match lv {
        HirLValue::Local(id) => Some(Term::Local(id.0)),
        HirLValue::Param(id) => Some(Term::Param(id.0)),
        // Seed a self-field relation only for a store that genuinely writes
        // `self`'s field — `self.f` or `alias.f` (alias == self). A store to
        // *another* instance's field must NOT seed `self.f == rhs` (it is false);
        // the kill path handles it separately.
        HirLValue::Field {
            receiver, index, ..
        } if is_self_or_alias(receiver, aliases, recv) => Some(Term::Field(*index)),
        HirLValue::Field { .. }
        | HirLValue::Index { .. }
        | HirLValue::Deref(_)
        | HirLValue::Error => None,
    }
}

/// The length term of an assignment target — `FieldLen(idx)` for a self buffer
/// field, `Len(place)` for a bare buffer binding — for the malloc-length
/// equality `length(target) == count`.
pub(crate) fn len_of_target(t: Term) -> Option<Term> {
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

/// Collect what every store in an expression subtree overwrites (`=`, `op=`,
/// `++`/`--`, `&x`), descending through the exhaustive [`HirVisit`] walk so a nested
/// write (a call argument, a value block) is still caught.
///
/// *Which* expressions write is [`axle_hir::HirExprKind::write`]'s answer. A
/// kill set that misses a write keeps a stale relation alive, which is how a
/// proven bound outlives the fact it rested on, so the enumeration is
/// deliberately somewhere a new expression kind cannot slip past it.
pub(crate) fn collect_writes(expr: &HirExpr, out: &mut Vec<Overwrite>, recv: Option<ParamId>) {
    struct WriteWalk<'a> {
        out: &'a mut Vec<Overwrite>,
        recv: Option<ParamId>,
    }
    impl HirVisit for WriteWalk<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            match expr.kind.write() {
                Some(ExprWrite::Place(lv)) => self.out.extend(lvalue_overwrite(lv)),
                Some(ExprWrite::AddrOf(inner)) => {
                    self.out.extend(escaped_overwrite(inner, self.recv))
                }
                None => {}
            }
            walk_hir_expr(self, expr);
        }
    }
    WriteWalk { out, recv }.visit_expr(expr);
}

/// What a store into `lv` overwrites.
///
/// A field store names its field, whatever the receiver: `self`, a local
/// alias of a guarded place, a field path or another instance all reach the
/// same storage, and only the field index survives every spelling. An element
/// store moves no binding, no field and no length.
fn lvalue_overwrite(lv: &HirLValue) -> Option<Overwrite> {
    match lv {
        HirLValue::Local(id) => Some(Overwrite::Binding(Term::Local(id.0))),
        HirLValue::Param(id) => Some(Overwrite::Binding(Term::Param(id.0))),
        HirLValue::Field { index, origin, .. } => Some(Overwrite::Field(FieldSlot {
            origin: *origin,
            index: *index,
        })),
        HirLValue::Deref(_) => Some(Overwrite::AnyField),
        HirLValue::Index { .. } | HirLValue::Error => None,
    }
}

/// What taking the address of `inner` may later overwrite: the binding it
/// names, or the field it reads, through a pointer the analysis does not
/// follow.
fn escaped_overwrite(inner: &HirExpr, recv: Option<ParamId>) -> Option<Overwrite> {
    if let HirExprKind::Field(f) | HirExprKind::SafeField(f) = &inner.kind {
        return Some(Overwrite::Field(f.slot()));
    }
    operand_term(inner, recv)
        .and_then(term_binding)
        .map(Overwrite::Binding)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        HirArithBinary, HirFieldExpr, HirNodeId, HirType, LocalId, ScalarSignedness, TypeId,
    };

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
        assert_eq!(affine_index(&local(3), None), Some((Term::Local(3), 0)));
    }

    #[test]
    fn test_affine_index_local_plus_and_literal_plus_local() {
        assert_eq!(
            affine_index(&arith(ArithOp::Add, local(1), lit(2)), None),
            Some((Term::Local(1), 2))
        );
        assert_eq!(
            affine_index(&arith(ArithOp::Add, lit(2), local(1)), None),
            Some((Term::Local(1), 2)),
            "literal + local commutes"
        );
    }

    #[test]
    fn test_affine_index_local_minus_literal_is_negative_offset() {
        assert_eq!(
            affine_index(&arith(ArithOp::Sub, local(1), lit(1)), None),
            Some((Term::Local(1), -1))
        );
    }

    #[test]
    fn test_affine_index_literal_is_an_offset_from_zero() {
        assert_eq!(affine_index(&lit(7), None), Some((Term::Zero, 7)));
        assert_eq!(affine_index(&lit(-1), None), Some((Term::Zero, -1)));
    }

    #[test]
    fn test_affine_index_non_affine_shapes_are_untracked() {
        // `5 * i` and `lit - local` are not affine offsets over a base binding.
        assert_eq!(
            affine_index(&arith(ArithOp::Mul, lit(5), local(1)), None),
            None
        );
        assert_eq!(
            affine_index(&arith(ArithOp::Sub, lit(4), local(1)), None),
            None
        );
    }

    fn field_store(receiver: HirExpr, index: u32) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(receiver),
            index,
            origin: TypeId::new(1),
            bytes: Default::default(),
        }
    }

    fn field_read(receiver: HirExpr, index: u32) -> HirExpr {
        node(HirExprKind::Field(HirFieldExpr::new(
            Box::new(receiver),
            index,
            TypeId::new(1),
        )))
    }

    /// Every spelling of a field store overwrites the same thing: the guarded
    /// name, a local alias of it, `self`, and a field path that reaches the
    /// object through another one. The path was the spelling that killed
    /// nothing, so a store into `h.bag.len` left `b.size()` standing.
    #[test]
    fn test_lvalue_overwrite_field_store_names_the_field_whatever_the_receiver() {
        let receivers = [
            local(7),
            local(8),
            node(HirExprKind::SelfExpr),
            field_read(local(9), 3),
        ];
        for receiver in receivers {
            let store = field_store(receiver, 2);
            let slot = FieldSlot {
                origin: TypeId::new(1),
                index: 2,
            };
            assert_eq!(lvalue_overwrite(&store), Some(Overwrite::Field(slot)));
        }
    }

    /// A store through a pointer may land in any field of any object.
    #[test]
    fn test_lvalue_overwrite_store_through_a_pointer_overwrites_any_field() {
        let store = HirLValue::Deref(Box::new(local(4)));
        assert_eq!(lvalue_overwrite(&store), Some(Overwrite::AnyField));
    }

    /// A binding store names the binding; an element store moves no binding,
    /// field or length.
    #[test]
    fn test_lvalue_overwrite_binding_and_element_stores() {
        let local_store = HirLValue::Local(LocalId::new(5));
        assert_eq!(
            lvalue_overwrite(&local_store),
            Some(Overwrite::Binding(Term::Local(5)))
        );
        let element = HirLValue::Index {
            receiver: Box::new(local(5)),
            idx: Box::new(lit(0)),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: Default::default(),
        };
        assert_eq!(lvalue_overwrite(&element), None);
    }

    /// `&b.len` lets a later store through the pointer reach the field, so the
    /// escape overwrites it; `&x` overwrites the binding.
    #[test]
    fn test_escaped_overwrite_of_a_field_and_of_a_binding() {
        assert_eq!(
            escaped_overwrite(&field_read(local(7), 1), None),
            Some(Overwrite::Field(FieldSlot {
                origin: TypeId::new(1),
                index: 1,
            }))
        );
        assert_eq!(
            escaped_overwrite(&local(7), None),
            Some(Overwrite::Binding(Term::Local(7)))
        );
    }
}
