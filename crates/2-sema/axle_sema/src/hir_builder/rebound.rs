//! Which names a function body ever re-binds as a whole.
//!
//! One question, asked once per function body and answered off the AST:
//! *does any statement in this body write the binding itself* — `a = …` — as
//! opposed to writing through it (`a[i] = …`, `a.f = …`)?
//!
//! It has to be the AST, and it has to be up front. The reader is
//! [`promote_array_size`](crate::hir_builder::stmt::var_decl), which runs at
//! the declaration and decides the local's **slot shape** — inline storage or
//! a pointer. By the time the body is lowered the slot is already emitted, so
//! a fact learned later cannot change it, and a slot of the wrong shape is not
//! a diagnostic: it is a store that lands beside the buffer it was meant for.
//!
//! # Which way conservative runs
//!
//! The answer is by **name**, not by [`LocalId`](axle_hir::LocalId) — the ids
//! do not exist yet when the question is asked. So two bindings that share a
//! name in sibling scopes share an answer, and re-binding either one is
//! reported for both. That direction is the safe one: a false *yes* costs a
//! promotion, so an array keeps a pointer slot and its bounds stay dynamic —
//! slower, correct. A false *no* is the failure this module exists to prevent:
//! an inline slot re-bound to a heap buffer, where the store writes a pointer
//! over the first elements and every later read still addresses the inline
//! array.
//!
//! A nested `fn` declared inside the body is walked too, for the same reason:
//! its own `a = …` cannot reach the enclosing binding, so counting it is a
//! false yes, and a false yes only costs speed.

use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::statement::{Block, Statement};
use axle_ast::types::AxleType;
use axle_ast::visitor::{walk_block, AstVisitor};
use axle_ast::{declaration::Declaration, program::Program};
use std::collections::HashSet;

/// Whether a binding is ever re-bound as a whole in the body being lowered.
///
/// A named answer rather than a `bool`, because both readings are defensible
/// at a call site and only one of them is safe: see the module docs on which
/// way the conservative default runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rebind {
    /// No statement in the body writes this binding itself.
    Never,
    /// Some statement does — or a homonym in a sibling scope does.
    Possible,
}

/// Every name that appears as the target of a whole-binding assignment
/// anywhere in `body`.
pub(crate) fn rebound_names(body: &Block) -> HashSet<String> {
    let mut collector = ReboundNames {
        names: HashSet::new(),
    };
    walk_block(&mut collector, body);
    collector.names
}

/// The collector. Every `visit_*` is a leaf: `walk_block` / `walk_statement` /
/// `walk_expression` own the descent and call back into `visit_expression` for
/// each node, so recursing here as well would re-walk each subtree once per
/// level.
struct ReboundNames {
    names: HashSet<String>,
}

impl AstVisitor for ReboundNames {
    fn visit_program(&mut self, _: &Program) {}
    fn visit_declaration(&mut self, _: &Declaration) {}
    fn visit_function(&mut self, _: &axle_ast::declaration::FunctionDecl) {}
    fn visit_statement(&mut self, _: &Statement) {}

    fn visit_expression(&mut self, expr: &Expression) {
        // Only a bare name is a re-binding. `a[i] = v` and `a.f = v` write
        // *through* the binding and leave its slot exactly as declared, which
        // is what makes the promotion sound in the first place.
        let ExpressionKind::Assignment { target, .. } = &expr.kind else {
            return;
        };
        if let ExpressionKind::Identifier(name) = &target.kind {
            self.names.insert(name.clone());
        }
    }

    fn visit_type(&mut self, _: &AxleType) {}
    fn visit_block(&mut self, _: &Block) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::expression::Expression;
    use axle_ast::statement::{Statement, StatementKind};
    use axle_ast::NodeId;
    use axle_diagnostics::Span;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(kind: ExpressionKind) -> Expression {
        Expression::new(kind, sp(), NodeId::new(0))
    }

    fn ident(name: &str) -> Expression {
        expr(ExpressionKind::Identifier(name.to_string()))
    }

    fn stmt(kind: StatementKind) -> Statement {
        Statement::new(kind, sp(), NodeId::new(0))
    }

    fn block(statements: Vec<Statement>) -> Block {
        Block {
            statements,
            span: sp(),
        }
    }

    fn assign(target: Expression, value: Expression) -> Statement {
        stmt(StatementKind::Expression(expr(
            ExpressionKind::Assignment {
                target: Box::new(target),
                value: Box::new(value),
            },
        )))
    }

    #[test]
    fn test_rebound_names_whole_binding_assignment_is_reported() {
        let body = block(vec![assign(ident("a"), ident("b"))]);
        assert!(rebound_names(&body).contains("a"));
    }

    /// The distinction the whole rule rests on: writing *through* a binding
    /// leaves its slot shape untouched, so an element store must not be read
    /// as a re-binding — every promoted array is written that way.
    #[test]
    fn test_rebound_names_element_store_is_not_a_rebinding() {
        let body = block(vec![assign(
            expr(ExpressionKind::IndexAccess {
                object: Box::new(ident("a")),
                index: Box::new(ident("i")),
            }),
            ident("v"),
        )]);
        assert!(rebound_names(&body).is_empty());
    }

    #[test]
    fn test_rebound_names_field_store_is_not_a_rebinding() {
        let body = block(vec![assign(
            expr(ExpressionKind::FieldAccess {
                object: Box::new(ident("a")),
                field: "f".to_string(),
            }),
            ident("v"),
        )]);
        assert!(rebound_names(&body).is_empty());
    }

    /// A re-binding nested in a branch is still a re-binding — the promotion
    /// is a claim about the whole body, not about its first statement.
    #[test]
    fn test_rebound_names_assignment_inside_a_branch_is_reported() {
        let inner = block(vec![assign(ident("a"), ident("b"))]);
        let body = block(vec![stmt(StatementKind::If {
            condition: ident("c"),
            then_block: inner,
            else_block: None,
            else_if: None,
        })]);
        assert!(rebound_names(&body).contains("a"));
    }

    #[test]
    fn test_rebound_names_body_with_no_assignment_reports_nothing() {
        let body = block(vec![stmt(StatementKind::Return(Some(ident("a"))))]);
        assert!(rebound_names(&body).is_empty());
    }
}
