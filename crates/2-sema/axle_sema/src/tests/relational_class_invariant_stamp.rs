//! The published class invariants — what a container maintains across every one
//! of its methods, stamped on the program instead of living inside one analysis.
//!
//! A class invariant is the only reason a container's internal `self.data[slot]`
//! is in bounds: nothing at the access says so, and the fact spans the
//! constructor, the grow method and the accessor. Deriving it is the most
//! expensive thing the relational engine does — an assume-guarantee fixpoint
//! over every method — so it is derived once and published.
//!
//! **A wrong edge here is a silent out-of-bounds read.** Every test below that
//! asserts an invariant is *absent* is therefore an anti-OOB tripwire, not a
//! missed-optimisation check.

use super::analyze_code;
use axle_hir::{HirClassInvariant, HirFieldTerm};

/// The canonical container shape: a buffer, a length and a capacity, with the
/// length never passing the capacity and the capacity never passing the buffer.
const SOUND_CONTAINER: &str = r#"
class Buf {
    data : i64[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 8;
        self.len = 0;
        self.data = malloc<i64>(8);
    }
    fn push(mut self, v : i64) : void {
        if (self.len < self.cap) {
            self.data[self.len] = v;
            self.len = self.len + 1;
        }
    }
}

fn main() : i32 {
    let b : Buf = new Buf();
    b.push(1);
    return 0;
}
"#;

/// The same class with a method that pushes `len` past `cap` unconditionally.
/// `len <= cap` is then simply false, and publishing it would let a consumer
/// elide a check on a slot the buffer does not have.
const BROKEN_BY_A_METHOD: &str = r#"
class Buf {
    data : i64[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 8;
        self.len = 0;
        self.data = malloc<i64>(8);
    }
    fn bump(mut self) : void {
        self.len = self.len + 100;
    }
}

fn main() : i32 {
    let b : Buf = new Buf();
    b.bump();
    return 0;
}
"#;

fn invariants_of(source: &str, class_name: &str) -> Vec<HirClassInvariant> {
    let program = analyze_code(source).expect("fixture must analyse");
    assert!(
        program.analyses_run.class_invariants,
        "the derivation must have run"
    );
    program
        .types
        .iter()
        .find_map(|(id, def)| match def {
            axle_hir::HirTypeDef::Class { name, .. } if name == class_name => Some(id),
            _ => None,
        })
        .and_then(|id| program.class_invariants.get(id).cloned())
        .unwrap_or_default()
}

/// A container that grows **through a temporary** — the shape every real grow
/// helper has, because the new buffer has to be filled before it replaces the
/// old one. `let nd : i64[] = malloc<i64>(n)` lowers `nd` to a pointer, not to
/// an array type, so a rule that gates on the array *spelling* fires on the
/// constructor's direct `self.data = malloc(…)` and misses this one.
const GROWS_THROUGH_A_TEMPORARY: &str = r#"
class Buf {
    data : i64[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 8;
        self.len = 0;
        self.data = malloc<i64>(8);
    }
    fn __grow(mut self) : void {
        let newCap : i64 = self.cap * 2;
        let nd : i64[] = malloc<i64>(newCap);
        let i : i64 = 0;
        while (i < self.len) { nd[i] = self.data[i]; i = i + 1; }
        self.data = nd;
        self.cap = newCap;
    }
    fn push(mut self, v : i64) : void {
        if (self.len >= self.cap) { self.__grow(); }
        self.data[self.len] = v;
        self.len = self.len + 1;
    }
}

fn main() : i32 {
    let b : Buf = new Buf();
    b.push(1);
    return 0;
}
"#;

/// A container whose growth is a **call-site product** — `__growTo(self.cap * 2)`,
/// the shape `ArrayList` has. The grow transfer recognises the product where it
/// is passed, so `cap' >= cap` is provable and the length relations survive the
/// helper. This is the shape that carries the full invariant, and nothing else
/// in the suite pins that it still does.
const GROWS_BY_A_CALL_SITE_PRODUCT: &str = r#"
class Buf {
    data : i8[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 16;
        self.len = 0;
        self.data = malloc<i8>(16);
    }
    fn __growTo(mut self, newCap : i64) : void {
        let nd : i8[] = malloc<i8>(newCap);
        let i : i64 = 0;
        while (i < self.len) { nd[i] = self.data[i]; i = i + 1; }
        self.data = nd;
        self.cap = newCap;
    }
    fn push(mut self, v : i8) : void {
        if (self.len + 1 > self.cap) { self.__growTo(self.cap * 2); }
        self.data[self.len] = v;
        self.len = self.len + 1;
    }
}

fn main() : i32 {
    let b : Buf = new Buf();
    b.push(1);
    return 0;
}
"#;

/// A container whose helper computes its own new capacity — a floor clamp and a
/// doubling `while`, the shape one allocation must use to cover an arbitrary
/// request (`StringBuilder::_reserve`, `ByteArrayOutputStream::__grow`). Nothing
/// crosses the interface for a caller to constrain, so the growth has to be read
/// from the helper's own body.
const GROWS_INSIDE_THE_HELPER: &str = r#"
class Buf {
    data : i8[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 16;
        self.len = 0;
        self.data = malloc<i8>(16);
    }
    fn __reserve(mut self, extra : i64) : void {
        let need : i64 = self.len + extra;
        if (need <= self.cap) { return; }
        let newcap : i64 = self.cap;
        if (newcap < 16) { newcap = 16; }
        while (newcap < need) {
            newcap = newcap * 2;
        }
        let bigger : i8[] = malloc<i8>(newcap);
        let i : i64 = 0;
        while (i < self.len) { bigger[i] = self.data[i]; i = i + 1; }
        self.data = bigger;
        self.cap = newcap;
    }
    fn pushOne(mut self, b : i8) : void {
        self.__reserve(1);
        self.data[self.len] = b;
        self.len = self.len + 1;
    }
}

fn main() : i32 {
    let b : Buf = new Buf();
    b.pushOne(65);
    return 0;
}
"#;

/// Is `hi - lo <= bound` among the published edges?
fn holds(edges: &[HirClassInvariant], hi: HirFieldTerm, lo: HirFieldTerm, bound: i128) -> bool {
    edges
        .iter()
        .any(|e| e.hi == hi && e.lo == lo && e.bound <= bound)
}

#[test]
fn test_a_sound_container_publishes_its_length_against_its_capacity() {
    // `len <= cap` — field 1 against field 2, in declaration order. This is the
    // fact a container's internal bounds proof is built on; without it published,
    // nothing downstream can reach it.
    let edges = invariants_of(SOUND_CONTAINER, "Buf");
    assert!(
        holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::Field(2), 0),
        "len <= cap must be published, got {edges:?}"
    );
}

#[test]
fn test_a_published_edge_never_names_a_local_or_a_parameter() {
    // The published type cannot express a local or a parameter, and this pins
    // that it stays that way: a class invariant relates a class to itself, and
    // an edge naming anything else would be true only of one call.
    for edge in invariants_of(SOUND_CONTAINER, "Buf") {
        for term in [edge.hi, edge.lo] {
            assert!(
                matches!(
                    term,
                    HirFieldTerm::Zero | HirFieldTerm::Field(_) | HirFieldTerm::FieldLen(_)
                ),
                "a class invariant may only name the class's own fields"
            );
        }
    }
}

#[test]
fn test_a_method_that_breaks_the_relation_withdraws_it() {
    // The tripwire. `bump` drives `len` past `cap`, so `len <= cap` does not
    // hold across the class and must not be published — a consumer that seeded
    // it would elide a store past the end of the buffer.
    let edges = invariants_of(BROKEN_BY_A_METHOD, "Buf");
    assert!(
        !holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::Field(2), 0),
        "an invariant one method breaks must not be published, got {edges:?}"
    );
}

#[test]
fn test_a_container_that_grows_through_a_temporary_keeps_its_buffer_relation() {
    // `cap == data.length` across a grow that goes through a local. The
    // capacity relation is what every field-rooted access rests on, and losing
    // it costs the whole class: with nothing tying `FieldLen(data)` to the new
    // capacity, the helper's exit carries no relation at all, and the
    // assume-guarantee fixpoint then withdraws every candidate naming either
    // term — not just the buffer ones.
    let edges = invariants_of(GROWS_THROUGH_A_TEMPORARY, "Buf");
    assert!(
        holds(&edges, HirFieldTerm::FieldLen(0), HirFieldTerm::Field(2), 0),
        "data.length <= cap must survive a grow through a temporary, got {edges:?}"
    );
    assert!(
        holds(&edges, HirFieldTerm::Field(2), HirFieldTerm::FieldLen(0), 0),
        "cap <= data.length must survive a grow through a temporary, got {edges:?}"
    );
}

#[test]
fn test_growth_through_a_call_site_product_carries_the_length_relations() {
    // The load-bearing pair. `len <= data.length` is what puts a container's own
    // `self.data[self.len]` in bounds, and it stands on `len <= cap` surviving
    // the grow — which needs `cap' >= cap`, which the grow transfer proves from
    // the product it sees at the call site.
    //
    // A container that instead computes its new capacity *inside* the helper —
    // a doubling `while` loop, the shape `StringBuilder::_reserve` has — reaches
    // `cap == data.length` and stops there: nothing relates the loop's result to
    // the old capacity, so `len <= cap` is withdrawn at the helper. Both shapes
    // are in the stdlib, and only this one is understood.
    let edges = invariants_of(GROWS_BY_A_CALL_SITE_PRODUCT, "Buf");
    assert!(
        holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::Field(2), 0),
        "len <= cap must survive the grow, got {edges:?}"
    );
    assert!(
        holds(&edges, HirFieldTerm::FieldLen(0), HirFieldTerm::Field(2), 0)
            && holds(&edges, HirFieldTerm::Field(2), HirFieldTerm::FieldLen(0), 0),
        "cap == data.length must survive the grow, got {edges:?}"
    );
    assert!(
        holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::FieldLen(0), 0),
        "len <= data.length is what bounds `self.data[self.len]`, got {edges:?}"
    );
}

#[test]
fn test_a_helper_that_grows_its_own_capacity_carries_the_length_relations() {
    // The same three relations as the call-site form, from a helper whose new
    // capacity never crosses its interface. Three shapes have to be read for
    // this, and each is a place monotonicity hides:
    //
    //   * `newcap = newcap * 2` — self-referential and not affine, so the
    //     additive shift rule cannot carry it and the term is killed once per
    //     iteration, taking every relation the loop entry established.
    //   * `if (newcap < 16) { newcap = 16; }` — a floor clamp is `max`, which
    //     never decreases; written as a bare assignment it is not monotone at
    //     all, so the guard is what makes it one.
    //   * `self.cap = newcap` — the helper's growth is its own body, so no
    //     argument at any call site can be the evidence.
    let edges = invariants_of(GROWS_INSIDE_THE_HELPER, "Buf");
    assert!(
        holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::Field(2), 0),
        "len <= cap must survive a helper that grows itself, got {edges:?}"
    );
    assert!(
        holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::FieldLen(0), 0),
        "len <= data.length is what bounds `self.data[self.len]`, got {edges:?}"
    );
    assert!(
        holds(&edges, HirFieldTerm::Field(2), HirFieldTerm::FieldLen(0), 0),
        "cap <= data.length must survive too, got {edges:?}"
    );
}
