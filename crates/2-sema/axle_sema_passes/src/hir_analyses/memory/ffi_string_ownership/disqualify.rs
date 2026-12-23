//! Which candidate locals must NOT carry the owned-FFI-string flag.
//!
//! The parent module proposes a candidate per owning initialiser; this one
//! withdraws every candidate whose buffer can outlive the scope-exit
//! `axle_string_free`: reassigned, returned, kept by a longer-lived value,
//! moved into a callee that retains it, or reachable through a taken address.
//!
//! Withdrawing leaks the buffer; keeping one that escapes frees storage someone
//! else still reads. Every rule here runs towards the leak. A candidate merely
//! *read* by a computation (`s.byteAt(0)`, `"x" + s`) does not escape and stays
//! freeable.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId};
use axle_hir_core::verdict::MachineForm;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{
    walk_hir_block, walk_hir_expr, walk_hir_function, walk_hir_stmt, HirVisit,
};

use axle_sema_facts::place::addr_taken;
use axle_sema_facts::place::escape::{FrameEscapes, FrameFacts};

use super::facts::OwnedStringFacts;

/// The members of `candidates` whose buffer may outlive its scope in `f`.
pub(super) fn disqualified_locals(
    f: &HirFunction,
    candidates: &HashSet<LocalId>,
    facts: &OwnedStringFacts,
) -> HashSet<LocalId> {
    let mut walk = Disqualifier {
        candidates,
        facts,
        escapes: FrameEscapes::of(
            f,
            &FrameFacts {
                is_trivial_struct: &|ty| facts.is_trivial_struct(ty),
                // Nothing here proves a value inert: each is followed to what
                // it reads.
                owns_nothing: &|_| false,
                retains_arg: &|target, index| facts.moves_string_into_callee(target, index),
            },
        ),
        machine: f.machine,
        still_released_here: HashSet::new(),
        withdrawn: HashSet::new(),
    };
    walk_hir_function(&mut walk, f);
    walk.withdraw_all(addr_taken::collect(&f.body).locals);
    walk.withdrawn
}

struct Disqualifier<'a> {
    candidates: &'a HashSet<LocalId>,
    facts: &'a OwnedStringFacts,
    /// Which locals leave the frame, so that a candidate stored into an
    /// aggregate leaves it only when the aggregate does.
    escapes: FrameEscapes,
    /// How the body is compiled: a machine's teardown descriptor owns the
    /// releases, in place of a free at the function's exit.
    machine: MachineForm,
    /// The expressions that keep an operand this frame still releases:
    ///
    /// - a struct literal bound to a local that stays in the frame;
    /// - in a machine, an exception built by the `throw` itself. The frame
    ///   nulls the slot a throw hands on and frees it on every other path, where
    ///   a plain function's exit free would leave the exception dangling.
    still_released_here: HashSet<HirNodeId>,
    withdrawn: HashSet<LocalId>,
}

impl Disqualifier<'_> {
    fn withdraw(&mut self, local: LocalId) {
        if self.candidates.contains(&local) {
            self.withdrawn.insert(local);
        }
    }

    fn withdraw_all(&mut self, locals: impl IntoIterator<Item = LocalId>) {
        for local in locals {
            self.withdraw(local);
        }
    }

    /// Withdraw each candidate `value` may be: a bare name, or one a branch or
    /// a block tail hands out.
    fn withdraw_value(&mut self, value: &HirExpr) {
        let names = value.value_leaves().into_iter();
        self.withdraw_all(names.filter_map(HirExpr::reads_local));
    }

    /// `let o = s;` makes `o` a second name for the buffer, which may leave the
    /// frame without ever being a candidate itself.
    fn visit_binding(&mut self, decl: &HirVariableDecl) {
        let Some(init) = &decl.init else {
            return;
        };
        self.withdraw_all(init.reads_local());
        if self.facts.confines_aggregate(init) && !self.escapes.escapes(decl.local) {
            self.still_released_here.insert(init.id);
        }
    }

    /// Withdraw each candidate `expr` writes, or hands to something that may
    /// outlive this scope.
    // The arms are the hand-offs; `kept_operands` enumerates every variant.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn withdraw_handed_on(&mut self, expr: &HirExpr) {
        self.withdraw_all(expr.written_local());
        for operand in expr.kept_operands() {
            self.withdraw_all(operand.local_reads());
        }
        match &expr.kind {
            HirExprKind::Call(call) => {
                for (index, arg) in call.args.iter().enumerate() {
                    if self.facts.moves_string_into_callee(&call.target, index) {
                        self.withdraw_all(arg.reads_local());
                    }
                }
            }
            HirExprKind::Assign(a) if a.target.outlives_scope() => {
                self.withdraw_all(a.value.local_reads());
            }
            // The local written to may be declared outside the loop that frees
            // the one read.
            HirExprKind::Assign(a) => self.withdraw_all(a.value.reads_local()),
            HirExprKind::Compound(c) if c.target.outlives_scope() => {
                self.withdraw_all(c.value.local_reads());
            }
            // A task may read a launch argument after this frame's exit.
            HirExprKind::Spawn(spawn) => {
                self.withdraw_all(spawn.launch_args().iter().filter_map(HirExpr::reads_local));
            }
            _ => {}
        }
    }
}

impl HirVisit for Disqualifier<'_> {
    fn visit_block(&mut self, block: &HirBlock) {
        if let Some(tail) = &block.result {
            self.withdraw_value(tail);
        }
        walk_hir_block(self, block);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::Return(Some(value)) = &stmt.kind {
            self.withdraw_value(value);
        }
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.visit_binding(decl);
        }
        if let HirStmtKind::Throw(throw) = &stmt.kind {
            if self.machine.is_machine() && throw.value.allocation_args().is_some() {
                self.still_released_here.insert(throw.value.id);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if !self.still_released_here.contains(&expr.id) {
            self.withdraw_handed_on(expr);
        }
        walk_hir_expr(self, expr);
    }
}
