//! Stamp `HirFunction::result_alias` — which argument each function's result
//! names, when it is one.
//!
//! A method returning `self` hands the caller its own receiver back under a new
//! name. The caller that binds the result and moves it moves the receiver; the
//! result escaping escapes the receiver. Without the verdict the caller reads
//! such a result as storage nobody it knows owns, and frees the receiver at its
//! scope exit after the callee it was moved to freed it too.
//!
//! The walk states each function's return sources; the ownership kernel solves
//! them over the call graph ([`ResultAliasTable`]). A function whose result the
//! caller provably owns alone, or that carries no storage an argument could
//! own, answers [`ResultAlias::NoInput`] from the returns-fresh verdict the
//! release side already reads, so the two cannot disagree on a fresh result.
//!
//! A native's body is compiled elsewhere, so its verdict is what the build
//! that compiled it exported: [`ResultAlias::Input`] for a stdlib body that
//! build solved as handing an argument back whole
//! (`HirProgram::stdlib_returned_arguments` — `return self`),
//! [`ResultAlias::AnyInput`] for one the build that compiled it flagged as
//! handing back a field of its receiver (`HirProgram::stdlib_opaque_returns`),
//! [`ResultAlias::NoInput`] for any other, whose result the stdlib contract
//! makes fresh. Left `Unread`, a reader would take every native as naming its
//! arguments, and withhold the release of every handle and object a native
//! mints.
//!
//! Its own pre-check row, right after `retention` (whose constructor verdicts
//! the returns-fresh proof reads) and before any inliner rewrites a body, so
//! every reader reads one verdict taken over the body as the author wrote it.
//!
//! Entry: the lowered program, receiver retention stamped. Exit: every function
//! with a body and every native carries its verdict, [`ResultAlias::AnyInput`]
//! where the solve cannot narrow it; a machine, a carried template and
//! an unreached body keep [`ResultAlias::Unread`], which a reader takes as
//! [`ResultAlias::AnyInput`].

use std::collections::BTreeMap;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::ResultAlias;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{DeclaredNativeResult, HirFunction, HirProgram};
use axle_hir::query::CallResult;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_ownership::decide::{ResultAliasTable, ReturnShape, ReturnSource};

use crate::hir_analyses::memory::launch_result::{result_may_borrow_arguments, ResultOwner};
use crate::hir_passes::drop_insertion::ProgramCallees;

/// Stamp every function's result alias.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    let callees = ProgramCallees::solved_returns(program, &facts);
    let shapes: BTreeMap<FunctionId, ReturnShape<FunctionId>> = program
        .functions
        .iter()
        .filter(|f| f.is_rewritable_body() || f.is_native)
        .map(|f| {
            let shape = match f.is_native {
                true => native_shape(program, f),
                false => return_shape(
                    f,
                    &facts,
                    ResultOwner::consumer_when(callees.function_hands_over(f.id)),
                ),
            };
            (f.id, shape)
        })
        .collect();
    let table = ResultAliasTable::solve(&shapes);
    for f in program.functions.iter_mut() {
        let verdict = table.get(&f.id);
        note_unproven(f, verdict);
        f.set_result_alias(verdict);
    }
}

/// File that the callers of `f` may not take its result for their own.
///
/// Only for a body this build walks: a native's verdict was concluded, and
/// filed, by the build that compiled it.
fn note_unproven(f: &HirFunction, verdict: ResultAlias) {
    if verdict != ResultAlias::AnyInput || !f.is_rewritable_body() {
        return;
    }
    record(|| Decision {
        pass: "result_alias",
        function: Some(f.id),
        node: None,
        subject: Subject::InputFlow,
        outcome: Outcome::Declined(Blocker::ResultMayNameAnInput),
        detail: format!("what `{}` returns may be part of an argument", f.name),
    });
}

/// What a native states to the solve, from the stdlib's export: a result that
/// is one of its arguments whole (a body the stdlib build solved as
/// `return self`) is that input; a result the build
/// flagged as a field of its receiver is a path the walk can say nothing
/// about; any other is fresh, the contract `ResultSources` and the string
/// passes read too.
fn native_shape(program: &HirProgram, native: &HirFunction) -> ReturnShape<FunctionId> {
    match program.declared_native_result(native.id) {
        DeclaredNativeResult::Argument(index) => {
            ReturnShape::Paths(vec![ReturnSource::Input { index }])
        }
        DeclaredNativeResult::ReceiverField => ReturnShape::Paths(vec![ReturnSource::Unread]),
        DeclaredNativeResult::Minted => ReturnShape::Owned,
    }
}

/// What `f` states to the solve: owned when its result names nothing an
/// argument owns, else one source per return path.
fn return_shape(
    f: &HirFunction,
    facts: &OwnershipFacts,
    owner: ResultOwner,
) -> ReturnShape<FunctionId> {
    if !result_may_borrow_arguments(&f.return_type, owner) {
        return ReturnShape::Owned;
    }
    let mut paths = Vec::new();
    f.for_each_return_value(|value| paths.push(return_source(f, facts, value)));
    ReturnShape::Paths(paths)
}

/// The source one returned value names.
fn return_source(
    f: &HirFunction,
    facts: &OwnershipFacts,
    value: &HirExpr,
) -> ReturnSource<FunctionId> {
    if let Some(index) = input_position(f, value) {
        return ReturnSource::Input { index };
    }
    let Some(CallResult { call, .. }) = value.produced_by_call() else {
        return ReturnSource::Unread;
    };
    let Some(callee) = facts.resolve(&call.target) else {
        return ReturnSource::Unread;
    };
    ReturnSource::Forwarded {
        callee,
        inputs: call.args.iter().map(|arg| input_position(f, arg)).collect(),
    }
}

/// The position of the borrowed input `expr` names whole: the receiver, or a
/// parameter the caller still owns. An `own` parameter is the callee's, so
/// handing it back hands over storage the caller already gave up — the
/// returns-fresh verdict's case, not an alias.
fn input_position(f: &HirFunction, expr: &HirExpr) -> Option<usize> {
    let param = match &expr.peel_transparent().kind {
        HirExprKind::Param(id) => *id,
        HirExprKind::SelfExpr => f.receiver_param()?,
        _ => return None,
    };
    let index = f.params.iter().position(|p| p.id == param)?;
    let borrowed = !f.params[index].ownership.retains_argument();
    borrowed.then_some(index)
}

#[cfg(test)]
mod tests {
    use axle_hir_core::verdict::ResultAlias;

    use crate::tests::analyze_code;

    use super::*;

    fn alias_of(program: &HirProgram, name: &str) -> ResultAlias {
        program
            .functions
            .iter()
            .find(|f| f.name.rsplit(|c: char| !c.is_alphanumeric()).next() == Some(name))
            .expect("the fixture declares the function")
            .result_alias
    }

    const SOURCE: &str = "\
class Node {
    pub n : i64;
    Node(n : i64) { self.n = n; }
    pub fn me(self) : Node { var k : i64 = 0; while (k < self.n) { k = k + 1; } return self; }
    pub fn again(self) : Node { var k : i64 = 0; while (k < self.n) { k = k + 1; } return self.me(); }
}
fn fresh(n : i64) : Node { return new Node(n); }
fn either(a : Node, b : Node, c : bool) : Node {
    var k : i64 = 0;
    while (k < 3) { k = k + 1; }
    if (c) { return a.me(); }
    return b.me();
}
fn main() : i32 {
    let a = new Node(1);
    let b = new Node(2);
    let x = a.me();
    let y = a.again();
    let z = fresh(3);
    let w = either(a, b, true);
    return (x.n + y.n + z.n + w.n) as i32;
}
";

    #[test]
    fn test_result_alias_returned_receiver_names_input_zero() {
        let program = analyze_code(SOURCE).expect("the fixture compiles");
        assert_eq!(alias_of(&program, "me"), ResultAlias::Input { index: 0 });
        assert_eq!(alias_of(&program, "again"), ResultAlias::Input { index: 0 });
    }

    #[test]
    fn test_result_alias_fresh_result_names_no_input() {
        let program = analyze_code(SOURCE).expect("the fixture compiles");
        assert_eq!(alias_of(&program, "fresh"), ResultAlias::NoInput);
    }

    #[test]
    fn test_result_alias_two_arguments_on_two_paths_any_input() {
        let program = analyze_code(SOURCE).expect("the fixture compiles");
        assert_eq!(alias_of(&program, "either"), ResultAlias::AnyInput);
    }

    /// A method's receiver is its argument at this position.
    const RECEIVER: usize = 0;

    /// The verdict `run` leaves on a native returning an owned object, after
    /// `declare` states what the stdlib says of its result.
    fn native_verdict(declare: impl FnOnce(&mut HirProgram, FunctionId)) -> ResultAlias {
        use axle_hir_core::ids::TypeId;
        use axle_hir_core::ty::HirType;

        let mut program = HirProgram::new();
        let native = program.push_function(HirFunction {
            name: "native".into(),
            return_type: HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1)))),
            is_native: true,
            ..Default::default()
        });
        declare(&mut program, native);
        run(&mut program);
        program.functions[native.index()].result_alias
    }

    /// A native the stdlib declares as handing back a field of its receiver
    /// may name its arguments: read as naming none, the caller would release
    /// the field the object still owns.
    #[test]
    fn test_result_alias_native_declared_borrowed_any_input() {
        let verdict = native_verdict(|program, native| {
            program.stdlib_opaque_returns.insert(native);
        });
        assert_eq!(verdict, ResultAlias::AnyInput);
    }

    /// A bodiless stdlib method whose body the stdlib build solved as
    /// `return self` names that receiver, as a visible `return self` does:
    /// read as fresh, the binding of its result is a second owner and the
    /// receiver is released twice.
    #[test]
    fn test_result_alias_native_exported_returning_its_receiver_names_input_zero() {
        let verdict = native_verdict(|program, native| {
            program.stdlib_returned_arguments.insert(native, RECEIVER);
        });
        assert_eq!(verdict, ResultAlias::Input { index: RECEIVER });
    }

    /// The control: any other native result is fresh by the stdlib contract,
    /// so the handle or object it mints is its caller's to release.
    #[test]
    fn test_result_alias_native_undeclared_no_input() {
        assert_eq!(native_verdict(|_, _| {}), ResultAlias::NoInput);
    }
}
