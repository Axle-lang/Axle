//! The values an expression gives to a new owner.
//!
//! ```text
//!  eat(own a, b)           a        what the callee takes
//!  new Box(a)              a        what the constructor takes
//!  h.one = a               a        what a place that outlives the binding is given
//!  let b = a;  f(a)        nothing  a name, a loan
//! ```
//!
//! The one door for the refusals that ask *may this value be given away here?*. It lists
//! the sites; each check says what may not reach one.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::HirSuperCall;

use super::OwnershipFacts;

impl OwnershipFacts {
    /// The operands of `expr` a new owner takes. A `Shared<T>` is counted by whoever
    /// receives it, so it is given to nobody.
    pub fn values_given_by<'e>(&self, expr: &'e HirExpr) -> Vec<&'e HirExpr> {
        if let HirExprKind::Call(call) = &expr.kind {
            let arguments = call.args.iter().enumerate();
            return arguments
                .filter(|(position, _)| self.consumes_arg(&call.target, *position))
                .map(|(_, argument)| argument)
                .collect();
        }
        if let HirExprKind::Assign(assign) = &expr.kind {
            let is_given = assign.target.is_memory_place() && self.store_consumes(&assign.value.ty);
            return is_given.then_some(&*assign.value).into_iter().collect();
        }
        let arguments = self.allocation_ctor_args(expr).into_iter();
        arguments
            .filter(|argument| argument.consumes())
            .map(|argument| argument.value)
            .collect()
    }

    /// The arguments of `super(..)` the base constructor takes.
    pub fn values_given_by_super<'e>(&self, call: &'e HirSuperCall) -> Vec<&'e HirExpr> {
        let arguments = self.constructor_args(call.base_ctor, &call.args);
        arguments
            .into_iter()
            .filter(|argument| argument.consumes())
            .map(|argument| argument.value)
            .collect()
    }
}
