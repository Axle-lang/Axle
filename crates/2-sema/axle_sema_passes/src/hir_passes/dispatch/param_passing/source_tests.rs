//! `param_passing`: which parameters cross the call boundary by address, and
//! the place each such call lends.
//!
//! Every fixture is real source through the whole front end, so what is read
//! is what the pass leaves after lowering, not a hand-built shape; the programs
//! that run them, and fail without the pass, are
//! `tests/samples/compile_pass/structs/mut_param_*.axle`.

use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::error::ErrorCode;
use crate::tests::{analyze_code, analyze_code_uninlined, user_fn};

/// The arguments of every call in `function`'s body that names the free function
/// `callee`, one list per call.
fn arguments_of_calls(program: &HirProgram, function: &str, callee: &str) -> Vec<Vec<HirExpr>> {
    struct Calls {
        wanted: axle_hir_core::ids::FunctionId,
        found: Vec<Vec<HirExpr>>,
    }
    impl HirVisit for Calls {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                if matches!(call.target, HirCallTarget::Function(id) if id == self.wanted) {
                    self.found.push(call.args.clone());
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut calls = Calls {
        wanted: user_fn(program, callee).id,
        found: Vec::new(),
    };
    calls.visit_block(&user_fn(program, function).body);
    calls.found
}

fn passing_of(program: &HirProgram, function: &str) -> Vec<ParamPassing> {
    user_fn(program, function)
        .params
        .iter()
        .map(|p| p.passing)
        .collect()
}

const SHIFT: &str = "\
struct P { x : i32; }
fn bump(mut p : P) : void { p.x = p.x + 1; }
fn main() : i32 {
    var a = P { x : 1 };
    bump(mut a);
    return a.x;
}
";

#[test]
fn test_param_passing_mut_struct_is_by_address_and_the_call_lends_its_place() {
    let program = analyze_code_uninlined(SHIFT);
    assert_eq!(passing_of(&program, "bump"), [ParamPassing::ByAddress]);

    let calls = arguments_of_calls(&program, "main", "bump");
    let [args] = calls.as_slice() else {
        panic!("exactly one call to `bump`, got {}", calls.len());
    };
    let HirExprKind::AddrOf(place) = &args[0].kind else {
        panic!("the argument is lent as `&a`, got {:?}", args[0].kind);
    };
    assert!(
        matches!(place.kind, HirExprKind::Local(_)),
        "the lent place is the caller's binding itself, not a copy of it"
    );
    assert!(
        matches!(&args[0].ty, HirType::HeapOwned(inner) if **inner == place.ty),
        "the lent argument is typed as the pointer the parameter slot is"
    );
}

#[test]
fn test_param_passing_other_prefixes_and_kinds_stay_by_value() {
    let program = analyze_code_uninlined(
        "\
struct P { x : i32; }
enum E { A, B }
fn plain(p : P) : i32 { return p.x; }
fn own_it(own p : P) : i32 { return p.x; }
fn scalar(n : i32) : i32 { return n + 1; }
fn variant(e : E) : bool { return e == E::B; }
fn main() : i32 { return 0; }
",
    );
    for function in ["plain", "own_it", "scalar", "variant"] {
        assert_eq!(
            passing_of(&program, function),
            [ParamPassing::ByValue],
            "`{function}` takes its argument as a value"
        );
    }
}

/// A constructor and a spawned task have no caller storage to hand a `mut`
/// struct parameter: each is refused, because writing a copy would leave the
/// caller's value as it was.
#[test]
fn test_param_passing_launch_target_and_constructor_refuse_a_mut_struct() {
    let errors = analyze_code(
        "struct P { x : i32; }
class Holder {
    pub n : i32;
    constructor(mut p : P) { p.x = 1; self.n = p.x; }
}
fn task(mut p : P) : i32 { p.x = p.x + 1; return p.x; }
fn main() : i32 {
    var a = P { x : 1 };
    let t = spawn task(mut a);
    let h = new Holder(mut a);
    return await t;
}
",
    )
    .expect_err("a `mut` struct parameter with no caller storage is refused");

    let refused: Vec<&str> = errors
        .iter()
        .filter(|e| e.code == ErrorCode::E0793)
        .map(|e| e.message.as_str())
        .collect();
    assert_eq!(refused.len(), 2, "{errors:?}");
    assert!(refused.iter().any(|m| m.contains("constructor")));
    assert!(refused.iter().any(|m| m.contains("cannot be spawned")));
}

#[test]
fn test_param_passing_trait_contract_and_its_body_agree_and_a_trait_call_lends() {
    let program = analyze_code_uninlined(
        "\
struct P { x : i32; }
trait Shifter { fn shift(self, mut p : P) : void; }
class Adder : Shifter {
    pub step : i32;
    constructor(step : i32) { self.step = step; }
    fn shift(self, mut p : P) : void { p.x = p.x + self.step; }
}
fn run(s : Shifter, mut p : P) : void { s.shift(p); }
fn main() : i32 { return 0; }
",
    );
    let contract = program
        .types
        .iter()
        .find_map(|(_, def)| match def {
            axle_hir::program::HirTypeDef::Trait { name, methods, .. } if name == "Shifter" => {
                Some(methods)
            }
            _ => None,
        })
        .expect("the trait is registered");
    assert_eq!(contract[0].params[0].passing, ParamPassing::ByAddress);
    let body = program
        .iter_user_functions()
        .find(|f| f.name == "Adder.shift")
        .expect("the class method is registered");
    assert_eq!(
        body.params[1].passing,
        ParamPassing::ByAddress,
        "the body binds its parameter the way the contract's call passes it"
    );
}

#[test]
fn test_param_passing_second_run_leaves_the_program_as_it_is() {
    let mut program = analyze_code_uninlined(SHIFT);
    let before = arguments_of_calls(&program, "main", "bump");
    crate::hir_passes::param_passing::run(&mut program);
    let after = arguments_of_calls(&program, "main", "bump");
    assert_eq!(
        format!("{before:?}"),
        format!("{after:?}"),
        "an argument already lent is not wrapped again"
    );
}
