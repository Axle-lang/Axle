//! Every store onto an owning target carries the verdict of the reclaim that
//! examined it. A store left without one is an internal error, so each shape
//! here compiles only because a reclaim filed for it.

use super::analyze_code;

const NODE: &str = "class Node {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
}
";

/// The internal-error messages `source` raises, empty when it analyses.
fn internal_errors(source: &str) -> Vec<String> {
    match analyze_code(&format!("{NODE}{source}")) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| format!("{e:?}")).collect(),
    }
}

#[test]
fn test_store_verdicts_constructor_first_store_displaces_nothing() {
    let errors = internal_errors(
        "class Holder {
    pub node : Node;
    constructor(n : i32) { self.node = new Node(n); }
}
fn main() : i32 { let h = new Holder(3); return h.node.n; }",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_store_verdicts_constructor_store_after_a_branch_store_is_declared() {
    let errors = internal_errors(
        "class Holder {
    pub node : Node;
    constructor(c : i32) {
        if (c > 1) { self.node = new Node(c); }
        self.node = new Node(2);
    }
}
fn main() : i32 { let h = new Holder(3); return h.node.n; }",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_store_verdicts_nullable_coalescing_store_is_declared() {
    let errors = internal_errors(
        "fn main() : i32 {
    let filler : Node = new Node(5);
    var s : Node | null = null;
    s ??= filler;
    if (s == null) { return 1; }
    return s.n;
}",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_store_verdicts_local_rebound_to_another_local_is_declared() {
    let errors = internal_errors(
        "fn main() : i32 {
    let p = new Node(1);
    var q : Node | null = null;
    q = p;
    if (q == null) { return 1; }
    return q.n;
}",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_store_verdicts_store_into_a_returned_borrowed_param_is_declared() {
    let errors = internal_errors(
        "fn f(a : i32[]) : i32[] {
    var curA = a;
    curA = new i32[2];
    return curA;
}
fn main() : i32 {
    let x : i32[] = new i32[4];
    let r : i32[] = f(x);
    return (r.length - 2) as i32;
}",
    );
    assert!(errors.is_empty(), "{errors:?}");
}

#[test]
fn test_store_verdicts_buffer_element_store_is_declared() {
    let errors = internal_errors(
        "fn main() : i32 {
    var a : i32[][] = new i32[][2];
    a[0] = new i32[4];
    a[0][0] = 1;
    return a[0][0];
}",
    );
    assert!(errors.is_empty(), "{errors:?}");
}
