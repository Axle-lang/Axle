//! A name given to the object in a slot of a field still finds it after the slot is
//! stored into.
//!
//! ```text
//!  let k = shelf.cards[0];
//!  sum(k, replace(mut shelf))     `k` is evaluated first and read last
//! ```
//!
//! The store releases what it displaces only when no name may still lead into it. Each
//! case keeps such a name across the store, fills the freed blocks, then reads it. The
//! displaced object is kept, which is a leak: these programs are held to their answers and
//! not to their balance.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, AllocCounter};

const PRELUDE: &str = r#"
class Card {
    pub v : i32;
    Card(v : i32) { self.v = v; }
    drop() { self.v = -7; }
}

class Shelf {
    pub cards : Card[];
    Shelf() {
        self.cards = new Card[1 as i64];
        self.cards[0] = new Card(5);
    }
}

/// Displaces the card, then takes back the blocks a release left.
fn replace(mut shelf : Shelf) : i32 {
    shelf.cards[0] = new Card(2);
    var spent = 0;
    for i of 0..20 {
        let z = new Card(40 + i);
        spent = spent + z.v;
    }
    return spent - spent;
}

fn sum(card : Card, more : i32) : i32 { return card.v + more; }

fn readLate(card : Card, mut shelf : Shelf) : i32 {
    let nothing = replace(mut shelf);
    return card.v + nothing;
}
"#;

/// The number of the displaced card.
const KEPT: i32 = 5;

/// A program that reads the displaced card after `body` replaced it exits with [`KEPT`].
fn assert_kept(tag: &str, body: &str) {
    let source = format!(
        "{PRELUDE}\nfn main() : i32 {{ var shelf = new Shelf(); let k = shelf.cards[0]; {body} }}\n"
    );
    for level in [OptLevel::O0, OptLevel::O2] {
        let (code, stderr) = build_source_and_run_at(
            &source,
            AllocCounter::Uncounted,
            &format!("replaced_slot_{tag}"),
            level,
        );
        assert_eq!(code, Some(KEPT), "{tag} at {level:?}\n{stderr}");
    }
}

#[test]
fn test_read_of_a_name_that_waits_in_the_arguments_stays_valid() {
    assert_kept("argument", "return sum(k, replace(mut shelf));");
}

#[test]
fn test_read_of_a_choice_that_waits_in_the_arguments_stays_valid() {
    assert_kept(
        "choice",
        "return sum(k.v == 5 ? k : k, replace(mut shelf));",
    );
}

#[test]
fn test_read_by_a_callee_that_replaces_the_slot_first_stays_valid() {
    assert_kept("callee", "return readLate(k, mut shelf);");
}

#[test]
fn test_read_through_a_second_name_stays_valid() {
    assert_kept("second_name", "let q = k; replace(mut shelf); return q.v;");
}
