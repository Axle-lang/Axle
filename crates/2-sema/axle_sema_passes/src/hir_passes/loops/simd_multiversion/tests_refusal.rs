//! The clause a function breaks that keeps it from a copy, asked of the
//! candidate itself, and the words each clause is described in.

use axle_common::limits;
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::program::{HirFunction, HirProgram};

use super::copyable::{Candidate, Uncopyable};
use super::tests::{analysed, function, RISKY, WIDE};

/// The first clause a function breaks, asked of the candidate itself.
fn refusal_of(program: &HirProgram, f: &HirFunction) -> Option<Uncopyable> {
    Candidate { program, f }.refusal()
}

#[test]
fn test_candidate_refusal_a_plain_wide_function_has_none() {
    let program = analysed(WIDE);
    let scale = function(&program, "scale").expect("the fixture defines it");
    assert_eq!(refusal_of(&program, scale), None);
}

#[test]
fn test_candidate_refusal_a_throwing_body_names_may_throw() {
    let src = RISKY;
    let program = analysed(src);
    let risky = function(&program, "risky").expect("the fixture defines it");
    assert_eq!(refusal_of(&program, risky), Some(Uncopyable::MayThrow));
}

#[test]
fn test_candidate_refusal_a_constructor_names_its_lifecycle() {
    let src = "
class Table {
    values : f32[];

    constructor(n : i32) {
        self.values = new f32[n];
    }
}

fn main() : i32 {
    let t : Table = new Table(16);
    return 0;
}
";
    let program = analysed(src);
    let constructor = program
        .functions
        .iter()
        .find(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }) && f.name.contains("Table"))
        .expect("the fixture declares a constructor");
    assert_eq!(
        refusal_of(&program, constructor),
        Some(Uncopyable::Lifecycle)
    );
}

#[test]
fn test_candidate_refusal_an_owned_parameter_is_named() {
    let src = "
fn consume(own x : i32[3]) : i32 { return x[0]; }

fn main() : i32 {
    let a : i32[3] = [1, 2, 3];
    return consume(a) - 1;
}
";
    let program = analysed(src);
    let consume = function(&program, "consume").expect("the fixture defines it");
    assert_eq!(
        refusal_of(&program, consume),
        Some(Uncopyable::OwnedParameter)
    );
}

/// A scalar function of exactly `statements` statements: the declaration and
/// the return are two, each step one.
fn scalar_source(statements: usize) -> String {
    let steps: String = (0..statements - 2)
        .map(|i| format!("    t = t + {i}.0;\n"))
        .collect();
    format!(
        "
fn big(k : f32) : f32 {{
    var t : f32 = k;
{steps}    return t;
}}

fn main() : i32 {{
    if (big(1.0) == 0.0) {{ return 1; }}
    return 0;
}}
"
    )
}

/// The size cap is inclusive: a body of exactly the cap can be copied, and one
/// statement more cannot. The clause is asked last, so a body that breaks no
/// other clause is refused by it alone.
#[test]
fn test_candidate_refusal_size_cap_is_inclusive() {
    let cap = limits::SIMD_MULTIVERSION_MAX_STMTS;

    let at_cap = analysed(&scalar_source(cap));
    let big = function(&at_cap, "big").expect("the fixture defines it");
    assert_eq!(big.body.stmt_count(), cap, "the fixture sits on the cap");
    assert_eq!(refusal_of(&at_cap, big), None);

    let over = analysed(&scalar_source(cap + 1));
    let big = function(&over, "big").expect("the fixture defines it");
    assert_eq!(big.body.stmt_count(), cap + 1, "one past the cap");
    assert_eq!(refusal_of(&over, big), Some(Uncopyable::TooLarge));
}

/// Every refusal has a sentence the journal can print, and no two clauses share
/// one: the line names the premise to change, so two clauses reading alike
/// would send the reader to the wrong one.
#[test]
fn test_uncopyable_describe_is_distinct_per_clause() {
    let clauses = [
        Uncopyable::Lifecycle,
        Uncopyable::ReceiverNotFirst,
        Uncopyable::Native,
        Uncopyable::CExport,
        Uncopyable::Async,
        Uncopyable::Closure,
        Uncopyable::TemplateBody,
        Uncopyable::CarriedBody,
        Uncopyable::ArenaFrame,
        Uncopyable::MayThrow,
        Uncopyable::OwnedParameter,
        Uncopyable::AddressedParameter,
        Uncopyable::ResultNeedsRelease,
        Uncopyable::TooLarge,
    ];
    let mut seen = std::collections::HashSet::new();
    for clause in clauses {
        let text = clause.describe();
        assert!(!text.is_empty(), "{clause:?}");
        assert!(seen.insert(text), "{clause:?} repeats a sentence: {text}");
    }
}
