//! Which locals of a function a name written at a byte offset can resolve to.
//!
//! A fact derived by walking the HIR, so it lives here rather than as a method
//! on `HirFunction`: a visitor override in `axle_hir` would put the walk's
//! names in the codegen-facing call graph.
//!
//! A `HirLocal` carries no block extent, so scope is read from the tree around
//! it. A `let` / `var` is visible when the block holding the statement contains
//! the offset and the statement ends at or before it. A binder a statement does
//! not declare is visible only inside what it scopes: a `for-of` pattern inside
//! the loop body, a C-style `for` header's `let` inside the loop, a `catch`
//! variable inside its handler, a `match` arm's pattern inside the arm.
//!
//! A local no binder form claims (a hand-built table entry, a synthesised one)
//! has no extent to test and is admitted by its declaration offset alone.
//!
//! Entry: a function, a source and an offset in that source. Exit: the ids of
//! the function's table entries visible there, in table order.

use std::collections::HashSet;

use axle_diagnostics::{SourceId, Span};
use axle_hir_core::ids::LocalId;

use axle_hir::expr::HirMatchArm;
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirCatchClause, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_catch_clause, walk_hir_function, walk_hir_match_arm, walk_hir_stmt,
    HirVisit,
};

/// A source position a name is written at.
#[derive(Debug, Clone, Copy)]
pub struct ScopePoint {
    /// The source the name is written in.
    pub source: SourceId,
    /// The byte offset of the name in that source.
    pub offset: u32,
}

impl ScopePoint {
    /// The locals of `function` a name written here can resolve to: declared in
    /// the source at or before the offset, and not owned by a scope that closed
    /// before it.
    pub fn visible_locals(self, function: &HirFunction) -> Vec<LocalId> {
        let mut scope = ScopeAt {
            source: self.source,
            offset: self.offset,
            scoped: HashSet::new(),
            visible: HashSet::new(),
        };
        walk_hir_function(&mut scope, function);

        function
            .locals
            .iter()
            .filter(|local| {
                let declared_before =
                    local.span.source() == self.source && local.span.start() <= self.offset;
                let in_scope =
                    scope.visible.contains(&local.id) || !scope.scoped.contains(&local.id);
                declared_before && in_scope
            })
            .map(|local| local.id)
            .collect()
    }
}

/// The walk behind [`ScopePoint::visible_locals`]: `scoped` is every local
/// a binder form claims, `visible` the claimed ones whose scope holds the
/// offset.
struct ScopeAt {
    source: SourceId,
    offset: u32,
    scoped: HashSet<LocalId>,
    visible: HashSet<LocalId>,
}

impl ScopeAt {
    /// Whether `span` lies in the source being asked about and covers the offset.
    fn scope_holds_offset(&self, span: Span) -> bool {
        span.contains(self.source, self.offset)
    }

    /// Claim `local` for a scope; it is visible when `scope_holds_offset`.
    fn claim(&mut self, local: LocalId, scope_holds_offset: bool) {
        self.scoped.insert(local);
        if scope_holds_offset {
            self.visible.insert(local);
        }
    }
}

impl HirVisit for ScopeAt {
    fn visit_block(&mut self, block: &HirBlock) {
        let holds_offset = self.scope_holds_offset(block.span);
        for stmt in &block.stmts {
            let Some(decl) = stmt.as_variable_decl() else {
                continue;
            };
            let declared_already = stmt.span.end() <= self.offset;
            self.claim(decl.local, holds_offset && declared_already);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::ForOf(for_of) = &stmt.kind {
            let in_body = self.scope_holds_offset(for_of.body.span);
            for local in for_of.pattern.locals() {
                self.claim(*local, in_body);
            }
        }
        if let HirStmtKind::ForLoop(header_loop) = &stmt.kind {
            let header_decl = header_loop
                .init
                .as_deref()
                .and_then(HirStmt::as_variable_decl);
            if let Some(decl) = header_decl {
                let in_loop = self.scope_holds_offset(stmt.span);
                self.claim(decl.local, in_loop);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_catch_clause(&mut self, clause: &HirCatchClause) {
        let in_handler = self.scope_holds_offset(clause.body.span);
        self.claim(clause.variable, in_handler);
        walk_hir_catch_clause(self, clause);
    }

    fn visit_match_arm(&mut self, arm: &HirMatchArm) {
        let in_arm = self.scope_holds_offset(arm.span);
        for local in arm.pattern.bound_locals() {
            self.claim(local, in_arm);
        }
        walk_hir_match_arm(self, arm);
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirLocal;
    use axle_hir::stmt::{HirForOfStmt, HirForPattern, HirLoopMeta, HirVariableDecl};

    use super::*;

    const SOURCE: SourceId = SourceId(1);
    const OTHER_SOURCE: SourceId = SourceId(2);
    const LET_BEFORE: LocalId = LocalId::new(0);
    const LOOP_VARIABLE: LocalId = LocalId::new(1);
    const LET_AFTER: LocalId = LocalId::new(2);
    const STRAY: LocalId = LocalId::new(9);
    /// Cursor inside the loop body.
    const IN_LOOP: u32 = 50;
    /// Cursor past the loop, before the second `let`.
    const BETWEEN: u32 = 65;
    /// Cursor past every declaration.
    const AT_END: u32 = 90;

    fn visible_at(source: SourceId, offset: u32) -> Vec<LocalId> {
        ScopePoint { source, offset }.visible_locals(&function())
    }

    fn span(start: u32, end: u32) -> Span {
        Span::with_source(SOURCE, start, end)
    }

    fn local(id: LocalId, name: &str, declared_at: u32) -> HirLocal {
        HirLocal {
            id,
            name: name.into(),
            span: span(declared_at, declared_at + 1),
            ..Default::default()
        }
    }

    fn let_stmt(id: LocalId, start: u32, end: u32) -> HirStmt {
        let decl = HirVariableDecl {
            local: id,
            name: "v".into(),
            ty: HirType::I32,
            init: None,
            mutability: Mutability::Mutable,
        };
        HirStmt::new(HirStmtKind::VariableDecl(decl), span(start, end))
    }

    fn for_of_stmt() -> HirStmt {
        let iterable = HirExpr::new(
            HirNodeId::new(1),
            span(26, 28),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let for_of = HirForOfStmt {
            pattern: HirForPattern::Identifier(LOOP_VARIABLE),
            iterable,
            body: HirBlock::new(Vec::new(), span(30, 60)),
            bounds_prechecks: Vec::new(),
            has_outer_continue: false,
            meta: HirLoopMeta::default(),
        };
        HirStmt::new(HirStmtKind::ForOf(for_of), span(20, 60))
    }

    /// `let a; for x of 0 { }  let b;` in one body spanning 0..100.
    fn function() -> HirFunction {
        let stmts = vec![
            let_stmt(LET_BEFORE, 10, 15),
            for_of_stmt(),
            let_stmt(LET_AFTER, 70, 75),
        ];
        HirFunction {
            locals: vec![
                local(LET_BEFORE, "a", 10),
                local(LOOP_VARIABLE, "x", 24),
                local(LET_AFTER, "b", 70),
            ],
            body: HirBlock::new(stmts, span(0, 100)),
            span: span(0, 100),
            ..Default::default()
        }
    }

    #[test]
    fn test_visible_locals_inside_a_loop_sees_the_loop_variable() {
        assert_eq!(visible_at(SOURCE, IN_LOOP), vec![LET_BEFORE, LOOP_VARIABLE]);
    }

    #[test]
    fn test_visible_locals_after_a_loop_does_not_leak_its_variable() {
        assert_eq!(visible_at(SOURCE, BETWEEN), vec![LET_BEFORE]);
        assert_eq!(visible_at(SOURCE, AT_END), vec![LET_BEFORE, LET_AFTER]);
    }

    #[test]
    fn test_visible_locals_other_source_sees_nothing() {
        assert!(visible_at(OTHER_SOURCE, AT_END).is_empty());
    }

    #[test]
    fn test_visible_locals_unclaimed_local_is_admitted_by_declaration_offset() {
        let mut f = function();
        f.locals.push(local(STRAY, "stray", 5));
        assert!(ScopePoint {
            source: SOURCE,
            offset: AT_END
        }
        .visible_locals(&f)
        .contains(&STRAY));
        assert!(!ScopePoint {
            source: SOURCE,
            offset: 4
        }
        .visible_locals(&f)
        .contains(&STRAY));
    }
}
