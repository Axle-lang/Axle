//! **E0283** — a read-only `self` receiver is mutated.
//!
//! A method whose receiver is declared `self` (not `mut self` / `own self`)
//! borrows the receiver read-only: it may read `self.field` but may not
//! **write** a field through the receiver, nor **call a `mut self` / `own self`
//! method** on the receiver (which would mutate it transitively). Constructors
//! and destructors carry an implicitly mutable receiver and are never checked
//! here (their injected receiver is `OwnershipKind::Mutable`).
//!
//! Scope: the receiver only. Ordinary borrowed params are not (yet) subject to
//! read-only enforcement — this check reads the receiver's declared
//! `OwnershipKind`, stamped by `hir_builder::function::builder` from the
//! `self` / `mut self` / `own self` spelling.

use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    HirCallTarget, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLValue, HirProgram,
};

use crate::error::SemanticError;

/// Run the receiver read-only check on one user function. No-op unless the
/// function has a read-only (`self`, `OwnershipKind::Borrowed`) receiver.
pub(crate) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // A constructor / destructor carries an implicitly mutable receiver (it
    // initialises / finalises the object) and is never subject to the `self`
    // read-only rule — including the synthesised default exception ctor.
    if matches!(
        f.kind,
        HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
    ) {
        return;
    }
    let Some(recv) = f
        .receiver_param()
        .and_then(|id| f.params.iter().find(|p| p.id == id))
    else {
        return;
    };
    if recv.ownership != OwnershipKind::Borrowed {
        return;
    }
    let mut checker = ReceiverChecker {
        program,
        self_id: recv.id.0,
        in_method: &f.name,
        errors,
    };
    checker.visit_block(&f.body);
}

struct ReceiverChecker<'a> {
    program: &'a HirProgram,
    self_id: u32,
    in_method: &'a str,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for ReceiverChecker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A write whose target roots at the receiver is a mutation of a
            // read-only `self`.
            HirExprKind::Assign(a) if self.roots_at_receiver_lv(&a.target) => {
                self.errors.push(SemanticError::receiver_readonly_write(
                    self.in_method,
                    expr.span,
                ));
            }
            HirExprKind::Compound(c) if self.roots_at_receiver_lv(&c.target) => {
                self.errors.push(SemanticError::receiver_readonly_write(
                    self.in_method,
                    expr.span,
                ));
            }
            HirExprKind::IncDec(i) if self.roots_at_receiver_lv(&i.target) => {
                self.errors.push(SemanticError::receiver_readonly_write(
                    self.in_method,
                    expr.span,
                ));
            }
            // Calling a `mut self` / `own self` method with the receiver as the
            // call's receiver mutates it transitively.
            HirExprKind::Call(call) => {
                if let HirCallTarget::Function(fid) = call.target {
                    if let Some(recv_arg) = call.args.first() {
                        if self.expr_roots_at_receiver(recv_arg) {
                            let callee = self.program.function(fid);
                            let mutates = callee
                                .receiver_param()
                                .and_then(|id| callee.params.iter().find(|p| p.id == id))
                                .is_some_and(|p| {
                                    matches!(
                                        p.ownership,
                                        OwnershipKind::Mutable | OwnershipKind::Owned
                                    )
                                });
                            if mutates {
                                self.errors.push(SemanticError::receiver_readonly_call(
                                    self.in_method,
                                    &callee.name,
                                    expr.span,
                                ));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl ReceiverChecker<'_> {
    /// Whether an lvalue write target ultimately writes through the receiver
    /// (`self.field = …`, `self.arr[i] = …`, `self = …`).
    fn roots_at_receiver_lv(&self, lv: &HirLValue) -> bool {
        match lv {
            HirLValue::Param(id) => id.0 == self.self_id,
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                self.expr_roots_at_receiver(receiver)
            }
            HirLValue::Deref(inner) => self.expr_roots_at_receiver(inner),
            // A local slot write is never a receiver write.
            HirLValue::Local(_) | HirLValue::Error => false,
        }
    }

    /// Whether an expression is (a projection of) the receiver — the explicit
    /// `self` keyword lowers to `SelfExpr`; the implicit bare-field form roots at
    /// `Param(self_id)`.
    fn expr_roots_at_receiver(&self, e: &HirExpr) -> bool {
        match &e.kind {
            HirExprKind::SelfExpr => true,
            HirExprKind::Param(id) => id.0 == self.self_id,
            HirExprKind::Field(f) => self.expr_roots_at_receiver(&f.receiver),
            HirExprKind::Index(i) => self.expr_roots_at_receiver(&i.receiver),
            HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => {
                self.expr_roots_at_receiver(inner)
            }
            _ => false,
        }
    }
}
