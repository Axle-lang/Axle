//! `HirStmt` / `HirBlock` — statement-level HIR.
//!
//! Most variants mirror the AST's `StatementKind` (locals re-typed by
//! `LocalId`, types by `HirType`, children as `HirExpr` / `HirStmt`).
//! Beyond those source-mirror variants, `HirStmtKind` carries a family
//! of *compiler-inserted* scope-exit releases — `Free`, `FreeArray`,
//! `DropArray`, `StringFree`, `StackDtor`,
//! `CloseStdlibHandle`, `CancelFutureHandle`, `DropOwnedObject`,
//! `DropTraitObject`, `DropEnumPayload` — synthesised by the
//! drop-insertion passes; these have no source equivalent. Decoration
//! like `span` stays on every node for diagnostics. The variant catalogue is
//! [`kind`], re-exported here.
//!
//! Payload structs and the small enums (`HirForPattern`,
//! `HirCatchClause`, `NestedItemRef`) live in
//! [`payloads`] and are re-exported here so
//! consumers keep their `use axle_hir::stmt::HirIfStmt` etc imports
//! unchanged.

mod block;
mod bulk_array;
mod effects;
mod iteration;
mod kind;
mod payloads;
mod select_diamond;

use axle_hir_core::verdict::FillElision;

use effects::side_effect;
use iteration::{bounds_precheck, inclusive_step, loops};

pub use bounds_precheck::{HirBoundsPrecheck, HirPrecheckLevel};
pub use bulk_array::BulkArrayOperands;
pub use inclusive_step::InclusiveStep;
pub use kind::HirStmtKind;
pub use loops::{HirLoop, HirLoopMut};
pub use payloads::{
    FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt, HirCatchClause, HirDoWhileStmt,
    HirElse, HirElseRef, HirForLoopStmt, HirForOfStmt, HirForPattern, HirIfStmt, HirLoopMeta,
    HirSuperCall, HirSynchronizedStmt, HirThrowStmt, HirTryCatchStmt, HirVariableDecl,
    HirWhileStmt, LoopRole, NestedItemRef, ReleasedStorage,
};
pub use select_diamond::SelectVerdict;
pub use side_effect::{Released, StmtSideEffect};

use axle_common::DataInit;
use axle_diagnostics::Span;

use crate::expr::{HirExpr, HirExprKind};

/// A sequence of statements — the body of a function, block
/// expression, `if`-branch, loop body, etc.
///
/// `stmts` captures side-effects only; the optional tail expression
/// in `result` carries the block's return value when it's used in
/// expression position (e.g. `let x = { compute(); answer };`). A
/// plain block without trailing expression has `result: None` and
/// is typed `HirType::Unit` by the containing expression / function.
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirBlock {
    pub stmts: Vec<HirStmt>,
    /// Trailing expression: its value is the block's value.
    /// `None` for statement-position blocks.
    pub result: Option<Box<HirExpr>>,
    pub span: Span,
}

/// A typed statement — carries a span plus its variant-specific data.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirStmt {
    pub span: Span,
    pub kind: HirStmtKind,
}

impl HirStmt {
    /// Wrap a statement `kind` with its source `span`.
    pub fn new(kind: HirStmtKind, span: Span) -> Self {
        Self { span, kind }
    }

    /// The declaration this statement is, when it is a `let`.
    pub fn as_variable_decl(&self) -> Option<&HirVariableDecl> {
        let HirStmtKind::VariableDecl(decl) = &self.kind else {
            return None;
        };

        Some(decl)
    }

    /// The expression this statement evaluates, when it is nothing else.
    pub fn as_expression(&self) -> Option<&HirExpr> {
        let HirStmtKind::Expression(value) = &self.kind else {
            return None;
        };

        Some(value)
    }

    /// The value this statement is, declares a name with, or returns: nothing the statement
    /// evaluates before it still waits for it.
    pub fn whole_value(&self) -> Option<&HirExpr> {
        let declared = self.as_variable_decl().and_then(|decl| decl.init.as_ref());
        declared
            .or_else(|| self.as_expression())
            .or_else(|| self.as_returned_value())
    }

    /// The value this statement returns, when it is a `return` that has one.
    pub fn as_returned_value(&self) -> Option<&HirExpr> {
        let HirStmtKind::Return(value) = &self.kind else {
            return None;
        };

        value.as_ref()
    }

    /// This release with a guard against a null operand, whatever the operand's
    /// type says: the scope-exit release of a local may trust a strict owned
    /// type, but a local a `drop` names can hold what a slot read left null.
    /// Only an object release has a guard to widen; every other statement is
    /// returned as it was.
    pub fn guarded_against_null(mut self) -> Self {
        if let HirStmtKind::DropOwnedObject { nullable, .. }
        | HirStmtKind::DropTraitObject { nullable, .. } = &mut self.kind
        {
            *nullable = true;
        }
        self
    }

    /// Stamp that the array a `let` statement allocates may start uninitialised —
    /// [`FillElision::Elided`] on a `T[N]`, [`DataInit::Unzeroed`] on a `new T[n]` — the
    /// facts' one write door, shared by the two passes that prove the zero-fill
    /// dead (`unzeroed_alloc` and the calloc elision of `array_idioms`). A statement
    /// that declares no array carries no such fact and is left untouched, and so
    /// is a `new T[n]` whose element owns something a stale slot could release.
    pub fn set_declared_array_unwritten(&mut self) {
        let HirStmtKind::VariableDecl(decl) = &mut self.kind else {
            return;
        };

        let Some(init) = decl.init.as_mut() else {
            return;
        };

        if let HirExprKind::ArrayRepeat { fill_elision, .. } = &mut init.kind {
            *fill_elision = FillElision::Elided;
        } else if let HirExprKind::NewArray(array) = &mut init.kind {
            if array.may_start_unzeroed() {
                array.set_data_init(DataInit::Unzeroed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::ids::{HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::HirLValue;
    use crate::expr::{HirAssignExpr, HirExprKind};

    #[test]
    fn empty_block_construction() {
        let b = HirBlock::empty(Span::dummy());
        assert!(b.stmts.is_empty());
    }

    #[test]
    fn break_continue_kinds() {
        let brk = HirStmt::new(HirStmtKind::Break, Span::dummy());
        let cont = HirStmt::new(HirStmtKind::Continue, Span::dummy());
        assert!(matches!(brk.kind, HirStmtKind::Break));
        assert!(matches!(cont.kind, HirStmtKind::Continue));
    }

    #[test]
    fn for_pattern_variants() {
        let _ = HirForPattern::Identifier(LocalId::new(0));
        let _ = HirForPattern::Destructure(vec![LocalId::new(1), LocalId::new(2)]);
    }

    fn int_literal(n: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(n),
        )
    }

    /// An accepted tail becomes the last statement and the block yields nothing.
    #[test]
    fn test_settle_result_as_statement_moves_an_accepted_tail() {
        let leading = HirStmt::new(HirStmtKind::Break, Span::dummy());
        let mut block = HirBlock::with_result(vec![leading], int_literal(1), Span::dummy());
        block.settle_result_as_statement(|_| true);
        assert!(block.result.is_none());
        assert!(matches!(
            block.stmts.last().map(|s| &s.kind),
            Some(HirStmtKind::Expression(_))
        ));
        assert_eq!(block.stmts.len(), 2, "the tail goes after what was there");
    }

    /// A refused tail stays: the block's value is not the caller's to take.
    #[test]
    fn test_settle_result_as_statement_keeps_a_refused_tail() {
        let mut block = HirBlock::with_result(Vec::new(), int_literal(1), Span::dummy());
        block.settle_result_as_statement(|_| false);
        assert!(block.result.is_some());
        assert!(block.stmts.is_empty());
    }

    /// A block with no tail has nothing to settle and never asks.
    #[test]
    fn test_settle_result_as_statement_without_a_tail_asks_nothing() {
        let mut block = HirBlock::empty(Span::dummy());
        block.settle_result_as_statement(|_| true);
        assert!(block.stmts.is_empty());
    }

    /// `single_assign` answers the body's shape only — one expression
    /// statement, no tail. A second statement, a tail expression or a
    /// non-assignment statement each leave it `None`.
    #[test]
    fn test_single_assign_matches_only_a_lone_assignment_statement() {
        fn int(n: i128) -> HirExpr {
            HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I32,
                HirExprKind::IntLiteral(n),
            )
        }
        fn assign_stmt() -> HirStmt {
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::I32,
                    HirExprKind::Assign(HirAssignExpr {
                        target: HirLValue::Local(LocalId::new(0)),
                        value: Box::new(int(1)),
                    }),
                )),
                Span::dummy(),
            )
        }
        assert!(HirBlock::new(vec![assign_stmt()], Span::dummy())
            .single_assign()
            .is_some());
        assert!(
            HirBlock::new(vec![assign_stmt(), assign_stmt()], Span::dummy())
                .single_assign()
                .is_none()
        );
        assert!(
            HirBlock::with_result(vec![assign_stmt()], int(0), Span::dummy())
                .single_assign()
                .is_none()
        );
        assert!(HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(int(1)), Span::dummy())],
            Span::dummy()
        )
        .single_assign()
        .is_none());
    }
}

#[cfg(test)]
mod whole_value_tests;
