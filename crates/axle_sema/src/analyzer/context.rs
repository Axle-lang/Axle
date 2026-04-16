//! Pass-2 analysis contexts — kept as proper stacks.
//!
//! The pre-E1 analyzer carried flat fields (`current_function_return_type`,
//! `in_throw_context`). When sema descended into a nested function or
//! nested `throw`/`loop`/`class`, those flags were clobbered and the
//! wrong state was used to validate the inner body. Making each context
//! a stack is the structural fix per §4/§5 of the audit.
//!
//! Four contexts today:
//!
//! - [`FunctionCtx`] — return type of the function currently analysed.
//! - [`ThrowCtx`]    — inside a `throw` expression (tolerates undefined
//!   exception constructors).
//! - [`LoopCtx`]     — inside a `while`/`for`/`do-while` body (allows
//!   `break` / `continue`).
//! - [`ClassCtx`]    — inside a class declaration / method body
//!   (gives `this` a concrete self-type).

use axle_ast::AxleType;

/// Stack frame describing the function currently analysed.
#[derive(Debug, Clone)]
pub struct FunctionCtx {
    pub return_type: AxleType,
}

/// Stack frame marking entry into a `throw` expression.
#[derive(Debug, Clone, Default)]
pub struct ThrowCtx;

/// Stack frame marking entry into a loop body.
///
/// A plain marker today — later passes will carry labels or
/// break/continue target NodeIds here.
#[derive(Debug, Clone, Default)]
pub struct LoopCtx;

/// Stack frame describing the class being analysed (for `this` resolution).
#[derive(Debug, Clone)]
pub struct ClassCtx {
    /// Class name — used to form `this`'s type as `Named { name, .. }`.
    pub name: String,
}
