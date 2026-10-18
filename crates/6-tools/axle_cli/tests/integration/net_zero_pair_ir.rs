//! The net-zero strong-refcount pair, read off the HIR.
//!
//! `let alias = cur;` — an alias of a `Shared<T>` binding declared earlier, read
//! once and only as a projection receiver — owes neither a retain nor a release.
//! Both halves are dropped, so the loop body keeps one retain where it had two
//! and two releases where it had three; the third release in `run` is the
//! exit release of `prev`, the final value the loop left in it.
//!
//! The witness is the **HIR**, not the IR: only the HIR names the bindings a
//! refcount operation is over, and an object's two releases reach the IR as
//! different SSA values (a phi here, a fresh load there) as often as the same
//! one. Counting `axle_shared_dealloc` call sites would therefore read a
//! difference that is not one.
//!
//! # What this does not guard
//!
//! That the rule **declines** where it must. Three samples carry that, and their
//! witness is the exit code rather than a shape: a pair wrongly dropped frees a
//! live block, so the program double-frees and its `EXPECTED_EXIT` check cannot
//! hold. They run in the compile-and-run corpus, not here.
//!
//! - `compile_pass/memory/shared_alias_read_twice_keeps_its_pair.axle` — read
//!   twice, so not "exactly one use".
//! - `compile_pass/memory/shared_alias_repointed_keeps_its_pair.axle` —
//!   re-pointed, so not "no lvalue write".
//! - `compile_pass/concurrency/synchronized_shared_counter_threads.axle` —
//!   untouched by this rule, and the sample whose lock a wider one would break.

use std::path::Path;

use super::support::{emit_hir, workspace_root};

/// Five million turns of `new shared Node` with an alias of each.
const NET_ZERO: &str = "tests/bench/memory/shared_rc_micro/shared_rc_micro.axle";

/// The body of `name`, cut out of the HIR dump so another function's operations
/// are not counted.
fn body_of(hir: &str, name: &str) -> String {
    let header = format!(": {name} {{");
    let start = hir
        .lines()
        .position(|l| l.trim_start().contains(&header))
        .unwrap_or_else(|| panic!("the HIR carries a `{name}` — dump:\n{hir}"));
    hir.lines()
        .skip(start)
        .take_while(|l| l.trim() != "},")
        .collect::<Vec<_>>()
        .join("\n")
}

fn run_body() -> String {
    let path = workspace_root().join(NET_ZERO);
    let hir = emit_hir(&path)
        .unwrap_or_else(|e| panic!("{} must compile: {e:?}", Path::new(NET_ZERO).display()));
    body_of(&hir, "run")
}

/// One retain and three releases: the alias's share is not taken, so the release
/// that balanced it is gone too. The three are the loop's two (`prev`'s
/// displaced value, `cur`'s scope exit) and `prev`'s own at function exit.
#[test]
fn test_a_net_zero_alias_takes_no_share() {
    let body = run_body();
    assert_eq!(
        body.matches("refcount_inc(").count(),
        1,
        "expected one retain — the alias's is the one that should be gone:\n{body}"
    );
    assert_eq!(
        body.matches("refcount_dec(").count(),
        3,
        "expected three releases — the alias's is the one that should be gone:\n{body}"
    );
}

/// Non-vacuity: the counts above are over a body that really does refcount, so a
/// `run` that stopped allocating would not pass them by accident.
#[test]
fn test_the_sample_really_moves_a_refcount() {
    let body = run_body();
    assert!(
        body.contains("shared Node("),
        "the sample allocates no shared Node, so nothing is counted:\n{body}"
    );
}
