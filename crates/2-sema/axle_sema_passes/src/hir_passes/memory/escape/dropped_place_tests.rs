//! A `drop` of one place of an object ends what is in the place. The object
//! that holds it stays with its function, which still releases it.

use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use crate::tests::{analyze_code, user_fn};

const CLASSES: &str = "\
class Item { pub words : i32[]; constructor() { self.words = new i32[8]; } }
class Holder {
    pub one : Item;
    pub items : Item[];
    constructor() {
        self.one = new Item();
        self.items = new Item[2];
        self.items[0] = new Item();
        self.items[1] = new Item();
    }
}
class Outer { pub held : Holder; constructor() { self.held = new Holder(); } }
fn main() : i32 { return 0; }
";

/// The verdict of every `new` in a body, in body order.
#[derive(Default)]
struct Verdicts {
    found: Vec<AllocEscape>,
}

impl HirVisit for Verdicts {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::HeapAlloc(alloc) = &expr.kind {
            self.found.push(alloc.escape);
        }
        walk_hir_expr(self, expr);
    }
}

/// The verdicts of the allocations of `fn probe`, whose body is `body`.
fn verdicts_of(body: &str) -> Vec<AllocEscape> {
    let source = format!("{CLASSES}fn probe(at : i64, early : bool) : void {{ {body} }}\n");
    let program = analyze_code(&source).expect("the fixture compiles");
    let mut verdicts = Verdicts::default();
    walk_hir_block(&mut verdicts, &user_fn(&program, "probe").body);
    verdicts.found
}

#[test]
fn test_escape_holder_of_a_dropped_field_stays_with_its_frame() {
    let verdicts = verdicts_of("var h = new Holder(); drop h.one;");
    assert_eq!(verdicts, vec![AllocEscape::OutlivesItsSlot]);
}

#[test]
fn test_escape_holder_of_a_dropped_slot_stays_with_its_frame() {
    for slot in ["h.items[0]", "h.items[at]"] {
        let verdicts = verdicts_of(&format!("var h = new Holder(); drop {slot};"));
        assert_eq!(verdicts, vec![AllocEscape::OutlivesItsSlot], "{slot}");
    }
}

#[test]
fn test_escape_holder_of_a_slot_dropped_on_one_path_stays_with_its_frame() {
    let verdicts = verdicts_of("var h = new Holder(); if (early) { drop h.items[1]; }");
    assert_eq!(verdicts, vec![AllocEscape::OutlivesItsSlot]);
}

/// No store empties a place two fields deep, so releasing the holder would
/// release the object a second time.
#[test]
fn test_escape_holder_of_a_place_no_store_empties_escapes() {
    let verdicts = verdicts_of("var o = new Outer(); drop o.held.one;");
    assert_eq!(verdicts, vec![AllocEscape::Escapes]);
}
