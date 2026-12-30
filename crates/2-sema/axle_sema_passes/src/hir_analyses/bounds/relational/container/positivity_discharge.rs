//! Whether every call site inside a class passes a `>= 1` argument.
//!
//! [`positivity`](super::positivity) proves a field `>= 1` from what is stored into it, and
//! the one store it cannot read locally is `self.f = param`: the answer then
//! lives at the *callers*. This module is that walk — enumerate the class's own
//! calls to the method, and ask each one's argument.
//!
//! # What this walk is, and is not
//! It enumerates the calls it can *see* — the ones inside the class — and says
//! whether all of them pass a `>= 1` argument. It does **not** decide whether
//! seeing those is seeing all of them: that gate is the caller's
//! (`positivity::rebind_keeps_positive` refuses anything but a `__`-private
//! method, whose rung forbids an outside caller, so the class's own methods are
//! therefore the complete set). Calling this walk on a public setter would return
//! a true answer about an incomplete set, which is exactly why the gate lives at
//! the call and not here.
//!
//! # Which way it errs
//! A helper with no call site certifies nothing (`found` stays false), a call
//! whose argument is unproven fails the whole discharge, and a call nested under
//! a guard the walk does not carry is simply unproven. Every one of those leaves
//! the field without its floor, so the access keeps its bounds check.

use std::collections::HashSet;

use axle_hir_core::ids::{FunctionId, ParamId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use super::field_guard::FieldGuard;
use super::positivity::{expr_ge_one, ClassScope, PosCtx};
use crate::hir_analyses::relational::domain::terms::Term;

/// `true` when method `target` is called at least once in the program and
/// *every* call passes an argument `>= 1` in position `arg_pos`. An argument is
/// `>= 1` when it is locally provable ([`expr_ge_one`]) **or** it is a bare
/// param/local dominated by a guard `arg > self.<positive field>` — since
/// `arg > F` and `F >= 0` give `arg >= 1`. That guarded case is the
/// `reserve(capacity)` → `if (capacity > self.cap) { __growTo(capacity) }` shape.
/// A target with no call site certifies nothing → `false`.
///
/// The callers are looked for in the **whole program**, not among the class's own
/// methods: a public grow helper called from one place is the case that needs it.
/// Two answers of the scope make that sound. [`ClassScope::calls`] has
/// established that a program walk lists every edge into `target`, and
/// [`ClassScope::callers`] is that walk, so only the bodies holding such an edge
/// are read here.
pub(crate) fn all_call_sites_discharge(
    target: FunctionId,
    arg_pos: usize,
    positive: &HashSet<FieldIndex>,
    scope: ClassScope<'_>,
) -> bool {
    let mut d = Discharge {
        target,
        arg_pos,
        positive,
        program: scope.program,
        receiver: None,
        reassigned: HashSet::new(),
        body: None,
        found: false,
        all_ok: true,
    };
    for &caller in scope.callers.callers_of(target) {
        let m = scope.program.function(caller);
        // A guard `q > self.F` holds for a later use of `q` only while nothing
        // writes `q` in this method.
        d.receiver = m.receiver_param();
        d.reassigned = Term::reassigned_in(&m.body);
        d.body = Some(&m.body);
        d.block(&m.body, &[]);
    }
    d.found && d.all_ok
}

/// Structured call-site walk threading the dominating `arg > self.field` guards
/// (an `if` extends them for its then-arm). A non-`if` statement is scanned for
/// target calls with the guards in force; a call nested under a deeper `if`
/// inside a loop simply keeps its check (conservative).
struct Discharge<'p> {
    target: FunctionId,
    arg_pos: usize,
    positive: &'p HashSet<FieldIndex>,
    program: &'p HirProgram,
    /// The receiver of the body currently being walked — a `self.<f>` guard term
    /// is `Field(f)` only for that parameter.
    receiver: Option<ParamId>,
    /// `Local`/`Param` terms reassigned in the method currently being walked —
    /// a guard naming one of them is not carried to a dominated call.
    reassigned: HashSet<Term>,
    /// The body currently being walked, so an argument spelled as a local
    /// (`__rehashInto(self.cap * factor)`) can be proven from that body's own
    /// writes. `None` before the first method.
    body: Option<&'p HirBlock>,
    found: bool,
    all_ok: bool,
}

impl Discharge<'_> {
    fn block(&mut self, b: &HirBlock, guards: &[FieldGuard]) {
        for s in &b.stmts {
            self.stmt(s, guards);
        }
        if let Some(r) = &b.result {
            self.scan(r, guards);
        }
    }

    fn stmt(&mut self, s: &HirStmt, guards: &[FieldGuard]) {
        if let HirStmtKind::If(f) = &s.kind {
            // A target call can hide in the guard condition itself — scan it (so
            // no call site is ever missed, which would be *un*sound: an
            // unchecked call could set the field non-positive).
            self.scan(&f.condition, guards);
            let mut then_guards = guards.to_vec();
            if let Some(guard) = FieldGuard::proven_by(&f.condition, self.receiver) {
                // Drop the guard if its term is reassigned in this method — its
                // value at the dominated call need not be the guarded one.
                if !self.reassigned.contains(&guard.term) {
                    then_guards.push(guard);
                }
            }
            self.block(&f.then_block, &then_guards);
            match &f.else_arm {
                Some(HirElse::Block(b)) => self.block(b, guards),
                Some(HirElse::ElseIf(inner)) => self.stmt(inner, guards),
                None => {}
            }
        } else {
            // A non-`if` statement introduces no dominating guard: scan its whole
            // expression tree for target calls under the guards already in force.
            let mut calls = GuardedCalls {
                discharge: self,
                guards,
            };
            walk_hir_stmt(&mut calls, s);
        }
    }

    fn scan(&mut self, e: &HirExpr, guards: &[FieldGuard]) {
        self.check_call(e, guards);
        let mut calls = GuardedCalls {
            discharge: self,
            guards,
        };
        walk_hir_expr(&mut calls, e);
    }

    fn check_call(&mut self, e: &HirExpr, guards: &[FieldGuard]) {
        let HirExprKind::Call(c) = &e.kind else {
            return;
        };
        // The resolution `CallerLists` found the bodies by. A site this walk
        // missed would leave the floor certified from the others alone.
        if self.program.resolve_call_fid(&c.target) != Some(self.target) {
            return;
        }
        self.found = true;
        let ok = c
            .args
            .get(self.arg_pos)
            .is_some_and(|a| self.arg_ge_one(a, guards));
        self.all_ok &= ok;
    }

    fn arg_ge_one(&self, a: &HirExpr, guards: &[FieldGuard]) -> bool {
        if expr_ge_one(a, PosCtx::new(self.positive, self.body, self.receiver)) {
            return true;
        }
        // Guarded: `a` is a bare param/local proven `a > self.F`, `F` positive.
        match Term::named_by(a) {
            Some(t) => guards
                .iter()
                .any(|guard| guard.term == t && self.positive.contains(&guard.field)),
            None => false,
        }
    }
}

/// A walk that checks every call it meets under one fixed guard set.
struct GuardedCalls<'a, 'p> {
    discharge: &'a mut Discharge<'p>,
    guards: &'a [FieldGuard],
}

impl HirVisit for GuardedCalls<'_, '_> {
    fn visit_expr(&mut self, e: &HirExpr) {
        self.discharge.check_call(e, self.guards);
        walk_hir_expr(self, e);
    }
}
