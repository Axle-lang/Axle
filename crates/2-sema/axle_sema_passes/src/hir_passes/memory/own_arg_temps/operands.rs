//! The ordered walk of `own_arg_temps`: which owed values of a statement's
//! expression are lifted into declarations ahead of it, and what is held back
//! to keep the evaluation order.
//!
//! Entry: an operand expression (a call, an allocation, an arithmetic, a
//! comparison, a bitwise operation, a unary, a cast, a field read, the value
//! stored into a name, or the unconditionally
//! evaluated side of a `&&`, `||` or `?:`). Exit: the declarations to place
//! ahead of the statement, in the order the original expression evaluated them,
//! with every lifted value already replaced by a read of its local.
//!
//! A value is lifted only to a place that runs it before everything the
//! original ran before it. So the walk visits operands left to right and keeps
//! the *residue* each one leaves in place: an inert residue (a name, a constant)
//! cannot be seen to move; a plain scalar that acts (`peek(a) + …`) is *spilled*
//! into a local of its own, but only once a later operand actually lifts
//! something — the spill is what makes the lifted value land after it; any other
//! acting residue (an object, a handle) cannot be copied into a temp without
//! inventing a second owner, so it closes the walk and nothing after it moves.
//!
//! What cannot move is named where it stands: what an operand is made from by
//! [`super::in_place`], an owed operand itself by [`super::filled_in_place`].

use std::collections::HashSet;

use axle_hir_core::naming;

use axle_hir::expr::{Binding, HirExpr, HirExprKind, HirLValue};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::HirStmtRewrite;

use super::holds::HolderDuringUse;
use super::operand::{Hold, Operand, ReleasedBy, Residue, Turn};
use super::{ArgsOwner, Binder};

/// Whether a store reads the place it writes before its value is evaluated.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetRead {
    /// `x = v`: the value is evaluated, then stored.
    Written,
    /// `x += v`: the place is read, then the value evaluated, then stored.
    ReadThenWritten,
}

impl Binder<'_> {
    /// Whether the place `target` names is reached without acting, so a value
    /// lifted ahead of the store runs before nothing it could observe: a name,
    /// or a field or an element of a name at an index that is itself inert.
    ///
    /// A name whose address is taken, or that the value writes (`later`), is not
    /// inert: the lifted call can change it. Only a place the store reads first is
    /// asked about its own name (`x += f()` reads `x`, `x = f()` does not); a
    /// field or an element always reads its receiver, which is asked the same way.
    fn place_is_inert(&self, target: &HirLValue, read: TargetRead, later: &BindingWrites) -> bool {
        let keeps_its_value = |name: Binding| match read {
            TargetRead::Written => true,
            TargetRead::ReadThenWritten => !self.address_taken.holds(name) && !later.contains(name),
        };
        let unwritten_name = |name: &HirExpr| {
            name.is_binding_place()
                && !self.address_taken.is_read_by(name)
                && !later.is_read_by(name)
        };
        match target {
            HirLValue::Local(local) => keeps_its_value(Binding::Local(*local)),
            HirLValue::Param(param) => keeps_its_value(Binding::Param(*param)),
            HirLValue::Field { receiver, .. } => unwritten_name(receiver),
            HirLValue::Index { receiver, idx, .. } => {
                unwritten_name(receiver) && self.address_taken.moves_unseen(idx, later)
            }
            HirLValue::Deref(_) | HirLValue::Error => false,
        }
    }

    /// Lift what the value of a store owes: ahead of the statement when nothing
    /// tells that the place is found later, inside the value otherwise.
    fn lift_stored_value(
        &mut self,
        target: &HirLValue,
        read: TargetRead,
        value: &mut HirExpr,
    ) -> Vec<HirStmt> {
        match self.place_is_inert(target, read, &value.binding_writes()) {
            true => self.lift_operand(value),
            false => {
                self.name_inside(value);
                Vec::new()
            }
        }
    }

    /// Lift the owed arguments of a call or allocation, in argument order.
    pub(super) fn bind_args(&mut self, call: &mut HirExpr) -> Vec<HirStmt> {
        if Self::has_acting_callee(call) {
            return Vec::new();
        }
        let receivers = self.receivers_of_arguments(call);
        let releasers = self.argument_releasers(call);
        let read_at_use = Self::arguments_read_at_use(call);
        let holders = self.holders_during(call);
        let Some((args, _)) = Self::root_args(call) else {
            return Vec::new();
        };
        let operands = args
            .iter_mut()
            .zip(receivers)
            .zip(releasers)
            .enumerate()
            .filter(|(index, _)| !read_at_use.contains(index))
            .map(|(_, ((expr, receiver), released_by))| Operand {
                expr,
                handed_to: Some(receiver),
                released_by,
            })
            .collect();
        self.lift_in_order(operands, holders)
    }

    /// [`Self::bind_args`] for a launch awaited with a deadline: a wait that expires leaves
    /// the task reading them, so each name says it is lent to that task.
    fn bind_args_of_a_timed_launch(&mut self, call: &mut HirExpr) -> Vec<HirStmt> {
        let declarations = self.bind_args(call);
        for declaration in &declarations {
            if let HirStmtKind::VariableDecl(named) = &declaration.kind {
                self.minter.lend_to_an_awaited_task(named.local);
            }
        }
        declarations
    }

    /// Who releases each argument of `call`, in order.
    fn argument_releasers(&self, call: &HirExpr) -> Vec<ReleasedBy> {
        let args = Self::args_of(call).map_or(&[][..], |(args, _)| args);
        args.iter()
            .enumerate()
            .map(|(index, arg)| match self.callee_takes(call, index, arg) {
                true => ReleasedBy::Callee,
                false => ReleasedBy::Caller,
            })
            .collect()
    }

    /// The positions of the arguments `call` reads itself, after it evaluated the others.
    /// They wait for nobody, so they take no place in the order.
    fn arguments_read_at_use(call: &HirExpr) -> HashSet<usize> {
        let HirExprKind::Call(call) = &call.kind else {
            return HashSet::new();
        };
        let positions = 0..call.args.len();
        positions
            .filter(|&index| call.target.reads_at_use(index))
            .collect()
    }

    /// Lift what the evaluation of `expr` owes, for each shape whose operands are
    /// all evaluated, unconditionally and in a known order.
    pub(super) fn lift_operand(&mut self, expr: &mut HirExpr) -> Vec<HirStmt> {
        let names_an_argument = self.known.facts.awaited_result_names_an_argument(expr);
        match &mut expr.kind {
            HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_) => self.bind_args(expr),
            HirExprKind::ArithBinary(b) => self.lift_both(&mut b.lhs, &mut b.rhs),
            HirExprKind::CmpBinary(b) => self.lift_both(&mut b.lhs, &mut b.rhs),
            HirExprKind::BitBinary(b) => self.lift_both(&mut b.lhs, &mut b.rhs),
            // The side that always runs is lifted, the others are named in place.
            HirExprKind::LogicBinary(b) => {
                self.name_inside(&mut b.rhs);
                self.lift_operand(&mut b.lhs)
            }
            HirExprKind::NullCoalesce(c) => {
                self.name_inside(&mut c.rhs);
                self.lift_operand(&mut c.lhs)
            }
            HirExprKind::Ternary(c) => {
                self.name_inside(&mut c.then_expr);
                self.name_inside(&mut c.else_expr);
                self.lift_operand(&mut c.cond)
            }
            HirExprKind::Match(choice) => self.lift_match(choice),
            HirExprKind::Block(block) => {
                self.rewrite_block(block);
                self.open_block(expr)
            }
            HirExprKind::Unary(u) => self.lift_operand(&mut u.operand),
            HirExprKind::Cast(c) => self.lift_read(vec![Operand::read(&mut c.expr)]),
            // The awaited call's arguments are evaluated ahead of the `await`,
            // whatever the handle's owner does with them after.
            HirExprKind::Await(awaited) => match &mut awaited.future.kind {
                HirExprKind::Spawn(launch) if names_an_argument => self.bind_args(&mut launch.call),
                HirExprKind::Spawn(_) => Vec::new(),
                _ => self.lift_operand(&mut awaited.future),
            },
            // The launch comes ahead of the deadline, so lifting its arguments keeps the order.
            HirExprKind::AwaitTimeout(awaited) => match &mut awaited.future.kind {
                HirExprKind::Spawn(launch) if names_an_argument => {
                    self.bind_args_of_a_timed_launch(&mut launch.call)
                }
                _ => Vec::new(),
            },
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.lift_read(vec![Operand::receiver(&mut f.receiver)])
            }
            HirExprKind::ArrayLen(l) => self.lift_read(vec![Operand::receiver(&mut l.receiver)]),
            HirExprKind::Index(i) => self.lift_read(vec![
                Operand::receiver(&mut i.receiver),
                Operand::read(&mut i.idx),
            ]),
            HirExprKind::Assign(a) => {
                self.lift_stored_value(&a.target, TargetRead::Written, &mut a.value)
            }
            HirExprKind::Compound(c) => {
                self.lift_stored_value(&c.target, TargetRead::ReadThenWritten, &mut c.value)
            }

            HirExprKind::EnumCtor { .. }
            | HirExprKind::StructInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. } => self.lift_parts(expr),

            HirExprKind::StringConcat { parts } => {
                self.lift_read(parts.iter_mut().map(Operand::read).collect())
            }
            HirExprKind::TupleAccess { base, .. } => self.lift_read(vec![Operand::read(base)]),
            HirExprKind::TypeCheck(test) => self.lift_read(vec![Operand::read(&mut test.expr)]),
            HirExprKind::RangeBinary(range) => self.lift_both(&mut range.lo, &mut range.hi),
            HirExprKind::ArenaAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. } => self.lift_texts_among_operands(expr),

            // An operation on a handle or a place reads what its one operand computed.
            HirExprKind::Deref(operand)
            | HirExprKind::AddrOf(operand)
            | HirExprKind::ShareOwned(operand)
            | HirExprKind::Downgrade(operand)
            | HirExprKind::UpgradeWeak(operand) => self.lift_operand(operand),
            HirExprKind::TryUnwrapShared(unwrap) => self.lift_operand(&mut unwrap.inner),

            // A choice of a type: only one arm is ever compiled.
            HirExprKind::MatchType(_) => {
                self.name_inside_operands(expr);
                Vec::new()
            }

            // A leaf, a place a block would turn into a copy, a launch whose
            // arguments are the task's, and the nodes later passes make.
            HirExprKind::Prefetch(_)
            | HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::SelfExpr
            | HirExprKind::FnValue(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::Error
            | HirExprKind::Closure(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => Vec::new(),
        }
    }

    /// Lift what the two operands of an operator owe, which takes neither.
    fn lift_both(&mut self, lhs: &mut HirExpr, rhs: &mut HirExpr) -> Vec<HirStmt> {
        self.lift_read(vec![Operand::read(lhs), Operand::read(rhs)])
    }

    /// [`Self::lift_in_order`] for an operation that only reads its operands.
    fn lift_read(&mut self, operands: Vec<Operand<'_>>) -> Vec<HirStmt> {
        self.lift_in_order(operands, HolderDuringUse::Stays)
    }

    /// Visit `operands` left to right, collecting the declarations of whatever
    /// they lift, with the spills that keep the order (see the module note).
    /// `at_use` is what the operation does to the objects its operands are read from.
    pub(super) fn lift_in_order<'e>(
        &mut self,
        operands: Vec<Operand<'e>>,
        at_use: HolderDuringUse,
    ) -> Vec<HirStmt> {
        let turns = self.turns_of(operands, at_use);
        let mut decls = Vec::new();
        let mut acting_before: Vec<&'e mut HirExpr> = Vec::new();
        let mut pinned = false;
        for turn in turns {
            if pinned {
                decls.extend(match turn.hold {
                    Hold::Nothing => self.name_behind_a_pin(turn.operand).into_iter().collect(),
                    Hold::ItsHandle => self.name_the_handle_behind_a_pin(turn.operand.expr),
                    Hold::Itself => self.name_the_object_behind_a_pin(turn.operand.expr),
                });
                continue;
            }
            let expr = turn.operand.expr;
            let lifted = match turn.hold {
                Hold::Nothing => self.lift_at(expr, turn.lifted_for),
                Hold::ItsHandle => self.name_the_handle(expr),
                Hold::Itself => self.name_the_object(expr),
            };
            if !lifted.is_empty() {
                for acting in acting_before.drain(..) {
                    decls.push(self.bind_to_temp(acting, naming::own_operand_temp));
                }
                decls.extend(lifted);
            }
            match Residue::of(expr, &self.address_taken, &turn.written_later) {
                Residue::Inert => {}
                Residue::Spillable => acting_before.push(expr),
                Residue::Pinned => pinned = true,
            }
        }
        decls
    }

    /// `operands`, each with what the ones after it and the operation do to it.
    fn turns_of<'e>(&self, operands: Vec<Operand<'e>>, at_use: HolderDuringUse) -> Vec<Turn<'e>> {
        let holds = self.holds_of(&operands, at_use);
        let last_raise = self.last_that_may_raise(&operands);
        let written_later = BindingWrites::after_each(
            operands.iter().map(|operand| &*operand.expr),
            BindingWrites::default(),
        );
        let after_each = holds.into_iter().zip(written_later);
        let turns = operands.into_iter().zip(after_each).enumerate();
        turns
            .map(|(index, (operand, (hold, written_later)))| {
                let waits_for_a_raise = last_raise.is_some_and(|raise| index < raise);
                let is_kept = waits_for_a_raise && Self::is_kept_by_the_object_made(&operand);
                Turn {
                    hold,
                    lifted_for: match is_kept {
                        true => Some(ArgsOwner::Call),
                        false => operand.handed_to,
                    },
                    written_later,
                    operand,
                }
            })
            .collect()
    }

    /// Name what `operand` owes without moving it. The declaration returned, if
    /// any, acts on nothing: it can stand ahead of every operand.
    fn name_behind_a_pin(&mut self, operand: Operand<'_>) -> Option<HirStmt> {
        let Operand {
            expr,
            handed_to,
            released_by,
        } = operand;
        if let Some(handle) = Self::payload_handle(expr) {
            return self.name_behind_a_pin(Operand {
                expr: handle,
                handed_to,
                released_by,
            });
        }
        let owed = released_by == ReleasedBy::Caller
            && handed_to.is_some_and(|owner| self.owes_release(owner, expr));
        let waits_at_null = owed && Self::can_start_at_null(&expr.ty);
        if waits_at_null || self.is_an_unnamed_text(expr) {
            return Some(self.fill_in_place(expr));
        }
        self.name_inside(expr);
        None
    }

    /// What an operand lifts: itself when it is an owed argument or a text, otherwise
    /// whatever its own operands owe.
    fn lift_at(&mut self, expr: &mut HirExpr, handed_to: Option<ArgsOwner>) -> Vec<HirStmt> {
        if self.is_an_unnamed_text(expr) {
            return self.name_owed(expr);
        }
        let Some(owner) = handed_to else {
            return self.lift_operand(expr);
        };
        if let Some(handle) = Self::payload_handle(expr) {
            return self.name_viewed_handle(handle);
        }
        match self.owes_release(owner, expr) {
            true => self.name_owed(expr),
            false => self.lift_operand(expr),
        }
    }

    /// The receiver of a method or of a read on a `Shared<T>`, and an argument
    /// written `*handle`, are the handle seen as its payload. The payload is the
    /// lent view; the handle underneath is the value that owns a count, and an
    /// unbound call result there has no name to release it under. A handle that
    /// has an owner (`slots[i].m(make())`) is not named, and its payload view pins
    /// the order.
    fn name_viewed_handle(&mut self, handle: &mut HirExpr) -> Vec<HirStmt> {
        match self.owes_release(ArgsOwner::Call, handle) {
            true => self.name_owed(handle),
            false => self.lift_operand(handle),
        }
    }

    /// Name `owed` and return its declaration, preceded by those of whatever the
    /// named value is itself built from: that is operand position too, and
    /// nothing else names it.
    pub(super) fn name_owed(&mut self, owed: &mut HirExpr) -> Vec<HirStmt> {
        let mut decl = self.bind_to_temp(owed, self.spelling_for(owed));
        if let Some(filling) = self.filling_of_the_receiver(&mut decl) {
            return self.rewrite_each(filling);
        }
        let mut decls = match Self::initialiser_of(&mut decl) {
            Some(init) => self.lift_operand(init),
            None => Vec::new(),
        };
        decls.push(decl);
        decls
    }
}
