//! The **write channel's recogniser** — which setter shapes it accepts as a
//! bounded write, and which it must refuse.
//!
//! The write channel retargets a statement-context `recv.set(i, v)` whose
//! out-of-range `throw` a relational proof discharges into a raw unchecked store.
//! Two halves must both hold for that to happen: the proof, and the recognition
//! of the setter's shape. They fail *independently and invisibly* — a recogniser
//! that matches nothing is indistinguishable, end to end, from a proof that
//! discharges nothing.
//!
//! That is not hypothetical. The recogniser demanded a literally single
//! `self.<D>[i] = v` statement, which no real container's setter is: the stdlib's
//! binds a slot, reads the previous element, stores, and returns the previous
//! value. A sample that declares its own class written to the expected shape
//! keeps the channel green while never firing on a real container. These tests
//! pin the shapes directly, so that failure mode cannot hide.
//!
//! Every rejection below is a soundness test, not a missed-optimisation one: an
//! accepted shape whose tail does more than one store would have that extra
//! effect **dropped** when the store is spliced at the call site.

use axle_hir::HirProgram;

use super::analyze_code;
use crate::hir_analyses::relational::fault_lower::single_index_store;

/// The names of the functions the recogniser accepts as bounded writes — the
/// recogniser alone, before any proof discharges anything.
///
/// Runs the recogniser itself ([`single_index_store`]) over each body, not the
/// `HirFunction::accessor` stamp: a recogniser that matches nothing and a proof
/// that discharges nothing are otherwise indistinguishable, and the stamp is
/// written by the `accessor_shape` pass, so reading it would state that pass's
/// conclusion rather than the recogniser's own.
fn recognised_bounded_writes(program: &HirProgram) -> Vec<String> {
    let mut names: Vec<String> = program
        .iter_user_functions()
        .filter(|f| single_index_store(&f.body, f.receiver_param()).is_some())
        .map(|f| f.name.clone())
        .collect();
    names.sort();
    names
}

/// Does the recogniser accept the fixture's `Vec.put` as a bounded write?
///
/// Every fixture below is the *same* class, main, and guard clause, differing
/// only in the tail under test — so a rejection is a statement about that tail
/// and nothing else. That shared shape is what keeps the rejections from being
/// vacuous: [`test_a_single_direct_store_is_recognised`] proves the pipeline
/// reaches `Vec.put` at all.
fn recognises_put(source: &str) -> bool {
    let program = analyze_code(source).expect("fixture must analyse");
    recognised_bounded_writes(&program)
        .iter()
        .any(|n| n.ends_with(".put"))
}

/// A setter written exactly as the retarget wants it: guard, then one store.
const DIRECT_STORE: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    constructor() { self.len = 0; }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        self.data[i] = v;
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return 0;
}
"#;

/// The shape a real container has: a bound local, a guard-proven previous-value
/// read, the store, and a `return` of the previous value. Every part of that is
/// still one store — the read and the store are the `getUnchecked` /
/// `setUnchecked` accesses a guard licenses (`Waived`, side-effect-free), so the
/// tail binds and returns only pure values, and the returned value is dead in
/// the statement context this channel retargets. A plain `self.data[slot]` read
/// is a *checked* access (`Checked`), which the recogniser refuses: dropping it
/// could drop its bounds trap.
const BOUND_LOCAL_AND_RETURN: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    constructor() { self.len = 0; }
    pub fn put(mut self, i : i32, v : i64) : i64 ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        let slot : i32 = i;
        unsafe {
            let previous : i64 = getUnchecked(self.data, slot);
            setUnchecked(self.data, slot, v);
            return previous;
        }
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return 0;
}
"#;

/// Two stores. Splicing only one at the call site would silently drop the other —
/// the tail is not a single effect and must be refused.
const TWO_STORES: &str = r#"
class Vec {
    data : i64[64];
    seen : i64[64];
    len : i32;
    constructor() { self.len = 0; }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        self.data[i] = v;
        self.seen[i] = 1;
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return 0;
}
"#;

/// The tail bumps a counter besides storing. That write is an effect the spliced
/// store does not carry, so the shape must be refused.
const EXTRA_EFFECT: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    writes : i32;
    constructor() { self.len = 0; self.writes = 0; }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        self.data[i] = v;
        self.writes = self.writes + 1;
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return 0;
}
"#;

/// The stored value is computed, not the parameter itself. The retarget
/// substitutes actuals for parameters; a derived value has no actual to
/// substitute, so the shape must be refused.
const DERIVED_VALUE: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    constructor() { self.len = 0; }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        self.data[i] = v + 1;
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return 0;
}
"#;

/// The store sits under a condition, so it does not always happen. Splicing it
/// unconditionally would store where the setter would not have.
const CONDITIONAL_STORE: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    constructor() { self.len = 0; }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        if (v > 0) { self.data[i] = v; }
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return 0;
}
"#;

#[test]
fn test_a_single_direct_store_is_recognised() {
    assert!(
        recognises_put(DIRECT_STORE),
        "the plainest bounded-write shape must be recognised"
    );
}

#[test]
fn test_a_bound_local_and_a_returned_previous_value_are_recognised() {
    // The load-bearing case: this is the shape every real container's setter
    // has. The recogniser must see through the binding (`slot` is substituted
    // into the index) and drop the dead `return` — refusing it is what kept this
    // channel from ever firing on a stdlib container.
    assert!(
        recognises_put(BOUND_LOCAL_AND_RETURN),
        "a bound slot and a returned previous value are still one store"
    );
}

#[test]
fn test_the_real_stdlib_setter_is_recognised() {
    // Straight through the front-end against the actual `ArrayList` — the tripwire
    // for a recogniser that only ever matched a fixture written to its own shape.
    // Merely mentioning the container pulls its methods into the program.
    let source = r#"
use std::collections::ArrayList;

fn main() : i32 ! IndexOutOfBoundsException {
    let v : ArrayList<i64> = new ArrayList<i64>();
    v.add(1);
    v.replace(0, 2);
    return 0;
}
"#;
    let program = analyze_code(source).expect("fixture must analyse");
    let names = recognised_bounded_writes(&program);
    assert!(
        names.iter().any(|n| n.ends_with(".replace")),
        "the stdlib container's own setter must be recognised, got {names:?}"
    );
}

#[test]
fn test_a_second_store_is_refused() {
    assert!(
        !recognises_put(TWO_STORES),
        "splicing one store would drop the other"
    );
}

#[test]
fn test_an_extra_effect_beside_the_store_is_refused() {
    assert!(
        !recognises_put(EXTRA_EFFECT),
        "the counter bump is an effect the spliced store does not carry"
    );
}

#[test]
fn test_a_derived_stored_value_is_refused() {
    assert!(
        !recognises_put(DERIVED_VALUE),
        "only a bare parameter has an actual to substitute"
    );
}

#[test]
fn test_a_conditional_store_is_refused() {
    assert!(
        !recognises_put(CONDITIONAL_STORE),
        "an unconditionally spliced store would write where the setter would not"
    );
}

/// The three shapes on one class, so a stamp that recognised only some of them
/// is visible as a missing variant rather than as a silently missing elision.
const ALL_THREE_SHAPES: &str = r#"
class Vec {
    data : i64[64];
    len : i32;
    constructor() { self.len = 0; }
    pub fn size(self) : i32 { return self.len; }
    pub fn get(self, i : i32) : i64 | null {
        if (i < 0 || i >= self.len) { return null; }
        return self.data[i];
    }
    pub fn put(mut self, i : i32, v : i64) : void ! IndexOutOfBoundsException {
        if (i < 0 || i >= self.len) { throw IndexOutOfBoundsException("out of range"); }
        self.data[i] = v;
    }
}

fn main() : i32 ! IndexOutOfBoundsException {
    let v : Vec = new Vec();
    v.put(0, 7);
    return (v.get(0) ?? 0) as i32 + v.size();
}
"#;

#[test]
fn test_each_accessor_shape_is_stamped_on_its_function() {
    // The stamp is what three consumers read instead of walking every body,
    // so a shape it misses is a shape the whole channel is blind to.
    use axle_hir::HirAccessor;
    let program = analyze_code(ALL_THREE_SHAPES).expect("fixture must analyse");
    let shape = |suffix: &str| {
        program
            .iter_user_functions()
            .find(|f| f.name.ends_with(suffix))
            .and_then(|f| f.accessor.clone())
    };
    assert!(
        program.analyses_run.accessor_shape,
        "the stamping pass must have run"
    );
    assert!(
        matches!(shape(".size"), Some(HirAccessor::Length { .. })),
        "`return self.len` is a length accessor"
    );
    assert!(
        matches!(shape(".get"), Some(HirAccessor::BoundedRead { .. })),
        "a null-faulting indexed read is a bounded read"
    );
    assert!(
        matches!(shape(".put"), Some(HirAccessor::BoundedWrite { .. })),
        "a throw-faulting indexed store is a bounded write"
    );
    assert!(
        shape("main").is_none(),
        "an ordinary function carries no accessor shape"
    );
}
