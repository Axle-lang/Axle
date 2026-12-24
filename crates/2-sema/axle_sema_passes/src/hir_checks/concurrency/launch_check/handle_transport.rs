//! E0729 — what crosses a handle slot, and what a launch hands to its task.
//!
//! A task's result travels in one `i64` slot: the launch widens it in, `await`
//! and `.timeout(ms)` narrow it out, so both ends gate the same set of types. A
//! `Future<T>` handed to a task would be consumed through another carrier's
//! table, to which it is no key.
//!
//! Entry: one user function and its program. Exit: the errors it produced; the
//! program is read-only.

use axle_diagnostics::Span;
use axle_hir_core::naming::{AWAIT_KEYWORD, TIMEOUT_METHOD};
use axle_hir_core::ty::HirType;

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};
use axle_hir::pretty;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::error::SemanticError;
use crate::hir_checks::concurrency::type_reach::TypeReach;

/// Walk `f`'s body, pushing every value that cannot cross.
pub(super) fn run(program: &HirProgram, errors: &mut Vec<SemanticError>, f: &HirFunction) {
    walk_hir_block(&mut HandleTransport { program, errors }, &f.body);
}

struct HandleTransport<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for HandleTransport<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Await(_) => self.check_portable(AWAIT_KEYWORD, &expr.ty, expr.span),
            HirExprKind::AwaitTimeout(_) => {
                self.check_portable(TIMEOUT_METHOD, &expr.ty, expr.span)
            }
            HirExprKind::Spawn(launch) => self.check_launch(launch, expr),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl HandleTransport<'_> {
    /// Gate the launch `expr`: its result when a `Future` hands it to a
    /// consumer, and each operand it carries into the task. A `Thread` entry's
    /// result is released on the worker and crosses no slot.
    fn check_launch(&mut self, launch: &HirSpawn, expr: &HirExpr) {
        if let Some(result) = expr.ty.future_value() {
            self.check_portable(&launch.runtime.verb(), result, expr.span);
        }
        self.refuse_handles_handed_over(launch);
    }

    /// Refuse `crossing` when no handle slot carries it; `verb` is the end of
    /// the slot the diagnostic names.
    fn check_portable(&mut self, verb: &str, crossing: &HirType, span: Span) {
        if !crossing.is_handle_portable() {
            let found = pretty::pretty_type(&self.program.types, crossing);
            self.errors
                .push(SemanticError::handle_type_not_portable(verb, &found, span));
        }
    }

    /// Refuse each launch operand that holds a `Future<T>` handle anywhere
    /// inside it — the handle itself, an array of them, or an object (a
    /// `Shared<T>` among them) with one in a field.
    fn refuse_handles_handed_over(&mut self, launch: &HirSpawn) {
        for operand in launch.launch_args() {
            if TypeReach::over(self.program).holds_future_handle(&operand.ty) {
                let found = pretty::pretty_type(&self.program.types, &operand.ty);
                self.errors
                    .push(SemanticError::future_handle_crosses_launch(
                        &launch.runtime.verb(),
                        &found,
                        operand.span,
                    ));
            }
        }
    }
}
