//! What a function returns through a call to itself is the caller's to release, and
//! the callee releases nothing it returned.
//!
//! The verdict of such a function rests on itself, so it has to hold through the call
//! graph's fixpoint, not on one body. Each refusal here is the twin of a proof: one
//! path that hands out somebody else's storage, anywhere on the cycle, takes the
//! release back from every caller.

use axle_hir_core::verdict::ReturnedStorage::{self, FreshAlloc, Unproven};

use crate::tests::{self, array_releases_in};

const REC: &str = "fn rec(n : i64) : i64[] {
    if (n == 0) { return new i64[1]; }
    return rec(n - 1);
}
";

/// The declarations the fixtures share.
const SHARED: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Node {
    pub v : i32;
    pub next : Node | null;
    Node(v : i32, own next : Node | null) { self.v = v; self.next = next; }
}
fn main() : i32 { return 0; }
";

/// What a caller of `name` is left holding.
fn handed_by(name: &str, functions: &str) -> ReturnedStorage {
    let program = tests::analyze_code_uninlined(&format!("{SHARED}{functions}"));
    *tests::user_fn(&program, name).returned_storage
}

#[test]
fn test_recursive_fresh_return_is_not_released_by_the_recursive_callee() {
    let pinned_local = "fn plain(n : i64) : i64 {
    var a : i64[] = new i64[n];
    let p : i64[] = a;
    return p[0];
}
";
    let body = format!("{REC}{pinned_local}");
    assert_eq!(array_releases_in("rec", &body), 0);
    assert_eq!(array_releases_in("plain", &body), 1);
}

/// A parameter the callee takes `own` is handed back by `return`, so the caller
/// owns the buffer and the callee releases nothing.
#[test]
fn test_own_parameter_returned_is_handed_to_the_caller_not_released_by_the_callee() {
    let body = "fn echo(own b : i64[]) : i64[] { return b; }
fn useEcho(n : i64) : i64 { let a : i64[] = echo(new i64[n]); return a[0]; }
";
    assert_eq!(array_releases_in("echo", body), 0);
    assert_eq!(array_releases_in("useEcho", body), 1);
}

#[test]
fn test_recursive_fresh_return_is_released_by_its_caller() {
    let callers = "fn direct(n : i64) : i64 { let a : i64[] = rec(n); a[0] = n; return a[0]; }
fn named(n : i64) : i64[] {
    if (n == 0) { return new i64[1]; }
    let inner : i64[] = named(n - 1);
    return inner;
}
fn second(n : i64) : i64 { let a : i64[] = named(n); a[0] = n; return a[0]; }
";
    let body = format!("{REC}{callers}");
    assert_eq!(array_releases_in("direct", &body), 1);
    assert_eq!(array_releases_in("named", &body), 0);
    assert_eq!(array_releases_in("second", &body), 1);
}

/// The other paths of a recursive function decide what it hands over.
#[test]
fn test_recursive_return_takes_the_verdict_of_its_other_paths() {
    let cases = [
        (
            "an object made at the bottom",
            "fn f(n : i32) : Card { if (n == 0) { return new Card(1); } return f(n - 1); }",
            FreshAlloc,
        ),
        (
            "a list that takes its own tail in",
            "fn f(n : i32) : Node {
    if (n == 0) { return new Node(0, null); }
    return new Node(n, f(n - 1));
}",
            FreshAlloc,
        ),
        (
            "null at the bottom",
            "fn f(n : i32) : Card | null {
    if (n == 0) { return null; }
    if (n == 1) { return new Card(1); }
    return f(n - 1);
}",
            FreshAlloc,
        ),
        (
            "a choice between two deeper calls",
            "fn f(n : i32) : Card {
    if (n < 2) { return new Card(n); }
    return n > 9 ? f(n - 1) : f(n - 2);
}",
            FreshAlloc,
        ),
        (
            "a field of a parameter at the bottom",
            "fn f(n : Node, k : i32) : Node | null {
    if (k == 0) { return n.next; }
    if (k == 1) { return new Node(1, null); }
    return f(n, k - 1);
}",
            Unproven,
        ),
    ];
    for (what, function, expected) in cases {
        assert_eq!(handed_by("f", function), expected, "{what}");
    }
}

/// One function of a ring that hands out a field takes the release back from the callers
/// of all three, whichever of them it is.
#[test]
fn test_recursive_ring_falls_whole_with_its_one_borrowed_path() {
    const RING: usize = 3;
    let ring = |borrowing: Option<usize>| -> String {
        let member = |index: usize| {
            let next = (index + 1) % RING;
            let bottom = match borrowing == Some(index) {
                true => "n.next",
                false => "new Node(1, null)",
            };
            format!(
                "fn f{index}(n : Node, k : i32) : Node | null {{
    if (k == 0) {{ return {bottom}; }}
    return f{next}(n, k - 1);
}}
"
            )
        };
        (0..RING).map(member).collect()
    };
    let verdicts = |source: &str| -> Vec<ReturnedStorage> {
        (0..RING)
            .map(|index| handed_by(&format!("f{index}"), source))
            .collect()
    };
    assert_eq!(verdicts(&ring(None)), [FreshAlloc; RING]);
    for borrowing in 0..RING {
        let source = ring(Some(borrowing));
        assert_eq!(verdicts(&source), [Unproven; RING], "f{borrowing}");
    }
}

/// A caller outside the cycle takes the verdict of the cycle.
#[test]
fn test_recursive_verdict_reaches_the_callers_outside_the_cycle() {
    let functions = "fn inside(n : i32) : Card {
    if (n == 0) { return new Card(1); }
    return inside(n - 1);
}
fn outside(n : i32) : Card { return inside(n); }
fn lent(h : Node, n : i32) : Node | null {
    if (n == 0) { return h.next; }
    return lent(h, n - 1);
}
fn relay(h : Node, n : i32) : Node | null {
    if (n == 7) { return new Node(1, null); }
    return lent(h, n);
}
";
    assert_eq!(handed_by("outside", functions), FreshAlloc);
    assert_eq!(handed_by("relay", functions), Unproven);
}
