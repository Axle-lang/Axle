//! What the walk of `own_arg_temps` left without a name: each value that owes a
//! release and stands where no declaration could be placed ahead of it.
//!
//! It asks the question the walk asks, [`Binder::owes_release`], of the body the
//! walk already rewrote. A value the walk named is a read of a local by then and
//! owes nothing, so what still owes is exactly what leaks.
//!
//! Entry: a rewritten body, while a recorder is live. Exit: one
//! [`Subject::NameRelease`] line per value.

use std::fmt;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirSuperCall};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_decisions::{self as decisions, Blocker, Decision, Outcome, Subject};

use super::{ArgsOwner, Binder};

/// Where an unnamed value stands.
#[derive(Clone, Copy)]
enum Position {
    /// Argument `index` of a call, of a `new` or of a `super(…)`.
    Argument { index: usize },
    /// The value a method or a field read is asked of.
    Receiver,
    /// A statement that computes it and throws it away.
    Discarded,
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Position::Argument { index } => write!(f, "argument {index} of a call"),
            Position::Receiver => write!(f, "the receiver of a read or of a call"),
            Position::Discarded => write!(f, "a result nobody reads"),
        }
    }
}

/// The walk over one rewritten body.
struct Unnamed<'a, 'b> {
    binder: &'a Binder<'b>,
    function: FunctionId,
}

impl Binder<'_> {
    /// File what `body` still computes, owes a release for and names nowhere.
    pub(super) fn note_unnamed(&self, function: FunctionId, body: &HirBlock) {
        if !decisions::recording() {
            return;
        }
        let mut unnamed = Unnamed {
            binder: self,
            function,
        };
        unnamed.visit_block(body);
    }
}

impl Unnamed<'_, '_> {
    fn note(&self, value: &HirExpr, position: Position) {
        decisions::record(|| Decision {
            pass: "own_arg_temps",
            function: Some(self.function),
            node: Some(value.id),
            subject: Subject::NameRelease,
            outcome: Outcome::Declined(Blocker::TemporaryHasNoName),
            detail: format!("{position} is released by nobody: no name holds it"),
        });
    }

    /// File `receiver`, or the handle it is the payload view of.
    fn note_receiver(&self, receiver: &HirExpr) {
        let owner = match &receiver.kind {
            HirExprKind::Cast(cast) if cast.kind.is_shared_payload() => &cast.expr,
            _ => receiver,
        };
        if self.binder.owes_release(ArgsOwner::Call, owner) {
            self.note(owner, Position::Receiver);
        }
    }

    /// File the arguments `call` hands over that stay the caller's to release.
    fn note_arguments(&self, call: &HirExpr) {
        let Some((args, owner)) = Binder::args_of(call) else {
            return;
        };
        let receivers = self.binder.receivers_of_arguments(call);
        for (index, (arg, handed_to)) in args.iter().zip(receivers).enumerate() {
            if owner == ArgsOwner::Method && index == 0 {
                self.note_receiver(arg);
                continue;
            }
            let owed = self.binder.owes_release(handed_to, arg);
            if owed && !self.binder.callee_takes(call, index, arg) {
                self.note(arg, Position::Argument { index });
            }
        }
    }

    /// File the arguments of `super(…)` that stay the constructor's to release.
    fn note_super_arguments(&self, call: &HirSuperCall) {
        let receivers = self
            .binder
            .receivers_in_constructor(call.base_ctor, &call.args);
        for (index, (arg, handed_to)) in call.args.iter().zip(receivers).enumerate() {
            if self.binder.owes_release(handed_to, arg) {
                self.note(arg, Position::Argument { index });
            }
        }
    }
}

impl HirVisit for Unnamed<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Expression(value) = &stmt.kind {
            if self.binder.owes_a_discarded_result(value) {
                self.note(value, Position::Discarded);
            }
        }
        if let HirStmtKind::SuperCall(call) = &stmt.kind {
            self.note_super_arguments(call);
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        // The arguments of a launch are the task's.
        if let HirExprKind::Spawn(launch) = &expr.kind {
            walk_hir_expr(self, &launch.call);
            return;
        }
        if let HirExprKind::Field(read) | HirExprKind::SafeField(read) = &expr.kind {
            self.note_receiver(&read.receiver);
        }
        self.note_arguments(expr);
        walk_hir_expr(self, expr);
    }
}
