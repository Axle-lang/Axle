//! Loops that store one owner into another, counted.
//!
//! A release written ahead of `a = b;` in a loop body is right on the first turn
//! and frees `b`'s storage twice on the second. Each shape here is one such loop,
//! run for zero to four turns: its answers prove that no value was read after its
//! release, and its tally at O0 that every block was released once, but for the
//! blocks the shape says it leaks. At O2 the optimiser drops allocations, and only
//! an excess of releases is looked for.

mod copies;
mod departures;
mod owners;
mod trades;
mod values;

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;

/// How many turns each shape is run for: `go(0)` to `go(4)`.
const RUNS: usize = 5;

struct Shape {
    /// What `go(turns)` returns.
    answers: [i32; RUNS],
    /// The blocks nobody releases over the whole program.
    leaked: u64,
    /// The program's `go(n : i32) : i32`, and what only it calls.
    source: &'static str,
}

/// What every shape calls. `churn` takes the blocks an early release gave back and
/// overwrites them, so that reading one answers a wrong value.
const COMMON: &str = r#"
class Node { pub n : i32; constructor(v : i32) { self.n = v; } drop() { gone(self.n); } }
fn gone(v : i32) : void { if (v < 0) { println("bad ${v}"); } }
class Box { pub kept : i32[]; constructor(own x : i32[]) { self.kept = x; } }
fn mk(v : i32) : i32[] { var x = new i32[4]; x[0] = v; return x; }
fn churn() : i32 {
    let a = mk(-9);
    let b = mk(-9);
    let c = mk(-9);
    let d = mk(-9);
    let e = mk(-9);
    let f = mk(-9);
    let g = mk(-9);
    let h = mk(-9);
    return a[0] + b[0] + c[0] + d[0] + e[0] + f[0] + g[0] + h[0];
}
fn eat(own x : i32[]) : i32 { return x[0]; }
fn look(x : i32[]) : i32 { return x[0]; }
fn pick(x : i32[]) : i32[] { return x; }
/// Which name a text was made for: each is longer than the one before.
fn seen(text : string) : i32 {
    if (text.contains("x9")) { return -1; }
    return text.length as i32;
}
fn churnText(n : i32) : i32 {
    let first = "x9${n}";
    let second = "x9x9${n}";
    let third = "x9x9x9${n}";
    return (first.length + second.length + third.length) as i32;
}
exception Boom { constructor() { super("boom"); } }
fn boom(k : i32) : void ! Boom { if (k == 1) { throw Boom(); } }
"#;

impl Shape {
    /// The shape with a `main` that exits on `0` when every answer is right.
    fn program(&self) -> String {
        let checks: String = self
            .answers
            .iter()
            .enumerate()
            .map(|(turns, answer)| format!("    if (go({turns}) != {answer}) {{ return 1; }}\n"))
            .collect();
        format!(
            "{COMMON}{}\nfn main() : i32 {{\n{checks}    return 0;\n}}\n",
            self.source
        )
    }

    fn assert_read_back_and_counted(&self, name: &str) {
        let program = self.program();
        let (allocs, frees) = tally_at(&program, &format!("loop_turns_{name}"), OptLevel::O0);
        assert_eq!(
            allocs,
            frees + self.leaked,
            "{name}: {allocs} allocations against {frees} releases, {} known to leak",
            self.leaked
        );
        let (allocs, frees) = tally_at(&program, &format!("loop_turns_{name}_o2"), OptLevel::O2);
        assert!(
            frees <= allocs,
            "{name} at O2: {allocs} allocations against {frees} releases"
        );
    }
}

/// One test per shape.
macro_rules! shapes {
    ($($theme:ident [$($name:ident = $shape:ident),* $(,)?])*) => {
        $($(#[test]
        fn $name() {
            $theme::$shape.assert_read_back_and_counted(stringify!($name));
        })*)*
    };
}

shapes! {
    copies [
        test_a_copy = A_COPY,
        test_a_return_ahead_of_a_copy = A_RETURN_AHEAD_OF_A_COPY,
        test_a_break_ahead_of_a_copy = A_BREAK_AHEAD_OF_A_COPY,
        test_a_continue_ahead_of_a_copy = A_CONTINUE_AHEAD_OF_A_COPY,
        test_a_return_after_a_copy = A_RETURN_AFTER_A_COPY,
        test_a_copy_under_a_branch = A_COPY_UNDER_A_BRANCH,
        test_a_copy_on_the_first_turn_only = A_COPY_ON_THE_FIRST_TURN_ONLY,
        test_a_return_ahead_of_a_chain = A_RETURN_AHEAD_OF_A_CHAIN,
        test_a_chain = A_CHAIN,
        test_a_return_in_an_inner_loop = A_RETURN_IN_AN_INNER_LOOP,
        test_a_copy_in_an_inner_loop = A_COPY_IN_AN_INNER_LOOP,
        test_owners_declared_on_each_outer_turn = OWNERS_DECLARED_ON_EACH_OUTER_TURN,
        test_a_while = A_WHILE,
        test_a_do_while = A_DO_WHILE,
        test_a_counted_for = A_COUNTED_FOR,
        test_a_loop_under_a_branch = A_LOOP_UNDER_A_BRANCH,
        test_a_copy_in_a_block = A_COPY_IN_A_BLOCK,
        test_two_loops = TWO_LOOPS,
        test_copies_in_both_directions = COPIES_IN_BOTH_DIRECTIONS,
        test_a_continue_in_a_while = A_CONTINUE_IN_A_WHILE,
        test_a_continue_in_a_do_while = A_CONTINUE_IN_A_DO_WHILE,
        test_a_copy_in_a_match_arm = A_COPY_IN_A_MATCH_ARM,
    ]
    trades [
        test_a_return_ahead_of_a_swap = A_RETURN_AHEAD_OF_A_SWAP,
        test_a_swap = A_SWAP,
        test_a_swapped_value_given_away = A_SWAPPED_VALUE_GIVEN_AWAY,
        test_a_swap_through_a_name_read_ahead_of_the_loop = A_SWAP_THROUGH_A_NAME_READ_AHEAD_OF_THE_LOOP,
        test_a_swap_with_a_return_inside = A_SWAP_WITH_A_RETURN_INSIDE,
        test_a_rotation = A_ROTATION,
        test_a_swap_then_a_copy = A_SWAP_THEN_A_COPY,
        test_a_break_ahead_of_a_swap = A_BREAK_AHEAD_OF_A_SWAP,
    ]
    values [
        test_a_return_ahead_of_a_refill = A_RETURN_AHEAD_OF_A_REFILL,
        test_a_refill = A_REFILL,
        test_a_new_value_replaced_by_a_copy = A_NEW_VALUE_REPLACED_BY_A_COPY,
        test_the_target_refilled_after_the_loop = THE_TARGET_REFILLED_AFTER_THE_LOOP,
        test_the_source_refilled_after_the_loop = THE_SOURCE_REFILLED_AFTER_THE_LOOP,
        test_a_new_value_on_each_turn = A_NEW_VALUE_ON_EACH_TURN,
        test_a_value_of_the_turn = A_VALUE_OF_THE_TURN,
        test_a_value_of_the_turn_with_no_exit = A_VALUE_OF_THE_TURN_WITH_NO_EXIT,
        test_a_copy_then_a_value_of_the_turn = A_COPY_THEN_A_VALUE_OF_THE_TURN,
        test_a_value_of_the_turn_then_a_copy = A_VALUE_OF_THE_TURN_THEN_A_COPY,
        test_one_value_of_the_turn_taken_twice = ONE_VALUE_OF_THE_TURN_TAKEN_TWICE,
        test_a_choice_between_the_owners = A_CHOICE_BETWEEN_THE_OWNERS,
        test_a_copy_handed_back_by_a_call = A_COPY_HANDED_BACK_BY_A_CALL,
        test_a_reader_bound_ahead_of_the_loop = A_READER_BOUND_AHEAD_OF_THE_LOOP,
    ]
    departures [
        test_the_target_given_away_after_the_loop = THE_TARGET_GIVEN_AWAY_AFTER_THE_LOOP,
        test_the_source_given_away_after_the_loop = THE_SOURCE_GIVEN_AWAY_AFTER_THE_LOOP,
        test_the_head_of_a_chain_given_away = THE_HEAD_OF_A_CHAIN_GIVEN_AWAY,
        test_a_second_name_given_away = A_SECOND_NAME_GIVEN_AWAY,
        test_the_target_kept_by_an_object = THE_TARGET_KEPT_BY_AN_OBJECT,
        test_the_target_dropped = THE_TARGET_DROPPED,
        test_the_target_returned = THE_TARGET_RETURNED,
        test_the_target_returned_ahead_of_the_copy = THE_TARGET_RETURNED_AHEAD_OF_THE_COPY,
        test_the_source_returned_ahead_of_the_copy = THE_SOURCE_RETURNED_AHEAD_OF_THE_COPY,
        test_the_head_of_a_chain_returned = THE_HEAD_OF_A_CHAIN_RETURNED,
        test_a_raise_in_a_call_ahead_of_a_copy = A_RAISE_IN_A_CALL_AHEAD_OF_A_COPY,
        test_a_throw_ahead_of_a_copy = A_THROW_AHEAD_OF_A_COPY,
        test_a_loop_inside_a_try = A_LOOP_INSIDE_A_TRY,
        test_a_try_inside_a_loop = A_TRY_INSIDE_A_LOOP,
        test_a_copy_in_a_finally = A_COPY_IN_A_FINALLY,
        test_a_defer_reading_the_target = A_DEFER_READING_THE_TARGET,
    ]
    owners [
        test_objects = OBJECTS,
        test_arrays_of_objects = ARRAYS_OF_OBJECTS,
        test_strings = STRINGS,
        test_a_chain_of_strings = A_CHAIN_OF_STRINGS,
        test_a_string_refilled = A_STRING_REFILLED,
        test_shared_handles = SHARED_HANDLES,
        test_a_field_lent_to_a_name = A_FIELD_LENT_TO_A_NAME,
        test_a_parameter_lent_to_a_name = A_PARAMETER_LENT_TO_A_NAME,
        test_a_copy_of_a_parameter_lent_to_a_name = A_COPY_OF_A_PARAMETER_LENT_TO_A_NAME,
        test_an_own_parameter = AN_OWN_PARAMETER,
        test_a_parameter_then_a_value_of_the_turn = A_PARAMETER_THEN_A_VALUE_OF_THE_TURN,
        test_an_owner_declared_by_the_header = AN_OWNER_DECLARED_BY_THE_HEADER,
        test_a_task_that_waits_between_turns = A_TASK_THAT_WAITS_BETWEEN_TURNS,
        test_enum_payloads = ENUM_PAYLOADS,
        test_nullable_owners = NULLABLE_OWNERS,
    ]
}
