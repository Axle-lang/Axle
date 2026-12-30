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

use axle_hir_core::naming;

use axle_hir::expr::{Binding, HirExpr, HirExprKind, HirLValue};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::HirStmtRewrite;

use axle_sema_facts::place::addr_taken::AddressTaken;

use super::{ArgsOwner, Binder};

/// One operand of an ordered sequence.
struct Operand<'e> {
    expr: &'e mut HirExpr,
    /// The convention the operand is handed under when it is an argument of a
    /// call or an allocation; `None` for an operand of an operator, which is
    /// consumed by the operation and owes nothing to a callee.
    handed_to: Option<ArgsOwner>,
    released_by: ReleasedBy,
}

impl<'e> Operand<'e> {
    /// An operand the operation reads and takes nothing of.
    fn read(expr: &'e mut HirExpr) -> Self {
        Operand {
            expr,
            handed_to: None,
            released_by: ReleasedBy::Caller,
        }
    }

    /// The value a field, an element or a length is read from. It stands where
    /// the receiver of a method does: the operand evaluated first, lent for the
    /// read, and an unbound result there has no other name. `make().surface`
    /// releases what `make` allocated once `make()` is named.
    fn receiver(expr: &'e mut HirExpr) -> Self {
        Operand {
            expr,
            handed_to: Some(ArgsOwner::Method),
            released_by: ReleasedBy::Caller,
        }
    }
}

/// Who releases an operand that owes its release.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReleasedBy {
    /// The frame that evaluates it.
    Caller,
    /// The callee that takes it for its own.
    Callee,
}

/// Whether a store reads the place it writes before its value is evaluated.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetRead {
    /// `x = v`: the value is evaluated, then stored.
    Written,
    /// `x += v`: the place is read, then the value evaluated, then stored.
    ReadThenWritten,
}

/// What an operand leaves behind after its own lifts, for the operands after it.
enum Residue {
    /// Nothing observable: a lifted value may pass it.
    Inert,
    /// A plain scalar computed in place: copying it into a temp ahead of a later
    /// lift preserves the order and creates no owner.
    Spillable,
    /// An acting value that is not a plain scalar. No later operand may be lifted
    /// past it.
    Pinned,
}

impl Residue {
    /// What `operand` leaves behind, `later` being what the operands after it
    /// write. A read of such a binding, or of one whose address is taken, is
    /// never inert: a value lifted ahead of it can write the binding, so the
    /// read must keep its place (spilled when it is a scalar, pinning the walk
    /// otherwise).
    fn of(operand: &HirExpr, address_taken: &AddressTaken, later: &BindingWrites) -> Residue {
        if address_taken.moves_unseen(operand, later) {
            return Residue::Inert;
        }
        match operand.ty.is_value_primitive() {
            true => Residue::Spillable,
            false => Residue::Pinned,
        }
    }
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
        let constructor_arguments = self.constructor_arguments(call);
        let releasers = self.argument_releasers(call);
        let Some((args, owner)) = Self::root_args(call) else {
            return Vec::new();
        };
        let operands = args
            .iter_mut()
            .zip(releasers)
            .enumerate()
            .map(|(index, (expr, released_by))| Operand {
                expr,
                handed_to: Some(owner.seen_by(constructor_arguments.get(index).copied())),
                released_by,
            })
            .collect();
        self.lift_in_order(operands)
    }

    /// Who releases each argument of `call`, in order.
    fn argument_releasers(&self, call: &HirExpr) -> Vec<ReleasedBy> {
        let args = Self::args_of(call).map_or(&[][..], |(args, _)| args);
        args.iter()
            .enumerate()
            .map(|(index, arg)| match self.is_given(call, index, arg) {
                true => ReleasedBy::Callee,
                false => ReleasedBy::Caller,
            })
            .collect()
    }

    /// Lift what the evaluation of `expr` owes, for each shape whose operands are
    /// all evaluated, unconditionally and in a known order.
    pub(super) fn lift_operand(&mut self, expr: &mut HirExpr) -> Vec<HirStmt> {
        let names_an_argument = self.awaited_result_names_an_argument(expr);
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
                Vec::new()
            }
            HirExprKind::Unary(u) => self.lift_operand(&mut u.operand),
            HirExprKind::Cast(c) => self.lift_operand(&mut c.expr),
            // The awaited call's arguments are evaluated ahead of the `await`,
            // whatever the handle's owner does with them after.
            HirExprKind::Await(awaited) => match &mut awaited.future.kind {
                HirExprKind::Spawn(launch) if names_an_argument => self.bind_args(&mut launch.call),
                HirExprKind::Spawn(_) => Vec::new(),
                _ => self.lift_operand(&mut awaited.future),
            },
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.lift_in_order(vec![Operand::receiver(&mut f.receiver)])
            }
            HirExprKind::ArrayLen(l) => {
                self.lift_in_order(vec![Operand::receiver(&mut l.receiver)])
            }
            HirExprKind::Index(i) => self.lift_in_order(vec![
                Operand::receiver(&mut i.receiver),
                Operand::read(&mut i.idx),
            ]),
            HirExprKind::Assign(a) => {
                self.lift_stored_value(&a.target, TargetRead::Written, &mut a.value)
            }
            HirExprKind::Compound(c) => {
                self.lift_stored_value(&c.target, TargetRead::ReadThenWritten, &mut c.value)
            }

            // Shapes whose operand order this walk does not model.
            HirExprKind::EnumCtor { .. }
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::TupleInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::MatchType(_)
            | HirExprKind::TypeCheck(_) => {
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
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::ShareOwned(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_) => Vec::new(),
        }
    }

    /// Lift what the two operands of an operator owe, which takes neither.
    fn lift_both(&mut self, lhs: &mut HirExpr, rhs: &mut HirExpr) -> Vec<HirStmt> {
        self.lift_in_order(vec![Operand::read(lhs), Operand::read(rhs)])
    }

    /// Whether `expr` awaits a task where it is launched and the result may name
    /// one of its arguments. The task cannot release what its awaiter still
    /// reads, so the frame names that argument and releases it, as for the same
    /// call written plainly; any other launch hands a fresh argument to its task.
    ///
    /// Asked at the awaited type: the launch's own is a `Future`, which names no
    /// storage.
    fn awaited_result_names_an_argument(&self, expr: &HirExpr) -> bool {
        let is_awaited = matches!(expr.kind, HirExprKind::Await(_));
        is_awaited
            && expr.produced_by_call().is_some_and(|result| {
                let named = self
                    .facts
                    .arguments_named_by_result(result.call, result.read_at);
                !named.is_empty()
            })
    }

    /// Visit `operands` left to right, collecting the declarations of whatever
    /// they lift, with the spills that keep the order (see the module note).
    fn lift_in_order<'e>(&mut self, operands: Vec<Operand<'e>>) -> Vec<HirStmt> {
        let mut decls = Vec::new();
        let mut acting_before: Vec<&'e mut HirExpr> = Vec::new();
        let mut pinned = false;
        let later = BindingWrites::after_each(
            operands.iter().map(|operand| &*operand.expr),
            BindingWrites::default(),
        );
        for (index, (operand, later)) in operands.into_iter().zip(later).enumerate() {
            if pinned {
                decls.extend(self.name_behind_a_pin(operand));
                continue;
            }
            let Operand {
                expr, handed_to, ..
            } = operand;
            let lifted = self.lift_at(expr, handed_to, index);
            if !lifted.is_empty() {
                for acting in acting_before.drain(..) {
                    decls.push(self.bind_to_temp(acting, naming::own_operand_temp));
                }
                decls.extend(lifted);
            }
            match Residue::of(expr, self.address_taken, &later) {
                Residue::Inert => {}
                Residue::Spillable => acting_before.push(expr),
                Residue::Pinned => pinned = true,
            }
        }
        decls
    }

    /// Name what `operand` owes without moving it. The declaration returned, if
    /// any, acts on nothing: it can stand ahead of every operand.
    fn name_behind_a_pin(&mut self, operand: Operand<'_>) -> Option<HirStmt> {
        let Operand {
            expr,
            handed_to,
            released_by,
        } = operand;
        let owed = released_by == ReleasedBy::Caller
            && handed_to.is_some_and(|owner| self.owes_release(owner, expr));
        if owed && Self::can_start_at_null(&expr.ty) {
            return Some(self.fill_in_place(expr));
        }
        self.name_inside(expr);
        None
    }

    /// What operand number `index` lifts: itself when it is an owed argument,
    /// otherwise whatever its own operands owe.
    fn lift_at(
        &mut self,
        expr: &mut HirExpr,
        handed_to: Option<ArgsOwner>,
        index: usize,
    ) -> Vec<HirStmt> {
        let Some(owner) = handed_to else {
            return self.lift_operand(expr);
        };
        let is_receiver = owner == ArgsOwner::Method && index == 0;
        if let Some(handle) = Self::payload_handle(expr).filter(|_| is_receiver) {
            return self.name_receiver_handle(handle);
        }
        match self.owes_release(owner, expr) {
            true => self.name_owed(expr),
            false => self.lift_operand(expr),
        }
    }

    /// The receiver of a method or of a read on a `Shared<T>` is the handle seen
    /// as its payload. The payload is the lent view; the handle underneath is the
    /// value that owns a count, and an unbound call result there has no name to
    /// release it under. A handle that has an owner (`slots[i].m(make())`)
    /// is not named, and its payload view pins the order.
    fn name_receiver_handle(&mut self, handle: &mut HirExpr) -> Vec<HirStmt> {
        match self.owes_release(ArgsOwner::Call, handle) {
            true => self.name_owed(handle),
            false => self.lift_operand(handle),
        }
    }

    /// Name `owed` and return its declaration, preceded by those of whatever the
    /// named value is itself built from: that is operand position too, and
    /// nothing else names it.
    fn name_owed(&mut self, owed: &mut HirExpr) -> Vec<HirStmt> {
        let mut decl = self.bind_to_temp(owed, naming::own_argument_temp);
        let mut decls = match Self::initialiser_of(&mut decl) {
            Some(init) => self.lift_operand(init),
            None => Vec::new(),
        };
        decls.push(decl);
        decls
    }
}
