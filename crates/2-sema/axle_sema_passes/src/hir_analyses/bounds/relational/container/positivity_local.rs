//! Whether every value a body can put in one local satisfies a caller's test.
//!
//! [`positivity`](super::positivity) proves a field `>= 1` from the shape of what is stored
//! into it, and a container's growth factor is routinely a local rather than a
//! literal: `let factor = 2; if (cap < LIMIT) { factor = 4; }` then
//! `__rehashInto(cap * factor)`. Reading only the literal shape, that product is
//! unproven, the field loses its `>= 1` floor, and with it `mask == cap - 1`
//! stops bounding anything — so every masked index in the class keeps a check.
//! The cost is invisible at the source: a growth policy rewritten from `cap * 2`
//! to `cap * factor` changes no behaviour and silently withdraws the elision.
//!
//! # Flow-insensitive by construction
//! The test is applied to *every* value the body can store into the local, so no
//! ordering of the writes can break the property, and where the local is read
//! never enters the answer — which is what lets this be a syntactic sweep rather
//! than a dataflow.
//!
//! # Which way it errs
//! The answer is `false` whenever the set of stored values is not enumerable from
//! this block alone: the local's address is taken, its value is mutated in place
//! (`+=`, `++`), it is captured into a closure environment or a lambda is present
//! at all (both bodies live outside this block), or it has no initialised
//! declaration here. Each of those leaves the field unproven, so the access keeps
//! its bounds check — the failure mode is a guard paid, never a guard dropped.
//!
//! The two channels that hand a local's storage to code this sweep cannot read
//! are taking its address and capturing it; both are refused structurally rather
//! than by reasoning about what `CaptureMode` supports.

use axle_hir::expr::{CaptureSource, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

/// `true` when `body` stores at least one value into `Local(id)`, every such
/// value satisfies `ok`, and no write escapes enumeration.
pub(crate) fn every_written_value(
    body: &HirBlock,
    id: u32,
    ok: impl FnMut(&HirExpr) -> bool,
) -> bool {
    let mut w = Walk {
        id,
        ok,
        writes: WriteSet::Unseen,
    };
    walk_hir_block(&mut w, body);
    w.writes == WriteSet::Proven
}

/// What the sweep has established about the values written into the local.
///
/// Precedence, strongest first: an unreadable write withdraws the answer
/// whatever else was seen, a refuted value beats the ones that passed, and a
/// local never written certifies nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteSet {
    /// A write this sweep cannot read as a value — the set is then not
    /// enumerable and the whole answer is withdrawn.
    Opaque,
    /// At least one enumerable write was found and every one passed the test.
    Proven,
    /// An enumerable write failed the test.
    Refuted,
    /// No write yet. A local this body never writes is one it does not own, so
    /// it certifies nothing.
    Unseen,
}

impl WriteSet {
    /// The set after one more enumerable write whose test answered `passed`.
    fn after_write(self, passed: bool) -> Self {
        match (self, passed) {
            (WriteSet::Opaque, _) => WriteSet::Opaque,
            (WriteSet::Refuted, _) => WriteSet::Refuted,
            (WriteSet::Proven | WriteSet::Unseen, false) => WriteSet::Refuted,
            (WriteSet::Proven | WriteSet::Unseen, true) => WriteSet::Proven,
        }
    }
}

struct Walk<F> {
    id: u32,
    ok: F,
    writes: WriteSet,
}

impl<F: FnMut(&HirExpr) -> bool> Walk<F> {
    /// Record one written value against the caller's test.
    fn note(&mut self, value: &HirExpr) {
        let passed = (self.ok)(value);
        self.writes = self.writes.after_write(passed);
    }

    /// A write the sweep cannot read as a value: the whole answer is withdrawn.
    fn withdraw(&mut self) {
        self.writes = WriteSet::Opaque;
    }

    /// `true` when `lv` names the local under test.
    fn targets_local(&self, lv: &HirLValue) -> bool {
        matches!(lv, HirLValue::Local(l) if l.0 == self.id)
    }
}

impl<F: FnMut(&HirExpr) -> bool> HirVisit for Walk<F> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if d.local.0 == self.id {
                match &d.init {
                    Some(init) => self.note(init),
                    // A declaration with no initialiser: what the binding holds
                    // before its first assignment is not written here.
                    None => self.withdraw(),
                }
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(a) if self.targets_local(&a.target) => self.note(&a.value),
            // `x += e` / `x++` read the old value, which this sweep does not
            // have; `&x` opens a store channel it cannot see at all.
            HirExprKind::Compound(c) if self.targets_local(&c.target) => self.withdraw(),
            HirExprKind::IncDec(d) if self.targets_local(&d.target) => self.withdraw(),
            HirExprKind::AddrOf(inner) => {
                if matches!(&inner.kind, HirExprKind::Local(l) if l.0 == self.id) {
                    self.withdraw();
                }
            }
            // A closure's body hangs off the lambda table, not this block, so a write
            // to the local from inside it is invisible. Any capture is therefore
            // opaque, whatever its `CaptureMode` — keying on the mode would rest on
            // `Borrow` being unimplemented and go quietly wrong the day it lands.
            HirExprKind::Closure(c) => {
                if c.captures
                    .iter()
                    .any(|cap| matches!(cap.source, CaptureSource::Local(l) if l.0 == self.id))
                {
                    self.withdraw();
                }
            }
            // A `Lambda` names a body in the lambda table with no capture list to
            // consult, so declining on *any* lambda in the block is coarse and costs
            // nothing real, and keeps the sweep's claim self-contained.
            HirExprKind::Lambda(_) => self.withdraw(),
            // Every other kind stores no value into a local; the guarded arms above
            // fall here when their target is a different local. Enumerated rather
            // than wildcarded so a newly added variant cannot take the no-op arm in
            // silence: one that stored a local would leave the set non-enumerable
            // while the answer still read as proven.
            HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::IntLiteral(_)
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
            | HirExprKind::Deref(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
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
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::{ArithOp, CompoundOp, IncDecOp};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{
        Capture, CaptureMode, EnvTier, HirAssignExpr, HirCompoundExpr, HirExpr, HirIncDecExpr,
    };
    use axle_hir::stmt::HirVariableDecl;

    use super::*;

    const ID: u32 = 7;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), HirType::I64, kind)
    }

    fn lit(n: i128) -> HirExpr {
        expr(HirExprKind::IntLiteral(n))
    }

    fn local() -> HirExpr {
        expr(HirExprKind::Local(LocalId::new(ID)))
    }

    /// `let <ID> = init;` — the declaration the sweep reads as the first write.
    fn decl(init: Option<HirExpr>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(ID),
                name: "factor".to_string(),
                ty: HirType::I64,
                init,
                mutability: Default::default(),
            }),
            Span::dummy(),
        )
    }

    /// A statement-position expression.
    fn stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), Span::dummy())
    }

    fn assign_to_local(value: HirExpr) -> HirExpr {
        expr(HirExprKind::Assign(HirAssignExpr {
            target: HirLValue::Local(LocalId::new(ID)),
            value: Box::new(value),
        }))
    }

    fn body(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock {
            stmts,
            ..Default::default()
        }
    }

    /// The caller's test used throughout: "is this a `>= 1` literal?".
    fn ge_one(e: &HirExpr) -> bool {
        matches!(&e.kind, HirExprKind::IntLiteral(k) if *k >= 1)
    }

    /// The shape the rule exists for: declared 2, reassigned 4 under a branch.
    #[test]
    fn test_every_written_value_all_positive_literals_is_proven() {
        let b = body(vec![decl(Some(lit(2))), stmt(assign_to_local(lit(4)))]);
        assert!(every_written_value(&b, ID, ge_one));
    }

    /// The control the covered sample's twin encodes: one write fails the test,
    /// so the whole answer fails — no ordering of the writes can rescue it.
    #[test]
    fn test_every_written_value_one_failing_write_is_not_proven() {
        let b = body(vec![decl(Some(lit(2))), stmt(assign_to_local(lit(0)))]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// A local this body never writes is one it does not own.
    #[test]
    fn test_every_written_value_unwritten_local_is_not_proven() {
        let b = body(vec![stmt(lit(2))]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// A declaration with no initialiser: what the binding holds first is not
    /// written here, so the set is incomplete.
    #[test]
    fn test_every_written_value_uninitialised_declaration_is_not_proven() {
        let b = body(vec![decl(None), stmt(assign_to_local(lit(4)))]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// `x += e` reads the old value, which this sweep does not have.
    #[test]
    fn test_every_written_value_compound_write_is_not_proven() {
        let b = body(vec![
            decl(Some(lit(2))),
            stmt(expr(HirExprKind::Compound(HirCompoundExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(ID)),
                op: CompoundOp::Arith(ArithOp::Add),
                value: Box::new(lit(1)),
            }))),
        ]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// `x++` likewise.
    #[test]
    fn test_every_written_value_incdec_write_is_not_proven() {
        let b = body(vec![
            decl(Some(lit(2))),
            stmt(expr(HirExprKind::IncDec(HirIncDecExpr {
                exactness: Default::default(),
                target: HirLValue::Local(LocalId::new(ID)),
                op: IncDecOp::PreInc,
            }))),
        ]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// `&x` opens a store channel the sweep cannot see at all.
    #[test]
    fn test_every_written_value_address_taken_is_not_proven() {
        let b = body(vec![
            decl(Some(lit(2))),
            stmt(expr(HirExprKind::AddrOf(Box::new(local())))),
        ]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// Captured into a closure environment: the write would happen in a body that
    /// is not in this block. Refused whatever the `CaptureMode`.
    #[test]
    fn test_every_written_value_captured_into_a_closure_is_not_proven() {
        let b = body(vec![
            decl(Some(lit(2))),
            stmt(expr(HirExprKind::Closure(axle_hir::expr::HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(1),
                captures: vec![Capture {
                    source: CaptureSource::Local(LocalId::new(ID)),
                    ty: HirType::I64,
                    mode: CaptureMode::ByValueCopy,
                    refcount_on_capture: false,
                    nullability: Default::default(),
                }],
                env_tier: EnvTier::Stack,
            }))),
        ]);
        assert!(!every_written_value(&b, ID, ge_one));
    }

    /// A closure that captures a *different* local says nothing about this one.
    #[test]
    fn test_every_written_value_closure_capturing_another_local_stays_proven() {
        let b = body(vec![
            decl(Some(lit(2))),
            stmt(expr(HirExprKind::Closure(axle_hir::expr::HirClosure {
                escape: Default::default(),
                fid: FunctionId::new(1),
                captures: vec![Capture {
                    source: CaptureSource::Local(LocalId::new(ID + 1)),
                    ty: HirType::I64,
                    mode: CaptureMode::ByValueCopy,
                    refcount_on_capture: false,
                    nullability: Default::default(),
                }],
                env_tier: EnvTier::Stack,
            }))),
        ]);
        assert!(every_written_value(&b, ID, ge_one));
    }

    /// A write nested inside an `if` is still a write: the sweep descends.
    #[test]
    fn test_every_written_value_descends_into_nested_blocks() {
        let inner = body(vec![stmt(assign_to_local(lit(0)))]);
        let b = body(vec![
            decl(Some(lit(2))),
            HirStmt::new(
                HirStmtKind::If(axle_hir::stmt::HirIfStmt {
                    condition: lit(1),
                    then_block: inner,
                    else_arm: None,
                }),
                Span::dummy(),
            ),
        ]);
        assert!(
            !every_written_value(&b, ID, ge_one),
            "a failing write under an `if` must still be seen — missing it would \
             prove a floor the body does not keep"
        );
    }
}
