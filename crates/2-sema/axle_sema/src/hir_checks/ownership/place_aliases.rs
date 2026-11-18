//! The one tracker of which locals currently name a place somebody else owns.
//!
//! `receiver_move` (a field of `self`), `launch_borrow` (a borrowed place handed
//! to a task) and `borrow_escape` (a borrowed parameter leaving the call) each
//! walk a body in source order and keep a map from a local to the place it was
//! bound to. They share the rule for when a binding is **forgotten**, decided
//! here: a rebinding to anything else clears the alias only when it runs on
//! every path. Inside a conditional region — a branch, a loop body, a handler,
//! a short-circuit operand, a match arm — the other path may still hold the old
//! alias, so the alias is kept: the answer stays a *may*-alias, and an escape
//! reached through it is refused rather than missed.
//!
//! Which way that errs: a local rebound on **every** arm of a branch keeps its
//! stale alias past the join, so an escape of it is refused although no path
//! holds the borrowed place. Silence there would be the double free.

use std::collections::HashMap;

use axle_hir::{ControlFlowRef, HirExpr, HirStmt, HirStmtKind, LocalId, OperatorRef};

/// What a visitor must undo when it leaves a construct it entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "a region entered and never left leaves every later rebinding conditional"]
pub(super) enum Region {
    /// The construct runs its parts conditionally; leaving restores the depth.
    Conditional,
    /// The construct runs its parts unconditionally; nothing changed.
    Straight,
}

/// The locals currently bound to a place, each with what describes it.
#[derive(Debug)]
pub(super) struct PlaceAliases<V> {
    bound: HashMap<LocalId, V>,
    /// How many enclosing constructs may skip the code being visited.
    conditional_depth: u32,
}

impl<V> PlaceAliases<V> {
    /// No local is bound to a place yet.
    pub(super) fn new() -> Self {
        PlaceAliases {
            bound: HashMap::new(),
            conditional_depth: 0,
        }
    }

    /// What `local` is bound to, if it names a tracked place.
    pub(super) fn get(&self, local: LocalId) -> Option<&V> {
        self.bound.get(&local)
    }

    /// Records what `local` is bound to now. `None` is a binding to anything
    /// else, which clears the alias only on a path that cannot be skipped.
    pub(super) fn rebind(&mut self, local: LocalId, place: Option<V>) {
        match place {
            Some(place) => {
                self.bound.insert(local, place);
            }
            None => {
                if self.conditional_depth == 0 {
                    self.bound.remove(&local);
                }
            }
        }
    }

    /// Enters `stmt`; the caller walks its parts, then hands the result back
    /// to [`Self::leave`].
    pub(super) fn enter_stmt(&mut self, stmt: &HirStmt) -> Region {
        let skippable = match &stmt.kind {
            HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::TryCatch(_) => true,
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => false,
        };
        self.enter(skippable)
    }

    /// Enters `expr`; a short-circuit operand, a conditional's arm and a match
    /// arm may not run.
    pub(super) fn enter_expr(&mut self, expr: &HirExpr) -> Region {
        let branches = expr
            .as_control_flow()
            .is_some_and(|flow| !matches!(flow, ControlFlowRef::Block(_)));
        let short_circuits = matches!(expr.as_operator(), Some(OperatorRef::Logic(_)));
        self.enter(branches || short_circuits)
    }

    /// Leaves the construct `region` was handed back for.
    pub(super) fn leave(&mut self, region: Region) {
        if region == Region::Conditional {
            self.conditional_depth -= 1;
        }
    }

    fn enter(&mut self, skippable: bool) -> Region {
        match skippable {
            true => {
                self.conditional_depth += 1;
                Region::Conditional
            }
            false => Region::Straight,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirExpr, HirExprKind, HirNodeId, HirStmt, HirStmtKind, HirType};

    use super::*;

    const ALIAS: LocalId = LocalId::new(3);

    fn block_statement() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Block(HirBlock::new(Vec::new(), Span::new(0, 1))),
            Span::new(0, 1),
        )
    }

    fn while_statement() -> HirStmt {
        let condition = HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        HirStmt::new(
            HirStmtKind::While(axle_hir::HirWhileStmt {
                condition,
                body: HirBlock::new(Vec::new(), Span::new(0, 1)),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::new(0, 1),
        )
    }

    #[test]
    fn test_place_aliases_unconditional_rebinding_clears_the_alias() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, Some("self.store".to_owned()));
        let region = aliases.enter_stmt(&block_statement());
        aliases.rebind(ALIAS, None);
        aliases.leave(region);
        assert!(aliases.get(ALIAS).is_none());
    }

    #[test]
    fn test_place_aliases_conditional_rebinding_keeps_the_alias() {
        let mut aliases = PlaceAliases::new();
        aliases.rebind(ALIAS, Some("self.store".to_owned()));
        let region = aliases.enter_stmt(&while_statement());
        aliases.rebind(ALIAS, None);
        aliases.leave(region);
        assert_eq!(aliases.get(ALIAS).map(String::as_str), Some("self.store"));
        aliases.rebind(ALIAS, None);
        assert!(aliases.get(ALIAS).is_none());
    }
}
