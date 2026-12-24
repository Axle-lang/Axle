//! The call payload: target, arguments and the per-call effect facts.

use std::mem;

use crate::expr::{call_target, CallEffect, HirExpr};

/// Call payload. `target` is already resolved by sema; codegen does
/// no additional name lookup.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCallExpr {
    pub target: call_target::HirCallTarget,
    pub args: Vec<HirExpr>,
    /// Span of just the callee identifier (e.g. `print` in
    /// `print("hi")`, `m` in `obj.m(x)`, `Foo` in `new Foo()`). Used
    /// by the LSP semantic-tokens handler so colouring stops at the
    /// identifier rather than spilling onto the parens / args.
    ///
    /// For sema-synthesised calls (refcount inc/dec, ctor / dtor
    /// inserts), this falls back to the enclosing expression span.
    pub callee_span: axle_diagnostics::Span,
    /// Per-call-site facts stamped by sema's `hir_analyses::call_effects`
    /// and read by codegen at the call site (e.g. the LLVM `tail`
    /// qualifier). Defaults pessimistic until the analysis runs.
    pub effect: CallEffect,
}

impl HirCallExpr {
    /// This call made to `target` instead, taking its arguments: the callee's
    /// effects are the new one's to state.
    pub fn redirected_to(&mut self, target: call_target::HirCallTarget) -> Self {
        Self {
            target,
            args: mem::take(&mut self.args),
            callee_span: self.callee_span,
            effect: CallEffect::default(),
        }
    }

    /// The argument a body-less call writes through — the buffer of a vector
    /// or word store — read off the target's declared position.
    pub fn written_argument(&self) -> Option<&HirExpr> {
        self.args.get(self.target.written_argument()?)
    }
}
