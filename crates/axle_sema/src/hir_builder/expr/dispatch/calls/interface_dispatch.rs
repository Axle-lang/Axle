//! `r.method(args)` where `r` is interface-typed — interface-contract
//! method-call lowering.
//!
//! Reached from [`super::method::method_call`] when the receiver peels
//! to an `HirTypeDef::Interface`. The method is resolved against the
//! interface's `methods` contract and the contracts it transitively
//! `extends` (a `Stream extends Closeable` value can call `close`); the
//! call lowers to [`HirCallTarget::InterfaceMethod`] keyed on the
//! interface that *declares* the slot, a RTTI-backed dispatch that keeps
//! the receiver a plain object pointer (no fat pointer, zero ABI change).
//! A name in no reachable contract is rejected with `E0030`.
//!
//! Entry: a converted interface-typed `receiver` + the surface
//! `(method, args)`. Exit: a typed `HirExpr` carrying the
//! `InterfaceMethod` call, or an error placeholder after a diagnostic.

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::convert_expression;
use axle_ast::Expression as AstExpression;
use axle_diagnostics::Span;
use axle_hir::{
    HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirInterfaceMethod, HirType, HirTypeDef,
    TypeId,
};

/// Lower `receiver.method(args)` against the interface contract of
/// `iface_id`. Resolves `method` by name through `iface_id`'s contract and
/// its `extends` closure (an inherited method dispatches against the
/// interface that declares it, so its `method_index` lines up with that
/// interface's `interface_vtables` row), type-checks the user args against
/// the contract signature, types the result by the contract return type,
/// and emits [`HirCallTarget::InterfaceMethod`]. A method name absent from
/// every reachable contract is rejected with `E0030`.
pub(super) fn interface_method_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    iface_id: TypeId,
    method: &str,
    method_span: Span,
    args: &[AstExpression],
    span: Span,
) -> HirExpr {
    // Resolve the contract slot by name, walking the `extends` closure:
    // a method declared on a super-interface (`InputStream extends
    // Closeable` → `close`) is dispatched against the interface that
    // *declares* it, so its `method_index` indexes that interface's
    // `interface_vtables` row — the receiver's own contract may not carry
    // the slot at all. Cloning the matched signature releases the
    // immutable borrow on `ctx.program` so the arg-type diagnostics below
    // can call `ctx.err`.
    let Some((declaring_iface, method_index, contract)) =
        resolve_in_interface_closure(ctx, iface_id, method)
    else {
        let iface_name = ctx.pretty_type(&HirType::User(iface_id));
        ctx.err(SemanticError::method_not_in_interface_contract(
            &iface_name,
            method,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };

    // Pull the declaring interface's implementors into the program so
    // `interface_vtables` has a dispatch row per concrete receiver keyed
    // on the interface that owns the slot — this call site may be the only
    // mention of it.
    if let HirTypeDef::Interface { name, .. } = ctx.program.type_def(declaring_iface) {
        let iface_name = name.clone();
        crate::hir_builder::stdlib_class::synthesize_implementors(ctx, &iface_name, method_span);
    }

    let mut user_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    check_contract_args(ctx, &contract, &mut user_args);

    // The receiver leads the HIR arg list so codegen has the object
    // pointer whose `__type_id` selects the concrete row in
    // `interface_vtables`; the user args follow in declared order.
    let call_args: Vec<HirExpr> = std::iter::once(receiver).chain(user_args).collect();
    let ret_ty = contract.return_type.clone();
    ctx.make_expr(
        span,
        ret_ty,
        HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::InterfaceMethod {
                interface: declaring_iface,
                method_index,
            },
            args: call_args,
            callee_span: method_span,
            effect: Default::default(),
        }),
    )
}

/// Find `method` in `start`'s interface contract or any interface it
/// transitively `extends`, returning the interface that *declares* it,
/// the method's index within that interface's `methods` list, and a clone
/// of the contract signature. Breadth-first from `start` so the most
/// specific declaration (the receiver's own contract) wins over an
/// inherited one of the same name. Depth-capped against a malformed cyclic
/// `extends` graph.
fn resolve_in_interface_closure(
    ctx: &LowerCtx,
    start: TypeId,
    method: &str,
) -> Option<(TypeId, u32, HirInterfaceMethod)> {
    let mut queue = std::collections::VecDeque::from([start]);
    let mut seen = std::collections::HashSet::new();
    let mut depth = 0;
    while let Some(iface_id) = queue.pop_front() {
        if depth > axle_common::limits::MAX_INHERITANCE_DEPTH || !seen.insert(iface_id) {
            continue;
        }
        depth += 1;
        let HirTypeDef::Interface {
            methods, extends, ..
        } = ctx.program.type_def(iface_id)
        else {
            continue;
        };
        if let Some(idx) = methods.iter().position(|m| m.name == method) {
            return Some((iface_id, idx as u32, methods[idx].clone()));
        }
        queue.extend(extends.iter().copied());
    }
    None
}

/// Arity + per-argument assignability check of `user_args` against the
/// interface `contract` (whose `params` carry no implicit `self`).
/// Emits `wrong_argument_count` / `argument_type_mismatch` rather than
/// failing the whole call, so one bad arg surfaces one diagnostic.
fn check_contract_args(
    ctx: &mut LowerCtx,
    contract: &HirInterfaceMethod,
    user_args: &mut [HirExpr],
) {
    let expected = contract.params.len();
    let found = user_args.len();
    if expected != found {
        let span = user_args.first().map(|a| a.span).unwrap_or(contract.span);
        ctx.err(SemanticError::wrong_argument_count(expected, found, span));
        return;
    }
    let params: Vec<HirType> = contract.params.iter().map(|p| p.ty.clone()).collect();
    for (arg, pty) in user_args.iter_mut().zip(params.iter()) {
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            let exp = ctx.pretty_type(pty);
            let got = ctx.pretty_type(&arg.ty);
            ctx.err(SemanticError::argument_type_mismatch(&exp, &got, arg.span));
            continue;
        }
        // Widen a narrower numeric literal/operand to the contract's
        // parameter width (e.g. an `i32` literal `0` into an `i64`
        // slot). Mirrors the regular-call (`check_call_signature`) and
        // `new` sites; without it the interface call emits an argument
        // whose type disagrees with the callee signature — invalid IR
        // the stdlib bitcode merge rejects on re-parse.
        super::wrap_implicit_widening(arg, pty);
    }
}
