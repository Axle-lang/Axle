//! Which payloads are refused, off real front-end output.

use axle_hir_core::positions::{FieldIndex, VariantIndex};

use axle_hir::program::HirProgram;

use crate::tests;

const DEAL: &str = "class Card { pub v : i32; Card(v : i32) { self.v = v; } }
class Hand { pub cards : Card[]; Hand(own cards : Card[]) { self.cards = cards; } }
enum Deal { Full(Card[]), Two(Card[], i32, Card[]), Empty }
enum Other { Held(Card[]), Nothing }
fn one(v : i32) : Card[] { let a = new Card[1]; a[0] = new Card(v); return a; }
fn eat(own k : Card[]) : i32 { return k[0].v; }
fn look(k : Card[]) : i32 { return k[0].v; }
fn sum(d : Deal) : i32 {
    return match (d) {
        Deal::Full(a) => a[0].v, Deal::Two(a, n, b) => a[0].v + n + b[0].v, Deal::Empty => 0
    };
}
";
const NEW: &str = "let k = new Card[1]; k[0] = new Card(n);";
const BORROWED: &str = "let k = new Card[1]; k[0] = h.cards[0];";

const FULL: (usize, usize) = (0, 0);
const TWO_FIRST: (usize, usize) = (1, 0);
const TWO_LAST: (usize, usize) = (1, 2);

fn program(extra: &str, body: &str) -> HirProgram {
    tests::analyze_code_uninlined(&format!(
        "{DEAL}{extra}
fn take(h : Hand, c : bool, n : i32) : i32 {{ {body} }}
fn main() : i32 {{ let h = new Hand(one(7)); return take(h, true, 1); }}"
    ))
}

/// The refused payloads of the enum `name`, as (variant, field), in order.
fn refused_in(program: &HirProgram, name: &str) -> Vec<(usize, usize)> {
    let shared = program.ownership_proofs.shared_payload_arrays.iter();
    let of_enum = shared.filter(|payload| program.type_def(payload.enum_ty).name() == name);
    let position = |variant: VariantIndex, field: FieldIndex| (variant.index(), field.index());
    let mut refused: Vec<_> = of_enum
        .map(|payload| position(payload.variant, payload.field))
        .collect();
    refused.sort_unstable();
    refused
}

fn refused_by(body: &str) -> Vec<(usize, usize)> {
    refused_in(&program("", body), "Deal")
}

#[test]
fn test_payload_of_an_array_that_alone_holds_its_objects_is_kept() {
    let bodies = [
        "let d = Deal::Full(k); return sum(d);",
        "let j = k; let d = Deal::Full(j); return sum(d);",
        "let d = Deal::Full(c ? k : one(3)); return sum(d);",
        "let d = Deal::Full(match (n) { 0 => k, _ => one(3) }); return sum(d);",
        "if (c) { let d = Deal::Full(k); return sum(d); } return k[0].v;",
        "if (c) { return eat(own k); } let d = Deal::Full(k); return sum(d);",
        "let p = k[0]; let s = p.v; let d = Deal::Full(k); return s + sum(d);",
        "let s = look(k); k[0] = new Card(4); let d = Deal::Full(k); return s + sum(d);",
        "let d = Deal::Full(one(n)); return sum(d) + k[0].v;",
        "let d = Deal::Full([new Card(1), new Card(2)]); return sum(d) + k[0].v;",
        "let a = new Card(1); let d = Deal::Full([a]); return sum(d) + k[0].v;",
        "let d = Deal::Two(one(1), 2, k); return sum(d);",
    ];
    for body in bodies {
        assert_eq!(refused_by(&format!("{NEW} {body}")), [], "{body}");
    }
}

#[test]
fn test_payload_of_an_array_that_shares_an_object_is_refused() {
    let bodies = [
        "let d = Deal::Full(k); return sum(d);",
        "let j = k; let d = Deal::Full(j); return sum(d);",
        "let d = Deal::Full(c ? one(3) : k); return sum(d);",
        "if (c) { let d = Deal::Full(k); return sum(d); } return k[0].v;",
        "let s = k[0].v; let d = Deal::Full([h.cards[0]]); return s + sum(d);",
    ];
    for body in bodies {
        assert_eq!(refused_by(&format!("{BORROWED} {body}")), [FULL], "{body}");
    }
}

#[test]
fn test_payload_of_an_array_with_one_object_in_two_slots_is_refused() {
    let body = "let k = new Card[2]; k[0] = new Card(n); k[1] = k[0];
        let d = Deal::Full(k); return sum(d);";
    assert_eq!(refused_by(body), [FULL]);
}

/// Each field of a variant is asked apart: a shared object in one says nothing of the other.
#[test]
fn test_two_arrays_of_one_variant_are_judged_apart() {
    let last = format!("{BORROWED} let d = Deal::Two(one(1), 2, k); return sum(d);");
    assert_eq!(refused_by(&last), [TWO_LAST]);
    let first = format!("{BORROWED} let d = Deal::Two(k, 2, one(1)); return sum(d);");
    assert_eq!(refused_by(&first), [TWO_FIRST]);
}

/// One value of the enum refuses the payload, whatever the other ones hold.
#[test]
fn test_one_shared_array_refuses_the_payload_for_every_value() {
    let body = format!(
        "{BORROWED} let good = Deal::Full(one(1)); let bad = Deal::Full(k);
        return sum(good) + sum(bad);"
    );
    assert_eq!(refused_by(&body), [FULL]);
}

/// The object goes in, or comes out, by the name a pattern gives the array.
#[test]
fn test_array_named_by_a_pattern_must_stay_the_only_holder() {
    let program_of = |arm: &str| {
        let body = format!(
            "var g = new Hand(one(2));
            g.cards = one(3);
            var d = Deal::Full(one(n));
            match (d) {{ Deal::Full(a) => {{ {arm} }}, _ => {{}} }}
            return 1;"
        );
        program("", &body)
    };
    let kept = program_of("a[0].v = 3; g.cards[0].v = look(a);");
    assert_eq!(refused_in(&kept, "Deal"), []);
    for arm in ["a[0] = g.cards[0];", "g.cards[0] = a[0];"] {
        assert_eq!(refused_in(&program_of(arm), "Deal"), [FULL], "{arm}");
    }
}

/// The array leaves the enum whole, its objects with it.
#[test]
fn test_array_handed_on_whole_by_a_pattern_is_kept() {
    let bodies = [
        "let e = match (d) { Deal::Full(a) => Deal::Full(a), _ => Deal::Empty }; return sum(e);",
        "let b = match (d) { Deal::Full(a) => a, _ => one(3) }; return b[0].v;",
        "return match (d) { Deal::Full(a) => eat(own a), _ => 0 };",
    ];
    for body in bodies {
        let body = format!("let d = Deal::Full(one(n)); {body}");
        assert_eq!(refused_by(&body), [], "{body}");
    }
}

/// The array read out of a refused payload carries the shared object along.
#[test]
fn test_refusal_follows_the_array_into_another_enum() {
    let body = format!(
        "{BORROWED} let d = Deal::Full(k);
        let o = match (d) {{ Deal::Full(a) => Other::Held(a), _ => Other::Nothing }};
        return match (o) {{ Other::Held(b) => b[0].v, _ => 0 }};"
    );
    let program = program("", &body);
    assert_eq!(refused_in(&program, "Deal"), [FULL]);
    assert_eq!(refused_in(&program, "Other"), [FULL]);
}

/// An `own` parameter is as good as what its callers give.
#[test]
fn test_own_parameter_given_to_a_payload_asks_its_callers() {
    let wrap = "fn wrap(own k : Card[]) : Deal { return Deal::Full(k); }";
    let call = "return sum(wrap(own k));";
    let unique = program(wrap, &format!("{NEW} {call}"));
    assert_eq!(refused_in(&unique, "Deal"), []);
    let shared = program(wrap, &format!("{BORROWED} {call}"));
    assert_eq!(refused_in(&shared, "Deal"), [FULL]);
}

/// A function nothing calls puts nothing in the enum.
#[test]
fn test_own_parameter_of_a_function_nobody_calls_refuses_nothing() {
    let wrap = "fn wrap(own k : Card[]) : Deal { return Deal::Full(k); }";
    let body = format!("{NEW} let d = Deal::Full(k); return sum(d);");
    assert_eq!(refused_in(&program(wrap, &body), "Deal"), []);
}

/// A library does not see what its users put in the enum.
#[test]
fn test_library_refuses_every_payload() {
    let program = tests::analyze_code_uninlined(DEAL);
    assert_eq!(refused_in(&program, "Deal"), [FULL, TWO_FIRST, TWO_LAST]);
    assert_eq!(refused_in(&program, "Other"), [FULL]);
}

/// Numbers have nothing to release, and a counted handle pays its own count: the payload
/// is not asked about.
#[test]
fn test_payload_whose_slots_no_object_owns_is_not_asked() {
    let extra = "enum Bag { Numbers(i32[]), Handles(Shared<Card>[]), None }";
    let body = "let b = Bag::Numbers(new i32[3]); return c ? 1 : 0;";
    assert_eq!(refused_in(&program(extra, body), "Bag"), []);
}
