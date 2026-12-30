//! `param_passing`: which parameters cross the call boundary by address, and
//! the place each such call lends.
//!
//! Every fixture is real source through the whole front end, so what is read
//! is what the pass leaves after lowering, not a hand-built shape; the programs
//! that run them, and fail without the pass, are
//! `tests/samples/compile_pass/structs/mut_param_*.axle`.

use axle_hir_core::stamp::Reason;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ParamPassing;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_sema_decisions::{recorder, Blocker, Outcome, Subject};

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

/// Every value a name holds in place is lent, from whatever place the caller names: a
/// binding, a field, a slot, a row, an element of a tuple.
#[test]
fn test_param_passing_mut_tuple_and_fixed_array_are_lent_from_any_place() {
    let program = analyze_code_uninlined(
        "\
struct Row { xs : i32[3]; pair : (i32, i32); }
fn set(mut a : i32[3]) : void { a[0] = 9; }
fn both(mut p : (i32, i32)) : void { p = (9, 9); }
fn relay(mut a : i32[3]) : void { set(mut a); }
fn main() : i32 {
    var row = Row { xs: [1, 2, 3], pair: (1, 1) };
    var rows = [[1, 2, 3], [4, 5, 6]];
    var mixed = ([1, 2, 3], 4);
    set(mut row.xs);
    set(mut rows[1]);
    set(mut mixed.0);
    both(mut row.pair);
    return 0;
}
",
    );
    for function in ["set", "both", "relay"] {
        assert_eq!(passing_of(&program, function), [ParamPassing::ByAddress]);
    }

    let lent = [("main", "set", 3), ("main", "both", 1), ("relay", "set", 1)];
    for (caller, callee, calls) in lent {
        let found = arguments_of_calls(&program, caller, callee);
        assert_eq!(found.len(), calls, "`{callee}` in `{caller}`");
        for argument in found.iter().flatten() {
            assert!(
                matches!(argument.kind, HirExprKind::AddrOf(_)),
                "`{caller}` hands `{callee}` a place: {argument:?}"
            );
        }
    }
}

/// A `T[N]` crosses as a pointer whatever the convention, so a constructor and an
/// `extern "C"` function write the caller's array where a tuple would be a copy.
#[test]
fn test_param_passing_a_constructor_takes_the_callers_fixed_array() {
    let program = analyze_code_uninlined(
        "\
class Holder {
    pub n : i32;
    Holder(mut a : i32[3]) { a[0] = 9; self.n = a[1]; }
}
fn main() : i32 {
    var a = [1, 2, 3];
    let h = new Holder(mut a);
    return h.n + a[0];
}
",
    );
    let constructor = program
        .iter_user_functions()
        .find(|f| f.name == "Holder::__ctor")
        .expect("the constructor is registered");
    assert_eq!(constructor.params[1].passing, ParamPassing::ByAddress);
}

/// Each of these would write a copy, with nothing said.
#[test]
fn test_param_passing_a_mut_value_with_no_caller_storage_is_refused() {
    let refused = [
        "class H { pub n : i32; H(mut p : (i32, i32)) { p = (9, 9); self.n = 1; } }
fn main() : i32 { var p = (1, 1); let h = new H(mut p); return h.n; }",
        "fn task(mut p : (i32, i32)) : i32 { p = (9, 9); return 1; }
fn main() : i32 { var p = (1, 1); let t = spawn task(mut p); return await t; }",
        "fn task(mut a : i32[3]) : i32 { a[0] = 9; return 1; }
fn main() : i32 { var a = [1, 2, 3]; let t = spawn task(mut a); return await t; }",
    ];
    for source in refused {
        let errors = analyze_code(source).expect_err("the write would be lost");
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(errors[0].code, ErrorCode::E0793, "{source}");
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
    Holder(mut p : P) { p.x = 1; self.n = p.x; }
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
    Adder(step : i32) { self.step = step; }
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

/// A struct wide enough that its by-value form is spread over scalar arguments.
const HIT: &str = "\
struct Hit {
    t : f32 = 0.0; a : i32 = 0; b : i32 = 0; c : i32 = 0; d : i32 = 0;
    nx : f32 = 0.0; ny : f32 = 0.0; nz : f32 = 0.0;
}
";

#[test]
fn test_param_passing_wide_struct_only_read_takes_a_read_only_address_and_the_call_lends_nothing() {
    let program = analyze_code_uninlined(&format!(
        "{HIT}
@inline(never)
fn shade(h : Hit, s : f32) : f32 {{ return h.t * s + h.nx; }}
fn main() : i32 {{
    let hit = Hit {{ t : 1.0 }};
    return shade(hit, 0.5) as i32;
}}
"
    ));
    assert_eq!(
        passing_of(&program, "shade"),
        [ParamPassing::ByReadOnlyAddress, ParamPassing::ByValue],
        "the struct is read through its address, the scalar stays a value"
    );

    let calls = arguments_of_calls(&program, "main", "shade");
    let [args] = calls.as_slice() else {
        panic!("exactly one call to `shade`, got {}", calls.len());
    };
    assert!(
        !matches!(args[0].kind, HirExprKind::AddrOf(_)),
        "the copy is codegen's to make, so the HIR argument is not lent: {:?}",
        args[0].kind
    );
}

#[test]
fn test_param_passing_wide_struct_keeps_its_convention_where_a_caller_may_not_know_the_stamp() {
    let program = analyze_code_uninlined(&format!(
        "{HIT}
trait Scorer {{ fn score(self, h : Hit) : f32; }}
class Flat : Scorer {{
    pub k : f32;
    Flat(k : f32) {{ self.k = k; }}
    fn score(self, h : Hit) : f32 {{ return h.t * self.k; }}
}}
fn read_a(h : Hit) : i32 {{ return h.a; }}
fn apply(f : (Hit) => i32, h : Hit) : i32 {{ return f(h); }}
fn main() : i32 {{
    let hit = Hit {{ a : 4 }};
    return apply(read_a, hit);
}}
"
    ));
    let contract = program
        .types
        .iter()
        .find_map(|(_, def)| match def {
            axle_hir::program::HirTypeDef::Trait { name, methods, .. } if name == "Scorer" => {
                Some(methods)
            }
            _ => None,
        })
        .expect("the trait is registered");
    assert_eq!(contract[0].params[0].passing, ParamPassing::ByValue);
    let body = program
        .iter_user_functions()
        .find(|f| f.name == "Flat.score")
        .expect("the class method is registered");
    assert_eq!(
        body.params[1].passing,
        ParamPassing::ByValue,
        "the body binds its parameter the way the trait call passes it"
    );
    assert_eq!(
        passing_of(&program, "read_a"),
        [ParamPassing::ByValue],
        "a function value's callers know a signature of types only"
    );
}

#[test]
fn test_param_passing_wide_struct_of_a_recursive_function_is_lent_only_by_the_mutual_pair() {
    let program = analyze_code_uninlined(&format!(
        "{HIT}
fn down(h : Hit, n : i32) : i32 {{
    if (n == 0) {{ return h.a; }}
    return down(h, n - 1);
}}
fn ping(h : Hit, n : i32) : i32 {{
    if (n == 0) {{ return h.a; }}
    return pong(h, n - 1);
}}
fn pong(h : Hit, n : i32) : i32 {{
    if (n == 0) {{ return h.b; }}
    return ping(h, n - 1);
}}
fn main() : i32 {{ return down(Hit {{ a : 1 }}, 3) + ping(Hit {{ a : 1 }}, 3); }}
"
    ));
    assert_eq!(
        passing_of(&program, "down"),
        [ParamPassing::ByValue, ParamPassing::ByValue],
        "a function that calls itself keeps the shape its tail-call rewrite needs"
    );
    for pair in ["ping", "pong"] {
        assert_eq!(
            passing_of(&program, pair)[0],
            ParamPassing::ByReadOnlyAddress,
            "`{pair}` is reached by direct calls only"
        );
    }
}

#[test]
fn test_param_passing_journal_files_each_struct_parameter_with_its_reason() {
    let log = recorder().expect("a fresh thread is not recording");
    let _program = analyze_code_uninlined(&format!(
        "{HIT}
struct P {{ x : i32; }}
fn shade(h : Hit) : f32 {{ return h.t; }}
fn narrow(p : P) : i32 {{ return p.x; }}
fn main() : i32 {{ return shade(Hit {{}}) as i32 + narrow(P {{ x : 1 }}); }}
"
    ));
    let lines: Vec<(Outcome, String)> = log
        .take()
        .into_iter()
        .filter(|d| d.pass == "param_passing" && d.subject == Subject::ParameterAbi)
        .map(|d| (d.outcome, d.detail))
        .collect();
    let line_for = |parameter: &str| {
        lines
            .iter()
            .find(|(_, detail)| detail.contains(parameter))
            .unwrap_or_else(|| panic!("no line for {parameter}: {lines:?}"))
    };
    assert_eq!(
        line_for("`shade` parameter `h`").0,
        Outcome::Applied(Reason::NoWriteThroughAndNoEscape)
    );
    assert_eq!(
        line_for("`narrow` parameter `p`").0,
        Outcome::Declined(Blocker::StructFitsInArgumentRegisters)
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

/// A class that omits a trait method receives the trait's default body, and a
/// trait-typed call reaches that body with the contract's convention. The body
/// is therefore one a slot can select, even though no impl block names it: it
/// must not be lent a read-only address its caller never hands it.
#[test]
fn test_param_passing_trait_default_body_keeps_the_contracts_convention() {
    let program = analyze_code_uninlined(&format!(
        "{HIT}
trait Scorer {{ fn score(self, h : Hit) : f32 {{ return h.t; }} }}
class Flat : Scorer {{
    pub k : f32;
    Flat(k : f32) {{ self.k = k; }}
}}
fn use_scorer(s : Scorer, h : Hit) : f32 {{ return s.score(h); }}
fn main() : i32 {{
    let scorer : Flat = new Flat(1.0);
    let hit = Hit {{ t : 2.0 }};
    return use_scorer(scorer, hit) as i32;
}}
"
    ));
    let row = program
        .trait_default_impls
        .iter()
        .find(|row| row.method_name == "score")
        .expect("the default body is grafted for the class that omits it");
    let body = program
        .iter_user_functions()
        .find(|f| f.id == row.function)
        .expect("the grafted body is a function");
    assert!(
        body.params
            .iter()
            .all(|p| p.passing != ParamPassing::ByReadOnlyAddress),
        "a trait call hands the contract's convention: {:?}",
        body.params.iter().map(|p| p.passing).collect::<Vec<_>>()
    );
}
