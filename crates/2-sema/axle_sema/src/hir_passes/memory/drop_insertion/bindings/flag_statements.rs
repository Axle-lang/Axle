//! The statements a drop flag is declared, written and read through.
//!
//! A flag is an ordinary boolean local of the body (`bindings::drop_flags`), so
//! each of these builds plain HIR: a declaration, a store of a literal, and the
//! `if (!flag) { release }` every flagged release is emitted behind.
//!
//! Entry: a flag local minted by [`Walker::declare_flag`]. Exit: statements the
//! caller places; nothing here touches the ledger or the scope stack.

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir::{
    naming, HirAssignExpr, HirBlock, HirExpr, HirExprKind, HirIfStmt, HirLValue, HirStmt,
    HirStmtKind, HirType, HirUnaryExpr, HirVariableDecl, LocalId, NodeBuilder, UnaryOp,
};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Mint a flag named for `local`, in `state`, and push its declaration to
    /// `out`. No value answers to it until the caller enrols one.
    pub(in super::super) fn declare_flag(
        &mut self,
        local: LocalId,
        state: FlagState,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> LocalId {
        let flag = self
            .minter
            .fresh(|_| naming::moved_flag_temp(local), HirType::Bool, span);
        self.local_tys.insert(flag, HirType::Bool);
        let initial = self.flag_value(state, span);
        let declaration = HirVariableDecl {
            local: flag,
            name: naming::moved_flag_temp(local),
            ty: HirType::Bool,
            init: Some(initial),
            mutability: Mutability::Mutable,
        };
        out.push(HirStmt::new(HirStmtKind::VariableDecl(declaration), span));
        flag
    }

    /// The literal `state` reads as.
    fn flag_value(&mut self, state: FlagState, span: Span) -> HirExpr {
        let value = matches!(state, FlagState::Set);
        self.build_expr(span, HirType::Bool, HirExprKind::BoolLiteral(value))
    }

    /// `flag = <state>;`
    pub(in super::super) fn flag_assignment(
        &mut self,
        flag: LocalId,
        state: FlagState,
        span: Span,
    ) -> HirStmt {
        let value = self.flag_value(state, span);
        let store = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(flag),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(store), span)
    }

    /// `release` behind the flag of `local`, when it has one:
    /// `if (!flag) { release }`. A local without a flag keeps `release` as is.
    pub(in super::super) fn guarded_by_drop_flag(
        &mut self,
        local: LocalId,
        release: HirStmt,
        span: Span,
    ) -> HirStmt {
        match self.flag_of(local) {
            Some(flag) => self.guarded_by_flag(flag, release, span),
            None => release,
        }
    }

    /// `release` behind `flag`: `if (!flag) { release }`.
    pub(in super::super) fn guarded_by_flag(
        &mut self,
        flag: LocalId,
        release: HirStmt,
        span: Span,
    ) -> HirStmt {
        let read = self.build_expr(span, HirType::Bool, HirExprKind::Local(flag));
        let condition = self.build_expr(
            span,
            HirType::Bool,
            HirExprKind::Unary(HirUnaryExpr {
                op: UnaryOp::LogicalNot,
                operand: Box::new(read),
            }),
        );
        let guard = HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![release], span),
            else_arm: None,
        };
        HirStmt::new(HirStmtKind::If(guard), span)
    }
}
