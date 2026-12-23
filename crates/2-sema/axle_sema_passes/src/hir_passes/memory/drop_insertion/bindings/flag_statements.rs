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
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::LocalRole;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};

use super::drop_flags::FlagState;
use crate::hir_passes::memory::drop_insertion::walk::walker::Walker;

impl Walker<'_> {
    /// Mint a flag named for `local`, in `state`, and push its declaration to
    /// `out`. No value answers to it until the caller enrols one.
    ///
    /// A flag starts as a [`LocalRole::DepartureFlag`]; one declared set, or
    /// later set by [`Self::flag_assignment`], is a [`LocalRole::DropFlag`].
    pub(in super::super) fn declare_flag(
        &mut self,
        local: LocalId,
        state: FlagState,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> LocalId {
        let role = match state {
            FlagState::Clear => LocalRole::DepartureFlag,
            FlagState::Set => LocalRole::DropFlag,
        };
        self.declare_boolean(naming::moved_flag_temp(local), role, state, span, out)
    }

    /// Declare, clear, the local the branches of a choice bound to `local`
    /// state its owner in (`bindings::partly_owned_choice`).
    pub(in super::super) fn declare_foreign_branch(
        &mut self,
        local: LocalId,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> LocalId {
        let name = naming::foreign_branch_temp(local);
        self.declare_boolean(name, LocalRole::DropFlag, FlagState::Clear, span, out)
    }

    fn declare_boolean(
        &mut self,
        name: String,
        role: LocalRole,
        state: FlagState,
        span: Span,
        out: &mut Vec<HirStmt>,
    ) -> LocalId {
        let flag = self
            .minter
            .fresh_in_role(|_| name.clone(), HirType::Bool, span, role);
        self.local_tys.insert(flag, HirType::Bool);
        let initial = self.flag_value(state, span);
        let declaration = HirVariableDecl {
            local: flag,
            name,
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

    /// `flag = <state>;`. Writing [`FlagState::Set`] this way does not mark the
    /// value leaving at the next statement, so the flag stops being a
    /// [`LocalRole::DepartureFlag`]; a clear leaves its role alone.
    pub(in super::super) fn flag_assignment(
        &mut self,
        flag: LocalId,
        state: FlagState,
        span: Span,
    ) -> HirStmt {
        if state == FlagState::Set {
            self.minter.restamp_role(flag, LocalRole::DropFlag);
        }
        self.flag_store(flag, state, span)
    }

    /// `flag = true;` written right before the statement the guarded value
    /// leaves its names at — a door (`bindings::departure_doors`), a `drop`. The machine teardown
    /// clears the value's frame slots there (`machine_lowering::frame::departure_hoist`).
    pub(in super::super) fn departure_mark(&mut self, flag: LocalId, span: Span) -> HirStmt {
        self.flag_store(flag, FlagState::Set, span)
    }

    /// `flag = source;`, for a flag that starts in a state only the program
    /// knows. Like a set, it says nothing about the next statement.
    pub(in super::super) fn flag_copy(
        &mut self,
        flag: LocalId,
        source: LocalId,
        span: Span,
    ) -> HirStmt {
        self.minter.restamp_role(flag, LocalRole::DropFlag);
        let state = self.build_expr(span, HirType::Bool, HirExprKind::Local(source));
        self.boolean_store(flag, state, span)
    }

    fn flag_store(&mut self, flag: LocalId, state: FlagState, span: Span) -> HirStmt {
        let value = self.flag_value(state, span);
        self.boolean_store(flag, value, span)
    }

    fn boolean_store(&mut self, flag: LocalId, value: HirExpr, span: Span) -> HirStmt {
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
        let condition = self.flag_is_clear(flag, span);
        let guard = HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![release], span),
            else_arm: None,
        };
        HirStmt::new(HirStmtKind::If(guard), span)
    }

    /// `if (!own) { own = true; } else { shared = true; }`, written where a
    /// member parting from its set's value leaves (`bindings::split_store`).
    ///
    /// `own` is clear exactly when the member holds a value of its own, so the
    /// value leaving is that one when `own` is clear and the shared one
    /// otherwise: the mark sets the flag of the value that leaves. Both sets
    /// go through [`Self::flag_assignment`], since a set under a condition
    /// does not mark the shared value leaving at every run of the statement
    /// that follows.
    pub(in super::super) fn value_selected_mark(
        &mut self,
        own: LocalId,
        shared: LocalId,
        span: Span,
    ) -> HirStmt {
        let condition = self.flag_is_clear(own, span);
        let own_leaves = self.flag_assignment(own, FlagState::Set, span);
        let shared_leaves = self.flag_assignment(shared, FlagState::Set, span);
        let choice = HirIfStmt {
            condition,
            then_block: HirBlock::new(vec![own_leaves], span),
            else_arm: Some(HirElse::Block(HirBlock::new(vec![shared_leaves], span))),
        };
        HirStmt::new(HirStmtKind::If(choice), span)
    }

    /// `!flag`.
    fn flag_is_clear(&mut self, flag: LocalId, span: Span) -> HirExpr {
        let read = self.build_expr(span, HirType::Bool, HirExprKind::Local(flag));
        self.build_not(span, read)
    }
}
