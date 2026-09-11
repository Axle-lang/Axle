//! Which expressions write, and what they write to — the single enumeration
//! every "does this body change that binding?" analysis rides.
//!
//! # Pipeline role
//!
//! An analysis that treats a binding as fixed over a region must first rule out
//! every write to it. Two of them do (`hir_passes::const_fold` propagating an
//! immutable `let`, `hir_analyses::len_source` folding a buffer's compile-time
//! count into an access's length source), and the relational engine's kill sets
//! ask the same question a third time. All three fail the same way: a write they
//! did not see becomes a value substituted, or a length assumed, that the running
//! program does not hold — a wrong constant, then a wrong bounds proof, then an
//! out-of-bounds access.
//!
//! Stating the answer here once makes the enumeration a *compiler-checked*
//! property rather than a claim each caller repeats. [`HirExprKind::write`]
//! matches exhaustively with no wildcard arm, so adding an expression kind that
//! carries an [`HirLValue`] breaks this build until it is classified. The
//! alternative — a `_ => None` in each caller — reads identically and is silently
//! wrong for exactly one commit, the one that adds the variant.
//!
//! # Entry / exit invariants
//!
//! Entry: any [`HirExpr`]. Exit: [`None`] iff the expression itself performs no
//! write; a caller still descends into subexpressions (through
//! [`crate::visitor::HirVisit`]) to reach nested ones.
//!
//! The classification is about the expression **node**, not its subtree: a call
//! whose argument contains an assignment answers [`None`] here, because the
//! assignment is its own node and the walk reaches it.

use crate::expr::{HirExpr, HirExprKind, HirLValue};

/// What an expression writes.
///
/// Two shapes because the language has two, and they need different treatment:
/// a store names its destination as a place, while handing out an address names
/// an operand and gives up on knowing what happens next.
#[derive(Debug, Clone, Copy)]
pub enum ExprWrite<'a> {
    /// A store to a place — `x = v`, `x op= v`, `x++`. The [`HirLValue`] is the
    /// destination; whether it rebinds a name or writes *through* one is the
    /// caller's distinction to make (see [`HirLValue`]'s variants).
    Place(&'a HirLValue),
    /// The address of an operand is handed out (`&x`). Nothing here bounds what
    /// is written through it, so a caller that tracks writes must treat the
    /// operand's root binding as written from this point on.
    AddrOf(&'a HirExpr),
}

impl HirExprKind {
    /// What this expression writes, or [`None`] when it writes nothing itself.
    ///
    /// # Exhaustive by construction
    /// The match below names every variant and carries no wildcard arm. That is
    /// the point of the function: a new expression kind that carries an
    /// [`HirLValue`] must be classified here or the workspace stops compiling,
    /// where a per-caller `_ => None` would read as "writes nothing" and be
    /// believed.
    ///
    /// # Direction of conservatism
    /// Over-reporting a write only declines an optimisation. **Under**-reporting
    /// one substitutes a value, or assumes a length, that the program does not
    /// hold — which downstream becomes an unguarded out-of-bounds access. A
    /// variant whose write-behaviour is unclear therefore belongs in the
    /// [`ExprWrite::AddrOf`] arm (treat the operand as written), never in the
    /// silent one.
    pub fn write(&self) -> Option<ExprWrite<'_>> {
        match self {
            // The three stores. Their target IS the write.
            HirExprKind::Assign(a) => Some(ExprWrite::Place(&a.target)),
            HirExprKind::Compound(c) => Some(ExprWrite::Place(&c.target)),
            HirExprKind::IncDec(d) => Some(ExprWrite::Place(&d.target)),
            // The address escape: the operand's binding may be written through
            // the pointer at any later point, by anything.
            HirExprKind::AddrOf(inner) => Some(ExprWrite::AddrOf(inner)),
            // Not the unclear case this arm's neighbour warns about: a
            // prefetch stores nothing, whatever its rw operand says. `rw = 1`
            // fetches the line for ownership; the store that follows is a
            // separate expression with its own write.
            HirExprKind::Prefetch(_) => None,

            // Everything else writes nothing *at this node*. Reads, literals and
            // pure constructions are obvious; the rest are enumerated because
            // exhaustiveness is the contract, and each is here because its own
            // payload holds no `HirLValue`:
            //
            // - allocations and aggregate constructions produce a fresh value;
            // - the refcount / ownership-transition nodes mutate a *header*, not
            //   a binding, so no name changes what it denotes;
            // - the concurrency nodes write only inside a body the walk reaches
            //   as its own statements;
            // - `Deref` is a read through a pointer (the write form is `Assign`
            //   with a `HirLValue::Deref` target).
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
            | HirExprKind::Deref(_)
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
            | HirExprKind::TaskIsAlive(_)
            | HirExprKind::FutureIsDone(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Error => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{HirAssignExpr, HirNodeId, HirType, LocalId};

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), HirType::I32, kind)
    }

    #[test]
    fn test_write_assign_reports_its_target_place() {
        let e = expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(4)),
            value: Box::new(expr(HirExprKind::IntLiteral(1))),
        }));
        match e.kind.write() {
            Some(ExprWrite::Place(HirLValue::Local(id))) => assert_eq!(id.0, 4),
            other => panic!("expected the assign target, got {other:?}"),
        }
    }

    #[test]
    fn test_write_addr_of_reports_its_operand() {
        let e = expr(HirExprKind::AddrOf(Box::new(expr(HirExprKind::Local(
            LocalId::new(2),
        )))));
        match e.kind.write() {
            Some(ExprWrite::AddrOf(inner)) => {
                assert!(matches!(inner.kind, HirExprKind::Local(id) if id.0 == 2))
            }
            other => panic!("expected the address operand, got {other:?}"),
        }
    }

    #[test]
    fn test_write_a_read_through_a_place_is_not_a_write() {
        // The error case: reading `*p` or `a[i]` must not read as a write, or
        // every consumer would decline every fold. The write forms are `Assign`
        // with a `Deref` / `Index` target, which is a different node.
        let deref = expr(HirExprKind::Deref(Box::new(expr(HirExprKind::Local(
            LocalId::new(1),
        )))));
        assert!(deref.kind.write().is_none());
        let call = expr(HirExprKind::Error);
        assert!(call.kind.write().is_none());
    }
}
