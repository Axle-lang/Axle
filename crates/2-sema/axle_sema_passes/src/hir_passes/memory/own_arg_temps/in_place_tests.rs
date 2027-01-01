//! Which owed values are named where they stand, asked of programs.

use axle_hir_core::naming::OWN_TEMP_PREFIX;

use crate::tests::{analyze_code_uninlined, user_fn};

const SHAPES: &str = "class Node { pub v : i32; Node(v : i32) { self.v = v; } drop() {} }
@inline(never)
fn made(v : i32) : Node { return new Node(v); }
@inline(never)
fn take(n : Node) : i32 { return n.v; }
@inline(never)
fn take_num(v : i32) : i32 { return v + 1; }
";

/// How many temporaries the pass declared in `job`, whose body is `body`.
fn temps_in(body: &str) -> usize {
    let source = format!("{SHAPES}fn job(n : i32) : i32 {{ {body} }}\n");
    let program = analyze_code_uninlined(&source);
    user_fn(&program, "job")
        .locals
        .iter()
        .filter(|local| local.name.starts_with(OWN_TEMP_PREFIX))
        .count()
}

/// An owed argument on the side of a choice that may run is named where it stands.
#[test]
fn test_in_place_owed_argument_in_a_ternary_arm_is_named() {
    assert_eq!(temps_in("return n > 1 ? take(made(n)) : 0;"), 1);
}

/// A scalar call in the same arm owes nothing; the owed call in the arm is named.
#[test]
fn test_in_place_scalar_call_in_a_ternary_arm_names_nothing() {
    assert_eq!(temps_in("return n > 1 ? take_num(n) : 0;"), 0);
    assert_eq!(temps_in("return n > 1 ? take(made(n)) : 0;"), 1);
}

/// Each arm of a choice names its own owed argument, and only the arm that runs makes it.
#[test]
fn test_in_place_each_ternary_arm_names_its_own_owed_argument() {
    assert_eq!(temps_in("return n > 1 ? take(made(1)) : take(made(2));"), 2);
}

/// A name handed to an arm is already released by the name; an owed call in an arm is named.
#[test]
fn test_in_place_a_name_in_an_arm_is_not_named() {
    assert_eq!(temps_in("let m = made(n); return n > 1 ? take(m) : 0;"), 0);
    assert_eq!(temps_in("return n > 1 ? take(made(n)) : 0;"), 1);
}

/// Nested choices name the owed argument at the innermost arm that makes it.
#[test]
fn test_in_place_nested_choice_names_the_owed_argument_once() {
    assert_eq!(
        temps_in("return n > 1 ? (n > 2 ? take(made(n)) : 0) : 0;"),
        1
    );
}

/// The right side of `&&` runs only when the left one holds, so it is named in place.
#[test]
fn test_in_place_owed_right_side_of_and_is_named() {
    assert_eq!(temps_in("return n > 1 && take(made(n)) > 0 ? 1 : 0;"), 1);
}

/// A scalar right side of `&&` owes nothing; the owed right side is named.
#[test]
fn test_in_place_scalar_right_side_of_and_names_nothing() {
    assert_eq!(temps_in("return n > 1 && take_num(n) > 0 ? 1 : 0;"), 0);
    assert_eq!(temps_in("return n > 1 && take(made(n)) > 0 ? 1 : 0;"), 1);
}

/// The right side of `||` is named in place the same way.
#[test]
fn test_in_place_owed_right_side_of_or_is_named() {
    assert_eq!(temps_in("return n > 1 || take(made(n)) > 0 ? 1 : 0;"), 1);
}

/// An arm of a `match` that builds the owed argument names it in place.
#[test]
fn test_in_place_owed_argument_in_a_match_arm_is_named() {
    assert_eq!(
        temps_in("return match (n) { 0 => take(made(n)), _ => 0 };"),
        1
    );
}

/// Scalar calls in the arms of a `match` owe nothing; the owed arm is named.
#[test]
fn test_in_place_scalar_calls_in_match_arms_name_nothing() {
    assert_eq!(
        temps_in("return match (n) { 0 => take_num(n), _ => 0 };"),
        0
    );
    assert_eq!(
        temps_in("return match (n) { 0 => take(made(n)), _ => 0 };"),
        1
    );
}

/// Each arm of a `match` names its own owed argument.
#[test]
fn test_in_place_each_match_arm_names_its_own_owed_argument() {
    assert_eq!(
        temps_in("return match (n) { 0 => take(made(1)), _ => take(made(2)) };"),
        2
    );
}

/// The condition of a choice always runs, so its owed argument is lifted ahead of it.
#[test]
fn test_in_place_owed_argument_in_a_condition_is_named_once() {
    assert_eq!(temps_in("return take(made(n)) > 0 ? 1 : 0;"), 1);
}

/// An operand beside a constant is named like any operand of the operation.
#[test]
fn test_operand_owed_argument_beside_a_constant_is_named() {
    assert_eq!(temps_in("return take(made(n)) + 1;"), 1);
    assert_eq!(temps_in("return 1 + take(made(n));"), 1);
}

/// A scalar call beside a constant owes nothing; the owed operand beside it is named.
#[test]
fn test_operand_scalar_call_beside_a_constant_names_nothing() {
    assert_eq!(temps_in("return take_num(n) + 1;"), 0);
    assert_eq!(temps_in("return take(made(n)) + 1;"), 1);
}

/// Two owed operands of one sum are each named. The first operand acts, so it is also spilled
/// into a local of its own before the second one is made: three names, as the evaluation needs.
#[test]
fn test_operand_two_owed_operands_of_a_sum_are_each_named() {
    assert_eq!(temps_in("return take(made(n)) + take(made(n + 1));"), 3);
    assert_eq!(temps_in("return take(made(n)) + 1;"), 1);
}
