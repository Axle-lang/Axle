//! Which names a function body ever re-binds as a whole.
//!
//! One question, asked once per function body and answered off the AST:
//! *can any statement in this body write the binding itself* — `a = …`,
//! `a += …`, `a++`, or `&a` — as opposed to writing through it (`a[i] = …`,
//! `a.f = …`)?
//!
//! It has to be the AST, and it has to be up front. Both readers decide at
//! the **declaration** something the body cannot revise.
//! [`promote_array_size`](crate::hir_builder::stmt::var_decl) picks the
//! local's slot shape — inline storage or a pointer — and by the time the
//! body is lowered the slot is already emitted; a slot of the wrong shape is
//! not a diagnostic but a store that lands beside the buffer it was meant
//! for. `var_decl`'s range binding needs it for a different reason: lowering
//! walks a body once, forwards, so the invalidation a write performs comes
//! *after* every read the walk has already seen — and a loop back edge puts
//! a read before a write that has already happened. A binding nothing writes
//! has nothing to invalidate, which is the only version of the question a
//! single forward pass can answer.
//!
//! `&a` counts, and it is not an assignment: a raw pointer is an opaque
//! mutation channel, so a body that takes one may write the binding through
//! it at any point the walk cannot see.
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

use std::collections::HashSet;

use axle_ast::declaration::FunctionDecl;
use axle_ast::expression::{Expression, ExpressionKind};
use axle_ast::statement::{Block, Statement, StatementKind};
use axle_ast::types::AxleType;
use axle_ast::visitor::{walk_block, AstVisitor};
use axle_ast::{declaration::Declaration, program::Program};
use axle_hir::naming;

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

/// Every name that a whole-binding write anywhere in `body` can reach.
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
    fn visit_function(&mut self, _: &FunctionDecl) {}
    /// A `for-of` over a class that speaks the slot protocol is lowered to a
    /// loop that assigns its own cursor — an assignment this walk cannot see in
    /// the source. Listing the cursor's name for every `for-of` costs nothing:
    /// no source name can equal it.
    fn visit_statement(&mut self, stmt: &Statement) {
        if matches!(stmt.kind, StatementKind::ForOf { .. }) {
            self.names.insert(naming::FOR_CURSOR_LOCAL.to_string());
        }
    }

    fn visit_expression(&mut self, expr: &Expression) {
        // Only a bare name is a re-binding. `a[i] = v` and `a.f = v` write
        // *through* the binding and leave its slot exactly as declared, which
        // is what makes the promotion sound in the first place.
        //
        // The five write spellings are asked together rather than one arm per
        // form: `a = v` and `a += v` and `a++` differ in what they compute and
        // not in what they do to the binding, and a rule that knew only the
        // first would answer `Never` for a counter.
        let written = match &expr.kind {
            ExpressionKind::Assignment { target, .. }
            | ExpressionKind::CompoundAssignment { target, .. } => target,
            ExpressionKind::PostIncrement(t)
            | ExpressionKind::PostDecrement(t)
            | ExpressionKind::PreIncrement(t)
            | ExpressionKind::PreDecrement(t)
            // Not a write, and counted as one: the address escapes into a
            // value this walk stops following, so a store through it lands
            // wherever that value travels.
            | ExpressionKind::AddressOf(t) => t,
            _ => return,
        };
        if let ExpressionKind::Identifier(name) = &written.kind {
            self.names.insert(name.clone());
        }
    }

    fn visit_type(&mut self, _: &AxleType) {}
    fn visit_block(&mut self, _: &Block) {}
}

#[cfg(test)]
mod tests {
    use axle_ast::expression::{BinaryOp, Expression};
    use axle_ast::statement::{Statement, StatementKind};
    use axle_ast::NodeId;
    use axle_diagnostics::Span;

    use super::*;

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

    /// A `for-of` lowers, for a slot-protocol class, to a loop that assigns its
    /// own cursor; the pre-scan lists that name so its initial value is never
    /// recorded as the value it always holds.
    #[test]
    fn test_rebound_names_for_of_lists_the_loop_cursor() {
        let looped = stmt(StatementKind::ForOf {
            pattern: axle_ast::pattern::ForPattern::Identifier("x".into()),
            iterable: ident("xs"),
            body: block(vec![]),
            vectorize_hint: None,
        });
        let names = rebound_names(&block(vec![looped]));
        assert!(names.contains(naming::FOR_CURSOR_LOCAL), "{names:?}");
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

    /// A counter is written by `+=` and by `++` and by neither `Assignment`
    /// arm. A rule that knew only the plain `=` answered `Never` for it, and
    /// the range reader would then hold a declaration-site value for a
    /// binding that changes every iteration.
    #[test]
    fn test_rebound_names_compound_assignment_is_a_rebinding() {
        let body = block(vec![stmt(StatementKind::Expression(expr(
            ExpressionKind::CompoundAssignment {
                target: Box::new(ident("n")),
                op: BinaryOp::Add,
                value: Box::new(ident("k")),
            },
        )))]);
        assert!(rebound_names(&body).contains("n"));
    }

    #[test]
    fn test_rebound_names_increment_is_a_rebinding() {
        for kind in [
            ExpressionKind::PostIncrement(Box::new(ident("n"))),
            ExpressionKind::PostDecrement(Box::new(ident("n"))),
            ExpressionKind::PreIncrement(Box::new(ident("n"))),
            ExpressionKind::PreDecrement(Box::new(ident("n"))),
        ] {
            let body = block(vec![stmt(StatementKind::Expression(expr(kind)))]);
            assert!(rebound_names(&body).contains("n"));
        }
    }

    /// `&n` writes nothing by itself and is still counted: the address is a
    /// mutation channel this walk stops following at the operand.
    #[test]
    fn test_rebound_names_address_of_is_a_possible_rebinding() {
        let body = block(vec![stmt(StatementKind::Expression(expr(
            ExpressionKind::AddressOf(Box::new(ident("n"))),
        )))]);
        assert!(rebound_names(&body).contains("n"));
    }

    /// The other half of the same claim: an element store through a binding
    /// is still not a re-binding, whichever write spelling it uses.
    #[test]
    fn test_rebound_names_compound_element_store_is_not_a_rebinding() {
        let body = block(vec![stmt(StatementKind::Expression(expr(
            ExpressionKind::CompoundAssignment {
                target: Box::new(expr(ExpressionKind::IndexAccess {
                    object: Box::new(ident("a")),
                    index: Box::new(ident("i")),
                })),
                op: BinaryOp::Add,
                value: Box::new(ident("v")),
            },
        )))]);
        assert!(rebound_names(&body).is_empty());
    }
}
