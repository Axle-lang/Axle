//! What an `own` argument may be read out of: each refusal sits beside the program one
//! gesture away that is accepted.

use crate::tests::raised_codes;

const TYPES: &str = "class Card { pub v : i32; pub next : Card | null;
    Card(v : i32) { self.v = v; self.next = null; } }
class Deck {
    pub cards : Card[]; pub rows : Card[][]; pub counts : i32[];
    pub names : string[]; pub shared : Shared<Card>[];
    Deck() { self.cards = [new Card(2)]; self.rows = [[new Card(3)]]; self.counts = [4];
        self.names = [\"a\"]; self.shared = [share new Card(5)]; }
    pub fn all(self) : Card[] { return self.cards; }
    pub fn made(self) : Card { return new Card(self.cards[0].v); } }
fn eat(own c : Card) : i32 { return c.v; }
fn count(own n : i32) : i32 { return n; }
fn name(own s : string) : i32 { return 1; }
fn hold(own h : Shared<Card>) : i32 { return h.v; }
fn look(c : Card) : i32 { return c.v; }
";

const E0504: &str = "E0504";

/// The bodies of `job`, declared with `params`, that do not raise E0504.
fn not_refused<'b>(params: &str, bodies: &[&'b str]) -> Vec<&'b str> {
    let source = |body: &str| format!("{TYPES}fn job({params}) : i32 {{ {body} }}");
    let is_missed = |body: &&&str| !raised_codes(&source(body)).contains(&E0504);
    bodies.iter().filter(is_missed).copied().collect()
}

/// The bodies of `job`, declared with `params`, that raise anything, with what they raise.
fn refused<'b>(params: &str, bodies: &[&'b str]) -> Vec<(&'b str, Vec<&'static str>)> {
    let source = |body: &str| format!("{TYPES}fn job({params}) : i32 {{ {body} }}");
    let raised = bodies
        .iter()
        .map(|body| (*body, raised_codes(&source(body))));
    raised.filter(|(_, codes)| !codes.is_empty()).collect()
}

#[test]
fn test_transfer_of_a_slot_of_a_borrowed_object_is_refused() {
    let bodies = [
        "return eat(own d.cards[0]);",
        "return eat(own d.rows[0][0]);",
        "let i = 0; return eat(own d.cards[i]);",
        "let k = d.cards[0]; return eat(own k);",
        "let k = d.cards[0]; let l = k; return eat(own l);",
        "let row = d.rows[0]; return eat(own row[0]);",
        "let a = d.all(); return eat(own a[0]);",
        "let a = d.all(); let k = a[0]; return eat(own k);",
        "let e = d; return eat(own e.cards[0]);",
        "var k = new Card(1); if (d.cards[0].v > 1) { k = d.cards[0]; } return eat(own k);",
    ];
    assert_eq!(not_refused("d : Deck", &bodies), [""; 0]);
}

#[test]
fn test_transfer_of_a_slot_of_a_borrowed_array_is_refused() {
    let bodies = [
        "return eat(own xs[0]);",
        "let k = xs[0]; return eat(own k);",
        "for (k of xs) { return eat(own k); } return 0;",
    ];
    assert_eq!(not_refused("xs : Card[]", &bodies), [""; 0]);
}

/// A slot of a `mut` parameter is refused where it is read, and not under a name: the
/// function may have filled the slot again before it gives the old object.
#[test]
fn test_transfer_out_of_a_mut_parameter_is_refused_in_place_only() {
    let params = "mut d : Deck";
    assert_eq!(
        not_refused(params, &["return eat(own d.cards[0]);"]),
        [""; 0]
    );
    let swap = "let k = d.cards[0]; d.cards[0] = new Card(9); return eat(own k);";
    assert_eq!(refused(params, &[swap]), []);
}

#[test]
fn test_transfer_of_what_the_function_owns_or_copies_is_accepted() {
    let borrowed = [
        "return look(d.cards[0]);",
        "return count(d.counts[0]);",
        "return name(d.names[0]);",
        "return hold(d.shared[0]);",
        "let k = d.names[0]; return name(k);",
        "return eat(new Card(d.cards[0].v));",
        "let k = d.made(); return eat(own k);",
        "let k = new Card(d.cards[0].v); return eat(own k);",
        "var k = d.cards[0]; k = new Card(1); return eat(own k);",
        "let a = [new Card(1)]; return eat(own a[0]);",
    ];
    assert_eq!(refused("d : Deck", &borrowed), []);
    assert_eq!(
        refused("own d : Deck", &["return eat(own d.cards[0]);"]),
        []
    );
}
