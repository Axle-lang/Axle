//! A bound call to a method an impl block marks `unsupported` has no body to
//! run: the target stays out of the dispatch, so the call is refused at the
//! call site instead of reaching codegen with no row.
//!
//! An `unsupported` arm answers the contract (the type still satisfies a
//! `<T: Trait>` bound) but reserves no slot and records no row. A value
//! receiver with no row is exactly that shape: the target is equipped by the
//! trait's block (some row exists) and the method it calls is not among them.
//! A class receiver, a box, or a template receiver keeps its own path and is
//! left untouched.

use axle_diagnostics::Span;
use axle_hir::visitor::{walk_hir_expr, walk_hir_function, walk_hir_lambda, HirVisit};
use axle_hir::{
    HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirType, HirTypeDef, TypeId,
};

use crate::error::SemanticError;
use crate::hir_checks::harness;
use crate::pretty;

pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    harness::for_each_user_function(program, errors, |f, errors| {
        if f.carried_body {
            return;
        }
        let mut calls = UnsupportedCalls { program, errors };
        walk_hir_function(&mut calls, f);
    });
    for lambda in &program.lambdas {
        let mut calls = UnsupportedCalls { program, errors };
        walk_hir_lambda(&mut calls, lambda);
    }
}

struct UnsupportedCalls<'a> {
    program: &'a HirProgram,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for UnsupportedCalls<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Call(call) = &expr.kind {
            self.check_call_expr(call, expr.span);
        }
        walk_hir_expr(self, expr);
    }
}

impl UnsupportedCalls<'_> {
    fn check_call_expr(&mut self, call: &HirCallExpr, span: Span) {
        let HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } = call.target
        else {
            return;
        };
        let Some(receiver) = call.args.first() else {
            return;
        };
        self.check_call(trait_id, method_index, &receiver.ty, span);
    }

    fn check_call(
        &mut self,
        trait_id: TypeId,
        method_index: u32,
        receiver: &HirType,
        span: Span,
    ) {
        let HirTypeDef::Trait { methods, .. } = self.program.type_def(trait_id) else {
            return;
        };
        let Some(method) = methods.get(method_index as usize) else {
            return;
        };
        let name = method.name.clone();
        let mut equipped = false;
        let mut has_body = false;
        for row in &self.program.impl_methods {
            if row.trait_id != trait_id || &row.receiver != receiver {
                continue;
            }
            equipped = true;
            if row.method == name {
                has_body = true;
                break;
            }
        }
        if !equipped || has_body {
            return;
        }
        let target = pretty::pretty_type(&self.program.types, receiver);
        self.errors
            .push(SemanticError::method_not_found(&target, &name, span));
    }
}
