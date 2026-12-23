//! Shared HIR-walk collectors — the reusable "walk a subtree, gather the
//! locals" helpers that retire per-consumer bespoke `impl HirVisit`
//! structs. A consumer wanting the set of locals a value reads calls
//! [`HirExpr::local_reads`] instead of re-declaring a one-off visitor.
//!
//! Lives in `axle_hir` (L1): a pure HIR walk over `HirExpr` / `HirBlock`,
//! usable by any HIR consumer.

use std::collections::HashSet;

use axle_hir_core::ids::{LocalId, ParamId};

use crate::expr::{CaptureSource, HirExpr, HirExprKind, RootBinding, WriteReach};
use crate::query::Probe;
use crate::stmt::{HirBlock, HirStmt};
use crate::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Tracks whether a specific local binding escapes the block being walked.
struct Escape {
    binding: LocalId,
    escapes: bool,
}
/// Where a read of the tracked binding sits inside one expression node.
/// A **total, infallible** classification: [`Escape::read_of_binding`] maps every
/// `HirExprKind` to exactly one variant and cannot panic, so the walker
/// reasons over these four cases instead of the whole HIR surface.
enum BoundRead<'a> {
    /// A bare whole-value read of the binding (`binding`) — it escapes.
    Whole,
    /// A contained field read (`binding.f` / `binding?.f`): the receiver
    /// is not itself an escaping read and a field access has no other
    /// child expressions, so the walk stops here.
    Field,
    /// A contained element read (`binding[i]`): the receiver is contained,
    /// but the index expression may still read the binding and is visited.
    Indexed(&'a HirExpr),
    /// Not a direct read of the binding — descend into the children, one
    /// of which may read it.
    Descend,
}
impl Escape {
    fn is_binding(&self, expr: &HirExpr) -> bool {
        matches!(&expr.kind, HirExprKind::Local(id) if *id == self.binding)
    }
    /// How `expr` reads the tracked binding. Total and infallible —
    /// enumerated with no `_`, so a new `HirExprKind` must be classified
    /// here rather than silently defaulting (CONV-003/028).
    fn read_of_binding<'a>(&self, expr: &'a HirExpr) -> BoundRead<'a> {
        match &expr.kind {
            // The address is a place expression that may name the binding, so the
            // walk descends into it. This asks about *escape*, and a prefetch is
            // the one address-taking shape that does not escape: nothing keeps the
            // pointer, so a read inside it is contained like any other.
            HirExprKind::Prefetch(_) => BoundRead::Descend,
            HirExprKind::Local(id) if *id == self.binding => BoundRead::Whole,
            HirExprKind::Field(f) | HirExprKind::SafeField(f) if self.is_binding(&f.receiver) => {
                BoundRead::Field
            }
            HirExprKind::Index(ix) if self.is_binding(&ix.receiver) => {
                BoundRead::Indexed(ix.idx.as_ref())
            }
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => BoundRead::Descend,
        }
    }
}
impl HirVisit for Escape {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // `escapes` moves false → true monotonically, so continuing the
        // walk after it is set only re-confirms it — the final value is
        // the same with or without an early-out.
        match self.read_of_binding(expr) {
            BoundRead::Whole => self.escapes = true,
            BoundRead::Field => {}
            BoundRead::Indexed(idx) => self.visit_expr(idx),
            BoundRead::Descend => walk_hir_expr(self, expr),
        }
    }
    fn visit_capture_source(&mut self, source: &CaptureSource) {
        // A closure / `spawn` that captures the binding can outlive the
        // block — the plain expression walk never surfaces the captured
        // local as a `Local` read, so this hook is where it is caught.
        match source {
            CaptureSource::Local(id) if *id == self.binding => self.escapes = true,
            CaptureSource::Local(_) | CaptureSource::Param(_) | CaptureSource::SelfRecv => {}
        }
    }
}

/// Does `local` escape `block` **as a whole value**: is its pointer read
/// anywhere the reference could outlive `block`, rather than only to reach one
/// of its own fields or elements?
///
/// A read counts as an escape unless it is the immediate receiver of a field
/// (`local.f`), safe-field (`local?.f`) or index (`local[i]`) access, which
/// extract a separate value. Any other occurrence — a bare read fed to a call,
/// return, throw, store or aggregate, `&local`, or a capture into a closure or
/// `spawn` — is one. An unrecognised position is reached through
/// [`walk_hir_expr`] and flagged, so the answer errs toward `true`: a false
/// positive keeps a resource live (a leak), never frees one still reachable.
///
/// Its one consumer is the catch-binding ownership stamp
/// (`HirCatchClause::binding_owned`): the caught exception may be freed at the
/// handler's exit only when its binding does not escape the handler.
pub fn value_escapes_block(block: &HirBlock, local: LocalId) -> bool {
    let mut e = Escape {
        binding: local,
        escapes: false,
    };
    walk_hir_block(&mut e, block);
    e.escapes
}

impl HirExpr {
    /// Every `LocalId` that appears as a read (a `Local(id)` expression)
    /// anywhere in this expression's subtree. Write targets are *not* included —
    /// a consumer that also needs assignment lvalues wants a different walk.
    pub fn local_reads(&self) -> HashSet<LocalId> {
        self.binding_reads().locals
    }

    /// Every local and parameter read anywhere in this expression's subtree —
    /// [`HirExpr::local_reads`] with the parameters alongside. Write targets are
    /// not included.
    pub fn binding_reads(&self) -> BindingReads {
        let mut reads = BindingReads::default();
        reads.visit_expr(self);
        reads
    }
}

/// The bindings an expression reads ([`HirExpr::binding_reads`]).
#[derive(Debug, Default)]
pub struct BindingReads {
    /// Locals read.
    pub locals: HashSet<LocalId>,
    /// Parameters read.
    pub params: HashSet<ParamId>,
}

impl BindingReads {
    /// Whether none of these reads is among `writes`: the expression answers the
    /// same after code that performs exactly those writes.
    pub fn is_disjoint_from(&self, writes: &BindingWrites) -> bool {
        self.locals.is_disjoint(&writes.locals) && self.params.is_disjoint(&writes.params)
    }
}

impl HirVisit for BindingReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Local(id) = expr.kind {
            self.locals.insert(id);
        }
        if let HirExprKind::Param(id) = expr.kind {
            self.params.insert(id);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        // A closure captures its source binding by reading it in the creating
        // frame — count a captured binding as a read.
        match source {
            CaptureSource::Local(id) => {
                self.locals.insert(*id);
            }
            CaptureSource::Param(id) => {
                self.params.insert(*id);
            }
            CaptureSource::SelfRecv => {}
        }
    }
}

impl HirBlock {
    /// Every `LocalId` written (an assignment target whose root resolves to a
    /// bare local) anywhere in this block. A `Field` / `Index` / `Deref` write
    /// reaches its root through a receiver the canonical descent visits as a
    /// read, so only a direct `Local` write target lands here.
    pub fn local_writes(&self) -> HashSet<LocalId> {
        struct Writes {
            locals: HashSet<LocalId>,
        }
        impl HirVisit for Writes {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let Some(id) = expr.written_local() {
                    self.locals.insert(id);
                }
                walk_hir_expr(self, expr);
            }
        }
        let mut w = Writes {
            locals: HashSet::new(),
        };
        walk_hir_block(&mut w, self);
        w.locals
    }
}

/// Record into `locals` / `params` any *binding* reassignment or address-of
/// `expr` performs at its own node (`x = …`, `x += …`, `x++`, `&x`). A write
/// *through* a binding (`obj.f = …`, `arr[i] = …`, `*p = …`) leaves the
/// binding's own value intact and is ignored; an address-taken local or
/// parameter IS a write, since the pointer may store through it.
///
/// *Which* expressions write is [`HirExprKind::write`]'s answer and *which
/// binding* one reaches is [`crate::expr::ExprWrite::binding`] at [`WriteReach::Rebinding`];
/// both matches are exhaustive, so an expression kind that starts carrying a
/// place breaks their build until it is classified.
///
/// This is the "binding-write" set — DISTINCT from [`HirBlock::local_writes`],
/// which tracks only bare `Local` targets (no params, no `AddrOf`). Keep
/// them apart: a caller wanting the invariance/stability write-set needs the
/// params + address-of; one wanting definite-assignment locals does not.
pub fn record_binding_write(
    expr: &HirExpr,
    locals: &mut HashSet<LocalId>,
    params: &mut HashSet<ParamId>,
) {
    let Some(write) = expr.kind.write() else {
        return;
    };
    match write.binding(WriteReach::Rebinding) {
        Some(RootBinding::Local(id)) => {
            locals.insert(id);
        }
        Some(RootBinding::Param(id)) => {
            params.insert(id);
        }
        None => {}
    }
}

impl HirBlock {
    /// The [`BindingWrites`] set of this whole block — one walk applying
    /// [`record_binding_write`] at every node, so every consumer of "may this
    /// binding be treated as fixed?" reads one answer.
    ///
    /// **Which way it errs.** Over-reporting a write only declines a fold;
    /// *under*-reporting one substitutes a value the running program does not
    /// hold, which downstream becomes a wrong bounds proof and then an
    /// out-of-bounds access. Every unclassified shape therefore counts as a
    /// write.
    pub fn binding_writes(&self) -> BindingWrites {
        let mut writes = BindingWrites::default();
        walk_hir_block(&mut writes, self);
        writes
    }
}

impl HirStmt {
    /// The [`BindingWrites`] set of this statement's whole subtree — the
    /// statement twin of [`HirBlock::binding_writes`], with the same per-node
    /// rule ([`record_binding_write`]).
    pub fn binding_writes(&self) -> BindingWrites {
        let mut writes = BindingWrites::default();
        writes.visit_stmt(self);
        writes
    }
}

impl HirExpr {
    /// The [`BindingWrites`] set of this expression's whole subtree — the
    /// expression twin of [`HirBlock::binding_writes`].
    pub fn binding_writes(&self) -> BindingWrites {
        let mut writes = BindingWrites::default();
        writes.visit_expr(self);
        writes
    }
}

impl HirExpr {
    /// Whether evaluating this expression reads the value of a binding `admits`
    /// accepts. The address of a binding (`&x`) reads no value, so it is
    /// skipped.
    pub fn reads_binding_where(&self, admits: impl Fn(RootBinding) -> bool) -> bool {
        self.any_expr(|node| {
            if let HirExprKind::AddrOf(place) = &node.kind {
                if place.is_binding_place() {
                    return Probe::Skip;
                }
            }
            let local = node.reads_local().map(RootBinding::Local);
            let param = node.reads_param().map(RootBinding::Param);
            Probe::found_when(local.or(param).is_some_and(&admits))
        })
    }
}

impl HirVisit for BindingWrites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        record_binding_write(expr, &mut self.locals, &mut self.params);
        walk_hir_expr(self, expr);
    }
}

/// The bindings a body reassigns or takes the address of
/// ([`HirBlock::binding_writes`]).
#[derive(Debug, Clone, Default)]
pub struct BindingWrites {
    /// Locals reassigned or address-taken.
    pub locals: HashSet<LocalId>,
    /// Parameters reassigned or address-taken.
    pub params: HashSet<ParamId>,
}

impl BindingWrites {
    /// `true` when `root` is among the names written.
    pub fn contains(&self, root: RootBinding) -> bool {
        match root {
            RootBinding::Local(id) => self.locals.contains(&id),
            RootBinding::Param(id) => self.params.contains(&id),
        }
    }

    /// `true` when `value` is a plain read of a local or a parameter written
    /// here, so reading it again may see another value.
    pub fn rewrites(&self, value: &HirExpr) -> bool {
        let local = value.reads_local().map(RootBinding::Local);
        let param = value.reads_param().map(RootBinding::Param);
        local.or(param).is_some_and(|root| self.contains(root))
    }

    /// Whether evaluating `expr` reads a binding written here.
    pub fn is_read_by(&self, expr: &HirExpr) -> bool {
        !self.is_empty() && expr.reads_binding_where(|root| self.contains(root))
    }

    /// For each of `operands`, evaluated in this order, what is written once it
    /// has been: by the operands after it, then by `beyond`.
    ///
    /// What asks is a rewrite that moves a later operand ahead: an operand left
    /// behind may only read what none of these writes.
    pub fn after_each<'e>(
        operands: impl DoubleEndedIterator<Item = &'e HirExpr>,
        beyond: BindingWrites,
    ) -> Vec<BindingWrites> {
        let mut written = beyond;
        let mut after: Vec<BindingWrites> = operands
            .rev()
            .map(|operand| {
                let once_it_ran = written.clone();
                written.visit_expr(operand);
                once_it_ran
            })
            .collect();
        after.reverse();
        after
    }

    /// `true` when nothing is written.
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.params.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ops::UnaryOp;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{HirAssignExpr, HirLValue};
    use crate::expr::{HirFieldExpr, HirUnaryExpr};
    use crate::stmt::HirStmtKind;

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I32, kind)
    }

    fn local(id: u32) -> HirExpr {
        expr(id, HirExprKind::Local(LocalId::new(id)))
    }

    fn assign(target: HirLValue) -> HirExpr {
        expr(
            1,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(expr(2, HirExprKind::IntLiteral(0))),
            }),
        )
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    #[test]
    fn test_binding_writes_contains_answers_by_the_kind_of_the_binding() {
        let mut writes = BindingWrites::default();
        assert!(writes.is_empty());
        writes.locals.insert(LocalId::new(1));
        assert!(!writes.is_empty());
        assert!(writes.contains(RootBinding::Local(LocalId::new(1))));
        assert!(!writes.contains(RootBinding::Param(ParamId::new(1))));
    }

    #[test]
    fn test_binding_writes_of_stmt_finds_a_nested_rebinding_and_an_address_of() {
        let call_arg = expr(3, HirExprKind::AddrOf(Box::new(local(5))));
        let block = expr(
            4,
            HirExprKind::Block(Box::new(HirBlock {
                stmts: vec![statement(assign(HirLValue::Local(LocalId::new(7))))],
                result: Some(Box::new(call_arg)),
                span: Span::dummy(),
            })),
        );
        let writes = statement(block).binding_writes();
        assert_eq!(
            writes.locals,
            HashSet::from([LocalId::new(7), LocalId::new(5)])
        );
        assert!(writes.params.is_empty());
    }

    #[test]
    fn test_binding_writes_of_expr_ignores_a_store_through_a_binding() {
        let store = assign(HirLValue::Deref(Box::new(local(3))));
        let writes = store.binding_writes();
        assert!(writes.locals.is_empty());
        assert!(writes.params.is_empty());
    }

    #[test]
    fn test_binding_reads_collects_locals_and_params_and_checks_disjointness() {
        let both = expr(
            3,
            HirExprKind::Block(Box::new(HirBlock {
                stmts: vec![statement(local(1))],
                result: Some(Box::new(expr(2, HirExprKind::Param(ParamId::new(4))))),
                span: Span::dummy(),
            })),
        );
        let reads = both.binding_reads();
        assert_eq!(reads.locals, HashSet::from([LocalId::new(1)]));
        assert_eq!(reads.params, HashSet::from([ParamId::new(4)]));
        let writes_param = assign(HirLValue::Param(ParamId::new(4))).binding_writes();
        let writes_other = assign(HirLValue::Local(LocalId::new(9))).binding_writes();
        assert!(!reads.is_disjoint_from(&writes_param));
        assert!(reads.is_disjoint_from(&writes_other));
    }

    #[test]
    fn test_binding_writes_of_expr_reports_a_param_reassignment() {
        let store = assign(HirLValue::Param(ParamId::new(2)));
        let writes = store.binding_writes();
        assert_eq!(writes.params, HashSet::from([ParamId::new(2)]));
    }

    /// `&p` hands out the address of a parameter's slot exactly as `&x` does a
    /// local's, and anything may store through it — so it is a write to `p`.
    #[test]
    fn test_record_binding_write_address_of_a_param_is_a_write() {
        let param = expr(2, HirExprKind::Param(ParamId::new(3)));
        let addr = expr(1, HirExprKind::AddrOf(Box::new(param)));
        let (mut locals, mut params) = (HashSet::new(), HashSet::new());
        record_binding_write(&addr, &mut locals, &mut params);
        assert!(params.contains(&ParamId::new(3)));
        assert!(locals.is_empty());
    }

    #[test]
    fn a_local_leaf_collects_its_id() {
        let e = expr(5, HirExprKind::Local(LocalId::new(5)));
        assert_eq!(e.local_reads(), HashSet::from([LocalId::new(5)]));
    }

    #[test]
    fn a_non_local_leaf_collects_nothing() {
        let lit = expr(1, HirExprKind::IntLiteral(0));
        assert!(lit.local_reads().is_empty());
    }

    fn block_with(e: HirExpr) -> HirBlock {
        HirBlock {
            stmts: vec![HirStmt::new(HirStmtKind::Expression(e), Span::dummy())],
            result: None,
            span: Span::dummy(),
        }
    }

    #[test]
    fn value_escapes_block_empty_body_does_not_escape() {
        let empty = HirBlock {
            stmts: vec![],
            result: None,
            span: Span::dummy(),
        };
        assert!(!value_escapes_block(&empty, LocalId::new(7)));
    }

    #[test]
    fn value_escapes_block_bare_whole_value_read_escapes() {
        // The binding read as a whole value escapes.
        let body = block_with(expr(1, HirExprKind::Local(LocalId::new(7))));
        assert!(value_escapes_block(&body, LocalId::new(7)));
    }

    #[test]
    fn value_escapes_block_field_read_of_binding_does_not_escape() {
        // `binding.f` extracts a field value; the object pointer is contained.
        let field = expr(
            2,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(expr(1, HirExprKind::Local(LocalId::new(7)))),
                0,
                TypeId::new(1),
            )),
        );
        let body = block_with(field);
        assert!(!value_escapes_block(&body, LocalId::new(7)));
    }

    #[test]
    fn value_escapes_block_unrelated_local_does_not_escape() {
        let body = block_with(expr(1, HirExprKind::Local(LocalId::new(9))));
        assert!(!value_escapes_block(&body, LocalId::new(7)));
    }

    /// Every kind of operand that reads, writes or lends one of two names.
    fn operand_alphabet() -> Vec<HirExpr> {
        const A: LocalId = LocalId::new(7);
        const P: ParamId = ParamId::new(3);
        let lent = |of| expr(20, HirExprKind::AddrOf(Box::new(of)));
        let twice = |e: HirExpr| {
            expr(
                21,
                HirExprKind::Unary(HirUnaryExpr {
                    op: UnaryOp::Neg,
                    operand: Box::new(e),
                    exactness: Default::default(),
                }),
            )
        };
        vec![
            expr(10, HirExprKind::IntLiteral(1)),
            expr(11, HirExprKind::Local(A)),
            expr(12, HirExprKind::Param(P)),
            assign(HirLValue::Local(A)),
            assign(HirLValue::Param(P)),
            lent(expr(13, HirExprKind::Local(A))),
            lent(expr(14, HirExprKind::Param(P))),
            twice(assign(HirLValue::Local(A))),
        ]
    }

    fn written_by_all<'e>(operands: impl Iterator<Item = &'e HirExpr>) -> BindingWrites {
        let mut written = BindingWrites::default();
        for operand in operands {
            let own = operand.binding_writes();
            written.locals.extend(own.locals);
            written.params.extend(own.params);
        }
        written
    }

    /// Over every triple of operands and every set written beyond them, each
    /// answer is the union of what the operands after it write, and what is
    /// beyond.
    #[test]
    fn test_after_each_is_the_union_of_what_follows_for_every_triple() {
        const BEYOND: LocalId = LocalId::new(99);
        let alphabet = operand_alphabet();
        for beyond in [HashSet::new(), HashSet::from([BEYOND])] {
            for (i, j, k) in triples(alphabet.len()) {
                let operands = [&alphabet[i], &alphabet[j], &alphabet[k]];
                let past = BindingWrites {
                    locals: beyond.clone(),
                    ..Default::default()
                };
                let after = BindingWrites::after_each(operands.into_iter(), past);
                assert_eq!(after.len(), operands.len());
                for (at, found) in after.iter().enumerate() {
                    let mut expected = written_by_all(operands[at + 1..].iter().copied());
                    expected.locals.extend(beyond.iter().copied());
                    assert_eq!(found.locals, expected.locals, "{at} of {i} {j} {k}");
                    assert_eq!(found.params, expected.params, "{at} of {i} {j} {k}");
                }
            }
        }
    }

    fn triples(len: usize) -> impl Iterator<Item = (usize, usize, usize)> {
        (0..len).flat_map(move |i| (0..len).flat_map(move |j| (0..len).map(move |k| (i, j, k))))
    }

    #[test]
    fn test_after_each_of_no_operand_is_empty() {
        let after = BindingWrites::after_each([].into_iter(), BindingWrites::default());
        assert!(after.is_empty());
    }
}
