//! Loop soundness matrix: owned objects built, kept, displaced and abandoned
//! across `for`, `while`, `break`, `continue` and early `return`, held to the
//! value the loop computes, the exact drop count and a balanced allocation
//! tally.
//!
//! A loop body is a scope that is entered many times and left through several
//! doors. A release attached to the fall-through door only leaks on `break`,
//! `continue` and `return`; one attached to every door and also to the fall-through
//! one frees twice. The scenarios leave through each door in turn.

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_loop_break_drops_the_iteration_object_of_the_round_that_broke() {
    assert_sound(
        "sm_loop_break",
        Expect { drops: 3, value: 3 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut rounds : i32 = 0;
    for (i of 0..10) {
        let n : Node = new Node(i, log);
        rounds = rounds + 1;
        if (i == 2) { break; }
    }
    return rounds;
}
"#,
    );
}

#[test]
fn test_loop_continue_drops_the_iteration_object_of_every_skipped_round() {
    assert_sound(
        "sm_loop_continue",
        Expect { drops: 5, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut odd : i32 = 0;
    for (i of 0..5) {
        let n : Node = new Node(i, log);
        if (i % 2 == 0) { continue; }
        odd = odd + 1;
    }
    return odd;
}
"#,
    );
}

#[test]
fn test_loop_early_return_drops_the_iteration_object_and_the_outer_local() {
    assert_sound(
        "sm_loop_early_return",
        Expect { drops: 5, value: 3 },
        r#"
fn find(log : Shared<Log>) : i32 {
    let outer : Node = new Node(100, log);
    for (i of 0..10) {
        let n : Node = new Node(i, log);
        if (i == 3) { return n.v; }
    }
    return -1;
}
fn scenario(log : Shared<Log>) : i32 {
    return find(log);
}
"#,
    );
}

#[test]
fn test_loop_nested_levels_drop_every_inner_and_outer_object() {
    assert_sound(
        "sm_loop_nested",
        Expect {
            drops: 15,
            value: 30,
        },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut acc : i32 = 0;
    for (i of 0..3) {
        let outer : Node = new Node(i, log);
        for (j of 0..4) {
            let inner : Node = new Node(j, log);
            acc = acc + outer.v + inner.v;
        }
    }
    return acc;
}
"#,
    );
}

#[test]
fn test_loop_nested_break_of_the_inner_loop_keeps_the_outer_running() {
    assert_sound(
        "sm_loop_nested_break",
        Expect { drops: 9, value: 3 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut hits : i32 = 0;
    for (i of 0..3) {
        let outer : Node = new Node(i, log);
        for (j of 0..5) {
            let inner : Node = new Node(j, log);
            if (j == 1) { hits = hits + 1; break; }
        }
    }
    return hits;
}
"#,
    );
}

#[test]
fn test_loop_while_with_break_and_continue_on_one_body_drops_each_round_once() {
    assert_sound(
        "sm_loop_while_break_continue",
        Expect { drops: 3, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut i : i32 = 0;
    let mut seen : i32 = 0;
    while (i < 3) {
        let n : Node = new Node(i, log);
        i = i + 1;
        if (i == 2) { continue; }
        seen = seen + 1;
        if (i == 3) { break; }
    }
    return seen;
}
"#,
    );
}

#[test]
fn test_loop_object_kept_in_an_outer_array_slot_survives_the_iteration() {
    assert_sound(
        "sm_loop_into_outer_array",
        Expect { drops: 4, value: 6 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut xs : Node[] = new Node[4];
    for (i of 0..4) {
        let n : Node = new Node(i, log);
        xs[i] = n;
    }
    let mut s : i32 = 0;
    for (i of 0..4) { s = s + xs[i].v; }
    return s;
}
"#,
    );
}

#[test]
fn test_loop_plain_object_carried_to_the_next_round_reads_its_old_value() {
    assert_sound(
        "sm_loop_carry_plain",
        Expect {
            drops: 0,
            value: 10,
        },
        r#"
class Wrap {
    pub value : i32;
    constructor(v : i32) { self.value = v; }
}
fn scenario(log : Shared<Log>) : i32 {
    let mut prev : Wrap = new Wrap(0);
    let mut acc : i32 = 0;
    for (i of 0..5) {
        let cur : Wrap = new Wrap(i + 1);
        acc = acc + prev.value;
        prev = cur;
    }
    return acc;
}
"#,
    );
}

#[test]
fn test_loop_recursive_function_releases_one_object_per_level() {
    assert_sound(
        "sm_loop_recursion",
        Expect {
            drops: 6,
            value: 15,
        },
        r#"
fn rec(log : Shared<Log>, d : i32) : i32 {
    let n : Node = new Node(d, log);
    if (d == 0) { return 0; }
    return rec(log, d - 1) + n.v;
}
fn scenario(log : Shared<Log>) : i32 {
    return rec(log, 5);
}
"#,
    );
}

#[test]
fn test_loop_factory_called_each_round_drops_every_returned_object() {
    assert_sound(
        "sm_loop_factory",
        Expect {
            drops: 8,
            value: 28,
        },
        r#"
fn make(v : i32, log : Shared<Log>) : Node { return new Node(v, log); }
fn scenario(log : Shared<Log>) : i32 {
    let mut s : i32 = 0;
    for (i of 0..8) {
        let n : Node = make(i, log);
        s = s + n.v;
    }
    return s;
}
"#,
    );
}

#[test]
fn test_loop_owned_argument_each_round_is_released_by_the_callee() {
    assert_sound(
        "sm_loop_own_arg",
        Expect {
            drops: 6,
            value: 15,
        },
        r#"
fn eat(own n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : i32 {
    let mut s : i32 = 0;
    for (i of 0..6) { s = s + eat(new Node(i, log)); }
    return s;
}
"#,
    );
}
