//! The range-value `for-of` desugar — `for (i of r)` over a range held in a
//! binding, a field or a call result, as the counted loop over the bounds the
//! value carries.
//!
//! # Pipeline role
//!
//! Entry: an already-lowered iterable whose type is `Range<T>` and whose node is
//! not the `lo..hi` written in the header ([`reads_a_held_range`]).
//! Exit: an ordinary `Block` holding an `if` on `r.inclusive` over two `for-of`
//! loops, one per range operator — no new `HirStmtKind`, so codegen keeps its
//! single counted-loop lowering, `trip_count` and `bind_induction_range` keep
//! seeing a `RangeBinary`, and no second emission path exists to keep in step.
//!
//! ```text
//! for (i of r) { … }
//! ⇒  {
//!        if (r.inclusive) { for (i of r.start ..= r.end) { … } }
//!        else             { for (i of r.start ..  r.end) { … } }
//!    }
//! ```
//!
//! The body is lowered once per arm, so a range whose exclusive end is not a
//! value of its element type (`0..=255` over `u8`) is walked in full by the
//! inclusive loop codegen already has, with no `end + 1` that could wrap.
//!
//! The loop is written as **AST** and lowered through the door a written loop
//! takes (see `for_of_iteration` for why), with the iterable lowered once to learn
//! its type. A path to a binding is read where it is written, at each use; a
//! computed range is evaluated once into a `$for_range_value` binding.

use std::collections::HashSet;

use axle_common::{NodeId, VectorizeHint};
use axle_diagnostics::Span;
use axle_hir_core::naming;
use axle_hir_core::naming::RANGE_FIELD_NAMES;
use axle_hir_core::ty::HirType;

use axle_ast::expression::{BinaryOp, Expression, ExpressionKind};
use axle_ast::pattern::ForPattern;
use axle_ast::statement::{Block, Statement, StatementKind};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

use super::synthetic::LoopLocal;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::stmt::convert_statement_seq;

/// The AST id every node of the desugar carries: they come from no parse, and the
/// HIR nodes they lower to mint their own. Lowering reads no table keyed by an AST
/// id, so the shared id (and the body lowered once per arm) aliases nothing.
const SYNTHESISED_NODE_ID: NodeId = NodeId::new(0);

/// The `for-of` as written: what the desugar reads off the AST.
pub(super) struct RangeValueSite<'a> {
    pub(super) pattern: &'a ForPattern,
    pub(super) iterable: &'a Expression,
    pub(super) body: &'a Block,
    pub(super) vectorize_hint: Option<VectorizeHint>,
    pub(super) span: Span,
}

/// Whether `iterable` is a range *value* — a `Range<T>` that is not the
/// `lo..hi` the loop header spells, which the loop reads the bounds of
/// directly.
pub(super) fn reads_a_held_range(iterable: &HirExpr) -> bool {
    matches!(iterable.ty, HirType::Range(_))
        && !matches!(iterable.kind, HirExprKind::RangeBinary(_))
}

impl RangeValueSite<'_> {
    /// Lower the loop into the block above. `iterable` is the already-lowered
    /// range value.
    pub(super) fn desugar(&self, ctx: &mut LowerCtx, iterable: HirExpr) -> HirStmt {
        let synth = Synth { span: self.span };
        let stmts = ctx.with_scope(|ctx| {
            let mut lowered: Vec<HirStmt> = Vec::new();
            let held = if self.iterable.is_place_path() {
                // One copy per use: each is lowered once, so the copies stay
                // distinct nodes.
                self.iterable.clone()
            } else {
                lowered.push(self.bind_range(ctx, iterable));
                synth.name(naming::FOR_RANGE_VALUE_LOCAL)
            };
            let counted = synth.counted_loop(self, &held);
            let diagnosed = ctx.errors.len();
            lowered.extend(convert_statement_seq(ctx, &counted));
            drop_repeated_diagnostics(&mut ctx.errors, diagnosed);
            lowered
        });
        HirStmt::new(
            HirStmtKind::Block(HirBlock::new(stmts, self.span)),
            self.span,
        )
    }

    /// Park a computed range in the loop's own binding, declared in the scope
    /// frame the loop's statements are lowered in so they can name it.
    fn bind_range(&self, ctx: &mut LowerCtx, iterable: HirExpr) -> HirStmt {
        let held = LoopLocal::immutable(
            naming::FOR_RANGE_VALUE_LOCAL,
            iterable.ty.clone(),
            self.span,
        );
        let local = held.register_nameable(ctx);
        held.declaration(local, Some(iterable))
    }
}

/// Keep the first of every diagnostic raised from `first` on. The body is
/// lowered once per arm, so a mistake in it is found twice, at one span, with one
/// message: the author wrote it once and reads it once.
fn drop_repeated_diagnostics(errors: &mut Vec<SemanticError>, first: usize) {
    let mut seen = HashSet::new();
    let raised = errors.split_off(first);
    errors.extend(
        raised
            .into_iter()
            .filter(|e| seen.insert((e.code, e.span, e.message.clone()))),
    );
}

/// Builds the synthetic AST. Every node carries the loop's own span, so a
/// diagnostic about a read the author never wrote points at the loop.
struct Synth {
    span: Span,
}

impl Synth {
    fn expr(&self, kind: ExpressionKind) -> Expression {
        Expression::new(kind, self.span, SYNTHESISED_NODE_ID)
    }

    fn name(&self, name: &str) -> Expression {
        self.expr(ExpressionKind::Identifier(name.to_string()))
    }

    fn field(&self, range: &Expression, field: &str) -> Expression {
        self.expr(ExpressionKind::FieldAccess {
            object: Box::new(range.clone()),
            field: field.to_string(),
        })
    }

    fn binary(&self, left: Expression, op: BinaryOp, right: Expression) -> Expression {
        self.expr(ExpressionKind::Binary {
            left: Box::new(left),
            op,
            right: Box::new(right),
        })
    }

    /// `for (<pattern> of range.start <op> range.end) <the author's body>`,
    /// with `op` the exclusive or the inclusive range operator.
    fn bounded_loop(
        &self,
        site: &RangeValueSite<'_>,
        range: &Expression,
        op: BinaryOp,
    ) -> Statement {
        let [start, end, _] = RANGE_FIELD_NAMES;
        let bounds = self.binary(self.field(range, start), op, self.field(range, end));
        Statement::new(
            StatementKind::ForOf {
                pattern: site.pattern.clone(),
                iterable: bounds,
                body: site.body.clone(),
                vectorize_hint: site.vectorize_hint,
            },
            self.span,
            SYNTHESISED_NODE_ID,
        )
    }

    fn block_of(&self, stmt: Statement) -> Block {
        Block::new(vec![stmt], self.span)
    }

    /// `if (range.inclusive) { <inclusive loop> } else { <exclusive loop> }`.
    fn counted_loop(&self, site: &RangeValueSite<'_>, range: &Expression) -> Statement {
        let [_, _, inclusive] = RANGE_FIELD_NAMES;
        let inclusive_loop = self.bounded_loop(site, range, BinaryOp::RangeInclusive);
        let exclusive_loop = self.bounded_loop(site, range, BinaryOp::Range);
        Statement::new(
            StatementKind::If {
                condition: self.field(range, inclusive),
                then_block: self.block_of(inclusive_loop),
                else_block: Some(self.block_of(exclusive_loop)),
                else_if: None,
            },
            self.span,
            SYNTHESISED_NODE_ID,
        )
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;

    fn site_over(iterable: &Expression, body: &Block) -> Statement {
        let pattern = ForPattern::Identifier("i".to_string());
        let site = RangeValueSite {
            pattern: &pattern,
            iterable,
            body,
            vectorize_hint: None,
            span: Span::new(0, 1),
        };
        let synth = Synth { span: site.span };
        synth.counted_loop(&site, iterable)
    }

    #[test]
    fn test_counted_loop_walks_inclusive_and_exclusive_arms_without_an_end_sum() {
        let range = Synth {
            span: Span::new(0, 1),
        }
        .name("r");
        let body = Block::new(Vec::new(), Span::new(0, 1));
        let looped = site_over(&range, &body);
        let StatementKind::If {
            then_block,
            else_block: Some(else_block),
            ..
        } = looped.kind
        else {
            panic!("expected an if on the inclusive flag");
        };
        let operator_of = |block: &Block| -> BinaryOp {
            let Some(Statement {
                kind: StatementKind::ForOf { iterable, .. },
                ..
            }) = block.statements.first()
            else {
                panic!("expected a for-of in the arm");
            };
            let ExpressionKind::Binary { op, right, .. } = &iterable.kind else {
                panic!("expected the bounds of the counted loop");
            };
            assert!(matches!(right.kind, ExpressionKind::FieldAccess { .. }));
            op.clone()
        };
        assert_eq!(operator_of(&then_block), BinaryOp::RangeInclusive);
        assert_eq!(operator_of(&else_block), BinaryOp::Range);
    }

    #[test]
    fn test_reads_a_held_range_accepts_a_range_typed_local_and_refuses_a_non_range() {
        let mut ctx = LowerCtx::new();
        let held = ctx.make_expr(
            Span::new(0, 1),
            HirType::Range(Box::new(HirType::I32)),
            HirExprKind::Local(axle_hir_core::ids::LocalId::new(0)),
        );
        assert!(reads_a_held_range(&held));
        let not_a_range = ctx.make_expr(Span::new(0, 1), HirType::I32, HirExprKind::IntLiteral(0));
        assert!(!reads_a_held_range(&not_a_range));
    }
}
