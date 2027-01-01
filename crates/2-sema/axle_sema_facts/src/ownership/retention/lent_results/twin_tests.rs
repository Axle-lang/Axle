//! Twins over what a function lends of its inputs, followed through a callee
//! that hands its argument back or builds a new value, and over the own
//! parameters a function surrenders, which count only when named once.

use super::*;

use crate::ownership::locals::sole_use_params::SoleUseParams;
use crate::test_support::analyze_code;

/// A class with an object field, and the functions the twins call.
const CARD: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Spare { pub card : Card; Spare() { self.card = new Card(1); } }
";

/// The inputs whose objects the result of `f` is, in the order of `f`'s parameters.
fn lent_inputs(functions: &str) -> Vec<usize> {
    let program = analyze_code(&format!("{CARD}{functions}")).expect("the fixture compiles");
    let facts = OwnershipFacts::build(&program);
    let results = LentResults::of_program(&program, &facts);
    let f = program
        .functions
        .iter()
        .find(|function| function.name == "f")
        .expect("the fixture declares `f`");
    (0..f.params.len())
        .filter(|&position| {
            let input = Input {
                function: f.id,
                position,
            };
            results.lent.contains(&Lent {
                input,
                part: LentPart::Object,
            })
        })
        .collect()
}

/// Whether the function `f` surrenders its own parameter `0`, counted once.
fn surrenders_first_param(functions: &str) -> bool {
    let program = analyze_code(&format!("{CARD}{functions}")).expect("the fixture compiles");
    let f = program
        .functions
        .iter()
        .find(|function| function.name == "f")
        .expect("the fixture declares `f`");
    SoleUseParams::owned(f).ids().contains(&ParamId::new(0))
}

#[test]
fn test_lent_results_a_field_of_the_input_is_lent_by_that_input() {
    assert_eq!(
        lent_inputs("fn f(s : Spare) : Card { return s.card; }"),
        [0]
    );
}

#[test]
fn test_lent_results_a_new_object_is_lent_by_no_input() {
    assert!(lent_inputs("fn f(s : Spare) : Card { return new Card(2); }").is_empty());
}

#[test]
fn test_lent_results_a_field_of_the_second_input_is_lent_by_the_second() {
    assert_eq!(
        lent_inputs("fn f(s : Spare, t : Spare) : Card { return t.card; }"),
        [1]
    );
}

#[test]
fn test_lent_results_a_field_of_the_first_input_is_not_lent_by_the_second() {
    assert_eq!(
        lent_inputs("fn f(s : Spare, t : Spare) : Card { return s.card; }"),
        [0]
    );
}

#[test]
fn test_lent_results_a_callee_that_hands_its_input_back_lends_it_through() {
    let source = "fn held(s : Spare) : Card { return s.card; }
fn f(s : Spare) : Card { return held(s); }";
    assert_eq!(lent_inputs(source), [0]);
}

#[test]
fn test_lent_results_a_callee_that_builds_a_new_value_lends_nothing_through() {
    let source = "fn made(s : Spare) : Card { return new Card(1); }
fn f(s : Spare) : Card { return made(s); }";
    assert!(lent_inputs(source).is_empty());
}

#[test]
fn test_sole_use_params_an_own_parameter_read_once_is_surrendered() {
    assert!(surrenders_first_param(
        "fn f(own s : Spare) : Card { return s.card; }"
    ));
}

/// The compiler rebinds an `own` parameter to a local before the body runs, so the body names
/// the parameter once and its reads go through that local: two reads still count as one mention.
#[test]
fn test_sole_use_params_an_own_parameter_read_twice_is_surrendered_through_its_rebinding() {
    let source = "fn f(own s : Spare) : i32 { let a : i32 = s.card.v; let b : i32 = s.card.v; return a + b; }";
    assert!(surrenders_first_param(source));
}

#[test]
fn test_sole_use_params_a_borrowed_parameter_is_not_surrendered() {
    assert!(!surrenders_first_param(
        "fn f(s : Spare) : Card { return s.card; }"
    ));
}
