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
//! Its own pre-check row, right after `retention` (whose constructor verdicts
//! the returns-fresh proof reads) and before any inliner rewrites a body, so
//! every reader reads one verdict taken over the body as the author wrote it.
//!
//! Entry: the lowered program, receiver retention stamped. Exit: every function
//! with a body carries its verdict, [`ResultAlias::AnyInput`] where the solve
//! cannot narrow it; a native keeps [`ResultAlias::Unread`].

use std::collections::BTreeMap;

use axle_hir::{FunctionId, HirExpr, HirExprKind, HirFunction, HirProgram};
use axle_hir_facts::ownership::retention::OwnershipFacts;

use axle_sema_kernel::ownership::decide::{ResultAliasTable, ReturnShape, ReturnSource};

use crate::hir_analyses::memory::launch_result::result_may_borrow_arguments;
use crate::hir_passes::memory::drop_insertion::program::callee_returns::ProgramCallees;

/// Stamp every function's result alias.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    let callees = ProgramCallees::of(program, &facts);
    let shapes: BTreeMap<FunctionId, ReturnShape<FunctionId>> = program
        .functions
        .iter()
        .filter(|f| f.is_rewritable_body())
        .map(|f| {
            let hands_over = callees.function_hands_over(f.id);
            (f.id, return_shape(f, &facts, hands_over))
        })
        .collect();
    let table = ResultAliasTable::solve(&shapes);
    for f in program.functions.iter_mut() {
        let verdict = table.get(&f.id);
        f.set_result_alias(verdict);
    }
}

/// What `f` states to the solve: owned when its result names nothing an
/// argument owns, else one source per return path.
fn return_shape(
    f: &HirFunction,
    facts: &OwnershipFacts,
    hands_over: bool,
) -> ReturnShape<FunctionId> {
    if !result_may_borrow_arguments(&f.return_type, hands_over) {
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
    let HirExprKind::Call(call) = &value.peel_transparent().kind else {
        return ReturnSource::Unread;
    };
    let Some(callee) = facts.resolve(&call.target) else {
        return ReturnSource::Unread;
    };
    ReturnSource::Forwarded {
        callee: FunctionId::new(callee),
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
    use crate::tests::analyze_code;

    use axle_sema_kernel::ownership::decide::ResultAlias;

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
    constructor(n : i64) { self.n = n; }
    pub fn me(self) : Node { let mut k : i64 = 0; while (k < self.n) { k = k + 1; } return self; }
    pub fn again(self) : Node { let mut k : i64 = 0; while (k < self.n) { k = k + 1; } return self.me(); }
}
fn fresh(n : i64) : Node { return new Node(n); }
fn either(a : Node, b : Node, c : bool) : Node {
    let mut k : i64 = 0;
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
}
