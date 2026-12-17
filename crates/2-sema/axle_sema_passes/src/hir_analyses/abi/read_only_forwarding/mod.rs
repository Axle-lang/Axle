//! Which read-only arguments are the caller's own read-only parameter, passed on.
//!
//! Pipeline role: an analysis row that stamps each call's
//! [`ReadOnlyArgSource`] list. Entry: every parameter carries its final passing,
//! which only the `hir_passes` transforms decide and which no analysis rewrite
//! changes. Exit: each call argument that is the enclosing function's own
//! [`ParamPassing::ByReadOnlyAddress`] parameter, read whole and handed to a
//! callee parameter of the same passing, carries
//! [`ReadOnlyArgSource::CallersIncomingCopy`] on its call, and a journal line
//! says so. A call in a function with such a parameter is restamped whole, so a
//! stamp from an earlier run does not outlive its argument.
//!
//! The storage behind such a parameter is a copy the function's caller made for
//! the function's own call: the body never writes it, no other path reaches it,
//! and the callee only reads. Copying it again would store the same bytes into a
//! second slot for a reader that cannot tell them apart. Anything else — a field,
//! a local, a by-value parameter — still gets a fresh copy, because only these
//! have storage nothing can write for the call.
//!
//! The stamp is positional and travels with its call. No rewrite after this row
//! replaces a forwarded argument or retargets its call, and the freshness sweep
//! fails on a stamp whose argument is not that parameter. The tail-call walk
//! and the sweep judge a stamp with `HirExpr::checked_read_only_source`; this
//! decision asks `HirFunction::takes_read_only_address`, the same question.

use std::collections::HashMap;
use std::mem;

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::verdict::{ParamPassing, ReadOnlyArgSource};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use journal::ForwardSite;

mod journal;

/// The passing of every parameter of each callee that takes any by a read-only
/// address. Sparse on purpose: a program with none is not walked.
struct Callees {
    passing: HashMap<FunctionId, Vec<ParamPassing>>,
    methods: HashMap<(TypeId, MethodId), FunctionId>,
}

impl Callees {
    fn of(program: &HirProgram) -> Self {
        let passing: HashMap<FunctionId, Vec<ParamPassing>> = program
            .functions
            .iter()
            .filter(|f| f.has_read_only_address_param())
            .map(|f| (f.id, f.params.iter().map(|p| p.passing).collect()))
            .collect();
        let methods = program
            .method_functions()
            .filter(|(_, function)| passing.contains_key(function))
            .collect();
        Self { passing, methods }
    }

    /// The passing of each argument of a call to `target`, positionally; `None`
    /// for a target that names no body whose parameters line up with the call.
    ///
    /// A trait call is absent on purpose: the body it reaches is chosen at run
    /// time and the contract's callers pass by value.
    fn argument_passing(&self, target: &HirCallTarget) -> Option<&[ParamPassing]> {
        let function =
            target.named_function(|class, method| self.methods.get(&(class, method)).copied())?;
        self.passing.get(&function).map(Vec::as_slice)
    }
}

/// Stamp the source of every read-only argument that is the caller's own
/// read-only parameter.
pub(crate) fn run(program: &mut HirProgram) {
    let callees = Callees::of(program);
    if callees.passing.is_empty() {
        return;
    }

    for f in &mut program.functions {
        if !f.has_read_only_address_param() {
            continue;
        }
        // The body is walked apart from the function so the walk can read the
        // function's parameters while it rewrites the body.
        let mut body = mem::take(&mut f.body);
        Forwarder {
            callees: &callees,
            caller: f,
        }
        .visit_block(&mut body);
        f.body = body;
    }
}

struct Forwarder<'a> {
    callees: &'a Callees,
    /// The function being walked, its body taken out.
    caller: &'a HirFunction,
}

impl Forwarder<'_> {
    /// Where the callee's read-only parameter at this position reads `arg` from:
    /// the caller's own incoming storage when `arg` is that parameter, else a
    /// fresh copy.
    fn source_of(&self, arg: &HirExpr, callee: Option<&ParamPassing>) -> ReadOnlyArgSource {
        match (callee, &arg.kind) {
            (Some(ParamPassing::ByReadOnlyAddress), HirExprKind::Param(param))
                if self.caller.takes_read_only_address(*param) =>
            {
                ReadOnlyArgSource::CallersIncomingCopy(*param)
            }
            _ => ReadOnlyArgSource::FreshCopy,
        }
    }

    /// Record one forwarded argument.
    fn file(&self, arg: &HirExpr) {
        ForwardSite {
            function: self.caller.id,
            function_name: self.caller.name.as_str(),
            node: arg.id,
        }
        .file();
    }
}

impl HirVisitMut for Forwarder<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let passing = self.callees.argument_passing(&call.target).unwrap_or(&[]);

        // Filled up to the last forwarded position only, so a call that forwards
        // nothing allocates nothing.
        let mut sources = Vec::new();
        for (index, arg) in call.args.iter().enumerate() {
            let source = self.source_of(arg, passing.get(index));
            if source != ReadOnlyArgSource::FreshCopy {
                sources.resize(index, ReadOnlyArgSource::FreshCopy);
                sources.push(source);
                self.file(arg);
            }
        }
        call.effect.set_read_only_arg_sources(sources);
    }
}

#[cfg(test)]
mod tests;
