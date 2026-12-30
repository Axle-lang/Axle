//! Opening a block that only fills the name it yields.
//!
//! An inline `catch` lowers to one. Its value is an object nobody names: what the block
//! declares ends with it, and the release side does not look for an owner inside.
//!
//! ```text
//! let n = made() catch _ { spare() };
//!
//! let n = { let t : Node; try { t = made(); } catch _ { t = spare(); } t };
//!
//!   a name receives it       let n : Node;
//!   ──► it is filled itself  try { n = made(); } catch _ { n = spare(); }
//!
//!   an argument is it        let arg : Node;
//!   ──► so is its name       try { arg = made(); } catch _ { arg = spare(); }
//!                            read(arg);
//!
//!   it is widened on the     let t : Node;
//!   way ──► `t` stays        try { t = made(); } catch _ { t = spare(); }
//!                            let n : Node | null = t;
//! ```
//!
//! In an arm of a choice the block runs on one path, so the choice is opened around it
//! ([`ArmEnds`]) and each arm fills the name:
//!
//! ```text
//! let n = c ? { …; t } : other();
//!
//!   let n : Node;
//!   if (c) { try { n = made(); } catch _ { n = spare(); } } else { n = other(); }
//! ```
//!
//! Either way what is left is a variable declared without a value, or one given a new
//! one, and `drop_insertion` answers for both whichever path ran. It releases an object
//! of the heap, so the objects the block makes are built there ([`build_on_the_heap`]).
//!
//! Entry: a statement, or a block in operand position whose own statements are already
//! rewritten. Exit: the statements of the block, to place ahead of the statement or
//! instead of it.

use std::mem;

use axle_common::lang::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};

use super::filled_in_place::build_on_the_heap;
use super::Binder;
use crate::hir_passes::memory::arm_ends::ArmEnds;

impl Binder<'_> {
    /// Take the statements out of `value`, leaving the name they fill. Nothing moves when
    /// the block holds something else until its end, or yields a value that owns nothing.
    pub(super) fn open_block(&self, value: &mut HirExpr) -> Vec<HirStmt> {
        if self.known.facts.names_no_storage(&value.ty) {
            return Vec::new();
        }
        let HirExprKind::Block(block) = &mut value.kind else {
            return Vec::new();
        };
        let Some(filled) = block.name_it_only_fills() else {
            return Vec::new();
        };

        let mut filling = HirBlock::new(mem::take(&mut block.stmts), block.span);
        if let Some(name) = block.result.take() {
            *value = *name;
        }
        StoresInto::the_same_name(filled).visit_block(&mut filling);
        filling.stmts
    }

    /// The statements that stand for `let n = { … }` or `n = { … };` when the block only
    /// fills a name: the same ones, filling `n`. `None` for any other statement, which is
    /// left as it was.
    ///
    /// The block's name goes away with it. Kept, it would be a second name for what `n`
    /// holds, and the value `n` held before would have two stores to answer to.
    pub(super) fn filling_of_the_receiver(&mut self, stmt: &mut HirStmt) -> Option<Vec<HirStmt>> {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            return self.filling_of_a_declaration(decl, stmt.span);
        }
        if let HirStmtKind::Expression(store) = &mut stmt.kind {
            return self.filling_of_a_store(store);
        }
        None
    }

    /// `let n = { … }`: `n` declared without a value, then what fills it.
    fn filling_of_a_declaration(
        &mut self,
        decl: &mut HirVariableDecl,
        span: Span,
    ) -> Option<Vec<HirStmt>> {
        let filling = self.filling_of(decl.init.as_mut()?, decl.local)?;
        let empty = HirVariableDecl {
            init: None,
            mutability: Mutability::Mutable,
            ..decl.clone()
        };
        let mut stmts = vec![HirStmt::new(HirStmtKind::VariableDecl(empty), span)];
        stmts.extend(filling);
        Some(stmts)
    }

    /// `n = { … };`: what fills `n`, and nothing before it.
    fn filling_of_a_store(&mut self, store: &mut HirExpr) -> Option<Vec<HirStmt>> {
        let HirExprKind::Assign(assign) = &mut store.kind else {
            return None;
        };
        let HirLValue::Local(receiver) = assign.target else {
            return None;
        };
        self.filling_of(&mut assign.value, receiver)
    }

    /// The statements that fill `receiver` with `value`, a block that only fills a name
    /// or a choice with such a block in an arm.
    ///
    /// A value under a cast is of another type than its receiver, and one that owns
    /// nothing has no owner to find: both are left whole.
    fn filling_of(&mut self, value: &mut HirExpr, receiver: LocalId) -> Option<Vec<HirStmt>> {
        if self.known.facts.names_no_storage(&value.ty) {
            return None;
        }
        let is_opened = match Self::is_an_object_or_a_buffer(&value.ty) {
            true => value.fills_a_name_in_an_arm() || value.builds_its_value_in_an_arm(),
            false => value.fills_a_name_in_an_arm(),
        };
        if is_opened {
            let read = self.build_expr(value.span, value.ty.clone(), HirExprKind::Local(receiver));
            let choice = mem::replace(value, read);
            let span = choice.span;
            let mut arms = FilledByEachArm {
                receiver,
                binder: self,
            };
            return Some(vec![HirStmt::new(arms.take_from_each_arm(choice), span)]);
        }
        Self::filling_of_a_block(value, receiver)
    }

    /// Whether a name of type `ty` releases what each store gives it, whichever arm ran.
    fn is_an_object_or_a_buffer(ty: &HirType) -> bool {
        ty.is_heap_owned_object() || ty.peel_nullable().is_dynamic_array()
    }

    /// The statements of the block `value` is, storing into `receiver` what they stored
    /// into the block's own name.
    fn filling_of_a_block(value: &mut HirExpr, receiver: LocalId) -> Option<Vec<HirStmt>> {
        let HirExprKind::Block(block) = &mut value.kind else {
            return None;
        };
        let filled = block.name_it_only_fills()?;
        if block.result.as_ref()?.reads_local() != Some(filled) {
            return None;
        }

        let mut filling = HirBlock::new(mem::take(&mut block.stmts), block.span);
        filling.stmts.retain(|stmt| {
            let declared = stmt.as_variable_decl();
            declared.is_none_or(|decl| decl.local != filled)
        });
        StoresInto { filled, receiver }.visit_block(&mut filling);
        Some(filling.stmts)
    }
}

/// Stores what each arm of a choice gives into `receiver`. The walk then meets a block that
/// only fills a name as the value of an ordinary store, and opens it; any other block ends
/// with the store.
struct FilledByEachArm<'b, 'a> {
    receiver: LocalId,
    binder: &'b mut Binder<'a>,
}

impl NodeBuilder for FilledByEachArm<'_, '_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.binder.node_ids()
    }
}

impl ArmEnds for FilledByEachArm<'_, '_> {
    fn take(&mut self, value: HirExpr) -> HirStmtKind {
        let only_fills_a_name = value.only_fills_a_name();
        match value.kind {
            HirExprKind::Block(block) if !only_fills_a_name => {
                HirStmtKind::Block(self.binder.ending_with_a_store(*block, self.receiver))
            }
            kind => {
                let value = HirExpr { kind, ..value };
                self.binder.store_into(self.receiver, value).kind
            }
        }
    }
}

/// Sends every store into `filled` to `receiver`, which releases what it is given.
struct StoresInto {
    filled: LocalId,
    receiver: LocalId,
}

impl StoresInto {
    /// The stores keep their target.
    fn the_same_name(filled: LocalId) -> Self {
        StoresInto {
            filled,
            receiver: filled,
        }
    }
}

impl HirVisitMut for StoresInto {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Assign(store) = &mut expr.kind {
            if store.target.as_local() == Some(self.filled) {
                build_on_the_heap(&mut store.value);
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, target: &mut HirLValue) {
        match target {
            HirLValue::Local(local) if *local == self.filled => *local = self.receiver,
            _ => walk_hir_lvalue_mut(self, target),
        }
    }
}

#[cfg(test)]
#[path = "opened_block_tests.rs"]
mod tests;
