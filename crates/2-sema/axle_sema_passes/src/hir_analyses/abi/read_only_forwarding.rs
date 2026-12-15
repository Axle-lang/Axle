//! Which read-only arguments are the caller's own read-only parameter, passed on.
//!
//! Pipeline role: an analysis row, run after every structural rewrite so the
//! shape it reads is the shape codegen lowers, and before `tail_call`, which
//! reads what it stamps. Entry: every parameter carries its final passing.
//! Exit: each call argument that is the enclosing function's own
//! [`ParamPassing::ByReadOnlyAddress`] parameter, read whole and handed to a
//! callee parameter of the same passing, carries
//! [`ReadOnlyArgSource::CallersIncomingCopy`] on its call, and a journal line says
//! so.
//!
//! The storage behind such a parameter is a copy the function's caller made for
//! this very call: the body never writes it, no other path reaches it, and the
//! callee only reads. Copying it again would store the same bytes into a second
//! slot for a reader that cannot tell them apart. Anything else — a field, a
//! local, a by-value parameter — still gets a fresh copy, because only these have
//! storage nothing can write for the call.
//!
//! It runs here and not beside the passing it reads because a body that moves
//! (inlined, outlined, multiversioned) carries its calls into a function whose
//! parameters are other bindings: a stamp laid down earlier would name a
//! parameter the argument no longer is.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, MethodId, ParamId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{ParamPassing, ReadOnlyArgSource};

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_decisions::{record, recording, Decision, Outcome, Subject};

/// The schedule label a journal line is filed under.
const PASS_LABEL: &str = "read_only_forwarding";

/// The passing of every parameter of each callee that takes any by a read-only
/// address. Sparse on purpose: a program with none is not walked.
struct Callees {
    functions: HashMap<FunctionId, Vec<ParamPassing>>,
    methods: HashMap<(TypeId, MethodId), FunctionId>,
}

impl Callees {
    fn of(program: &HirProgram) -> Self {
        let functions: HashMap<FunctionId, Vec<ParamPassing>> = program
            .functions
            .iter()
            .filter(|f| f.has_read_only_address_param())
            .map(|f| (f.id, f.params.iter().map(|p| p.passing).collect()))
            .collect();
        let methods = program
            .method_functions()
            .filter(|(_, function)| functions.contains_key(function))
            .collect();
        Self { functions, methods }
    }

    /// The passing of each argument of a call to `target`, positionally; `None`
    /// for a target that names no body whose parameters line up with the call.
    ///
    /// A trait call is absent on purpose: the body it reaches is chosen at run
    /// time and the contract's callers pass by value.
    fn argument_passing(&self, target: &HirCallTarget) -> Option<&[ParamPassing]> {
        let function = match target {
            HirCallTarget::Function(id) => id,
            HirCallTarget::Method { class, method } => self.methods.get(&(*class, *method))?,
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Builtin(_)
            | HirCallTarget::VectorBuiltin { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => return None,
        };
        self.functions.get(function).map(Vec::as_slice)
    }
}

/// Stamp the source of every read-only argument that is the caller's own
/// read-only parameter.
pub(crate) fn run(program: &mut HirProgram) {
    let callees = Callees::of(program);
    if callees.functions.is_empty() {
        return;
    }

    for f in &mut program.functions {
        let incoming: HashSet<ParamId> = f
            .params
            .iter()
            .filter(|p| p.passing == ParamPassing::ByReadOnlyAddress)
            .map(|p| p.id)
            .collect();
        if incoming.is_empty() {
            continue;
        }
        let mut forwarder = Forwarder {
            callees: &callees,
            incoming: &incoming,
            caller: f.id,
            caller_name: f.name.clone(),
        };
        forwarder.visit_block(&mut f.body);
    }
}

struct Forwarder<'a> {
    callees: &'a Callees,
    /// The read-only parameters of the function being walked.
    incoming: &'a HashSet<ParamId>,
    caller: FunctionId,
    caller_name: String,
}

impl Forwarder<'_> {
    /// Record one forwarded argument, when a journal is recording.
    fn file(&self, arg: &HirExpr) {
        if !recording() {
            return;
        }
        let function = self.caller;
        let node = arg.id;
        let detail = format!(
            "`{}` hands its read-only parameter on to a callee that only reads it, so the \
             callee reads the storage the caller made for this call",
            self.caller_name
        );
        record(move || Decision {
            pass: PASS_LABEL,
            function: Some(function),
            node: Some(node),
            subject: Subject::ParameterAbi,
            outcome: Outcome::Applied(Reason::ArgumentForwardedWithoutCopy),
            detail,
        });
    }
}

impl HirVisitMut for Forwarder<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let Some(passing) = self.callees.argument_passing(&call.target) else {
            return;
        };

        let arg_count = call.args.len();
        for (index, (arg, passing)) in call.args.iter().zip(passing).enumerate() {
            let HirExprKind::Param(param) = arg.kind else {
                continue;
            };
            let forwarded =
                *passing == ParamPassing::ByReadOnlyAddress && self.incoming.contains(&param);
            if !forwarded {
                continue;
            }
            call.effect.set_read_only_arg_source(
                index,
                arg_count,
                ReadOnlyArgSource::CallersIncomingCopy(param),
            );
            self.file(arg);
        }
    }
}
