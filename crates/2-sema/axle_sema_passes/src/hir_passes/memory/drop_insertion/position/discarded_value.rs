//! Which blocks of an expression are statements once nobody reads its value.
//!
//! ```text
//!  match s { A => { x = a; }, B => { x = b; } };     nobody reads the match:
//!            └ statements ┘        └ statements ┘    its arms are statements
//!
//!  f(match s { A => { … }, B => { … } });            nobody reads the call, and the
//!                                                    call reads the match: values
//! ```
//!
//! One rule, three readers. Told apart, they would settle one store twice, or never:
//!
//! | Reader | What it does with such a block |
//! |---|---|
//! | `walk::nested_blocks` | walks it, and lifts the store that ends it into its statements |
//! | `handles::abandoned` | counts the stores of launch handles the walk lifts |
//! | `program::collectors` | leaves its stores to the walk, which meets each in its turn |
//!
//! Entry: an expression in a position where its value is dropped. Exit: the part of
//! it that is dropped in turn, borrowed as the reader needs it.

use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchType};
use axle_hir::stmt::HirBlock;
use axle_hir::visitor::{walk_hir_pattern, HirVisit};

/// A scan that tells the blocks the walk runs as statements from the values an
/// expression reads.
pub(in super::super) trait VisitDiscarded: HirVisit {
    /// `block` is a statement block of its own.
    fn visit_statement_block(&mut self, block: &HirBlock);

    /// Scan `expr`, whose value is dropped: an expression statement, or the tail of a
    /// statement block.
    fn visit_discarded_expr(&mut self, expr: &HirExpr) {
        match DiscardedValue::of(expr) {
            DiscardedValue::Block(block) => self.visit_statement_block(block),
            DiscardedValue::Match(choice) => {
                self.visit_expr(&choice.scrutinee);
                for arm in &choice.arms {
                    walk_hir_pattern(self, &arm.pattern);
                    if let Some(guard) = &arm.guard {
                        self.visit_expr(guard);
                    }
                    self.visit_discarded_expr(&arm.body);
                }
            }
            DiscardedValue::MatchType(choice) => {
                for arm in &choice.arms {
                    self.visit_discarded_expr(&arm.body);
                }
            }
            DiscardedValue::ReadsItsParts(expr) => self.visit_expr(expr),
        }
    }
}

/// An expression whose value is dropped, to be read.
enum DiscardedValue<'e> {
    /// The block is a statement block.
    Block(&'e HirBlock),
    /// The scrutinee and the guards are read, the arms are dropped.
    Match(&'e HirMatch),
    /// A `match type` over a type not known yet: the arms are dropped.
    MatchType(&'e HirMatchType),
    /// The expression reads whatever block it holds.
    ReadsItsParts(&'e HirExpr),
}

impl<'e> DiscardedValue<'e> {
    fn of(expr: &'e HirExpr) -> Self {
        match &expr.kind {
            HirExprKind::Block(block) => Self::Block(block),
            HirExprKind::Match(choice) => Self::Match(choice),
            HirExprKind::MatchType(choice) => Self::MatchType(choice),
            _ => Self::ReadsItsParts(expr),
        }
    }
}

/// [`DiscardedValue`], to be rewritten.
pub(in super::super) enum DiscardedValueMut<'e> {
    Block(&'e mut HirBlock),
    Match(&'e mut HirMatch),
    MatchType(&'e mut HirMatchType),
    ReadsItsParts(&'e mut HirExpr),
}

impl<'e> DiscardedValueMut<'e> {
    pub(in super::super) fn of(expr: &'e mut HirExpr) -> Self {
        match expr.kind {
            HirExprKind::Block(ref mut block) => Self::Block(block),
            HirExprKind::Match(ref mut choice) => Self::Match(choice),
            HirExprKind::MatchType(ref mut choice) => Self::MatchType(choice),
            _ => Self::ReadsItsParts(expr),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::visitor::walk_hir_expr;

    use crate::tests::{analyze_code_uninlined, user_fn};

    use super::*;

    /// The part each version of the rule names, for every expression of a body.
    #[derive(Default)]
    struct Answers {
        read: Vec<&'static str>,
        rewritten: Vec<&'static str>,
    }

    impl HirVisit for Answers {
        fn visit_expr(&mut self, expr: &HirExpr) {
            self.read.push(match DiscardedValue::of(expr) {
                DiscardedValue::Block(_) => "block",
                DiscardedValue::Match(_) => "match",
                DiscardedValue::MatchType(_) => "match type",
                DiscardedValue::ReadsItsParts(_) => "reads",
            });
            self.rewritten
                .push(match DiscardedValueMut::of(&mut expr.clone()) {
                    DiscardedValueMut::Block(_) => "block",
                    DiscardedValueMut::Match(_) => "match",
                    DiscardedValueMut::MatchType(_) => "match type",
                    DiscardedValueMut::ReadsItsParts(_) => "reads",
                });
            walk_hir_expr(self, expr);
        }
    }

    /// The walk lifts a store out of the blocks the handle scan counted, so what one
    /// calls a statement block the other must too.
    #[test]
    fn test_discarded_value_the_reader_and_the_rewriter_name_the_same_part() {
        let program = analyze_code_uninlined(
            "enum Side { Left(i32), Right }
fn id(v : i32) : i32 { return v; }
fn f(s : Side) : i32 {
    var x = 0;
    match s { Side::Left(v) => { x = id(v); }, Side::Right => { x = 2; } }
    return id(match s { Side::Left(v) => id(v), Side::Right => x });
}",
        );
        let mut answers = Answers::default();
        answers.visit_block(&user_fn(&program, "f").body);

        assert_eq!(answers.read, answers.rewritten);
        for part in ["block", "match", "reads"] {
            assert!(answers.read.contains(&part), "no {part} in the fixture");
        }
    }
}
