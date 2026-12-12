//! The end of a range `for-of` is evaluated once, when the loop is entered.
//!
//! # Pipeline role
//!
//! A pre-check transform, the row after `param_passing`. Entry: every body is
//! complete, and every argument lent by address reads `&place`. Exit: each range
//! loop whose end could answer differently on a second evaluation reads an
//! immutable `$for_range_end` local declared ahead of it, in a `Block` with the
//! loop; every other loop is left as it was.
//!
//! Codegen tests the induction against `hi` on every iteration, so an end read
//! straight from the source would be re-evaluated each time: a call run per
//! iteration, a field the body shrinks seen shrinking. Binding it keeps the range
//! a loop `lo` already is (evaluated once), and lets every check, analysis and
//! the emitter see one meaning.
//!
//! The decision is taken here, over finished bodies, because one of its facts
//! belongs to the whole function: which bindings it hands the address of
//! ([`addr_taken`]). An `&n` taken before the loop, or further on inside an
//! enclosing loop, lets a store through a pointer or a call change `n` with no
//! write to its name, and a body still being lowered cannot know of it.
//!
//! An end the body cannot change stays in place, since reading it again answers
//! the same; binding it would hide the very shape the bounds proofs, the
//! trip-count analyses and the idiom recognisers read:
//!
//! | End | Stays in place when the body |
//! |---|---|
//! | a function of bindings ([`HirExpr::is_function_of_bindings`]): literals, constants, names, arithmetic, the length of an array held in a name | writes none of the names it reads, and, when the function hands out the address of one of them, also stores through no pointer and runs no code it does not show |
//! | a field read or the length of an array held in a field ([`HirExpr::is_relocatable_operand`]) | writes none of the names it reads, stores into no field, stores through no pointer, takes no address and runs no code it does not show: no call, constructor, release, task-runtime entry or base constructor |
//! | one that reads an element | also stores into no element |
//!
//! A store into an array element cannot change a field or a scalar binding, so
//! an end over a body that only fills an array stays in place; a store through a
//! pointer can land on any of them.
//!
//! The loop an array `for-of` desugars into keeps its end: its index carries
//! [`LocalRole::ArrayWalkIndex`], because its element read follows the array's
//! name and the bound it was proven against must follow it too.
//!
//! When the end is bound, the start is bound first unless it is a literal:
//! evaluating the end may change what the start reads (a call that writes a
//! global, a store through a pointer), and the two keep the order they were
//! written in.
//!
//! Binding an end `xs.length` also withdraws the guard elisions lowering drew
//! from it ([`LengthPremise`]). Lowering proves `xs[i]` under
//! `for (i of 0..xs.length)` on the premise that the header reads `xs.length`
//! again on every turn; the end is bound precisely because the body may change
//! what `xs` names, and from then on `i` counts to the length of an `xs` the
//! access may no longer read. One verdict, [`EndBinder::end_is_fixed_during`],
//! decides both, so a loop whose `xs` the body leaves alone keeps its end in
//! place and its accesses proven.

use std::collections::HashSet;
use std::mem;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming;
use axle_hir_core::verdict::LocalRole;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue, RootBinding};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{
    HirBlock, HirForOfStmt, HirForPattern, HirStmt, HirStmtKind, HirVariableDecl,
};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use crate::hir_passes::LocalMinter;

/// Bind the end of every range `for-of` a second evaluation could answer
/// differently, in every function that holds a body.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for function in program.iter_user_functions_mut() {
        bind_in(function, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

/// [`run`] over one function. Its address-taken set and its array walks are
/// read once, before the walk, for every loop it holds.
fn bind_in(function: &mut HirFunction, ids: &mut NodeIdAllocator) {
    let taken = addr_taken::collect(&function.body);
    let array_walks = function.locals_stamped(|local| local.role == LocalRole::ArrayWalkIndex);
    let mut binder = EndBinder {
        taken: &taken,
        array_walks: &array_walks,
        minter: LocalMinter::for_function(function),
        ids,
    };
    binder.visit_block(&mut function.body);
    binder.minter.commit_to(function);
}

/// The walk that binds the ends of one function's loops.
struct EndBinder<'a> {
    /// Every binding the function hands the address of, wherever it does.
    taken: &'a AddressTaken,
    /// The indices of the loops array `for-of`s desugar into.
    array_walks: &'a HashSet<LocalId>,
    minter: LocalMinter,
    ids: &'a mut NodeIdAllocator,
}

impl EndBinder<'_> {
    /// `true` when `end` answers the same on every evaluation of the loop
    /// header: `body` writes none of the names it reads, and nothing in `body`
    /// can change what it reads without writing a name.
    fn end_is_fixed_during(&self, end: &HirExpr, body: &HirBlock) -> bool {
        if !end.binding_reads().is_disjoint_from(&body.binding_writes()) {
            return false;
        }
        if end.is_function_of_bindings() {
            return match self.taken.is_read_by(end) {
                true => !body.memory_effects().may_rewrite_an_addressed_binding(),
                false => true,
            };
        }
        if !end.is_relocatable_operand() {
            return false;
        }
        let effects = body.memory_effects();
        let what_it_reads_may_change = match end.reads_an_element() {
            true => effects.may_rewrite_a_field() || effects.may_rewrite_an_element(),
            false => effects.may_rewrite_a_field(),
        };
        !what_it_reads_may_change
    }

    /// Whether `for_of` is the loop an array `for-of` desugars into.
    fn walks_an_array(&self, for_of: &HirForOfStmt) -> bool {
        match &for_of.pattern {
            HirForPattern::Identifier(index) => self.array_walks.contains(index),
            HirForPattern::Destructure(_) => false,
        }
    }

    /// The declarations to run ahead of `for_of`, whose range is rewritten to
    /// read the locals they bind, and whose body loses the elisions that rested
    /// on the end being read again. Empty when the end is fixed already, when
    /// the iterable is not a range written in place, or when the loop walks an
    /// array.
    fn bind_range_end_once(&mut self, for_of: &mut HirForOfStmt, span: Span) -> Vec<HirStmt> {
        if self.walks_an_array(for_of) {
            return Vec::new();
        }
        let HirExprKind::RangeBinary(range) = &mut for_of.iterable.kind else {
            return Vec::new();
        };
        if self.end_is_fixed_during(&range.hi, &for_of.body) {
            return Vec::new();
        }
        if let Some(premise) = LengthPremise::of(&for_of.pattern, &range.hi) {
            premise.withdraw_from(&mut for_of.body);
        }
        let start = match range.lo.as_int_literal() {
            Some(_) => None,
            None => Some(self.bind_once(naming::FOR_RANGE_START_LOCAL, &mut range.lo, span)),
        };
        let end = self.bind_once(naming::FOR_RANGE_END_LOCAL, &mut range.hi, span);
        start.into_iter().chain([end]).collect()
    }

    /// Move `slot`'s expression into a fresh immutable local named `name`,
    /// leave a read of that local in its place, and return the declaration.
    fn bind_once(&mut self, name: &str, slot: &mut HirExpr, span: Span) -> HirStmt {
        let ty = slot.ty.clone();
        let local = self.minter.fresh(|_| name.to_string(), ty.clone(), span);
        let read = HirExpr::new(
            self.ids.fresh(),
            span,
            ty.clone(),
            HirExprKind::Local(local),
        );
        let value = mem::replace(slot, read);
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: name.to_string(),
                ty,
                init: Some(value),
                mutability: Mutability::Immutable,
            }),
            span,
        )
    }
}

impl HirVisitMut for EndBinder<'_> {
    /// Inner loops first: an outer end is then judged over a body whose inner
    /// ends already sit in declarations inside it, which moves no write and no
    /// effect out of that body.
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        walk_hir_stmt_mut(self, stmt);
        let span = stmt.span;
        let HirStmtKind::ForOf(for_of) = &mut stmt.kind else {
            return;
        };
        let declarations = self.bind_range_end_once(for_of, span);
        if declarations.is_empty() {
            return;
        }
        let emptied = HirStmtKind::Block(HirBlock::new(Vec::new(), span));
        let loop_stmt = HirStmt::new(mem::replace(&mut stmt.kind, emptied), span);
        let stmts = declarations.into_iter().chain([loop_stmt]).collect();
        stmt.kind = HirStmtKind::Block(HirBlock::new(stmts, span));
    }
}

/// What lowering assumed when it proved an `xs[i]` under
/// `for (i of 0..xs.length)`: `i` is below the length of the `xs` the access
/// reads, because the header reads that length again on every turn.
///
/// Built only for a loop whose end is about to be bound once, where the
/// assumption no longer holds. It covers an access by its shape, so an `xs[i]`
/// proven under an inner `if (i < xs.length)` loses its elision too: a spurious
/// withdrawal costs a guard, a missed one reads out of bounds.
struct LengthPremise {
    /// The loop's induction.
    induction: LocalId,
    /// The binding whose length the end reads.
    array: RootBinding,
}

impl LengthPremise {
    /// The premise a loop counting `pattern` up to `end` gives its body, or
    /// `None` when the end is not the length of an array held in a name, the
    /// only end lowering proves an access against.
    fn of(pattern: &HirForPattern, end: &HirExpr) -> Option<Self> {
        let induction = match pattern {
            HirForPattern::Identifier(induction) => *induction,
            HirForPattern::Destructure(_) => return None,
        };
        let HirExprKind::ArrayLen(length) = &end.kind else {
            return None;
        };
        let array = RootBinding::named_by(&length.receiver)?;
        Some(LengthPremise { induction, array })
    }

    /// Whether `receiver[index]` is an access the premise may have proven.
    fn covers(&self, receiver: &HirExpr, index: &HirExpr) -> bool {
        let induction = RootBinding::Local(self.induction);
        let by_the_induction = RootBinding::named_by(index) == Some(induction);
        by_the_induction && RootBinding::named_by(receiver) == Some(self.array)
    }

    /// Put back the guard of every access in `body` whose elision is the
    /// lowering-time length proof the premise covers.
    fn withdraw_from(mut self, body: &mut HirBlock) {
        self.visit_block(body);
    }
}

impl HirVisitMut for LengthPremise {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Index(read) = &mut expr.kind {
            if self.covers(&read.receiver, &read.idx) {
                read.withdraw_symbolic_length_proof();
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, target: &mut HirLValue) {
        let covered = match &*target {
            HirLValue::Index { receiver, idx, .. } => self.covers(receiver, idx),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        };
        if covered {
            target.withdraw_index_symbolic_length_proof();
        }
        walk_hir_lvalue_mut(self, target);
    }
}

#[cfg(test)]
#[path = "for_of_range_end_tests.rs"]
mod tests;
