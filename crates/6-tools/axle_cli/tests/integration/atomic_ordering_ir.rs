//! The ordered atomic methods emit the ordering their name states, and the
//! plain ones keep the strongest.
//!
//! The exit code of `atomic_ordering_variants.axle` cannot tell an acquire load
//! from a sequentially consistent one on a test machine, so the emitted text is
//! read. The raw `-O1` module is read: the optimiser would otherwise be free to
//! reshape the instruction before it is compared. The sample holds both families
//! in one `main`, which is the non-vacuity half: an emission that stamped every
//! access acquire/release would still pass the ordered assertions, and fails the
//! sequentially consistent ones.

use axle_codegen::OptLevel;

use super::support::{emit_ir_raw, workspace_root};

const SAMPLE: &str = "tests/samples/compile_pass/concurrency/atomic_ordering_variants.axle";

/// The body of `main`, so a declaration elsewhere in the module is not read as
/// an instruction of it.
fn main_body() -> String {
    let ir = emit_ir_raw(&workspace_root().join(SAMPLE), OptLevel::O1).expect("raw emit");
    let start = ir
        .lines()
        .position(|l| l.starts_with("define") && l.contains("@main("))
        .expect("the sample defines main");
    ir.lines()
        .skip(start)
        .take_while(|l| *l != "}")
        .collect::<Vec<_>>()
        .join("\n")
}

/// The instruction lines of `body` holding every one of `needles`.
fn sites<'a>(body: &'a str, needles: &[&str]) -> Vec<&'a str> {
    body.lines()
        .filter(|l| needles.iter().all(|n| l.contains(n)))
        .collect()
}

/// One access shape the sample holds, with how many call sites of it `main`
/// carries: a single degraded site among several still leaves the others
/// matching, so presence alone would not notice it.
struct Expected {
    needles: &'static [&'static str],
    at_least: usize,
    what: &'static str,
}

fn assert_all_present(body: &str, expected: &[Expected]) {
    for e in expected {
        let found = sites(body, e.needles).len();
        assert!(
            found >= e.at_least,
            "main holds {found} {} (expected at least {}):\n{body}",
            e.what,
            e.at_least
        );
    }
}

#[test]
fn test_ordered_methods_emit_acquire_release_and_acq_rel() {
    assert_all_present(
        &main_body(),
        &[
            Expected {
                needles: &["load atomic i32, ptr", " acquire"],
                at_least: 3,
                what: "i32 acquire loads",
            },
            Expected {
                needles: &["load atomic i64, ptr", " acquire"],
                at_least: 1,
                what: "i64 acquire loads",
            },
            Expected {
                needles: &["load atomic i8, ptr", " acquire"],
                at_least: 2,
                what: "flag acquire loads",
            },
            Expected {
                needles: &["store atomic i32", " release"],
                at_least: 1,
                what: "i32 release stores",
            },
            Expected {
                needles: &["store atomic i64", " release"],
                at_least: 1,
                what: "i64 release stores",
            },
            Expected {
                needles: &["store atomic i8", " release"],
                at_least: 1,
                what: "flag release stores",
            },
            Expected {
                needles: &["cmpxchg", "i32", "acq_rel acquire"],
                at_least: 2,
                what: "i32 acq_rel cmpxchg",
            },
            Expected {
                needles: &["cmpxchg", "i64", "acq_rel acquire"],
                at_least: 2,
                what: "i64 acq_rel cmpxchg",
            },
            Expected {
                needles: &["cmpxchg", "i8", "acq_rel acquire"],
                at_least: 2,
                what: "flag acq_rel cmpxchg",
            },
        ],
    );
}

#[test]
fn test_plain_methods_beside_them_stay_sequentially_consistent() {
    assert_all_present(
        &main_body(),
        &[
            Expected {
                needles: &["load atomic i32, ptr", "seq_cst"],
                at_least: 1,
                what: "i32 plain get at seq_cst",
            },
            Expected {
                needles: &["load atomic i64, ptr", "seq_cst"],
                at_least: 1,
                what: "i64 plain get at seq_cst",
            },
            Expected {
                needles: &["load atomic i8, ptr", "seq_cst"],
                at_least: 1,
                what: "flag plain get at seq_cst",
            },
            Expected {
                needles: &["store atomic i32", "seq_cst"],
                at_least: 1,
                what: "i32 plain set at seq_cst",
            },
            Expected {
                needles: &["store atomic i64", "seq_cst"],
                at_least: 1,
                what: "i64 plain set at seq_cst",
            },
            Expected {
                needles: &["store atomic i8", "seq_cst"],
                at_least: 1,
                what: "flag plain set at seq_cst",
            },
            Expected {
                needles: &["cmpxchg", "i32", "seq_cst seq_cst"],
                at_least: 1,
                what: "i32 plain compareAndSet at seq_cst",
            },
            Expected {
                needles: &["cmpxchg", "i64", "seq_cst seq_cst"],
                at_least: 1,
                what: "i64 plain compareAndSet at seq_cst",
            },
            Expected {
                needles: &["cmpxchg", "i8", "seq_cst seq_cst"],
                at_least: 1,
                what: "flag plain compareAndSet at seq_cst",
            },
            Expected {
                needles: &["atomicrmw xchg", "i32", "seq_cst"],
                at_least: 1,
                what: "i32 swap at seq_cst",
            },
            Expected {
                needles: &["atomicrmw xchg", "i64", "seq_cst"],
                at_least: 1,
                what: "i64 swap at seq_cst",
            },
            Expected {
                needles: &["atomicrmw add", "i32", "seq_cst"],
                at_least: 2,
                what: "i32 incrementAndGet / addAndGet at seq_cst",
            },
            Expected {
                needles: &["atomicrmw add", "i64", "seq_cst"],
                at_least: 1,
                what: "i64 addAndGet at seq_cst",
            },
        ],
    );
}

#[test]
fn test_no_ordered_access_degrades_to_a_weaker_pairing_than_its_name() {
    let body = main_body();
    let loads = sites(&body, &["load atomic"]);
    assert!(!loads.is_empty(), "main holds no atomic load:\n{body}");
    assert!(
        loads
            .iter()
            .all(|l| l.contains(" acquire") || l.contains("seq_cst")),
        "an atomic load carries an ordering outside acquire / seq_cst:\n{}",
        loads.join("\n")
    );
    let stores = sites(&body, &["store atomic"]);
    assert!(!stores.is_empty(), "main holds no atomic store:\n{body}");
    assert!(
        stores
            .iter()
            .all(|l| l.contains(" release") || l.contains("seq_cst")),
        "an atomic store carries an ordering outside release / seq_cst:\n{}",
        stores.join("\n")
    );
}
