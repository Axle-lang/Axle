//! Exception soundness matrix: owned objects alive across a throw, a catch, a
//! rethrow and a `finally`, held to the value the surviving path computes, the
//! exact drop count and a balanced allocation tally.
//!
//! The unwind path is a second release path beside the fall-through one. A
//! scenario here is red when the unwind frees an object the handler still reads
//! (a use-after-free), skips one (a leak) or frees one the normal exit frees
//! again (a double free).

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_exception_callee_throws_while_the_caller_owns_a_local() {
    assert_sound(
        "sm_exc_callee_throws",
        Expect { drops: 1, value: 1 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn thrower(n : Node) : i32 ! Boom { throw Boom("t"); }
fn outer(log : Shared<Log>) : i32 ! Boom {
    let a : Node = new Node(7, log);
    return thrower(a) + 1;
}
fn scenario(log : Shared<Log>) : i32 {
    try { let r : i32 = outer(log); return 0; } catch e : Boom { return 1; }
}
"#,
    );
}

#[test]
fn test_exception_try_catch_finally_with_returns_runs_every_release_once() {
    assert_sound(
        "sm_exc_finally_return",
        Expect {
            drops: 2004,
            value: 103,
        },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn risky(mut log : Shared<Log>, c : bool) : i32 ! Boom {
    let n : Node = new Node(1, log);
    try {
        let m : Node = new Node(2, log);
        if (c) { throw Boom("x"); }
        return m.v + n.v;
    } catch e : Boom {
        return 100;
    } finally {
        log.n = log.n + 1000;
    }
}
fn scenario(mut log : Shared<Log>) : i32 {
    try {
        let a : i32 = risky(log, false);
        let b : i32 = risky(log, true);
        return a + b;
    } catch e : Boom { return -1; }
}
"#,
    );
}

#[test]
fn test_exception_caught_in_every_loop_round_releases_that_rounds_object() {
    assert_sound(
        "sm_exc_loop_caught",
        Expect { drops: 5, value: 5 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn boom(v : i32) : void ! Boom { throw Boom("x"); }
fn scenario(log : Shared<Log>) : i32 {
    let mut caught : i32 = 0;
    for (i of 0..5) {
        let n : Node = new Node(i, log);
        try { boom(n.v); } catch e : Boom { caught = caught + 1; }
    }
    return caught;
}
"#,
    );
}

#[test]
fn test_exception_try_body_object_is_released_by_the_finally_path() {
    assert_sound(
        "sm_exc_finally_scope",
        Expect { drops: 2, value: 6 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = new Node(1, log);
    let mut seen : i32 = 0;
    try {
        let m : Node = new Node(5, log);
        seen = n.v + m.v;
    } finally {
        seen = seen + 0;
    }
    return seen;
}
"#,
    );
}

#[test]
fn test_exception_across_three_frames_each_holding_an_owned_object() {
    assert_sound(
        "sm_exc_three_frames",
        Expect { drops: 3, value: 1 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn c(log : Shared<Log>) : i32 ! Boom {
    let n : Node = new Node(3, log);
    throw Boom("deep");
}
fn b(log : Shared<Log>) : i32 ! Boom {
    let n : Node = new Node(2, log);
    return c(log) + n.v;
}
fn a(log : Shared<Log>) : i32 ! Boom {
    let n : Node = new Node(1, log);
    return b(log) + n.v;
}
fn scenario(log : Shared<Log>) : i32 {
    try { return a(log); } catch e : Boom { return 1; }
}
"#,
    );
}

#[test]
fn test_exception_owned_argument_released_by_a_callee_that_throws() {
    assert_sound(
        "sm_exc_own_arg_throws",
        Expect { drops: 1, value: 1 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn eat(own n : Node) : void ! Boom { throw Boom("x"); }
fn scenario(log : Shared<Log>) : i32 {
    try { eat(new Node(1, log)); return 0; } catch e : Boom { return 1; }
}
"#,
    );
}

#[test]
fn test_exception_reassignment_inside_a_try_with_finally_drops_both_objects() {
    assert_sound(
        "sm_exc_finally_reassign",
        Expect { drops: 2, value: 2 },
        r#"
fn scenario(log : Shared<Log>) : i32 {
    let mut a : Node = new Node(1, log);
    try { a = new Node(2, log); } finally { }
    return a.v;
}
"#,
    );
}

#[test]
fn test_exception_break_out_of_a_try_in_a_loop_runs_finally_and_releases() {
    assert_sound(
        "sm_exc_break_in_try",
        Expect {
            drops: 2002,
            value: 2,
        },
        r#"
fn scenario(mut log : Shared<Log>) : i32 {
    let mut seen : i32 = 0;
    for (i of 0..10) {
        try {
            let n : Node = new Node(i, log);
            seen = seen + 1;
            if (i == 1) { break; }
        } finally {
            log.n = log.n + 1000;
        }
    }
    return seen;
}
"#,
    );
}

#[test]
fn test_exception_thrown_object_field_read_after_catch_matches_the_throw() {
    assert_sound(
        "sm_exc_payload_fields",
        Expect {
            drops: 1,
            value: 42,
        },
        r#"
exception Coded {
    pub code : i32;
    constructor(c : i32) { super("coded"); self.code = c; }
}
fn raise(log : Shared<Log>) : void ! Coded {
    let n : Node = new Node(1, log);
    throw Coded(42);
}
fn scenario(log : Shared<Log>) : i32 {
    try { raise(log); return 0; } catch e : Coded { return e.code; }
}
"#,
    );
}

#[test]
fn test_exception_recursion_unwinds_every_level_exactly_once() {
    assert_sound(
        "sm_exc_recursion",
        Expect { drops: 6, value: 3 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn dive(log : Shared<Log>, d : i32) : i32 ! Boom {
    let n : Node = new Node(d, log);
    if (d == 0) { throw Boom("bottom"); }
    return dive(log, d - 1) + n.v;
}
fn scenario(log : Shared<Log>) : i32 {
    let mut caught : i32 = 0;
    try { dive(log, 5); } catch e : Boom { caught = 3; }
    return caught;
}
"#,
    );
}
