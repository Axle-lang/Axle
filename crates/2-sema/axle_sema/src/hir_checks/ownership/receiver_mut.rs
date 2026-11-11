//! **E0283** — a read-only parameter is written or mutated.
//!
//! A `self` receiver, and a **struct** parameter, declared without `mut` / `own`
//! is a read-only borrow: the body may read it but may not **write** a field
//! or an element through it, nor **call a `mut self` / `own self` method** on
//! it (which would mutate it transitively), nor **hand it to a `mut` struct
//! parameter** of a callee (which writes the struct it is handed).
//!
//! Only a struct is checked among the ordinary parameters, because only there
//! is the write lost: a struct is passed by value, so the write lands in a copy
//! and the caller sees nothing. A class or an array is an address, the write
//! reaches the caller's object and does what it says.
//!
//! Reassigning an ordinary parameter as a whole (`n = n + 1`) is not a write
//! through it: the parameter is a local slot in its own body. The receiver has
//! no such form, `self = …` is refused.
//!
//! Constructors and destructors carry an implicitly mutable receiver and are
//! never checked here (their injected receiver is `OwnershipKind::Mutable`).
//! The rule reads each parameter's declared `OwnershipKind`, stamped by
//! `hir_builder::function::builder` from the `mut` / `own` spelling.

use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    naming, CalleeReceiver, HirCallExpr, HirExpr, HirExprKind, HirFunction, HirFunctionKind,
    HirLValue, HirParameter, HirProgram, HirType,
};

use crate::error::SemanticError;

/// Run the read-only check on one user function, once per borrowed parameter
/// (the receiver included).
pub(crate) fn check_function(
    program: &HirProgram,
    f: &HirFunction,
    errors: &mut Vec<SemanticError>,
) {
    // A constructor / destructor carries an implicitly mutable receiver (it
    // initialises / finalises the object) and is never subject to the read-only
    // rule — including the synthesised default exception ctor.
    if matches!(
        f.kind,
        HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
    ) {
        return;
    }
    let receiver = f.receiver_param();
    for param in &f.params {
        if param.ownership != OwnershipKind::Borrowed {
            continue;
        }
        let role = if Some(param.id) == receiver {
            ParamRole::Receiver
        } else {
            ParamRole::Ordinary
        };
        if role == ParamRole::Ordinary && !is_struct_value(program, &param.ty) {
            continue;
        }
        let mut checker = ReadOnlyChecker {
            program,
            param,
            role,
            in_function: &f.name,
            errors,
        };
        checker.visit_block(&f.body);
    }
}

/// Whether `ty` is a `struct` held by value, the one ordinary parameter whose
/// write is lost on the way back.
fn is_struct_value(program: &HirProgram, ty: &HirType) -> bool {
    match ty {
        HirType::User(id) => program.is_struct_type(*id),
        _ => false,
    }
}

/// How the read-only parameter is spelled, which picks the wording of the
/// diagnostic and whether rebinding it whole is a write.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ParamRole {
    /// The `self` receiver.
    Receiver,
    /// Any other parameter.
    Ordinary,
}

struct ReadOnlyChecker<'a> {
    program: &'a HirProgram,
    param: &'a HirParameter,
    role: ParamRole,
    in_function: &'a str,
    errors: &'a mut Vec<SemanticError>,
}

impl HirVisit for ReadOnlyChecker<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            // A write whose target roots at the parameter is a mutation of a
            // read-only borrow.
            HirExprKind::Assign(a) if self.writes_through_param(&a.target) => {
                self.report_write(expr);
            }
            HirExprKind::Compound(c) if self.writes_through_param(&c.target) => {
                self.report_write(expr);
            }
            HirExprKind::IncDec(i) if self.writes_through_param(&i.target) => {
                self.report_write(expr);
            }
            // Calling a `mut self` / `own self` method with the parameter as the
            // call's receiver mutates it transitively.
            HirExprKind::Call(call) => {
                let receiver_arg = call.args.first();
                if receiver_arg.is_some_and(|arg| self.expr_roots_at_param(arg)) {
                    let callee = self.program.callee_receiver(&call.target);
                    if let Some(callee) = callee.filter(CalleeReceiver::may_write) {
                        self.report_call(callee.method, expr);
                    }
                }
                if self.lends_param_to_a_mut_struct(call) {
                    self.report_lend(expr);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

impl ReadOnlyChecker<'_> {
    fn report_write(&mut self, expr: &HirExpr) {
        let error = match self.role {
            ParamRole::Receiver => {
                SemanticError::receiver_readonly_write(self.in_function, expr.span)
            }
            ParamRole::Ordinary => {
                SemanticError::param_readonly_write(&self.param.name, self.in_function, expr.span)
            }
        };
        self.errors.push(error);
    }

    fn report_call(&mut self, method: &str, expr: &HirExpr) {
        let error = match self.role {
            ParamRole::Receiver => {
                SemanticError::receiver_readonly_call(self.in_function, method, expr.span)
            }
            ParamRole::Ordinary => SemanticError::param_readonly_call(
                &self.param.name,
                method,
                self.in_function,
                expr.span,
            ),
        };
        self.errors.push(error);
    }

    /// Whether `call` binds the parameter to a `mut` struct parameter of its
    /// callee, the receiver aside (a `mut self` call is reported on its own).
    /// The callee writes the struct it is handed, and a read-only struct
    /// parameter is a copy: the write would stop in this frame.
    fn lends_param_to_a_mut_struct(&self, call: &HirCallExpr) -> bool {
        self.program
            .callee_params(&call.target)
            .iter()
            .zip(&call.args)
            .filter(|(callee_param, _)| callee_param.name != naming::SELF_PARAM_NAME)
            .filter(|(callee_param, _)| {
                callee_param.ownership == OwnershipKind::Mutable
                    && is_struct_value(self.program, &callee_param.ty)
            })
            .any(|(_, argument)| self.expr_roots_at_param(argument))
    }

    fn report_lend(&mut self, expr: &HirExpr) {
        self.errors.push(SemanticError::readonly_param_lent_to_mut(
            &self.param.name,
            self.in_function,
            expr.span,
        ));
    }

    /// Whether an lvalue write target ultimately writes through the parameter
    /// (`p.field = …`, `p.arr[i] = …`, and `self = …` for the receiver).
    fn writes_through_param(&self, lv: &HirLValue) -> bool {
        match lv {
            HirLValue::Param(id) => self.role == ParamRole::Receiver && id.0 == self.param.id.0,
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                self.expr_roots_at_param(receiver)
            }
            HirLValue::Deref(inner) => self.expr_roots_at_param(inner),
            // A local slot write is never a parameter write.
            HirLValue::Local(_) | HirLValue::Error => false,
        }
    }

    /// Whether an expression is (a projection of) the parameter. The explicit
    /// `self` keyword lowers to `SelfExpr`; the implicit bare-field form and
    /// every ordinary parameter root at `Param(id)`.
    fn expr_roots_at_param(&self, e: &HirExpr) -> bool {
        match &e.kind {
            HirExprKind::SelfExpr => self.role == ParamRole::Receiver,
            HirExprKind::Param(id) => id.0 == self.param.id.0,
            HirExprKind::Field(f) => self.expr_roots_at_param(&f.receiver),
            HirExprKind::Index(i) => self.expr_roots_at_param(&i.receiver),
            HirExprKind::Deref(inner) | HirExprKind::AddrOf(inner) => {
                self.expr_roots_at_param(inner)
            }
            _ => false,
        }
    }
}
