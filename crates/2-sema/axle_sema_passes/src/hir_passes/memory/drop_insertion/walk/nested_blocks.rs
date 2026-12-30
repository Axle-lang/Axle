//! The blocks living inside expressions: a `match` arm, a block expression, a branch
//! of a choice. The statement walk steps over them, so they are reached here, each in
//! the position it holds.
//!
//! ```text
//!  let r = match s { A => { … }, … };     read      BlockPosition::Value
//!  match s { A => { … }, … };             dropped   BlockPosition::Statement
//! ```
//!
//! The position decides what becomes of a store that ends the block. Dropped, it is
//! lifted into the statements, where the release of the value it supersedes has a
//! place to go. Read, it is the block's value and stays.
//!
//! Entry: a statement or an expression of the block being walked. Exit: every block
//! in it went through `rewrite_block`, in a frame of its own.

use std::mem;

use axle_hir_core::ids::LocalId;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirMatch, HirMatchArm};
use axle_hir::pattern::HirPattern;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{self, HirStmtRewrite};

use super::walker::Walker;
use crate::hir_passes::memory::drop_insertion::position::discarded_value::DiscardedValueMut;
use crate::hir_passes::memory::drop_insertion::position::BlockPosition;

impl Walker<'_> {
    /// Reach the blocks of `stmt`'s own expressions. The value of an expression
    /// statement is dropped, and every other statement reads what it holds.
    pub(super) fn reach_blocks_of(&mut self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::Expression(expr) => self.reach_discarded_expr(expr),
            _ => self.reaching_value_blocks(|walker| {
                visitor::rewrite_value_blocks_in_stmt(walker, stmt);
            }),
        }
    }

    /// Reach the blocks of `expr`, an expression that sits where `position` says.
    pub(super) fn reach_expr(&mut self, expr: &mut HirExpr, position: BlockPosition) {
        match position {
            BlockPosition::Statement => self.reach_discarded_expr(expr),
            BlockPosition::Value => self.reach_read_expr(expr),
        }
    }

    /// Reach the blocks of an expression whose value something reads.
    pub(super) fn reach_read_expr(&mut self, expr: &mut HirExpr) {
        self.reaching_value_blocks(|walker| visitor::rewrite_value_blocks(walker, expr));
    }

    /// Reach the blocks of an expression whose value nobody reads: an expression
    /// statement, the update of a `for`, the tail of a statement block.
    pub(super) fn reach_discarded_expr(&mut self, expr: &mut HirExpr) {
        match DiscardedValueMut::of(expr) {
            DiscardedValueMut::Block(block) => self.rewrite_block(block),
            DiscardedValueMut::Match(choice) => {
                self.reach_match(choice, BlockPosition::Statement);
            }
            DiscardedValueMut::MatchType(choice) => {
                for arm in &mut choice.arms {
                    self.reach_discarded_expr(&mut arm.body);
                }
            }
            DiscardedValueMut::ReadsItsParts(expr) => self.reach_read_expr(expr),
        }
    }

    /// Reach the blocks of a `match` that sits where `position` says. Its arms sit there
    /// too, and the match itself reads its scrutinee, its patterns and its guards.
    pub(super) fn reach_match(&mut self, choice: &mut HirMatch, position: BlockPosition) {
        self.reach_read_expr(&mut choice.scrutinee);
        for arm in &mut choice.arms {
            self.reaching_value_blocks(|walker| {
                visitor::rewrite_pattern_value_blocks(walker, &mut arm.pattern);
            });
            if let Some(guard) = &mut arm.guard {
                self.reach_read_expr(guard);
            }
            self.reach_arm_body(arm, position);
        }
    }

    /// Reach the body of `arm`, whose end releases the payloads the arm took out of the
    /// scrutinee.
    ///
    /// `rewrite_block` files those releases in the frame it opens, so a body that is not
    /// a block is made one.
    fn reach_arm_body(&mut self, arm: &mut HirMatchArm, position: BlockPosition) {
        let taken = self.payloads_taken_by(&arm.pattern);
        if !taken.is_empty() {
            self.make_body_a_block(arm);
            self.pending_binders = taken;
        }
        self.reach_expr(&mut arm.body, position);
    }

    /// The names of `pattern` that own the payload they bind. A name that only reads
    /// one leaves its release to the scrutinee.
    fn payloads_taken_by(&self, pattern: &HirPattern) -> Vec<LocalId> {
        let HirPattern::EnumVariant { bindings, .. } = pattern else {
            return Vec::new();
        };
        bindings
            .iter()
            .map(|(_, local)| *local)
            .filter(|local| self.binder_owns_payload.contains(local))
            .collect()
    }

    fn make_body_a_block(&mut self, arm: &mut HirMatchArm) {
        if matches!(arm.body.kind, HirExprKind::Block(_)) {
            return;
        }
        let span = arm.span;
        let ty = arm.body.ty.clone();
        let placeholder = self.build_error(span, ty.clone());
        let value = mem::replace(&mut arm.body, placeholder);
        let block = HirBlock::with_result(Vec::new(), value, span);
        arm.body = self.build_expr(span, ty, HirExprKind::Block(Box::new(block)));
    }

    /// Run `reach` with every block it enters read as a value.
    pub(super) fn reaching_value_blocks(&mut self, reach: impl FnOnce(&mut Self)) {
        let outer = mem::replace(&mut self.block_position, BlockPosition::Value);
        reach(self);
        self.block_position = outer;
    }
}
