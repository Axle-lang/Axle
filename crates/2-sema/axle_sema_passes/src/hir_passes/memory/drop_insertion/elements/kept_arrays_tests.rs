//! An array given away on some paths, off real front-end output: the release under its drop
//! flag empties the slots where nobody else holds their objects, and there only.

use crate::tests::{self, FreeArrays};

const HAND: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Hand { pub cards : Card[]; Hand(own cards : Card[]) { self.cards = cards; } }
enum Deal { Full(Card[]), Empty }
fn one(v : i32) : Card[] { let a = new Card[1]; a[0] = new Card(v); return a; }
fn eat(own k : Card[]) : i32 { return k[0].v; }
fn look(k : Card[]) : i32 { return k[0].v; }
";

/// The arrays `take` frees when it runs `body` after filling `k`.
fn freed_by(body: &str) -> FreeArrays {
    freed_after("let k = new Card[1]; k[0] = new Card(n);", body)
}

fn freed_after(filling: &str, body: &str) -> FreeArrays {
    let program = tests::analyze_code_uninlined(&format!(
        "{HAND}fn take(mut h : Hand, c : bool, n : i32) : i32 {{
    h.cards = one(n);
    {filling}
    {body}
}}
fn main() : i32 {{ return 0; }}"
    ));
    FreeArrays::of(&program, "take")
}

#[test]
fn test_array_given_on_one_path_releases_its_objects_on_the_other() {
    let bodies = [
        "if (c) { h.cards = k; } return 0;",
        "if (c) { h.cards = k; } else { h.cards = one(3); } return 0;",
        "h.cards = c ? k : one(3); return 0;",
        "h.cards = match (n) { 0 => k, _ => one(3) }; return 0;",
        "var got = 0; if (c) { got = eat(own k); } return got;",
        "if (c) { let other = new Hand(own k); return other.cards[0].v; } return 0;",
        "if (c) { let d = Deal::Full(k); return 1; } return 0;",
        "for (i of 0..3) { if (c && i == 1) { h.cards = k; break; } } return 0;",
    ];
    for body in bodies {
        let freed = freed_by(body);
        assert!(freed.walking >= 1, "{body}");
        assert_eq!(freed.bare, 0, "{body}");
    }
}

/// What is read, lent or named before the array leaves keeps nothing of it.
#[test]
fn test_array_looked_at_before_it_is_given_releases_its_objects() {
    let bodies = [
        "let seen = look(k); if (c) { h.cards = k; } return seen;",
        "let p = k[0]; if (c) { h.cards = k; } return p.v;",
        "k[0].v = 9; if (c) { h.cards = k; } return 0;",
        "k[0] = new Card(5); if (c) { h.cards = k; } return 0;",
    ];
    for body in bodies {
        assert_eq!(freed_by(body).bare, 0, "{body}");
    }
}

/// An object of the array has a holder besides it, on the path that keeps the array too.
#[test]
fn test_array_sharing_an_object_leaves_its_slots_on_every_path() {
    let shared = [
        "let k = new Card[1]; k[0] = h.cards[0];",
        "let k = new Card[2]; k[0] = new Card(n); k[1] = k[0];",
    ];
    for filling in shared {
        let freed = freed_after(filling, "if (c) { return eat(own k); } return 0;");
        assert!(freed.bare >= 1, "{filling}");
    }
}

/// The name placed in the literal keeps its own release, so the slots are left to it.
#[test]
fn test_array_literal_of_a_name_leaves_the_object_to_that_name() {
    let filling = "let first = new Card(n); let k : Card[] = [first];";
    let freed = freed_after(filling, "if (c) { return eat(own k); } return 0;");
    assert_eq!(
        freed.walking, 1,
        "the array `h.cards` held before, and no other"
    );
}
