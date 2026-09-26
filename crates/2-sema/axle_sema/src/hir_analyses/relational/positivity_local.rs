//! Whether every value a body can put in one local satisfies a caller's test.
//!
//! [`super::positivity`] proves a field `>= 1` from the shape of what is stored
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
//! than by reasoning about what today's `CaptureMode` supports.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{CaptureSource, HirBlock, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind};

/// `true` when `body` stores at least one value into `Local(id)`, every such
/// value satisfies `ok`, and no write escapes enumeration.
pub(super) fn every_written_value(
    body: &HirBlock,
    id: u32,
    ok: impl FnMut(&HirExpr) -> bool,
) -> bool {
    let mut w = Walk {
        id,
        ok,
        seen: false,
        all_ok: true,
        opaque: false,
    };
    walk_hir_block(&mut w, body);
    w.seen && w.all_ok && !w.opaque
}

struct Walk<F> {
    id: u32,
    ok: F,
    /// At least one enumerable write was found. A local this body never writes
    /// is one it does not own, so it certifies nothing.
    seen: bool,
    all_ok: bool,
    /// A write this sweep cannot read as a value — the set is then not
    /// enumerable and the whole answer is withdrawn.
    opaque: bool,
}

impl<F: FnMut(&HirExpr) -> bool> Walk<F> {
    /// Record one written value against the caller's test.
    fn note(&mut self, value: &HirExpr) {
        self.seen = true;
        self.all_ok &= (self.ok)(value);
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
                    None => self.opaque = true,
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
            HirExprKind::Compound(c) if self.targets_local(&c.target) => self.opaque = true,
            HirExprKind::IncDec(d) if self.targets_local(&d.target) => self.opaque = true,
            HirExprKind::AddrOf(inner) => {
                if matches!(&inner.kind, HirExprKind::Local(l) if l.0 == self.id) {
                    self.opaque = true;
                }
            }
            // A closure's body is not in this block — it hangs off the program's
            // lambda table — so a write to the local from inside it is invisible
            // to this sweep. Any capture of the local is therefore opaque,
            // whatever its `CaptureMode`: keying on the mode would make the rule
            // rest on `Borrow` being unimplemented, and the day it lands the rule
            // would go quietly wrong instead of loudly declining.
            HirExprKind::Closure(c) => {
                if c.captures
                    .iter()
                    .any(|cap| matches!(cap.source, CaptureSource::Local(l) if l.0 == self.id))
                {
                    self.opaque = true;
                }
            }
            // A `Lambda` names a body in the lambda table and carries no capture
            // list to consult, so which bindings it reaches cannot be answered
            // from here. Declining on *any* lambda in the block is coarse and
            // costs nothing real — a growth factor decided in a method that also
            // builds a lambda — and it keeps the sweep's claim self-contained
            // rather than resting on how lambdas are rewritten upstream.
            HirExprKind::Lambda(_) => self.opaque = true,
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, Capture, CaptureMode, CompoundOp, EnvTier, FunctionId, HirAssignExpr,
        HirCompoundExpr, HirExpr, HirIncDecExpr, HirNodeId, HirType, HirVariableDecl, IncDecOp,
        LocalId,
    };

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
            stmt(expr(HirExprKind::Closure(axle_hir::HirClosure {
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
            stmt(expr(HirExprKind::Closure(axle_hir::HirClosure {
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
                HirStmtKind::If(axle_hir::HirIfStmt {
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
