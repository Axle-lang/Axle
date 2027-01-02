//! When a view held by a name is lost, off real front-end output: the store of
//! `Holder.part` releases what it displaces only where no name still reads it.

use axle_hir::stmt::HirStmtKind;

use crate::tests;

const HOLDER: &str = "class Part {
    pub value : i32;
    Part(value : i32) { self.value = value; }
}
class Holder {
    pub part : Part;
    Holder() { self.part = new Part(1); }
    pub fn piece(self) : Part { return self.part; }
}
fn replace(mut h : Holder) : i32 { h.part = new Part(2); return 0; }
fn valueOf(p : Part) : i32 { return p.value; }
fn sum(a : i32, p : Part, b : i32) : i32 { return a + p.value + b; }
trait Step { fn step(self, mut h : Holder) : i32; }
class Quiet : Step {
    n : i32;
    Quiet() { self.n = 0; }
    fn step(self, mut h : Holder) : i32 { return self.n + h.part.value; }
}
";

/// A second declarer of `Step.step`, which replaces the part it is lent.
const REPLACER: &str = "class Replacer : Step {
    n : i32;
    Replacer() { self.n = 0; }
    fn step(self, mut h : Holder) : i32 { return self.n + replace(mut h); }
}
";

/// Whether the store of `replace` releases what it displaces, in a program where `job`
/// runs `body`.
fn releases_the_replaced_part(body: &str) -> bool {
    releases_the_replaced_part_beside("", body)
}

/// [`releases_the_replaced_part`], in a program that also declares `declarations`.
fn releases_the_replaced_part_beside(declarations: &str, body: &str) -> bool {
    let job = format!("fn job(mut h : Holder, stepper : Step, c : bool) : i32 {{ {body} }}");
    let program = tests::analyze_code_uninlined(&format!(
        "{HOLDER}{declarations}{job}\nfn main() : i32 {{ return 0; }}"
    ));
    let releases = tests::count_stmts(&program, "replace", |kind| {
        matches!(
            kind,
            HirStmtKind::Free(_) | HirStmtKind::DropOwnedObject { .. }
        )
    });
    releases > 0
}

#[test]
fn test_view_life_a_replacement_outside_the_life_of_the_name_releases() {
    let bodies = [
        // Before the name.
        "replace(mut h); let p = h.part; return p.value;",
        "for i of 0..3 { replace(mut h); } let p = h.piece(); return valueOf(p);",
        "while (h.part.value > 9) { replace(mut h); } let p = h.part; return p.value;",
        // After its last read.
        "let p = h.part; let n = p.value; replace(mut h); return n;",
        "let p = h.piece(); let n = valueOf(p); replace(mut h); return n + replace(mut h);",
        "let p = h.part; let q = p; let n = q.value; replace(mut h); return n;",
        // A name of one turn, replaced at the end of it.
        "var s = 0; for i of 0..3 { let p = h.part; s = s + p.value; replace(mut h); } return s;",
        // A loop that ends before the replacement.
        "let p = h.part; var s = 0; for i of 0..3 { s = s + p.value; } replace(mut h); return s;",
        // A name declared in a branch dies with it.
        "var n = 0; if (c) { let p = h.part; n = p.value; } replace(mut h); return n;",
        // Read in the test alone.
        "let p = h.part; if (p.value > 0) { replace(mut h); } return 0;",
    ];
    for body in bodies {
        assert!(releases_the_replaced_part(body), "{body}");
    }
}

#[test]
fn test_view_life_a_replacement_under_the_name_keeps_the_part() {
    let bodies = [
        "let p = h.part; replace(mut h); return p.value;",
        "let p = h.piece(); if (c) { replace(mut h); } return valueOf(p);",
        // The next turn reads it again.
        "let p = h.part; var s = 0; for i of 0..3 { s = s + p.value; replace(mut h); } return s;",
        "let p = h.part; var s = 0; while (p.value > s) { s = s + 1; replace(mut h); } return s;",
        // The outer loop comes back to the inner one.
        "let p = h.part; var s = 0;
         for i of 0..3 { for j of 0..3 { s = s + p.value; } replace(mut h); } return s;",
        // The `defer` reads it on the way out.
        "let p = h.part; defer valueOf(p); replace(mut h); return 0;",
        "let p = h.part; defer { let n = p.value; } let n = 1; replace(mut h); return n;",
        // It waits for the call while the last argument replaces it.
        "let p = h.part; return sum(1, p, replace(mut h));",
        // The second name outlives the first.
        "let p = h.part; let q = p; replace(mut h); return q.value;",
        // One arm replaces, the other reads.
        "let p = h.part; var s = 0;
         for i of 0..3 { if (c) { replace(mut h); } else { s = p.value; } } return s;",
        // A handler reads what the body replaced.
        "let p = h.part; try { replace(mut h); throw Exception(\"m\"); } catch e : Exception { return p.value; }",
    ];
    for body in bodies {
        assert!(!releases_the_replaced_part(body), "{body}");
    }
}

/// `s.step(..)` runs the body of one declarer, and what the call may do is what any of them
/// does: a name crosses the call when all are quiet, and does not when one replaces.
#[test]
fn test_view_life_a_trait_call_under_the_name_does_what_its_declarers_do() {
    let bodies = [
        "let p = h.part; let n = stepper.step(mut h); return n + p.value;",
        "let p = h.piece(); if (c) { stepper.step(mut h); } return valueOf(p);",
        "let p = h.part; var n = 0; for i of 0..3 { n = n + p.value + stepper.step(mut h); } return n;",
        "let p = h.part; return sum(1, p, stepper.step(mut h));",
    ];
    for body in bodies {
        assert!(releases_the_replaced_part(body), "{body}");
        assert!(!releases_the_replaced_part_beside(REPLACER, body), "{body}");
    }
}

/// The replacement is out of the life of the name, whichever declarer runs.
#[test]
fn test_view_life_a_trait_call_after_the_last_read_releases() {
    let body = "let p = h.part; let n = p.value; return n + stepper.step(mut h);";
    assert!(releases_the_replaced_part_beside(REPLACER, body));
}

/// A pointer into what the name leads to is read after the last read of the name: no life
/// follows the pointer, so the address alone loses the view.
#[test]
fn test_view_life_an_address_in_the_name_keeps_the_part() {
    let bodies = [
        "let p = h.part; unsafe { let at = &p.value; replace(mut h); return *at; }",
        "let p = h.piece(); unsafe { let at = &p.value; replace(mut h); return *at; }",
        "let p = h.part; unsafe { let at = &p; replace(mut h); return (*at).value; }",
        // Through a second name.
        "let p = h.part; let q = p; unsafe { let at = &q.value; replace(mut h); return *at; }",
        // On one path only.
        "let p = h.part; if (c) { unsafe { let at = &p.value; replace(mut h); return *at; } } return 0;",
    ];
    for body in bodies {
        assert!(!releases_the_replaced_part(body), "{body}");
    }
}

/// The address of another name says nothing of the one that holds the view.
#[test]
fn test_view_life_the_address_of_another_name_releases() {
    let bodies = [
        "var n : i32 = 1; let p = h.part; unsafe { let at = &n; let v = p.value; replace(mut h); return v + *at; }",
        "var n : i32 = 1; unsafe { let at = &n; let p = h.part; let v = p.value; replace(mut h); return v + *at; }",
        "let other = new Part(3); let p = h.part; unsafe { let at = &other.value; let v = p.value; replace(mut h); return v + *at; }",
        // The loop that takes it is over when the part is replaced.
        "var n : i32 = 1; let p = h.part; var s = 0;
         for i of 0..3 { unsafe { let at = &n; s = s + p.value + *at; } } replace(mut h); return s;",
    ];
    for body in bodies {
        assert!(releases_the_replaced_part(body), "{body}");
    }
}

/// The address of the name is harmless while nothing the function runs replaces the part.
#[test]
fn test_view_life_an_address_in_the_name_nothing_replaces_releases() {
    let body = "let p = h.part; unsafe { let at = &p.value; h.part.value = 4; return *at; }";
    assert!(releases_the_replaced_part(body));
}

/// The address of a field is a store into it: whoever holds a view of that field is
/// under it, and whoever holds one of another field is not.
#[test]
fn test_view_life_the_address_of_a_field_is_a_store_into_that_field_alone() {
    let pair = "class Pair {
    pub left : Part;
    pub right : Part;
    Pair() { self.left = new Part(1); self.right = new Part(2); }
}
fn renew(mut two : Pair) : void { two.left = new Part(3); }
";
    let renewed_beside = |taken: &str| {
        let program = tests::analyze_code_uninlined(&format!(
            "{HOLDER}{pair}fn job(mut two : Pair) : i32 {{
                let p = two.left;
                unsafe {{ let at = &two.{taken}; }}
                return p.value;
            }}
            fn main() : i32 {{ return 0; }}"
        ));
        let releases = tests::count_stmts(&program, "renew", |kind| {
            matches!(
                kind,
                HirStmtKind::Free(_) | HirStmtKind::DropOwnedObject { .. }
            )
        });
        releases > 0
    };
    assert!(renewed_beside("right"));
    assert!(!renewed_beside("left"));
}
