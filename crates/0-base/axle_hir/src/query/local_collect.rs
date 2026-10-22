//! Shared HIR-walk collectors — the reusable "walk a subtree, gather the
//! locals" helpers that retire per-consumer bespoke `impl HirVisit`
//! structs. A consumer wanting the set of locals a value reads calls
//! [`collect_local_reads`] instead of re-declaring a one-off visitor.
//!
//! Lives in `axle_hir` (L1): a pure HIR walk over `HirExpr` / `HirBlock`,
//! usable by any HIR consumer.

use std::collections::HashSet;

use crate::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use crate::{
    CaptureSource, ExprWrite, HirBlock, HirExpr, HirExprKind, HirLValue, LocalId, ParamId,
};

/// Tracks whether a specific local binding escapes the block being walked.
struct Escape {
    binding: LocalId,
    escapes: bool,
}
/// Where a read of the tracked binding sits inside one expression node.
/// A **total, infallible** classification: [`Escape::classify`] maps every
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
    /// Classify `expr` against the tracked binding. Total and infallible —
    /// enumerated with no `_`, so a new `HirExprKind` must be classified
    /// here rather than silently defaulting (CONV-003/028).
    fn classify<'a>(&self, expr: &'a HirExpr) -> BoundRead<'a> {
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
            | HirExprKind::MallocArray(_)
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
            | HirExprKind::Lambda(_)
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
        match self.classify(expr) {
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
/// Does `local` escape `block` **as a whole value** — i.e. is its pointer read
/// anywhere the reference could outlive `block`, rather than only to reach one
/// of its own fields/elements?
///
/// Conservative and sound: a read of `local` counts as an escape **unless** it
/// is the immediate receiver of a field (`local.f`), safe-field (`local?.f`),
/// or index (`local[i]`) access — those extract a separate value, leaving the
/// object pointer contained. Every other occurrence — a bare read fed to a
/// call / return / throw / store / aggregate / `&local`, or a capture into a
/// closure / `spawn` — is treated as an escape. The walker only ever *widens*
/// the escaping set (an unrecognised position is reached through
/// [`walk_hir_expr`] and its bare read flagged), so the answer errs toward
/// `true`: a false positive keeps a resource live (a benign leak), never frees
/// one still reachable.
///
/// The sole consumer is the catch-binding ownership stamp
/// (`hir_builder`'s try/catch lowering → `HirCatchClause::binding_owned`): the
/// caught exception object may be freed at the handler's scope exit only when
/// its binding does not escape the handler.
pub fn value_escapes_block(block: &HirBlock, local: LocalId) -> bool {
    let mut e = Escape {
        binding: local,
        escapes: false,
    };
    walk_hir_block(&mut e, block);
    e.escapes
}

/// Every `LocalId` that appears as a read (a `Local(id)` expression)
/// anywhere in `expr`'s subtree. Write targets are *not* included — a
/// consumer that also needs assignment lvalues wants a different walk.
pub fn collect_local_reads(expr: &HirExpr) -> HashSet<LocalId> {
    struct Reads {
        locals: HashSet<LocalId>,
    }
    impl HirVisit for Reads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = expr.kind {
                self.locals.insert(id);
            }
            walk_hir_expr(self, expr);
        }
        fn visit_capture_source(&mut self, source: &crate::CaptureSource) {
            // A closure captures its source binding by reading it in the
            // creating frame — count a captured local as a read.
            if let CaptureSource::Local(id) = source {
                self.locals.insert(*id);
            }
        }
    }
    let mut r = Reads {
        locals: HashSet::new(),
    };
    r.visit_expr(expr);
    r.locals
}

/// Every `LocalId` written (an assignment target whose root resolves to a
/// bare local) anywhere in `block`. A `Field` / `Index` / `Deref` write
/// reaches its root through a receiver the canonical descent visits as a
/// read, so only a direct `Local` write target lands here.
pub fn collect_local_writes(block: &HirBlock) -> HashSet<LocalId> {
    struct Writes {
        locals: HashSet<LocalId>,
    }
    impl HirVisit for Writes {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let Some(id) = expr.lvalue_write_target().and_then(HirLValue::as_local) {
                self.locals.insert(id);
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut w = Writes {
        locals: HashSet::new(),
    };
    walk_hir_block(&mut w, block);
    w.locals
}

/// Record into `locals` / `params` any *binding* reassignment or address-of
/// `expr` performs at its own node (`x = …`, `x += …`, `x++`, `&x`). A write
/// *through* a binding (`obj.f = …`, `arr[i] = …`, `*p = …`) leaves the
/// binding's own value intact and is ignored; an address-taken local or
/// parameter IS a write, since the pointer may store through it.
///
/// *Which* expressions write is [`HirExprKind::write`]'s answer, never a list
/// restated here: that match is exhaustive, so an expression kind that starts
/// carrying a place breaks its build until it is classified. Spelled as a
/// second hand-rolled `match` it would have an invisible "writes nothing" and a
/// missed variant would read exactly like a binding nothing reassigns.
///
/// This is the "binding-write" set — DISTINCT from [`collect_local_writes`],
/// which tracks only bare `Local` targets (no params, no `AddrOf`). Keep
/// them apart: a caller wanting the invariance/stability write-set needs the
/// params + address-of; one wanting definite-assignment locals does not.
pub fn record_binding_write(
    expr: &HirExpr,
    locals: &mut HashSet<LocalId>,
    params: &mut HashSet<ParamId>,
) {
    match expr.kind.write() {
        Some(ExprWrite::Place(target)) => match target {
            HirLValue::Local(l) => {
                locals.insert(*l);
            }
            HirLValue::Param(p) => {
                params.insert(*p);
            }
            // A store *through* a place changes the pointee, never the binding
            // that names it; `Error` never reaches a consumer.
            HirLValue::Field { .. }
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => {}
        },
        // `&x` hands the address out; anything may store through it, so the
        // operand's root binding is written from here on. `&x.field` names the
        // pointee, not the binding, so only a bare leaf counts.
        Some(ExprWrite::AddrOf(inner)) => {
            if let HirExprKind::Local(l) = &inner.kind {
                locals.insert(*l);
            } else if let HirExprKind::Param(p) = &inner.kind {
                params.insert(*p);
            }
        }
        None => {}
    }
}

/// The [`BindingWrites`] set of a whole `block` — one walk
/// applying [`record_binding_write`] at every node, so every consumer of "may
/// this binding be treated as fixed?" reads one answer.
///
/// **Which way it errs.** Over-reporting a write only declines a fold;
/// *under*-reporting one substitutes a value the running program does not hold,
/// which downstream becomes a wrong bounds proof and then an out-of-bounds
/// access. Every unclassified shape therefore counts as a write.
pub fn collect_binding_writes(block: &HirBlock) -> BindingWrites {
    let mut writes = BindingWrites::default();
    walk_hir_block(&mut writes, block);
    writes
}

impl HirVisit for BindingWrites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        record_binding_write(expr, &mut self.locals, &mut self.params);
        walk_hir_expr(self, expr);
    }
}

/// The bindings a body reassigns or takes the address of
/// ([`collect_binding_writes`]).
#[derive(Debug, Default)]
pub struct BindingWrites {
    /// Locals reassigned or address-taken.
    pub locals: HashSet<LocalId>,
    /// Parameters reassigned or address-taken.
    pub params: HashSet<ParamId>,
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::expr::HirFieldExpr;
    use crate::ids::TypeId;
    use crate::{HirNodeId, HirStmt, HirStmtKind, HirType};

    fn expr(id: u32, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(id), Span::dummy(), HirType::I32, kind)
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
        assert_eq!(collect_local_reads(&e), HashSet::from([LocalId::new(5)]));
    }

    #[test]
    fn a_non_local_leaf_collects_nothing() {
        let lit = expr(1, HirExprKind::IntLiteral(0));
        assert!(collect_local_reads(&lit).is_empty());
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
}
