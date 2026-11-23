//! A store into an owned local ends one generation of its value.
//!
//! Two families. Objects count their `drop()` calls through the shared log
//! (`assert_drop_count`): a store must run the displaced object's destructor
//! once, and a transfer between locals must not run any twice. Buffers carry a
//! value check as well as a balance: a buffer released while a name still
//! reads it comes back as a wrong answer, which a count alone would hide.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, tally_at, AllocCounter};
use super::drop_support::assert_drop_count;

/// The exit code a buffer program answers when every read saw a live buffer.
const ANSWER: i32 = 0;

/// Build `source` at `O0` and require as many releases as allocations, then
/// run it at `O0` and `O2` and require [`ANSWER`].
fn assert_balanced_and_correct(tag: &str, source: &str) {
    let (allocs, frees) = tally_at(source, tag, OptLevel::O0);
    assert_eq!(
        allocs, frees,
        "{tag}: {allocs} allocations, {frees} releases at O0"
    );
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(source, AllocCounter::Uncounted, tag, level);
        assert_eq!(
            code,
            Some(ANSWER),
            "{tag}: a read saw a released buffer at {level:?}\n{stderr}"
        );
    }
}

/// `grow` replaces `buf` ten times by a bigger block-local, writing the old
/// contents across; `main` checks the final length and a sentinel byte copied
/// from the first buffer.
fn grow_program(body: &str) -> String {
    format!(
        "fn grow(total : i32) : i32 {{
    let mut buf : i8[] = new i8[64];
    buf[0] = 7;
    let mut used : i32 = 1;
    {body}
    if (buf[0] != 7) {{ return 1; }}
    return 0;
}}
fn main() : i32 {{
    let mut bad : i32 = 0;
    for (k of 0..10) {{ bad = bad + grow(1000); }}
    return bad;
}}
"
    )
}

#[test]
fn test_buffer_replaced_by_a_loop_local_stays_readable_and_balances() {
    let source = grow_program(
        "while (used < total) {
        let mut bigger : i8[] = new i8[(used + 128) as i64];
        for (i of 0..used) { bigger[i] = buf[i]; }
        buf = bigger;
        used = used + 64;
    }",
    );
    assert_balanced_and_correct("generation_loop_local", &source);
}

#[test]
fn test_buffer_replaced_under_an_if_balances_when_taken() {
    let source = grow_program(
        "while (used < total) {
        if (used + 64 > buf.length) {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            for (i of 0..used) { bigger[i] = buf[i]; }
            buf = bigger;
        }
        used = used + 64;
    }",
    );
    assert_balanced_and_correct("generation_if_taken", &source);
}

#[test]
fn test_buffer_replaced_under_an_if_balances_when_never_taken() {
    let source = grow_program(
        "while (used < total) {
        if (used + 64 > 100000) {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            for (i of 0..used) { bigger[i] = buf[i]; }
            buf = bigger;
        }
        used = used + 64;
    }",
    );
    assert_balanced_and_correct("generation_if_not_taken", &source);
}

#[test]
fn test_buffer_replaced_in_an_else_branch_balances() {
    let source = grow_program(
        "while (used < total) {
        if (used < 0) {
            used = used + 1;
        } else {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            for (i of 0..used) { bigger[i] = buf[i]; }
            buf = bigger;
        }
        used = used + 64;
    }",
    );
    assert_balanced_and_correct("generation_else_branch", &source);
}

#[test]
fn test_buffer_replaced_from_a_nested_block_balances() {
    let source = grow_program(
        "while (used < total) {
        {
            let mut bigger : i8[] = new i8[(used + 128) as i64];
            for (i of 0..used) { bigger[i] = buf[i]; }
            buf = bigger;
        }
        used = used + 64;
    }",
    );
    assert_balanced_and_correct("generation_nested_block", &source);
}

#[test]
fn test_buffer_replaced_before_a_break_and_a_continue_balances() {
    let source = grow_program(
        "while (used < total) {
        let mut bigger : i8[] = new i8[(used + 128) as i64];
        for (i of 0..used) { bigger[i] = buf[i]; }
        if (used > 500) {
            buf = bigger;
            break;
        }
        buf = bigger;
        used = used + 64;
        if (used < 200) { continue; }
        used = used + 1;
    }",
    );
    assert_balanced_and_correct("generation_break_continue", &source);
}

#[test]
fn test_buffer_abandoned_by_an_early_return_before_the_store_balances() {
    let source = "fn grow(total : i32) : i32 {
    let mut buf : i8[] = new i8[64];
    buf[0] = 7;
    let mut used : i32 = 1;
    while (used < total) {
        let mut bigger : i8[] = new i8[(used + 128) as i64];
        if (used > 400) { return buf[0] as i32 - 7; }
        for (i of 0..used) { bigger[i] = buf[i]; }
        buf = bigger;
        used = used + 64;
    }
    return buf[0] as i32 - 7;
}
fn main() : i32 {
    let mut bad : i32 = 0;
    for (k of 0..10) { bad = bad + grow(1000); }
    return bad;
}
";
    assert_balanced_and_correct("generation_early_return", source);
}

#[test]
fn test_buffer_replaced_through_a_call_that_reads_it_balances() {
    let source = "fn growTo(buf : i8[], used : i32, room : i32) : i8[] {
    let mut n : i8[] = new i8[room as i64];
    for (i of 0..used) { n[i] = buf[i]; }
    return n;
}
fn grow(total : i32) : i32 {
    let mut buf : i8[] = new i8[64];
    buf[0] = 7;
    let mut used : i32 = 1;
    while (used < total) {
        buf = growTo(buf, used, used + 128);
        used = used + 64;
    }
    if (buf[0] != 7) { return 1; }
    return 0;
}
fn main() : i32 {
    let mut bad : i32 = 0;
    for (k of 0..10) { bad = bad + grow(1000); }
    return bad;
}
";
    assert_balanced_and_correct("generation_call_result", source);
}

/// `a = b; b = c;` — each store hands one buffer on, and each buffer is
/// released by exactly one name.
#[test]
fn test_buffer_transfer_chain_between_locals_releases_each_buffer_once() {
    let source = "fn run() : i32 {
    let mut a : i8[] = new i8[16];
    let mut b : i8[] = new i8[32];
    let c : i8[] = new i8[48];
    a[0] = 1; b[0] = 2;
    a = b;
    b = c;
    return a[0] as i32 + b.length as i32 - 2 - 48;
}
fn main() : i32 { return run(); }
";
    assert_balanced_and_correct("generation_transfer_chain", source);
}

#[test]
fn test_buffer_self_assignment_is_a_no_op_for_the_release() {
    let source = "fn run() : i32 {
    let mut a : i8[] = new i8[16];
    a[0] = 5;
    a = a;
    return a[0] as i32 - 5;
}
fn main() : i32 { return run(); }
";
    assert_balanced_and_correct("generation_self_assignment", source);
}

#[test]
fn test_buffer_replaced_in_a_function_that_may_throw_balances() {
    let source =
        "exception Oops : ParseException { constructor(message : string) { super(message); } }
fn grow(total : i32) : i32 ! Oops {
    let mut buf : i8[] = new i8[64];
    buf[0] = 7;
    let mut used : i32 = 1;
    while (used < total) {
        let mut bigger : i8[] = new i8[(used + 128) as i64];
        for (i of 0..used) { bigger[i] = buf[i]; }
        buf = bigger;
        if (used > 700) { throw Oops(\"late\"); }
        used = used + 64;
    }
    return buf[0] as i32 - 7;
}
fn main() : i32 {
    let mut bad : i32 = 0;
    for (k of 0..4) {
        try { bad = bad + grow(1000); } catch e : Oops { bad = bad + 0; }
    }
    return bad;
}
";
    assert_balanced_and_correct("generation_throws", source);
}

/// `prev` and `cur` share the arena, the tier of every value a reassigned slot
/// holding an object with a destructor takes. The rewind drains the newest
/// first: `Tag(2)` then `Tag(1)`, so `21`. A store that also ran the displaced
/// destructor would read `121`; one the declaration's object escaped reads `2`.
#[test]
fn test_object_reassigned_from_another_local_drains_both_objects_newest_first() {
    assert_drop_count(
        "generation_object_from_local",
        21,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Tag = new Tag(1, log);
    let cur : Tag = new Tag(2, log);
    prev = cur;
}
"#,
    );
}

#[test]
fn test_object_reassigned_from_a_block_local_runs_every_destructor_once() {
    assert_drop_count(
        "generation_object_outer_inner",
        2,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut outer : Node = new Node(0, log);
    if (true) {
        let inner : Node = new Node(9, log);
        outer = inner;
    }
}
"#,
    );
}

#[test]
fn test_object_chain_between_locals_in_a_loop_runs_every_destructor_once() {
    assert_drop_count(
        "generation_object_loop",
        4,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut first : Node = new Node(100, log);
    for (i of 0..3) {
        let a : Node = new Node(i, log);
        first = a;
    }
}
"#,
    );
}

#[test]
fn test_object_self_assignment_runs_one_destructor() {
    assert_drop_count(
        "generation_object_self",
        1,
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut a : Node = new Node(1, log);
    a = a;
}
"#,
    );
}
