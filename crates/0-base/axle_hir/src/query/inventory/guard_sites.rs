//! The bounds guards a program keeps outside an indexed access — the other
//! half of the inventory `axle build --emit=checks` prints.
//!
//! [`crate::query::indexed_accesses`] lists every `a[i]`. Four more constructs emit
//! the same out-of-bounds trap, each decided by a stamp of its own:
//!
//! | Construct | Stamp that keeps the trap |
//! |---|---|
//! | a `realloc` standing for a growth copy | `CopyBounds::Checked` on `HirNewArray::supersedes` |
//! | a bulk copy idiom (`HirStmtKind::ArrayCopy`) | [`BulkBounds::Checked`] |
//! | a loop-bounds precheck (`bounds_prechecks` on a loop) | its presence: a precheck is a guard |
//! | a word-access builtin | `WordGuard::Checked` on its table row |
//!
//! Only kept guards are listed. Read-only, over the bodies codegen emits
//! ([`HirProgram::walk_emitted_bodies`]).

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::BulkBounds;

use crate::expr::{HirExpr, HirExprKind};
use crate::program::HirProgram;
use crate::query::emitted_bodies::{BodyInventory, BodyPosition};
use crate::stmt::{HirStmt, HirStmtKind};

/// Which construct carries a guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardKind {
    /// The copy a `realloc` replaced, checked against both buffers.
    ReallocCopy,
    /// A bulk copy checked once against both buffers.
    BulkCopy,
    /// A loop's hoisted check of the accesses its body makes.
    LoopPrecheck,
    /// A word read or write checked against its buffer.
    WordAccess,
}

/// One kept guard outside an indexed access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardSite {
    /// The function and the loops around the guarded construct.
    pub at: BodyPosition,
    /// The node the caller's description is of.
    pub node: HirNodeId,
    /// Where the guarded construct is written.
    pub span: Span,
    /// Which construct it is.
    pub kind: GuardKind,
    /// What the caller's `describe` made of the node.
    pub description: String,
}

impl HirProgram {
    /// Every kept guard outside an indexed access, in function order and,
    /// within a body, in walk order. `describe` is asked once per guard.
    pub fn guard_sites(&self, describe: impl FnMut(&HirExpr) -> String) -> Vec<GuardSite> {
        let mut inventory = GuardInventory {
            describe,
            found: Vec::new(),
        };
        self.walk_emitted_bodies(&mut inventory);
        inventory.found
    }
}

/// What [`HirProgram::guard_sites`] collects along the walk.
struct GuardInventory<D> {
    describe: D,
    found: Vec<GuardSite>,
}

impl<D: FnMut(&HirExpr) -> String> GuardInventory<D> {
    fn note(&mut self, at: BodyPosition, about: &HirExpr, span: Span, kind: GuardKind) {
        let description = (self.describe)(about);
        self.found.push(GuardSite {
            at,
            node: about.id,
            span,
            kind,
            description,
        });
    }
}

impl<D: FnMut(&HirExpr) -> String> BodyInventory for GuardInventory<D> {
    fn at_stmt(&mut self, at: BodyPosition, stmt: &HirStmt) {
        if let HirStmtKind::ArrayCopy(copy) = &stmt.kind {
            match copy.bounds {
                BulkBounds::Checked { .. } => {
                    self.note(at, &copy.dst, stmt.span, GuardKind::BulkCopy);
                }
                BulkBounds::Proven => {}
            }
        }
        if let Some(looping) = stmt.kind.as_loop() {
            for precheck in looping.bounds_prechecks() {
                self.note(at, &precheck.receiver, stmt.span, GuardKind::LoopPrecheck);
            }
        }
    }

    fn at_expr(&mut self, at: BodyPosition, expr: &HirExpr) {
        if let HirExprKind::NewArray(allocation) = &expr.kind {
            if allocation.guards_its_growth_copy() {
                self.note(at, expr, expr.span, GuardKind::ReallocCopy);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            if call.target.is_checked_word_access() {
                self.note(at, expr, expr.span, GuardKind::WordAccess);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir_core::tables::builtins::id_for;
    use axle_hir_core::ty::HirType;

    use super::*;
    use crate::expr::{CallEffect, HirCallExpr, HirCallTarget};
    use crate::program::HirFunction;
    use crate::stmt::HirBlock;

    const CHECKED_WORD: &str = "word_get_u16_le";
    const UNCHECKED_WORD: &str = "word_get_u16_le_unchecked";
    const CALL_NODE: HirNodeId = HirNodeId::new(7);

    fn word_call(builtin: &str) -> HirStmt {
        let id = id_for(builtin).expect("the word builtin is registered");
        let call = HirExpr::new(
            CALL_NODE,
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(call), Span::dummy())
    }

    fn sites_of(stmts: Vec<HirStmt>) -> Vec<GuardSite> {
        let mut program = HirProgram::default();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        });
        program.guard_sites(|e| format!("n{}", e.id))
    }

    #[test]
    fn test_guard_sites_lists_a_checked_word_access_and_skips_an_unchecked_one() {
        let sites = sites_of(vec![word_call(CHECKED_WORD), word_call(UNCHECKED_WORD)]);
        let kinds: Vec<(GuardKind, &str)> = sites
            .iter()
            .map(|site| (site.kind, site.description.as_str()))
            .collect();
        assert_eq!(kinds, vec![(GuardKind::WordAccess, "n7")]);
    }

    #[test]
    fn test_guard_sites_of_a_body_with_no_guard_is_empty() {
        assert!(sites_of(Vec::new()).is_empty());
    }
}
