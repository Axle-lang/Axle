//! Which stores replace a value somebody still reads the inside of, off real front-end
//! output.

use super::{held_parts, PartHolder};
use crate::hir_passes::memory::drop_insertion::test_support::with_program_tables;
use crate::tests::{self, user_fn};

const HOLDER: &str = "class Part { pub value : i32; Part(value : i32) { self.value = value; } }
class Holder {
    pub part : Part;
    pub cells : i32[];
    Holder(value : i32) { self.part = new Part(value); self.cells = new i32[4]; }
}
struct Pack { part : Part; }
enum Slot { Full(Part), Empty }
@inline(never)
fn eat(own h : Holder) : i32 { return h.part.value; }
@inline(never)
fn keep(own p : Part) : i32 { return p.value; }
@inline(never)
fn build(h : Holder) : Part { return new Part(h.part.value); }
@inline(never)
fn valueOf(p : Part) : i32 { return p.value; }
";

/// Who holds a part of what the stores of `fn job(c : bool) : i32 { <body> }` displace.
///
/// Read off the finished program, where the releases already stand: they are statements,
/// and name no part.
fn part_holders(body: &str) -> Vec<PartHolder> {
    let program = tests::analyze_code_uninlined(&format!(
        "{HOLDER}fn job(c : bool) : i32 {{ {body} }}\nfn main() : i32 {{ return job(true); }}"
    ));
    with_program_tables(&program, |tables| {
        let parts = held_parts(user_fn(&program, "job"), tables.callee_returns());
        parts.read_past.into_values().collect()
    })
}

fn replaces_under_a_reader(body: &str) -> bool {
    part_holders(body).contains(&PartHolder::AName)
}

#[test]
fn test_stores_read_past_a_part_read_after_the_store_is_listed() {
    let bodies = [
        "var h = new Holder(1); let p = h.part; h = new Holder(2); return p.value;",
        "var h = new Holder(1); let p = h.part; if (c) { h = new Holder(2); } return valueOf(p);",
        "var h = new Holder(1); let cells = h.cells; h = new Holder(2); return cells[0];",
        // Through a second name.
        "var h = new Holder(1); let p = h.part; let q = p; h = new Holder(2); return q.value;",
        // The name is older than the store.
        "var last = new Part(0); var h = new Holder(1); last = h.part; h = new Holder(2); return last.value;",
        // The next turn reads what this one replaces, at the last statement of the body.
        "var h = new Holder(1); let p = h.part; var s = 0; for i of 0..3 { s += p.value; h = new Holder(i); } return s;",
        // The store of the next turn, though the name is given after this one.
        "var last = new Part(0); var h = new Holder(1); for i of 0..3 { h = new Holder(i); last = h.part; } return last.value;",
        // Only some branches read the part.
        "var h = new Holder(1); let p = c ? h.part : new Part(4); h = new Holder(2); return p.value;",
        // A `defer` reads it on the way out.
        "var h = new Holder(1); let p = h.part; defer valueOf(p); h = new Holder(2); return 0;",
        // The loop holds what it iterates.
        "var h = new Holder(1); var s = 0; for (e of h.cells) { h = new Holder(2); s += e; } return s;",
        // A literal is made here, and holds what was read.
        "var p = Pack { part: new Part(1) }; let parts = [p.part]; p = Pack { part: new Part(2) }; return parts[0].value;",
        // A payload read in place.
        "var s = Slot::Full(new Part(3)); let p = match s { Slot::Full(n) => n, Slot::Empty => new Part(0) }; s = Slot::Empty; return p.value;",
        // What a pattern binds, in the arm that replaces the value.
        "var s = Slot::Full(new Part(3)); match (s) { Slot::Full(n) => { s = Slot::Empty; return n.value; } _ => {} } return 0;",
        "var s = Slot::Full(new Part(3)); return match (s) { Slot::Full(n) => { s = Slot::Empty; valueOf(n); } _ => 0 };",
        "var s = Slot::Full(new Part(3)); return 1 + match (s) { Slot::Full(n) => { s = Slot::Empty; valueOf(n); } _ => 0 };",
        "var s = Slot::Full(new Part(3)); match (s) { all => { s = Slot::Empty; return match (all) { Slot::Full(n) => n.value, _ => 0 }; } }",
        // Named again in the arm, or read again by a loop of the arm.
        "var s = Slot::Full(new Part(3)); match (s) { Slot::Full(n) => { let q = n; s = Slot::Empty; return q.value; } _ => {} } return 0;",
        "var s = Slot::Full(new Part(3)); var t = 0; match (s) { Slot::Full(n) => { for i of 0..3 { t += n.value; s = Slot::Empty; } } _ => {} } return t;",
        // Kept by a name older than the `match`.
        "var last = new Part(0); var s = Slot::Full(new Part(3)); match (s) { Slot::Full(n) => { last = n; } _ => {} } s = Slot::Empty; return last.value;",
    ];
    for body in bodies {
        assert!(replaces_under_a_reader(body), "{body}");
    }
}

#[test]
fn test_stores_read_past_a_part_nobody_reads_again_is_not_listed() {
    let bodies = [
        "var h = new Holder(1); h = new Holder(2); return h.part.value;",
        "var h = new Holder(1); let p = h.part; let n = p.value; h = new Holder(2); return n;",
        // The value of the store is the last reader: it runs first.
        "var h = new Holder(1); let p = h.part; h = new Holder(p.value); return h.part.value;",
        // Read out of the new value.
        "var h = new Holder(1); h = new Holder(2); let p = h.part; return p.value;",
        // A name of one turn.
        "var h = new Holder(1); var s = 0; for i of 0..3 { let p = h.part; s += p.value; h = new Holder(i); } return s;",
        // A number is a copy, and so is what a call makes.
        "var h = new Holder(1); let n = h.part.value; h = new Holder(2); return n;",
        "var h = new Holder(1); let p = build(h); h = new Holder(2); return p.value;",
        // The arm reads what it bound, then replaces the value: a state machine.
        "var s = Slot::Full(new Part(3)); var t = 0; for i of 0..3 { match (s) { Slot::Full(n) => { t += n.value; s = Slot::Empty; } _ => { s = Slot::Full(new Part(i)); } } } return t;",
        // Another arm replaces it, on either side.
        "var s = Slot::Full(new Part(3)); match (s) { Slot::Empty => { s = Slot::Full(new Part(4)); } Slot::Full(n) => { return n.value; } } return 0;",
        "var s = Slot::Full(new Part(3)); match (s) { Slot::Full(n) => { return n.value; } Slot::Empty => { s = Slot::Full(new Part(4)); } } return 0;",
        // The `match` comes after the store.
        "var s = Slot::Full(new Part(3)); s = Slot::Full(new Part(4)); return match (s) { Slot::Full(n) => n.value, _ => 0 };",
        // The whole value is followed by the ledger.
        "var h = new Holder(1); let k = h; h = new Holder(2); return k.part.value;",
    ];
    for body in bodies {
        assert!(!replaces_under_a_reader(body), "{body}");
    }
}

/// The part has an owner of its own from then on, whenever the store runs.
#[test]
fn test_stores_read_past_a_part_given_to_an_owner_is_owned() {
    let start =
        "var h = new Holder(1); if (c) { eat(own h); h = new Holder(5); } var k = new Holder(7);";
    let bodies = [
        "k.part = h.part; h = new Holder(2); return h.part.value;",
        "let p = h.part; k.part = p; h = new Holder(2); return h.part.value;",
        "let p = h.part; h = new Holder(2); k.part = p; return h.part.value;",
        "let p = h.part; let q = p; h = new Holder(2); k.part = q; return h.part.value;",
        "let p = h.part; h = new Holder(2); return keep(own p);",
    ];
    for body in bodies {
        let holders = part_holders(&format!("{start} {body}"));
        assert!(
            holders.contains(&PartHolder::AnOwner),
            "{body}: {holders:?}"
        );
    }
}

#[test]
fn test_stores_read_past_a_part_only_lent_has_no_owner() {
    let bodies = [
        "var h = new Holder(1); let p = h.part; h = new Holder(valueOf(p)); return h.part.value;",
        "var h = new Holder(1); let p = h.part; let q = Pack { part: p }; h = new Holder(2); return q.part.value;",
        "var h = new Holder(1); var k = new Holder(7); k.part = build(h); h = new Holder(2); return k.part.value;",
    ];
    for body in bodies {
        let holders = part_holders(body);
        assert!(
            !holders.contains(&PartHolder::AnOwner),
            "{body}: {holders:?}"
        );
    }
}

/// Whether something read out of the name `h` was given to an owner.
fn gives_a_part_of_h(body: &str) -> bool {
    let program = tests::analyze_code_uninlined(&format!(
        "{HOLDER}fn job(c : bool) : i32 {{ {body} }}\nfn main() : i32 {{ return job(true); }}"
    ));
    let job = user_fn(&program, "job");
    let mut locals = job.locals.iter();
    let h = locals.find(|local| local.name == "h");
    let h = h.expect("the fixture declares `h`").id;
    with_program_tables(&program, |tables| {
        let parts = held_parts(job, tables.callee_returns());
        parts.given_out_of.contains(&h)
    })
}

#[test]
fn test_held_parts_tell_the_names_a_part_of_which_was_given() {
    // Given away and filled again on one path, `h` may part with its field.
    let start =
        "var h = new Holder(1); if (c) { eat(own h); h = new Holder(5); } let k = new Holder(7);";
    let given = [
        "k.part = h.part; h = new Holder(2); return 0;",
        "let p = h.part; k.part = p; h = new Holder(2); return 0;",
        "k.part = c ? h.part : new Part(3); return 0;",
        "let p = h.part; h = new Holder(2); return keep(own p);",
    ];
    for body in given.map(|body| format!("{start} {body}")) {
        assert!(gives_a_part_of_h(&body), "{body}");
    }
    let kept = [
        "let h = new Holder(1); let p = h.part; return p.value;",
        "let h = new Holder(1); let k = new Holder(2); k.part = build(h); return 0;",
        "let h = new Holder(1); let k = new Holder(2); k.part = new Part(h.part.value); return 0;",
        "let h = new Holder(1); return valueOf(h.part);",
    ];
    for body in kept {
        assert!(!gives_a_part_of_h(body), "{body}");
    }
}
