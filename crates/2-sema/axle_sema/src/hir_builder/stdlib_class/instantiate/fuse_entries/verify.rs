//! Is every use of the fused pair one the rewrite handles?
//!
//! [`super::rewrite`] re-points `self.<key>` / `self.<value>` onto one fused
//! `entries` array, and it handles a fixed set of shapes: an indexing, the
//! allocation that creates the buffer, and a whole-array bind to a local. A use
//! it does not handle would be left naming a field the instance no longer has.
//!
//! So the check runs over the **template**, before anything is minted or
//! rewritten, and a `false` declines the whole fusion while the instantiation is
//! still untouched. Verifying mid-rewrite would mean discovering the problem
//! with half the bodies already re-pointed.
//!
//! # Which way it errs
//!
//! Towards `false`. Every shape not positively recognised disqualifies, so a use
//! nobody thought of costs the fusion (one cache line and one allocation per
//! map) rather than producing a body that reads the wrong bytes.

use axle_hir::{FunctionId, HirExpr, HirExprKind, HirLValue, HirStmt, HirStmtKind};

use crate::hir_builder::ctx::LowerCtx;

/// `true` when every use of the two fields, across every template body, is a
/// shape [`rewrite`] handles.
pub(super) fn uses_are_rewritable(
    ctx: &LowerCtx,
    template_methods: &[FunctionId],
    key_idx: u32,
    val_idx: u32,
) -> bool {
    for &fid in template_methods {
        let Some(f) = ctx.program.functions.get(fid.0 as usize) else {
            return false;
        };
        let mut check = UseCheck {
            key_idx,
            val_idx,
            aliases: Vec::new(),
            ok: true,
        };
        check.visit_block_ref(&f.body);
        if !check.ok {
            return false;
        }
    }
    true
}

/// Counts the fused fields' uses and rejects any that is not an indexing, an
/// array allocation, or a whole-array bind to a local.
struct UseCheck {
    key_idx: u32,
    val_idx: u32,
    /// Locals bound to a whole fused array, so their scope-exit release is
    /// recognised rather than counted as an unhandled bare use.
    aliases: Vec<u32>,
    ok: bool,
}

impl UseCheck {
    fn is_fused_self_field(&self, e: &HirExpr) -> bool {
        matches!(&e.kind, HirExprKind::Field(f)
            if matches!(f.receiver.kind, HirExprKind::SelfExpr)
                && (f.index == self.key_idx || f.index == self.val_idx))
    }

    /// Walk statements, allowing the two statement-level shapes and descending
    /// into everything else with the expression rule.
    fn visit_block_ref(&mut self, block: &axle_hir::HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt_ref(stmt);
        }
        if let Some(result) = block.result.as_ref() {
            self.visit_expr_ref(result);
        }
    }

    fn visit_stmt_ref(&mut self, stmt: &HirStmt) {
        // `self.<fused> = malloc<T>(n)` and `let x : T[] = self.<fused>` are the
        // two statement shapes; their fused-field operand is consumed here so the
        // expression rule below never sees it bare.
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Field {
                    receiver, index, ..
                } = &a.target
                {
                    if matches!(receiver.kind, HirExprKind::SelfExpr)
                        && (*index == self.key_idx || *index == self.val_idx)
                    {
                        if matches!(a.value.kind, HirExprKind::MallocArray(_)) {
                            return;
                        }
                        self.ok = false;
                        return;
                    }
                }
            }
        }
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = d.init.as_ref() {
                if self.is_fused_self_field(init) {
                    self.aliases.push(d.local.0);
                    return;
                }
            }
        }
        // The scope-exit release of a whole-array alias. Both halves alias one
        // buffer after the fusion, so one of the two releases has to go — and it
        // is a shape the rewrite must be able to find, not one to trip over.
        if let HirStmtKind::FreeArray { ptr, .. } = &stmt.kind {
            if let HirExprKind::Local(l) = &ptr.kind {
                if self.aliases.contains(&l.0) {
                    return;
                }
            }
        }
        walk_stmt_ref(self, stmt);
    }

    fn visit_expr_ref(&mut self, e: &HirExpr) {
        // The only bare use allowed is as the receiver of an indexing.
        if let HirExprKind::Index(i) = &e.kind {
            if self.is_fused_self_field(&i.receiver) {
                self.visit_expr_ref(&i.idx);
                return;
            }
        }
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Index { receiver, idx, .. } = &a.target {
                if self.is_fused_self_field(receiver) {
                    self.visit_expr_ref(idx);
                    self.visit_expr_ref(&a.value);
                    return;
                }
            }
        }
        if self.is_fused_self_field(e) {
            self.ok = false;
            return;
        }
        walk_expr_ref(self, e);
    }
}

/// Minimal read-only descent. The canonical `HirVisit` would serve, but the
/// checker needs to *consume* a matched shape before its children are walked,
/// which a post-order visit cannot express.
fn walk_stmt_ref(c: &mut UseCheck, stmt: &HirStmt) {
    struct Bridge<'a>(&'a mut UseCheck);
    impl axle_hir::visitor::HirVisit for Bridge<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0.visit_expr_ref(e);
        }
        fn visit_stmt(&mut self, s: &HirStmt) {
            self.0.visit_stmt_ref(s);
        }
    }
    let mut b = Bridge(c);
    axle_hir::visitor::walk_hir_stmt(&mut b, stmt);
}

fn walk_expr_ref(c: &mut UseCheck, e: &HirExpr) {
    struct Bridge<'a>(&'a mut UseCheck);
    impl axle_hir::visitor::HirVisit for Bridge<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0.visit_expr_ref(e);
        }
        fn visit_stmt(&mut self, s: &HirStmt) {
            self.0.visit_stmt_ref(s);
        }
    }
    let mut b = Bridge(c);
    axle_hir::visitor::walk_hir_expr(&mut b, e);
}
