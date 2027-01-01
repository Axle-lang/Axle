//! Twins over which functions suspend: a wait in a body, a call that reaches a
//! wait, a recursive cycle with or without a wait in it, and a trait slot whose
//! declarer waits or does not. Each pair differs in that one fact.

use crate::call::from_hir::TraitPolicy;
use crate::call::suspending::derive;
use crate::call::trait_rows::TraitRows;
use crate::test_support::analyze_code;

/// Whether the function named `function` in `source` suspends its caller's task.
fn suspends_in(source: &str, function: &str) -> bool {
    let program = analyze_code(source).unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
    let rows = TraitRows::of(&program);
    let traits = TraitPolicy::Expand(&rows);
    let frames = derive(&program, traits).expect("the test graph is well formed");
    let f = program
        .functions
        .iter()
        .find(|f| f.name == function)
        .expect("the fixture declares it");
    frames.suspends(f.id)
}

const ADD: &str = "fn add(a : i32, b : i32) : i32 { return a + b; }\n";

#[test]
fn test_suspends_a_function_that_sleeps_suspends() {
    let source =
        format!("{ADD}fn nap() : i32 {{ sleep(1); return 1; }}\nfn main() : i32 {{ return 0; }}");
    assert!(suspends_in(&source, "nap"));
}

#[test]
fn test_suspends_a_function_that_only_adds_does_not_suspend() {
    let source =
        format!("{ADD}fn pure() : i32 {{ return add(1, 2); }}\nfn main() : i32 {{ return 0; }}");
    assert!(!suspends_in(&source, "pure"));
}

#[test]
fn test_suspends_a_caller_of_a_sleeping_function_suspends_through_it() {
    let source = format!(
        "{ADD}fn nap() : i32 {{ sleep(1); return 1; }}\nfn mid() : i32 {{ return nap(); }}\nfn top() : i32 {{ return mid(); }}\nfn main() : i32 {{ return 0; }}"
    );
    assert!(suspends_in(&source, "top"));
}

#[test]
fn test_suspends_a_caller_of_a_pure_chain_does_not_suspend() {
    let source = format!(
        "{ADD}fn mid() : i32 {{ return add(1, 2); }}\nfn top() : i32 {{ return mid(); }}\nfn main() : i32 {{ return 0; }}"
    );
    assert!(!suspends_in(&source, "top"));
}

#[test]
fn test_suspends_a_recursive_cycle_with_a_wait_suspends_every_member() {
    let source = "fn ping(n : i32) : i32 { if (n > 0) { return pong(n - 1); } sleep(1); return 0; }
fn pong(n : i32) : i32 { return ping(n); }
fn main() : i32 { return 0; }";
    assert!(suspends_in(source, "ping"));
    assert!(suspends_in(source, "pong"));
}

#[test]
fn test_suspends_a_recursive_cycle_without_a_wait_suspends_no_member() {
    let source = "fn lull(n : i32) : i32 { if (n > 0) { return hush(n - 1); } return 0; }
fn hush(n : i32) : i32 { return lull(n); }
fn main() : i32 { return 0; }";
    assert!(!suspends_in(source, "lull"));
    assert!(!suspends_in(source, "hush"));
}

#[test]
fn test_suspends_a_trait_call_whose_declarer_sleeps_suspends() {
    let source = "trait Rests { fn rest(self) : i32; }
class Cat : Rests { pub(file) n : i32; Cat() { self.n = 1; } pub fn rest(self) : i32 { sleep(1); return self.n; } }
fn through_a_trait(r : Rests) : i32 { return r.rest(); }
fn main() : i32 { return 0; }";
    assert!(suspends_in(source, "through_a_trait"));
}

#[test]
fn test_suspends_a_trait_call_whose_declarer_does_not_sleep_does_not_suspend() {
    let source = "trait Rests { fn rest(self) : i32; }
class Still : Rests { pub(file) n : i32; Still() { self.n = 1; } pub fn rest(self) : i32 { return self.n; } }
fn through_a_trait(r : Rests) : i32 { return r.rest(); }
fn main() : i32 { return 0; }";
    assert!(!suspends_in(source, "through_a_trait"));
}
