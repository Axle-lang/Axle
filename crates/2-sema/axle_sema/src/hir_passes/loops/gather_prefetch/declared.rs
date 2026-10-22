//! Which locals the loop body itself binds.
//!
//! The gather hint sits at the **head** of a loop body and re-emits two array
//! receivers there, so a receiver the body declares does not exist yet at the
//! point the hint would name it. Answered from the body's statements rather
//! than from a type, and split from [`super::recognise`] because the shape of a
//! gather and the provenance of its receivers are different questions: one
//! reads an expression tree, the other the statements around it.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_stmt, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirForPattern, HirStmt, HirStmtKind, LocalId};

/// Every local `body` declares, at any depth.
///
/// # Why the hint needs this
///
/// `hint_loop` inserts the hint at `body.stmts[0]`, and the hint re-emits the
/// table and the index array by name. `find` walks the whole body, so it will
/// happily recognise a gather over a buffer the body allocates per iteration —
/// and the hint would then read that name one statement *above* its own
/// declaration.
///
/// The failure is not subtle and it is not a mis-optimisation: codegen has no
/// binding for the local at that point and answers a typed internal error, so a
/// program that compiles at `-O0` stops compiling at `-O1`. Had the addressing
/// happened to resolve, the size test's header load (`ptr - 8` through an
/// uninitialised slot) would have been the next thing to go wrong.
pub(super) fn declared_in(body: &HirBlock) -> HashSet<LocalId> {
    let mut scan = DeclaredScan {
        locals: HashSet::new(),
    };
    walk_hir_block(&mut scan, body);
    scan.locals
}

struct DeclaredScan {
    locals: HashSet<LocalId>,
}

impl HirVisit for DeclaredScan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.locals.insert(decl.local);
            }
            // A binder too: resting this gate on `Scan`'s non-descent would
            // make it a gate about `Scan` rather than scope, and a name bound
            // here is one the hint could read above its own binding.
            HirStmtKind::ForOf(fo) => match &fo.pattern {
                HirForPattern::Identifier(id) => {
                    self.locals.insert(*id);
                }
                HirForPattern::Destructure(ids) => {
                    self.locals.extend(ids.iter().copied());
                }
            },
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Whether `receiver` names a local the loop body itself declares.
pub(super) fn declared_inside(receiver: &HirExpr, body_locals: &HashSet<LocalId>) -> bool {
    matches!(&receiver.kind, HirExprKind::Local(id) if body_locals.contains(id))
}
