//! The bounds guards a program keeps outside an indexed access — the other
//! half of the inventory `axle build --emit=checks` prints.
//!
//! [`super::indexed_accesses`] lists every `a[i]`. Four more constructs emit
//! the same out-of-bounds trap, each decided by a stamp of its own:
//!
//! | Construct | Stamp that keeps the trap |
//! |---|---|
//! | a `realloc` standing for a growth copy (`HirNewArray::supersedes`) | [`CopyBounds::Checked`] |
//! | a bulk copy idiom (`HirStmtKind::ArrayCopy`) | [`BulkBounds::Checked`] |
//! | a loop-bounds precheck (`bounds_prechecks` on a loop) | its presence: a precheck is a guard |
//! | a word-access builtin | `WordGuard::Checked` on its table row |
//!
//! Only kept guards are listed. Read-only, over the bodies codegen emits.

use axle_common::word_access::WordGuard;
use axle_diagnostics::Span;

use crate::expr::{CopyBounds, HirCallTarget, HirExpr, HirExprKind};
use crate::ids::{FunctionId, HirNodeId};
use crate::program::HirProgram;
use crate::stmt::{BulkBounds, HirBoundsPrecheck, HirLoop, HirStmt, HirStmtKind};
use crate::tables::builtins::word_intrinsic;
use crate::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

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
    /// The function whose body holds the guard.
    pub function: FunctionId,
    /// The node the caller's description is of.
    pub node: HirNodeId,
    /// Where the guarded construct is written.
    pub span: Span,
    /// Which construct it is.
    pub kind: GuardKind,
    /// How many loops enclose the construct in its function body.
    pub loop_depth: u32,
    /// What the caller's `describe` made of the node.
    pub description: String,
}

impl HirProgram {
    /// Every kept guard outside an indexed access, in function order and,
    /// within a body, in walk order. `describe` is asked once per guard.
    pub fn guard_sites(&self, describe: impl FnMut(&HirExpr) -> String) -> Vec<GuardSite> {
        let mut collect = Collect {
            function: FunctionId::new(0),
            loop_depth: 0,
            describe,
            found: Vec::new(),
        };
        let emitted = self.functions.iter().filter(|f| !f.is_template_body);
        for function in emitted {
            collect.function = function.id;
            collect.visit_function(function);
        }
        collect.found
    }
}

/// The walk behind [`HirProgram::guard_sites`].
struct Collect<D> {
    function: FunctionId,
    loop_depth: u32,
    describe: D,
    found: Vec<GuardSite>,
}

impl<D: FnMut(&HirExpr) -> String> Collect<D> {
    fn note(&mut self, about: &HirExpr, span: Span, kind: GuardKind) {
        let description = (self.describe)(about);
        self.found.push(GuardSite {
            function: self.function,
            node: about.id,
            span,
            kind,
            loop_depth: self.loop_depth,
            description,
        });
    }

    fn note_prechecks(&mut self, prechecks: &[HirBoundsPrecheck], span: Span) {
        for precheck in prechecks {
            self.note(&precheck.receiver, span, GuardKind::LoopPrecheck);
        }
    }
}

impl<D: FnMut(&HirExpr) -> String> HirVisit for Collect<D> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ArrayCopy(copy) = &stmt.kind {
            match copy.bounds {
                BulkBounds::Checked { .. } => self.note(&copy.dst, stmt.span, GuardKind::BulkCopy),
                BulkBounds::Proven => {}
            }
        }
        let is_loop = match stmt.kind.as_loop() {
            Some(HirLoop::ForOf(l)) => {
                self.note_prechecks(&l.bounds_prechecks, stmt.span);
                1
            }
            Some(HirLoop::While(l)) => {
                self.note_prechecks(&l.bounds_prechecks, stmt.span);
                1
            }
            Some(HirLoop::For(l)) => {
                self.note_prechecks(&l.bounds_prechecks, stmt.span);
                1
            }
            Some(HirLoop::DoWhile(_)) => 1,
            None => 0,
        };
        self.loop_depth += is_loop;
        walk_hir_stmt(self, stmt);
        self.loop_depth -= is_loop;
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::NewArray(m) = &expr.kind {
            let checked_copy = m
                .supersedes
                .as_ref()
                .is_some_and(|source| source.copy_bounds == CopyBounds::Checked);
            if checked_copy {
                self.note(expr, expr.span, GuardKind::ReallocCopy);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            if let HirCallTarget::Builtin(id) = &call.target {
                let checked_word =
                    word_intrinsic(*id).is_some_and(|word| word.access.guard == WordGuard::Checked);
                if checked_word {
                    self.note(expr, expr.span, GuardKind::WordAccess);
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::builtins::id_for;
    use crate::{CallEffect, HirBlock, HirCallExpr, HirFunction, HirType};

    const CHECKED_WORD: &str = "word_get_u16_le";
    const UNCHECKED_WORD: &str = "word_get_u16_le_unchecked";
    const CALL_NODE: u32 = 7;

    fn word_call(builtin: &str) -> HirStmt {
        let id = id_for(builtin).expect("the word builtin is registered");
        let call = HirExpr::new(
            HirNodeId::new(CALL_NODE),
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
        program.guard_sites(|e| format!("n{}", e.id.0))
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
