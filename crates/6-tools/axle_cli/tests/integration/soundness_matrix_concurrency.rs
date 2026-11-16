//! Concurrency soundness matrix: objects and handles moved into `spawn` and
//! `async fn`, returned out of them, thrown across them and abandoned with
//! them, held to the value the awaited result carries, the exact drop count and
//! a balanced allocation tally.
//!
//! A launch is a hand-over: the launcher stops owning what the task owns, and
//! the task releases it on whichever path it ends by (return, throw,
//! abandonment). A scenario is red when both sides release it, when neither
//! does, or when the launcher releases it while the task still reads it.

use super::soundness_matrix_support::{assert_sound, Expect};

#[test]
fn test_spawn_owned_argument_is_released_by_the_task_and_its_value_returns() {
    assert_sound(
        "sm_conc_spawn_own_arg",
        Expect { drops: 1, value: 7 },
        r#"
fn work(own n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : i32 {
    let t = spawn work(new Node(7, log));
    return await t;
}
"#,
    );
}

#[test]
fn test_spawn_one_task_per_round_releases_every_owned_argument() {
    assert_sound(
        "sm_conc_spawn_loop",
        Expect {
            drops: 50,
            value: 1225,
        },
        r#"
fn work(log : Shared<Log>, n : Node) : i32 { return n.v; }
fn scenario(log : Shared<Log>) : i32 {
    let mut total : i32 = 0;
    for (i of 0..50) {
        let t = spawn work(log, new Node(i, log));
        total = total + await t;
    }
    return total;
}
"#,
    );
}

#[test]
fn test_spawn_shared_handle_argument_keeps_the_pointee_alive_for_the_task() {
    assert_sound(
        "sm_conc_spawn_shared_arg",
        Expect {
            drops: 1,
            value: 500,
        },
        r#"
fn touch(s : Shared<Node>) : i32 {
    let mut t : i32 = 0;
    for (i of 0..100) { t = t + s.v; }
    return t;
}
fn scenario(log : Shared<Log>) : i32 {
    let s : Shared<Node> = share new Node(5, log);
    let t = spawn touch(s);
    return await t;
}
"#,
    );
}

#[test]
fn test_spawn_returning_an_object_hands_it_to_the_awaiting_scope() {
    assert_sound(
        "sm_conc_spawn_returns_object",
        Expect { drops: 1, value: 2 },
        r#"
fn make(log : Shared<Log>) : Node { return new Node(2, log); }
fn scenario(log : Shared<Log>) : i32 {
    let t = spawn make(log);
    let n : Node = await t;
    return n.v;
}
"#,
    );
}

#[test]
fn test_spawn_borrowing_a_local_object_reads_it_before_the_launcher_releases_it() {
    assert_sound(
        "sm_conc_spawn_borrowed_local",
        Expect {
            drops: 1,
            value: 600,
        },
        r#"
fn work(log : Shared<Log>, n : Node) : i32 {
    let mut s : i32 = 0;
    for (i of 0..200) { s = s + n.v; }
    return s;
}
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = new Node(3, log);
    let t = spawn work(log, n);
    return await t;
}
"#,
    );
}

#[test]
fn test_spawn_task_that_throws_releases_its_object_and_reraises_at_the_await() {
    assert_sound(
        "sm_conc_spawn_throws",
        Expect { drops: 1, value: 1 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
fn work(log : Shared<Log>) : i32 ! Boom {
    let n : Node = new Node(1, log);
    throw Boom("task");
}
fn scenario(log : Shared<Log>) : i32 {
    let t = spawn work(log);
    try { return await t; } catch e : Boom { return 1; }
}
"#,
    );
}

#[test]
fn test_async_owned_argument_is_released_by_the_coroutine_once() {
    assert_sound(
        "sm_conc_async_own_arg",
        Expect { drops: 1, value: 3 },
        r#"
fn crunch(n : i32) : i32 { return n; }
async fn w(own n : Node) : i32 {
    let t = spawn crunch(1);
    let v = await t;
    return n.v + v;
}
fn scenario(log : Shared<Log>) : i32 {
    return await w(new Node(2, log));
}
"#,
    );
}

#[test]
fn test_async_returning_an_object_after_a_suspension_hands_it_to_the_caller() {
    assert_sound(
        "sm_conc_async_returns_object",
        Expect { drops: 1, value: 4 },
        r#"
fn crunch(n : i32) : i32 { return n; }
async fn mk(log : Shared<Log>) : Node {
    let t = spawn crunch(4);
    let v = await t;
    return new Node(v, log);
}
fn scenario(log : Shared<Log>) : i32 {
    let n : Node = await mk(log);
    return n.v;
}
"#,
    );
}

#[test]
fn test_async_local_object_released_on_both_the_return_and_the_throw_path() {
    assert_sound(
        "sm_conc_async_throw_owned_local",
        Expect { drops: 2, value: 1 },
        r#"
exception Boom { constructor(m : string) { super(m); } }
async fn af(log : Shared<Log>, fail : bool) : i32 ! Boom {
    let n : Node = new Node(1, log);
    await Async::sleep(0);
    if (fail) { throw Boom("a"); }
    return n.v;
}
fn scenario(log : Shared<Log>) : i32 {
    let f = af(log, true);
    try { let r : i32 = await f; } catch e : Boom { }
    let g = af(log, false);
    try { return await g; } catch e : Boom { return 0; }
}
"#,
    );
}
