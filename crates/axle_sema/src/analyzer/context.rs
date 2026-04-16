//! Pass-2 analysis contexts — now kept as proper stacks.
//!
//! The pre-E1 analyzer carried flat fields (`current_function_return_type:
//! Option<AxleType>`, `in_throw_context: bool`). When sema descended into a
//! nested function or a second `throw` expression nested under a
//! synthesised lambda, those flags were clobbered and the wrong return
//! type (or throw context) was used to validate the inner body.
//!
//! E1 introduces one-level-indirection stacks with RAII-style push/pop:
//!
//! - [`FunctionCtx`] — return type of the function currently being
//!   analysed. Nested functions push a new frame; the outer frame is
//!   restored on pop.
//! - [`ThrowCtx`] — boolean "are we inside a `throw` expression?" marker.
//!   Also stack-structured so analysing nested throws keeps behaviour
//!   well-defined.

use axle_ast::AxleType;

/// One stack frame describing the function currently being analysed.
#[derive(Debug, Clone)]
pub struct FunctionCtx {
    pub return_type: AxleType,
}

/// One stack frame marking we are inside a `throw` expression.
#[derive(Debug, Clone, Default)]
pub struct ThrowCtx;
