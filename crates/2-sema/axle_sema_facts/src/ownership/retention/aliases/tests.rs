//! Each answer of the result-alias door, over callees stamped by hand.

use axle_diagnostics::Span;
use axle_hir_core::ids::{BuiltinId, FunctionId, HirNodeId, ImportId, LocalId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};

use super::OwnershipFacts;

/// The class the owned arguments and results point at.
const CLASS: u32 = 1;
/// The position of the owned argument in every call built here.
const OWNED_AT: usize = 1;

fn owned() -> HirType {
    HirType::HeapOwned(Box::new(HirType::User(TypeId::new(CLASS))))
}

fn local(id: u32, ty: HirType) -> HirExpr {
    HirExpr::new(
        HirNodeId::new(id),
        Span::dummy(),
        ty,
        HirExprKind::Local(LocalId::new(id)),
    )
}

/// A call to `target` with a scalar at position 0 and an owned object at
/// [`OWNED_AT`].
fn call(target: HirCallTarget) -> HirCallExpr {
    HirCallExpr {
        target,
        args: vec![local(0, HirType::I64), local(1, owned())],
        callee_span: Span::dummy(),
        effect: Default::default(),
    }
}

/// The facts of a program holding one callee stamped `alias`; `None` leaves it
/// as no stamp reached it.
fn facts_with_callee(alias: Option<ResultAlias>) -> (OwnershipFacts, FunctionId) {
    let mut program = HirProgram::new();
    let mut callee = HirFunction {
        name: "callee".into(),
        return_type: owned(),
        ..Default::default()
    };
    if let Some(alias) = alias {
        callee.set_result_alias(alias);
    }
    let id = program.push_function(callee);
    (OwnershipFacts::build(&program), id)
}

/// The positions of the arguments the result of `call` may name.
fn named(facts: &OwnershipFacts, call: &HirCallExpr, result_ty: &HirType) -> Vec<usize> {
    facts
        .arguments_named_by_result(call, result_ty)
        .into_iter()
        .map(|arg| {
            call.args
                .iter()
                .position(|candidate| std::ptr::eq(candidate, arg))
                .expect("a named argument is one of the call's")
        })
        .collect()
}

/// A callee no stamp reached (synthesised after the stamp) may hand back any
/// argument it was given: the reader would otherwise free one value twice.
#[test]
fn test_result_alias_unread_callee_names_every_argument_holding_a_pointer() {
    let (facts, callee) = facts_with_callee(None);
    let call = call(HirCallTarget::Function(callee));
    assert_eq!(named(&facts, &call, &owned()), vec![OWNED_AT]);
}

#[test]
fn test_result_alias_any_input_names_every_argument_holding_a_pointer() {
    let (facts, callee) = facts_with_callee(Some(ResultAlias::AnyInput));
    let call = call(HirCallTarget::Function(callee));
    assert_eq!(named(&facts, &call, &owned()), vec![OWNED_AT]);
}

/// The control of the two above: a result proven fresh names nothing.
#[test]
fn test_result_alias_no_input_names_no_argument() {
    let (facts, callee) = facts_with_callee(Some(ResultAlias::NoInput));
    let call = call(HirCallTarget::Function(callee));
    assert!(named(&facts, &call, &owned()).is_empty());
}

#[test]
fn test_result_alias_input_names_that_argument_only() {
    let (facts, callee) = facts_with_callee(Some(ResultAlias::Input { index: OWNED_AT }));
    let call = call(HirCallTarget::Function(callee));
    assert_eq!(named(&facts, &call, &owned()), vec![OWNED_AT]);
}

/// A chain of calls each handing back its argument whole names the argument
/// at the chain's root: the binding of `b.setEnv(k, v).setDirectory(d)` is a
/// second name of `b`, not of the inner call, and joins `b`'s release.
#[test]
fn test_result_alias_input_chain_names_the_argument_at_its_root() {
    let (facts, callee) = facts_with_callee(Some(ResultAlias::Input { index: OWNED_AT }));
    let inner = HirExpr::new(
        HirNodeId::new(2),
        Span::dummy(),
        owned(),
        HirExprKind::Call(call(HirCallTarget::Function(callee))),
    );
    let outer = HirCallExpr {
        target: HirCallTarget::Function(callee),
        args: vec![local(3, HirType::I64), inner],
        callee_span: Span::dummy(),
        effect: Default::default(),
    };
    let named = facts.arguments_named_by_result(&outer, &owned());
    let root = LocalId::new(OWNED_AT as u32);
    assert!(
        matches!(named.as_slice(), [arg] if matches!(arg.kind, HirExprKind::Local(id) if id == root)),
        "the chain names its root argument, got {named:?}"
    );
}

/// The control: a chain whose inner call hands back something less than one
/// argument whole stops there, and the inner call is what is named.
#[test]
fn test_result_alias_input_chain_stops_at_a_call_that_is_not_its_argument() {
    let (facts, callee) = facts_with_callee(Some(ResultAlias::Input { index: OWNED_AT }));
    let fresh = HirExpr::new(
        HirNodeId::new(2),
        Span::dummy(),
        owned(),
        HirExprKind::Call(call(HirCallTarget::Constructor(TypeId::new(CLASS)))),
    );
    let outer = HirCallExpr {
        target: HirCallTarget::Function(callee),
        args: vec![local(3, HirType::I64), fresh],
        callee_span: Span::dummy(),
        effect: Default::default(),
    };
    assert_eq!(named(&facts, &outer, &owned()), vec![OWNED_AT]);
}

/// A function value may be any function, so it is read as naming every
/// argument it could.
#[test]
fn test_result_alias_indirect_call_names_every_argument_holding_a_pointer() {
    let (facts, _) = facts_with_callee(None);
    let callee = Box::new(local(2, HirType::I64));
    let call = call(HirCallTarget::Indirect(callee));
    assert_eq!(named(&facts, &call, &owned()), vec![OWNED_AT]);
}

/// A constructor, a builtin and an extern run no body that hands back a view.
#[test]
fn test_result_alias_constructor_builtin_and_extern_name_no_argument() {
    let (facts, _) = facts_with_callee(None);
    for target in [
        HirCallTarget::Constructor(TypeId::new(CLASS)),
        HirCallTarget::Builtin(BuiltinId::new(0)),
        HirCallTarget::Import(ImportId::new(0)),
    ] {
        let call = call(target);
        assert!(named(&facts, &call, &owned()).is_empty());
    }
}

/// A `string` result is the string passes' to decide, whatever the stamp.
#[test]
fn test_result_alias_string_result_is_decided_elsewhere() {
    let (facts, callee) = facts_with_callee(None);
    let call = call(HirCallTarget::Function(callee));
    assert!(named(&facts, &call, &HirType::String).is_empty());
}

#[test]
fn test_result_names_an_argument_reads_only_a_call() {
    let (facts, callee) = facts_with_callee(None);
    let as_value =
        |kind: HirExprKind| HirExpr::new(HirNodeId::new(3), Span::dummy(), owned(), kind);
    let unread_call = as_value(HirExprKind::Call(call(HirCallTarget::Function(callee))));
    assert!(facts.result_names_an_argument(&unread_call));
    assert!(!facts.result_names_an_argument(&local(4, owned())));
}
