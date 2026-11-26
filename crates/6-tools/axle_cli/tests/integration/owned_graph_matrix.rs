//! The owned object graph across the tiers: a container built in place keeps its
//! children beside it only while nothing replaces one of them, whatever the
//! spelling of the replacement.
//!
//! Each program folds what it reads back into the shared log, so a wrong tier or
//! a lost store is a wrong count, and is held to as many releases as
//! allocations — a pair whose destructor was dropped while a replacement child
//! lived in it leaks that child.

use super::drop_support::assert_drop_count;

/// The classes every scenario builds pairs from, and the three ways a field of
/// a pair is replaced after construction.
const PAIR_CLASSES: &str = "
class Wrap {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}

class Pair {
    pub a : Wrap;
    pub b : Wrap;
    constructor(x : i32) {
        self.a = new Wrap(x);
        self.b = new Wrap(x + 1);
    }
    pub fn replaceFirst(mut self, own replacement : Wrap) : void { self.a = replacement; }
}

fn swapIn(mut target : Pair, own replacement : Wrap) : void { target.a = replacement; }
";

/// `body` after `PAIR_CLASSES`, the program's `scenario` adding what it computes
/// to the log.
fn scenario(body: &str) -> String {
    format!("{PAIR_CLASSES}\nfn scenario(mut log : Shared<Log>) : void {{\n{body}\n}}\n")
}

/// A pair whose first child is replaced through a parameter keeps its teardown.
#[test]
fn test_owned_graph_field_replaced_through_a_parameter_balances() {
    let source = scenario(
        "    let p = new Pair(3);
    swapIn(mut p, new Wrap(9));
    log.n = log.n + p.a.v + p.b.v;",
    );
    assert_drop_count("owned_graph_param_overwrite", 13, &source);
}

/// A method storing into its own field replaces the child of its receiver.
#[test]
fn test_owned_graph_field_replaced_by_a_method_balances() {
    let source = scenario(
        "    let p = new Pair(3);
    p.replaceFirst(new Wrap(9));
    log.n = log.n + p.a.v + p.b.v;",
    );
    assert_drop_count("owned_graph_method_overwrite", 13, &source);
}

/// A store through an alias of the pair is a store the per-body count never
/// ties to it.
#[test]
fn test_owned_graph_field_replaced_through_an_alias_balances() {
    let source = scenario(
        "    let p = new Pair(3);
    var q = p;
    q.a = new Wrap(9);
    log.n = log.n + p.a.v + p.b.v;",
    );
    assert_drop_count("owned_graph_alias_overwrite", 13, &source);
}

/// The control: fields written only at construction keep the promotion, and the
/// program still balances.
#[test]
fn test_owned_graph_written_only_at_construction_balances() {
    let source = scenario(
        "    let p = new Pair(3);
    log.n = log.n + p.a.v + p.b.v;",
    );
    assert_drop_count("owned_graph_construction_only", 7, &source);
}

/// A pair that is replaced into and a pair that never is, in one body: the
/// verdict belongs to each pair, so one refusal does not spread to its
/// neighbour and the neighbour's promotion does not excuse the first.
#[test]
fn test_owned_graph_refused_and_admitted_pairs_in_one_body_balance() {
    let source = scenario(
        "    let refused = new Pair(3);
    swapIn(mut refused, new Wrap(9));
    let kept = new Pair(5);
    log.n = log.n + refused.a.v + refused.b.v + kept.a.v + kept.b.v;",
    );
    assert_drop_count("owned_graph_mixed_pairs", 24, &source);
}

/// The same refusals inside a loop, where each round builds its own pair.
#[test]
fn test_owned_graph_replaced_pair_per_round_balances() {
    let source = scenario(
        "    for (i of 0..3) {
        let p = new Pair(i);
        swapIn(mut p, new Wrap(10));
        log.n = log.n + p.a.v + p.b.v;
    }",
    );
    assert_drop_count("owned_graph_per_round_overwrite", 36, &source);
}
