//! Which locals a subtree binds — the one answer to "is this name declared
//! inside here".
//!
//! A pass that moves code out of a block (a loop-invariant hoist, a prefetch at
//! the head of a loop body) must not carry a read of a name above the place
//! that binds it: codegen has no slot for it there. Every binder form is named
//! here, so a pass that asks cannot miss one a later lowering introduces.
//!
//! Entry: any block. Exit: every local a `let` (a `for` header's and a `try`
//! resource's included), a `for-of` pattern, a `match` arm's pattern or a
//! `catch` clause binds, at any depth. A closure's body is a function of its
//! own and binds nothing in the block.

use std::collections::HashSet;
use std::slice;

use axle_hir_core::ids::LocalId;

use crate::expr::{HirExpr, HirMatchArm};
use crate::stmt::{HirBlock, HirCatchClause, HirForPattern, HirStmt, HirStmtKind};
use crate::visitor::{
    walk_hir_block, walk_hir_catch_clause, walk_hir_match_arm, walk_hir_stmt, HirVisit,
};

impl HirBlock {
    /// Every local this block binds, at any depth.
    pub fn locals_bound_within(&self) -> HashSet<LocalId> {
        let mut binders = Binders {
            locals: HashSet::new(),
        };
        walk_hir_block(&mut binders, self);
        binders.locals
    }

    /// The locals this block declares, at any depth, with a buffer of scalars
    /// allocated at the declaration (`let out : i64[] = new i64[n];`).
    ///
    /// What the declaration says, and only that: a later store or a second name
    /// is the caller's question, asked of the uses.
    pub fn locals_declared_with_new_scalar_buffers(&self) -> HashSet<LocalId> {
        let mut declared = NewScalarBuffers {
            locals: HashSet::new(),
        };
        walk_hir_block(&mut declared, self);
        declared.locals
    }
}

/// The walk behind [`HirBlock::locals_declared_with_new_scalar_buffers`].
struct NewScalarBuffers {
    locals: HashSet<LocalId>,
}

impl HirVisit for NewScalarBuffers {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let allocated = decl.init.as_ref().is_some_and(HirExpr::is_array_allocation);
            if allocated && decl.ty.is_scalar_buffer() {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

impl HirForPattern {
    /// The locals this pattern binds, in source order.
    pub fn locals(&self) -> &[LocalId] {
        match self {
            HirForPattern::Identifier(local) => slice::from_ref(local),
            HirForPattern::Destructure(locals) => locals,
        }
    }
}

struct Binders {
    locals: HashSet<LocalId>,
}

impl HirVisit for Binders {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.locals.insert(decl.local);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_for_pattern(&mut self, pattern: &HirForPattern) {
        self.locals.extend(pattern.locals().iter().copied());
    }

    fn visit_match_arm(&mut self, arm: &HirMatchArm) {
        self.locals.extend(arm.pattern.bound_locals());
        walk_hir_match_arm(self, arm);
    }

    fn visit_catch_clause(&mut self, clause: &HirCatchClause) {
        self.locals.insert(clause.variable);
        walk_hir_catch_clause(self, clause);
    }
}
