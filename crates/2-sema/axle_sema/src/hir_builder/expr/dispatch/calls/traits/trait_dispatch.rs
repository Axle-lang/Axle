//! `r.method(args)` where `r` is trait-typed — trait-contract
//! method-call lowering.
//!
//! Reached from [`super::method_call`] when the receiver peels
//! to an `HirTypeDef::Trait`. The method is resolved against the
//! trait's `methods` contract and the contracts it transitively
//! `extends` (a `Stream extends Closeable` value can call `close`); the
//! call lowers to [`HirCallTarget::TraitMethod`] keyed on the
//! trait that *declares* the slot, a RTTI-backed dispatch that keeps
//! the receiver a plain object pointer (no fat pointer, zero ABI change).
//! A name in no reachable contract is rejected with `E0030`.
//!
//! Entry: a converted trait-typed `receiver` + the surface
//! `(method, args)`. Exit: a typed `HirExpr` carrying the
//! `TraitMethod` call, or an error placeholder after a diagnostic.

use std::iter;

use axle_diagnostics::Span;
use axle_hir::build::NodeBuilder;
use axle_hir::{HirCallTarget, HirExpr, HirTraitMethod, HirType, HirTypeDef, TypeId};

use axle_sema_kernel::dataflow::{walk_ordered, Order};

use crate::assignability::AssignContext;
use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::coerce::struct_value;
use crate::hir_builder::expr::convert_expression;
use crate::hir_builder::expr::dispatch::calls::{
    wrap_implicit_widening, wrap_nullable_param, CalledMethod,
};
use crate::hir_builder::stdlib_class;

/// Lower `receiver.method(args)` against the trait contract of
/// `iface_id`. Resolves `method` by name through `iface_id`'s contract and
/// its `extends` closure (an inherited method dispatches against the
/// trait that declares it, so its `method_index` lines up with that
/// trait's `trait_dispatch_rows` row), type-checks the user args against
/// the contract signature, types the result by the contract return type,
/// and emits [`HirCallTarget::TraitMethod`]. A method name absent from
/// every reachable contract is rejected with `E0030`.
pub(crate) fn trait_method_call(
    ctx: &mut LowerCtx,
    receiver: HirExpr,
    iface_id: TypeId,
    site: CalledMethod<'_>,
) -> HirExpr {
    let CalledMethod {
        method,
        method_span,
        args,
        span,
    } = site;
    // Resolve the contract slot by name, walking the `extends` closure: a method
    // declared on a super-trait (`InputStream extends Closeable` → `close`) is
    // dispatched against the trait that *declares* it, so `method_index` indexes
    // that trait's row. Cloning the signature frees the borrow on `ctx.program`.
    let Some((declaring_iface, method_index, contract)) =
        resolve_in_trait_closure(ctx, iface_id, method)
    else {
        let iface_name = ctx.pretty_type(&HirType::User(iface_id));
        ctx.err(SemanticError::method_not_in_trait_contract(
            &iface_name,
            method,
            span,
        ));
        ctx.walk_args_for_errors(args);
        return ctx.make_error(span, HirType::Unit);
    };
    // The receiver's own type is what binds the contract: `Source<i32>`'s
    // `pull(self) : T` is `pull(self) : i32`. A slot a *supertrait* declares is
    // written over that trait's parameters, which no edge records, and stays
    // unbound.
    let receiver_args = receiver.ty.trait_args_of(iface_id);
    let contract = match (declaring_iface == iface_id, receiver_args) {
        (true, Some(args)) => contract.with_type_params_bound(args),
        _ => contract,
    };

    // Pull the declaring trait's implementors into the program so
    // `trait_dispatch_rows` has a dispatch row per concrete receiver keyed
    // on the trait that owns the slot — this call site may be the only
    // mention of it.
    if let HirTypeDef::Trait { name, .. } = ctx.program.type_def(declaring_iface) {
        let iface_name = name.clone();
        stdlib_class::synthesize_implementors(ctx, &iface_name, method_span);
    }

    let mut user_args: Vec<HirExpr> = args.iter().map(|a| convert_expression(ctx, a)).collect();
    check_contract_args(ctx, &contract, &mut user_args, span);

    // The receiver leads the HIR arg list so codegen has the object
    // pointer whose `__type_id` selects the concrete row in
    // `trait_dispatch_rows`; the user args follow in declared order.
    let call_args: Vec<HirExpr> = iter::once(receiver).chain(user_args).collect();
    let ret_ty = contract.return_type.clone();
    ctx.make_call(
        span,
        ret_ty,
        HirCallTarget::TraitMethod {
            trait_id: declaring_iface,
            method_index,
        },
        call_args,
        method_span,
    )
}

/// Find `method` in `start`'s trait contract or any trait it
/// transitively `extends`, returning the trait that *declares* it,
/// the method's index within that trait's `methods` list, and a clone
/// of the contract signature. Breadth-first from `start` so the most
/// specific declaration (the receiver's own contract) wins over an
/// inherited one of the same name. Termination is by visited-set, matching
/// `collect_trait_closure` / `trait_chain_reaches`: a depth counter would
/// abandon a *wide* `extends` closure (more direct parents than
/// `MAX_INHERITANCE_DEPTH`) mid-way and miss a method declared on a
/// late-visited super-trait — a spurious E0030 on a valid call.
///
/// **The visit order is the answer, not a way of computing it.** It is what
/// makes the nearest declaration win, and the returned `method_index` is an
/// index into *that* trait's dispatch row — so resolving `m` against `Base`
/// when `Sub` redeclares it does not merely pick another body, it indexes
/// another row. `axle_sema_kernel::dataflow::propagate` computes the same
/// closure and returns a `HashSet`, which has no order to offer; the walk here
/// is [`walk_ordered`] with [`Order::Breadth`], the entry point that exists
/// because that difference is load-bearing.
/// `test_trait_dispatch_redeclared_method_resolves_against_the_receivers_own_contract`
/// is the guard, and it reads `(Base, 1)` where `(Sub, 0)` is due once the
/// order is gone. `collect_trait_closure` is not the shared answer either: it
/// is LIFO, a different winner in the same diamond.
///
/// The closure is walked whole rather than abandoned at the first match. It is
/// a trait's `extends` graph — units of nodes — and stopping early would mean
/// re-spelling the traversal here to carry the exit, which is the thing this
/// call is here to avoid.
fn resolve_in_trait_closure(
    ctx: &LowerCtx,
    start: TypeId,
    method: &str,
) -> Option<(TypeId, u32, HirTraitMethod)> {
    let order = walk_ordered([start], Order::Breadth, |iface_id| {
        match ctx.program.type_def(iface_id) {
            HirTypeDef::Trait { extends, .. } => extends.clone(),
            _ => Vec::new(),
        }
    });
    order.into_iter().find_map(|iface_id| {
        let HirTypeDef::Trait { methods, .. } = ctx.program.type_def(iface_id) else {
            return None;
        };
        let idx = methods.iter().position(|m| m.name == method)?;
        Some((iface_id, idx as u32, methods[idx].clone()))
    })
}

/// Arity + per-argument assignability check of `user_args` against the
/// trait `contract` (whose `params` carry no implicit `self`).
/// Emits `wrong_argument_count` / `argument_type_mismatch` rather than
/// failing the whole call, so one bad arg surfaces one diagnostic.
///
/// `call_span` is the call site: it is the arity-error fallback when no
/// argument is present (a zero-arg call to a one-param method), so the
/// diagnostic points at the offending call, not the trait declaration in
/// another file.
fn check_contract_args(
    ctx: &mut LowerCtx,
    contract: &HirTraitMethod,
    user_args: &mut [HirExpr],
    call_span: Span,
) {
    let expected = contract.params.len();
    let found = user_args.len();
    if expected != found {
        let span = user_args.first().map(|a| a.span).unwrap_or(call_span);
        ctx.err(SemanticError::wrong_argument_count(expected, found, span));
        return;
    }
    let params: Vec<HirType> = contract.params.iter().map(|p| p.ty.clone()).collect();
    for (arg, pty) in user_args.iter_mut().zip(params.iter()) {
        if !ctx.is_assignable_in(&arg.ty, pty, AssignContext::CallArgument) {
            ctx.err_argument_mismatch(&arg.ty, pty, arg.span);
            continue;
        }
        // Widen a narrower numeric literal/operand to the contract's parameter width (e.g. an
        // `i32` literal `0` into an `i64` slot). Mirrors the regular-call and `new` sites;
        // without it the trait call emits an argument whose type disagrees with the callee
        // signature — invalid IR the stdlib bitcode merge rejects on re-parse.
        struct_value::read_through_address(ctx, arg, pty);
        wrap_implicit_widening(ctx.node_ids(), arg, pty);
        // Materialise the tagged `{ i1, T }` nullable representation when a
        // bare value flows into a `T | null` contract slot — the same wrap
        // the regular-call boundary applies. Without it the parameter
        // receives a raw scalar (a silent miscompile).
        wrap_nullable_param(ctx.node_ids(), arg, pty);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExprKind, HirProgram, HirStmtKind,
        HirType, HirTypeDef, TypeId,
    };

    use crate::tests::analyze_code;

    /// The `TypeId` of the trait named `name`.
    fn trait_id(hir: &HirProgram, name: &str) -> TypeId {
        hir.types
            .iter()
            .find_map(|(id, def)| match def {
                HirTypeDef::Trait { name: n, .. } if n == name => Some(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("trait `{name}` not found"))
    }

    /// The `(trait_id, method_index)` the function ending in `suffix` reaches:
    /// its call goes through the shared dispatcher, whose body holds the one
    /// `TraitMethod` node the resolution produced.
    fn dispatched_slot(hir: &HirProgram, suffix: &str) -> (TypeId, u32) {
        let caller = hir
            .functions
            .iter()
            .find(|f| f.name.ends_with(suffix))
            .unwrap_or_else(|| panic!("function `{suffix}` not found"));
        let dispatchers: HashSet<FunctionId> =
            hir.trait_call_dispatchers.values().copied().collect();
        let dispatcher = calls_in_body(&caller.body)
            .find_map(|c| match &c.target {
                HirCallTarget::Function(fid) if dispatchers.contains(fid) => Some(*fid),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{suffix}` reaches no shared dispatcher"));
        let body = &hir
            .functions
            .get(dispatcher.0 as usize)
            .expect("the dispatcher table names a function")
            .body;
        let slots: Vec<(TypeId, u32)> = calls_in_body(body)
            .filter_map(|c| match &c.target {
                HirCallTarget::TraitMethod {
                    trait_id,
                    method_index,
                } => Some((*trait_id, *method_index)),
                _ => None,
            })
            .collect();
        assert_eq!(slots.len(), 1, "expected one trait dispatch, got {slots:?}");
        slots[0]
    }

    fn calls_in_body(body: &HirBlock) -> impl Iterator<Item = &HirCallExpr> {
        body.stmts.iter().filter_map(|st| match &st.kind {
            HirStmtKind::Return(Some(e)) | HirStmtKind::Expression(e) => match &e.kind {
                HirExprKind::Call(c) => Some(c),
                _ => None,
            },
            _ => None,
        })
    }

    /// A redeclared method resolves against the receiver's **own** contract,
    /// not the supertrait's.
    ///
    /// `resolve_in_trait_closure` is breadth-first *from the receiver's trait*,
    /// so the nearest declaration wins and the emitted
    /// `TraitMethod { trait_id, method_index }` names the trait whose
    /// `trait_dispatch_rows` row actually carries the slot. The two traits give
    /// `m` different indices here (`Base` puts it second, `Sub` first), so a
    /// walk that lost the "start first" ordering — a set-returning reachability
    /// engine has no ordering to lose it from — would emit `(Base, 1)` and
    /// index the wrong dispatch row.
    #[test]
    fn test_trait_dispatch_redeclared_method_resolves_against_the_receivers_own_contract() {
        let src = "trait Base {
    fn a(self) : i32;
    fn m(self) : i32;
}
trait Sub : Base {
    fn m(self) : i32;
}
class C : Sub {
    constructor() {}
    fn a(self) : i32 { return 1; }
    fn m(self) : i32 { return 2; }
}
fn callThroughSub(s : Sub) : i32 { return s.m(); }
";
        let hir = analyze_code(src).expect("redeclaring program compiles");
        assert_eq!(
            dispatched_slot(&hir, "callThroughSub"),
            (trait_id(&hir, "Sub"), 0),
            "the receiver's own contract declares `m` and must own the slot"
        );
    }

    /// A call through a trait **application** is typed from the arguments the
    /// receiver's own type carries: `Source<i32>`'s `pull(self) : T` is an
    /// `i32` at this call site, not the unbound `TypeParam(0)` the contract
    /// declares. Without the binding the return is a type error, so this is the
    /// fact the whole shape rests on.
    #[test]
    fn test_trait_dispatch_binds_the_receiver_arguments_into_the_contract() {
        let src = "trait Source<T> {
    fn pull(self) : T;
}
class Counter : Source<i32> {
    constructor() {}
    fn pull(self) : i32 { return 7; }
}
fn read(source : Source<i32>) : i32 { return source.pull(); }
";
        let hir = analyze_code(src).expect("a call through an applied trait compiles");
        let f = hir
            .functions
            .iter()
            .find(|f| f.name.ends_with("read"))
            .expect("function `read` not found");
        let mut found = Vec::new();
        for st in &f.body.stmts {
            if let HirStmtKind::Return(Some(e)) = &st.kind {
                if let HirExprKind::Call(_) = &e.kind {
                    found.push(e.ty.clone());
                }
            }
        }
        assert_eq!(
            found,
            vec![HirType::I32],
            "the contract's `T` is bound to the receiver's argument"
        );
    }

    /// The counterpart: a method the receiver's contract does **not** declare
    /// resolves through `extends` onto the trait that does, keeping that
    /// trait's index.
    #[test]
    fn test_trait_dispatch_inherited_method_resolves_against_the_declaring_supertrait() {
        let src = "trait Base {
    fn a(self) : i32;
    fn m(self) : i32;
}
trait Sub : Base {
    fn b(self) : i32;
}
class C : Sub {
    constructor() {}
    fn a(self) : i32 { return 1; }
    fn b(self) : i32 { return 2; }
    fn m(self) : i32 { return 3; }
}
fn callThroughSub(s : Sub) : i32 { return s.m(); }
";
        let hir = analyze_code(src).expect("inheriting program compiles");
        assert_eq!(
            dispatched_slot(&hir, "callThroughSub"),
            (trait_id(&hir, "Base"), 1),
            "`m` is declared second on `Base`, and that is the row it indexes"
        );
    }
}
