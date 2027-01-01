//! One object of an array lent to a function, off real front-end output: a store into its
//! slot still releases what it displaces, unless the function keeps the object or something
//! may replace it while the call is under way.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HAND: &str = "class Part { pub n : i32; Part(n : i32) { self.n = n; } }
class Card {
    pub v : i32; pub part : Part; pub parts : Part[];
    Card(v : i32) { self.v = v; self.part = new Part(v); self.parts = [new Part(v)]; }
    pub fn cost(self) : i32 { return self.v; }
    pub fn grow(mut self) : void { self.v += 1; }
    pub fn me(self) : Card { return self; }
}
struct Row { numbers : i32[]; name : i32; }
trait Judge { fn judge(self, card : Card) : i32; }
class Kind : Judge { Kind() { } pub fn judge(self, card : Card) : i32 { return card.v; } }
class Hand {
    pub cards : Card[]; pub rows : Row[]; pub turn : i32;
    Hand() { self.turn = 0; self.cards = new Card[2]; self.rows = new Row[2]; }
    pub fn deal(mut self) : i32 { self.cards[0] = new Card(2); return 0; }
    pub fn refill(mut self) : i32 { self.cards = new Card[2]; return 0; }
    pub fn write(mut self) : void { self.rows[0] = Row { numbers: new i32[3], name: 1 }; }
    pub fn count(self) : i32 { return self.cards[1].cost(); }
}
fn price(card : Card) : i32 { return card.v; }
fn relay(card : Card) : i32 { return price(card) + card.cost(); }
fn down(card : Card, n : i32) : i32 { if (n == 0) { return card.v; } return down(card, n - 1); }
fn add(card : Card, n : i32) : i32 { return card.v + n; }
fn late(n : i32, card : Card) : i32 { return card.v + n; }
fn both(one : Card, two : Card) : i32 { return one.v + two.v; }
fn weigh(part : Part) : i32 { return part.n; }
fn widen(mut card : Card) : void { card.v += 1; }
fn sum(row : Row, n : i32) : i32 { return row.numbers[0] + n; }
fn risky(card : Card) : i32 ! Exception { if (card.v > 3) { throw Exception(\"x\"); } return 0; }
";

/// How many of the stores into a slot made by `method` release what they displace, when
/// `job` runs `body` beside the functions `callee`.
fn released_beside(callee: &str, method: &str, body: &str) -> usize {
    let program = tests::analyze_code_uninlined(&format!(
        "{HAND}{callee}
fn job(mut hand : Hand, judge : Judge, i : i32) : i32 {{ hand.turn = i; {body} }}
fn main() : i32 {{ return 0; }}"
    ));
    tests::count_stmts(&program, method, |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    })
}

const DEAL: &str = "Hand.deal";

#[test]
fn test_lent_slot_a_callee_that_only_looks_changes_nothing() {
    let bodies = [
        "return price(hand.cards[0]);",
        "return hand.cards[i].cost();",
        "return relay(hand.cards[0]) + down(hand.cards[1], 3);",
        "return both(hand.cards[0], hand.cards[0]);",
        "return judge.judge(hand.cards[0]);",
        "return weigh(hand.cards[0].part);",
        "widen(mut hand.cards[0]); hand.cards[1].grow(); return 0;",
        "try { return risky(hand.cards[0]); } catch e : Exception { return 1; }",
        "for (k of 0..2) { hand.cards[k] = new Card(k); i32Of(price(hand.cards[k])); } return 0;",
    ];
    let callee = "fn i32Of(n : i32) : i32 { return n; }";
    for body in bodies {
        assert_eq!(released_beside(callee, DEAL, body), 1, "{body}");
    }
}

/// The other arguments run while the object is in hand.
#[test]
fn test_lent_slot_an_argument_that_changes_nothing_is_cleared() {
    let bodies = [
        "return add(hand.cards[0], price(hand.cards[1]));",
        "return add(hand.cards[0], hand.count() + i * 2);",
        "return late(hand.deal(), hand.cards[0]);",
        "return late(hand.refill(), hand.cards[0]);",
    ];
    for body in bodies {
        assert_eq!(released_beside("", DEAL, body), 1, "{body}");
    }
}

#[test]
fn test_lent_slot_a_later_argument_that_may_replace_it_leaves_it_alone() {
    let bodies = [
        "return add(hand.cards[0], hand.deal());",
        "return add(hand.cards[0], hand.refill());",
        "return add(hand.cards[0], 1 + add(hand.cards[1], hand.deal()));",
        "return add(hand.cards[0], i > 0 ? hand.deal() : 1);",
        "return add(hand.cards[0], hand.count() + hand.deal());",
    ];
    for body in bodies {
        assert_eq!(released_beside("", DEAL, body), 0, "{body}");
    }
}

/// The same hazard over an array of structs, whose slots hold a buffer and no object.
#[test]
fn test_lent_slot_a_struct_in_a_slot_follows_the_same_rule() {
    let rewrite = "fn rewrite(mut hand : Hand) : i32 { hand.write(); return 0; }";
    let cases = [
        ("return sum(hand.rows[0], i);", 1),
        ("return sum(hand.rows[0], rewrite(mut hand));", 0),
    ];
    for (body, released) in cases {
        let by_the_slot = released_beside(rewrite, "Hand.write", body);
        assert_eq!(by_the_slot, released, "{body}");
    }
}

/// The callee reaches the slot a second time, through the hand.
#[test]
fn test_lent_slot_a_callee_that_may_replace_it_leaves_it_alone() {
    let callees = [
        "fn act(card : Card, mut hand : Hand) : i32 { hand.deal(); return card.v; }",
        "fn act(card : Card, mut hand : Hand) : i32 { hand.cards[0] = new Card(3); return card.v; }",
        "fn act(card : Card, mut hand : Hand) : i32 { hand.refill(); return card.v; }",
        "fn deep(card : Card, mut hand : Hand) : i32 { hand.deal(); return card.v; }
fn act(card : Card, mut hand : Hand) : i32 { return deep(card, mut hand); }",
    ];
    for callee in callees {
        let released = released_beside(callee, DEAL, "return act(hand.cards[0], mut hand);");
        assert_eq!(released, 0, "{callee}");
    }
}

/// Somebody else holds the object once the call is over.
#[test]
fn test_lent_slot_an_object_kept_or_handed_back_is_left_alone() {
    let cases = [
        (
            "",
            "let kept = hand.cards[0].me(); hand.deal(); return kept.v;",
        ),
        (
            "fn take(card : Card, mut all : Part[]) : void { all[0] = card.parts[0]; }",
            "var all = new Part[1]; take(hand.cards[0], mut all); return all[0].n;",
        ),
        (
            "fn part(card : Card) : Part { return card.part; }",
            "let kept = part(hand.cards[0]); hand.deal(); return kept.n;",
        ),
    ];
    for (callee, body) in cases {
        assert_eq!(released_beside(callee, DEAL, body), 0, "{callee} {body}");
    }
}

/// Nobody can say what a function value runs.
#[test]
fn test_lent_slot_an_unknown_callee_leaves_it_alone() {
    let program = tests::analyze_code_uninlined(&format!(
        "{HAND}fn job(hand : Hand, run : (Card) => i32) : i32 {{ return run(hand.cards[0]); }}
fn main() : i32 {{ return 0; }}"
    ));
    let released = tests::count_stmts(&program, DEAL, |kind| {
        matches!(kind, HirStmtKind::ReclaimSlot { .. })
    });
    assert_eq!(released, 0);
}

/// Whether `job` releases the object its own array loses, with `between` in between.
fn local_store_releases(between: &str) -> bool {
    let body = format!(
        "var mine = new Card[1]; mine[0] = new Card(1); {between} mine[0] = new Card(2); return mine[0].v;"
    );
    released_beside("", "job", &body) > 0
}

#[test]
fn test_lent_slot_of_a_local_array_is_cleared_when_nobody_keeps_it() {
    assert!(local_store_releases("let n = price(mine[0]);"));
    assert!(local_store_releases(
        "let n = add(mine[0], mine[0].cost());"
    ));
    assert!(!local_store_releases(
        "let kept = mine[0].me(); let n = kept.v;"
    ));
}
