//! The decision fields an expression carries — enumerated once, for everyone.
//!
//! # Pipeline role
//!
//! Sema decides and stamps; codegen reads and never re-derives (CONV-001). The
//! set of *stamped fields* is therefore a contract, and more than one consumer
//! needs to walk it: the annotated HIR dump renders them, and the schedule
//! observer hashes them to tell whether a pass changed anything a later stage
//! reads.
//!
//! Those consumers live in different crates, and enumerating the fields
//! separately in each is not merely duplication — it is a silent failure mode
//! with a direction. A field added to the dump but missed by the fingerprint
//! makes the observer report "this pass changed nothing" about a pass that
//! changed exactly that field, which is a wrong answer wearing the shape of a
//! right one. One enumeration, and a new field reaches every consumer at once.
//!
//! This covers the decisions stamped on an **expression**. The three other
//! levels a decision can be stamped at — a local, a function, and a
//! program-level side table such as [`crate::HirProgram::div_guard_safe`] —
//! are enumerated by [`crate::program::hash_program`], for the same reason and
//! against the same failure.
//!
//! # Shape
//!
//! A callback rather than a returned collection: the fingerprint runs this over
//! the whole program once per scheduled pass, and a `Vec` per node would be
//! allocation the consumer never keeps.

use crate::{HirExpr, HirExprKind};

/// One stamped decision on one node.
pub struct Field {
    /// Short name, as the annotated dump prints it.
    pub name: &'static str,
    /// The verdict itself.
    pub value: String,
    /// `[Pass: Reason]` when the field is [`Stamped`](crate::Stamped), `None`
    /// for a bare field. The absence is information: it says the decision has
    /// no attributable proof, not that none was made.
    pub provenance: Option<String>,
}

impl Field {
    fn bare(name: &'static str, value: String) -> Self {
        Field {
            name,
            value,
            provenance: None,
        }
    }
}

/// Call `f` once per decision field `expr` carries, in a stable order.
///
/// Only the node's own fields — descent belongs to the caller, which knows
/// whether it wants one node, a statement, or the program.
pub fn for_each(expr: &HirExpr, mut f: impl FnMut(Field)) {
    match &expr.kind {
        HirExprKind::Index(i) => {
            f(Field::bare("check", format!("{:?}", i.check)));
            f(Field::bare("len", format!("{:?}", i.len_source)));
            f(Field::bare("idx", format!("{:?}", i.idx_signedness)));
        }
        HirExprKind::ArrayLen(l) => f(Field::bare("len", format!("{:?}", l.len_source))),
        // The presence of the node *is* the decision; it carries no field a
        // later pass could change without minting or removing the node itself.
        HirExprKind::Prefetch(_) => {}
        HirExprKind::Cast(c) => f(Field {
            name: "narrowing_fit",
            value: format!("{:?}", c.narrowing_fit.value),
            provenance: c.narrowing_fit.provenance(),
        }),
        HirExprKind::ArithBinary(b) => {
            if let Some(div) = &b.div {
                f(Field {
                    name: "div_guard",
                    value: format!("{:?}", div.guard.value),
                    provenance: div.guard.provenance(),
                });
            }
        }
        HirExprKind::Call(c) => {
            f(Field::bare("fault", format!("{:?}", c.effect.fault())));
            f(Field::bare("tail", format!("{:?}", c.effect.tail_position)));
        }
        HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) | HirExprKind::StackAlloc(a) => {
            f(Field::bare("alloc", format!("{:?}", a.strategy)));
        }
        HirExprKind::ArenaAlloc(a) => f(Field::bare("alloc", format!("{:?}", a.strategy))),
        HirExprKind::MallocArray(m) => {
            f(Field::bare("alloc", format!("{:?}", m.strategy)));
            f(Field::bare("count_check", format!("{:?}", m.runtime_check)));
        }
        // Enumerated rather than left to a wildcard, and deliberately: this is
        // the stamped-field contract, so a new expression kind that carries a
        // decision must break this match until someone says what it decides.
        // A `_` would let it compile and report nothing — the annotated dump
        // silent about it, the observer blind to the pass that writes it.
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
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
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
        | HirExprKind::Error => {}
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use crate::decision::fields::for_each;
    use crate::{HirExpr, HirExprKind, HirNodeId, HirType};

    /// A node with nothing stamped on it yields nothing — the enumeration is
    /// the decisions, not the shapes.
    ///
    /// The stamped cases are covered where a real front end produces them
    /// (`axle_sema::pretty::hir_dump::decisions`): hand-building an indexed
    /// read here would only prove this file agrees with a model of sema, which
    /// is the failure mode the corpus exists to catch.
    #[test]
    fn test_for_each_undecided_node_yields_nothing() {
        let e = HirExpr {
            id: HirNodeId(1),
            kind: HirExprKind::IntLiteral(7),
            ty: HirType::I64,
            span: Span::dummy(),
        };
        let mut seen = 0;
        for_each(&e, |_| seen += 1);
        assert_eq!(seen, 0);
    }
}
