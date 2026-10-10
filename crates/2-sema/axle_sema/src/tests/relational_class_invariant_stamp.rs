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

use axle_hir::{HirClassInvariant, HirFieldTerm, HirTypeDef};

use super::analyze_code;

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
    pub fn push(mut self, v : i64) : void {
        if (self.len < self.cap) {
            self.data[self.len] = v;
            self.len = self.len + 1;
        }
    }
}

fn main() : i32 {
    let mut b : Buf = new Buf();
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
    pub fn bump(mut self) : void {
        self.len = self.len + 100;
    }
}

fn main() : i32 {
    let mut b : Buf = new Buf();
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
            HirTypeDef::Class { name, .. } if name == class_name => Some(id),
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
        let mut nd : i64[] = malloc<i64>(newCap);
        let mut i : i64 = 0;
        while (i < self.len) { nd[i] = self.data[i]; i = i + 1; }
        self.data = nd;
        self.cap = newCap;
    }
    pub fn push(mut self, v : i64) : void {
        if (self.len >= self.cap) { self.__grow(); }
        self.data[self.len] = v;
        self.len = self.len + 1;
    }
}

fn main() : i32 {
    let mut b : Buf = new Buf();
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
        let mut nd : i8[] = malloc<i8>(newCap);
        let mut i : i64 = 0;
        while (i < self.len) { nd[i] = self.data[i]; i = i + 1; }
        self.data = nd;
        self.cap = newCap;
    }
    pub fn push(mut self, v : i8) : void {
        if (self.len + 1 > self.cap) { self.__growTo(self.cap * 2); }
        self.data[self.len] = v;
        self.len = self.len + 1;
    }
}

fn main() : i32 {
    let mut b : Buf = new Buf();
    b.push(1);
    return 0;
}
"#;

/// A helper that *looks* like it grows the capacity and does not: it reads the
/// field into a local and writes it straight back. `fill` then advances `len`
/// past a capacity that never moves.
///
/// The tripwire for reading "the helper writes a value that cannot be smaller"
/// as "the helper grew the field". The capacity-doubling transfer concludes the
/// **strict** `t < cap'`, which it earns from a `* k` (`k >= 2`); a value that
/// merely does not shrink earns nothing. Reading it as a growth published
/// `len <= 0` and `len <= cap - 16` on this very class — both false after the
/// first `fill`, and a licence to drop the check that catches it.
const A_HELPER_THAT_DOES_NOT_GROW: &str = r#"
class Buf {
    data : i8[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 16;
        self.len = 0;
        self.data = malloc<i8>(16);
    }
    fn __noop(mut self) : void {
        let mut n : i64 = self.cap;
        self.cap = n;
    }
    pub fn fill(mut self) : void {
        self.__noop();
        self.len = self.len + 1;
    }
}

fn main() : i32 {
    let mut b : Buf = new Buf();
    let mut i : i64 = 0;
    while (i < 100) { b.fill(); i = i + 1; }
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
fn test_a_helper_that_only_fails_to_shrink_is_not_a_growth() {
    // Anti-OOB. `fill` drives `len` to 100 against a capacity fixed at 16, so
    // every relation bounding `len` — by `cap`, by the buffer, or by a constant
    // — is false, and publishing one lets a consumer drop the check that would
    // catch it.
    let edges = invariants_of(A_HELPER_THAT_DOES_NOT_GROW, "Buf");
    assert!(
        !holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::Field(2), 0),
        "len <= cap is false here and must not be published, got {edges:?}"
    );
    assert!(
        !holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::FieldLen(0), 0),
        "len <= data.length is false here too, got {edges:?}"
    );
    assert!(
        !holds(&edges, HirFieldTerm::Field(1), HirFieldTerm::Zero, 0),
        "len is unbounded here; `len <= 0` would be absurd, got {edges:?}"
    );
}
