//! Which classes the object-sharing analysis finds to have more than one holder,
//! read off programs the real front end produced.
//!
//! The kernel's lattice is tested beside it; these pin what the pass files into
//! it: which stores are unique transfers, which are not, and how a family is
//! drawn.

use axle_hir_core::verdict::{ClassSharing, SharingWitnessKind};

use axle_hir::program::HirProgram;

use super::{analyze_code, analyze_code_recovering};

const ITEM: &str = "class Item {
    pub n : i32;
    constructor(n : i32) { self.n = n; }
    drop() { }
}
";

fn sharing_of(program: &HirProgram, class: &str) -> ClassSharing {
    program
        .types
        .iter()
        .find(|(_, def)| def.name() == class)
        .and_then(|(_, def)| def.class_facts())
        .map(|facts| facts.sharing)
        .unwrap_or_else(|| panic!("no class named {class}"))
}

fn witness_kinds(program: &HirProgram, class: &str) -> Vec<SharingWitnessKind> {
    let id = program
        .types
        .iter()
        .find(|(_, def)| def.name() == class)
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no class named {class}"));
    program
        .ownership_proofs
        .sharing_witnesses
        .iter()
        .filter(|w| w.class == id)
        .map(|w| w.site.kind)
        .collect()
}

fn program(source: &str) -> HirProgram {
    analyze_code(source).expect("the fixture is a valid program")
}

/// The shape the ledger entry names: one element read out of a field array and
/// stored into another. Both teardowns would release it.
#[test]
fn test_object_sharing_element_copied_between_field_arrays_counts_the_class() {
    let source = format!(
        "{ITEM}
class Holder {{
    a : Item[] = new Item[2];
    b : Item[] = new Item[2];
    pub fn fill(mut self) : void {{
        self.a[0] = new Item(1);
        self.b[0] = self.a[0];
    }}
}}
"
    );
    let p = program(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Counted);
    assert_eq!(
        witness_kinds(&p, "Item"),
        vec![SharingWitnessKind::ElementStore]
    );
}

/// The error case that keeps the pass honest: stores that hand an object over
/// leave the class sole, so nothing pays for a count it does not need.
#[test]
fn test_object_sharing_fresh_stores_leave_the_class_sole() {
    let source = format!(
        "{ITEM}
class Holder {{
    a : Item[] = new Item[2];
    pub fn fill(mut self) : void {{
        self.a[0] = new Item(1);
        self.a[1] = new Item(2);
    }}
}}
"
    );
    let p = program(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Sole);
    assert!(p.ownership_proofs.sharing_witnesses.is_empty());
}

#[test]
fn test_object_sharing_owned_parameter_moved_into_a_field_is_a_unique_transfer() {
    let source = format!(
        "{ITEM}
class Holder {{
    item : Item;
    constructor(own it : Item) {{ self.item = it; }}
}}
"
    );
    assert_eq!(sharing_of(&program(&source), "Item"), ClassSharing::Sole);
}

/// A borrowed parameter parked in a field is not handed over: the caller still
/// holds it. The program is refused by the borrow check, which runs after this
/// analysis, so the verdict is read from the recovered program.
#[test]
fn test_object_sharing_borrowed_parameter_stored_in_a_field_counts_the_class() {
    let source = format!(
        "{ITEM}
class Holder {{
    item : Item;
    constructor() {{ self.item = new Item(0); }}
    pub fn keep(mut self, it : Item) : void {{ self.item = it; }}
}}
"
    );
    let (p, _refused) = analyze_code_recovering(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Counted);
    assert_eq!(
        witness_kinds(&p, "Item"),
        vec![SharingWitnessKind::UnprovenValue]
    );
}

/// A pointer typed as a base may hold a derived object, so the two share one
/// representation and one verdict.
#[test]
fn test_object_sharing_counts_a_base_and_its_descendant_together() {
    let source = "class Base {
    pub n : i32;
}
class Derived extends Base {
    pub m : i32;
}
class Holder {
    a : Base[] = new Base[2];
    b : Base[] = new Base[2];
    pub fn fill(mut self) : void {
        self.a[0] = new Derived();
        self.b[0] = self.a[0];
    }
}
";
    let p = program(source);
    assert_eq!(sharing_of(&p, "Base"), ClassSharing::Counted);
    assert_eq!(sharing_of(&p, "Derived"), ClassSharing::Counted);
}

/// A class unrelated to the counted family is untouched by it.
#[test]
fn test_object_sharing_unrelated_class_stays_sole() {
    let source = format!(
        "{ITEM}
class Other {{
    pub n : i32;
}}
class Holder {{
    a : Item[] = new Item[2];
    b : Item[] = new Item[2];
    pub fn fill(mut self) : void {{
        self.a[0] = new Item(1);
        self.b[0] = self.a[0];
    }}
}}
"
    );
    assert_eq!(sharing_of(&program(&source), "Other"), ClassSharing::Sole);
}

/// The report is a function of the program: the same source gives the same
/// sites in the same order.
#[test]
fn test_object_sharing_witnesses_are_deterministic() {
    let source = format!(
        "{ITEM}
class Holder {{
    a : Item[] = new Item[2];
    b : Item[] = new Item[2];
    pub fn fill(mut self) : void {{
        self.a[0] = new Item(1);
        self.b[0] = self.a[0];
        self.b[1] = self.a[0];
    }}
}}
"
    );
    let first = program(&source).ownership_proofs.sharing_witnesses;
    let second = program(&source).ownership_proofs.sharing_witnesses;
    assert_eq!(first.len(), 2);
    assert_eq!(first, second);
}

/// A local holding one fresh allocation, moved into a slot once, is a unique
/// transfer: the local is not a second holder.
#[test]
fn test_object_sharing_fresh_local_moved_into_an_element_stays_sole() {
    let source = format!(
        "{ITEM}
class Holder {{
    a : Item[] = new Item[2];
    pub fn fill(mut self) : void {{
        let it = new Item(1);
        self.a[0] = it;
    }}
}}
"
    );
    let p = program(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Sole);
    assert!(p.ownership_proofs.sharing_witnesses.is_empty());
}

/// A call whose callee hands its caller a fresh object is a unique transfer, so
/// storing its result leaves the class sole.
#[test]
fn test_object_sharing_call_result_of_a_fresh_return_stays_sole() {
    let source = format!(
        "{ITEM}
fn build(v : i32) : Item {{ return new Item(v); }}
class Holder {{
    a : Item[] = new Item[2];
    pub fn fill(mut self) : void {{ self.a[0] = build(1); }}
}}
"
    );
    let p = program(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Sole);
    assert!(p.ownership_proofs.sharing_witnesses.is_empty());
}

/// A borrowed parameter stored into an element is not handed over, exactly as
/// when it is stored into a field: the element store counts the class.
#[test]
fn test_object_sharing_borrowed_parameter_stored_in_an_element_counts_the_class() {
    let source = format!(
        "{ITEM}
class Holder {{
    a : Item[] = new Item[2];
    pub fn keep(mut self, it : Item) : void {{ self.a[0] = it; }}
}}
"
    );
    let (p, _refused) = analyze_code_recovering(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Counted);
    assert_eq!(
        witness_kinds(&p, "Item"),
        vec![SharingWitnessKind::UnprovenValue]
    );
}

const MAKERS: &str = "trait Maker {
    fn make(self) : Item;
}
class One : Maker {
    pub fn make(self) : Item { return new Item(1); }
}
";

/// A call through a trait-typed receiver whose every implementer hands back a
/// fresh object is a unique transfer, as a direct call to such a body is: the
/// answer is the one `drop_insertion` reads, over the same dispatch rows.
#[test]
fn test_object_sharing_trait_call_result_of_fresh_returns_stays_sole() {
    let source = format!(
        "{ITEM}{MAKERS}
class Two : Maker {{
    pub fn make(self) : Item {{ return new Item(2); }}
}}
class Holder {{
    a : Item[] = new Item[2];
    pub fn fill(mut self, m : Maker) : void {{ self.a[0] = m.make(); }}
}}
"
    );
    let p = program(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Sole);
    assert!(witness_kinds(&p, "Item").is_empty());
}

/// One implementer that hands out an object it keeps is enough: the call's
/// answer is the weakest over the bodies dispatch may reach.
#[test]
fn test_object_sharing_trait_call_with_one_aliasing_implementer_counts_the_class() {
    let source = format!(
        "{ITEM}{MAKERS}
class Keeper : Maker {{
    held : Item;
    constructor() {{ self.held = new Item(3); }}
    pub fn make(self) : Item {{ return self.held; }}
}}
class Holder {{
    a : Item[] = new Item[2];
    pub fn fill(mut self, m : Maker) : void {{ self.a[0] = m.make(); }}
}}
"
    );
    let (p, _refused) = analyze_code_recovering(&source);
    assert_eq!(sharing_of(&p, "Item"), ClassSharing::Counted);
    assert_eq!(
        witness_kinds(&p, "Item"),
        vec![SharingWitnessKind::UnprovenCallResult]
    );
}
