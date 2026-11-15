//! Spliced arena containers through the real front end: the owned leaf children
//! of a container the arena takes live in the arena with it, and every shape that
//! needs the container's destructor keeps both on the heap.
//!
//! The fixtures are the shape `ctor_inline` splices — a container whose
//! constructor is one `self.field = value` per field — carried past the end of a
//! loop iteration so the stack cannot take it. Every test first asserts where the
//! allocations landed, so a change in the promotion rules turns these red instead
//! of vacuously green.

use super::analyze_code;
use super::tier_probe::{released_arena_locals, Placements};

const LEAF: &str = "class W {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
}
";

const CONTAINER: &str = "class P {
    pub a : W;
    pub n : i32;
    constructor(n : i32) {
        self.a = new W(n);
        self.n = n;
    }
}
";

/// The container of the repro carried out of its iteration by `out = p`.
const CARRIED: &str = "fn pick(k : i32) : i32 {
    let mut out = new P(1);
    let mut acc = 0;
    for (i of 0..k) {
        let p = new P(i);
        acc = acc + p.a.v;
        out = p;
    }
    return acc + out.n + out.a.v;
}
";

/// The same container, but its child field is written a second time.
const REASSIGNED: &str = "fn pick(k : i32) : i32 {
    let mut out = new P(1);
    let mut acc = 0;
    for (i of 0..k) {
        let mut p = new P(i);
        p.a = new W(i + 100);
        acc = acc + p.a.v;
        out = p;
    }
    return acc + out.n + out.a.v;
}
";

/// The container is handed to the caller, so it leaves the frame.
const RETURNED: &str = "fn build(n : i32) : P {
    let p = new P(n);
    return p;
}
";

/// A child whose class has a destructor of its own.
const TRACKED_CONTAINER: &str = "class T {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    drop() { println(self.v); }
}
class H {
    pub a : T;
    pub n : i32;
    constructor(n : i32) {
        self.a = new T(n);
        self.n = n;
    }
}
fn pick(k : i32) : i32 {
    let mut out = new H(1);
    let mut acc = 0;
    for (i of 0..k) {
        let p = new H(i);
        acc = acc + p.a.v;
        out = p;
    }
    return acc + out.n + out.a.v;
}
";

/// A container that also owns a string.
const STRING_CONTAINER: &str = "class S {
    pub a : W;
    pub tag : string;
    constructor(n : i32) {
        self.a = new W(n);
        self.tag = \"x\";
    }
}
fn pick(k : i32) : i32 {
    let mut out = new S(1);
    let mut acc = 0;
    for (i of 0..k) {
        let p = new S(i);
        acc = acc + p.a.v;
        out = p;
    }
    return acc + out.a.v;
}
";

/// The fixtures read what `ctor_inline` leaves behind, so they run the full
/// front end: the editor preset switches that splice off, and the container's
/// children would then be allocated inside its constructor, out of the body the
/// probes read.
fn analysed(parts: &[&str]) -> axle_hir::HirProgram {
    analyze_code(&parts.concat()).expect("the fixture analyses")
}

/// The container and the child both land in the arena, and the container
/// registers nothing: the rewind that reclaims it reclaims what its destructor
/// would have freed. A registered destructor here frees an arena block.
#[test]
fn test_spliced_container_children_join_the_arena_with_no_finalizer() {
    let program = analysed(&[LEAF, CONTAINER, CARRIED]);
    let placed = Placements::of(&program, "pick");
    let containers = placed.arena_of("P");
    assert!(
        !containers.is_empty(),
        "the container is carried out of its iteration, which is an arena site: {placed:?}"
    );
    assert!(
        containers.iter().all(|site| !site.registers_finalizer),
        "a container whose children share its tier registers no destructor: {placed:?}"
    );
    assert!(
        !placed.arena_of("W").is_empty(),
        "the child goes to the arena with its container: {placed:?}"
    );
    assert_eq!(
        placed.heap_of("W"),
        0,
        "no child is left on the heap: {placed:?}"
    );
    assert_eq!(
        placed.heap_of("P"),
        0,
        "no container is left on the heap: {placed:?}"
    );
}

/// The rewind is the only release of an arena container and its children, so no
/// release statement may name either.
#[test]
fn test_spliced_arena_container_children_file_no_release() {
    let program = analysed(&[LEAF, CONTAINER, CARRIED]);
    assert!(
        released_arena_locals(&program, "pick").is_empty(),
        "an arena local is released by the rewind alone"
    );
}

/// A second store into the child field is released by the field-store reclaim
/// with `libc::free`, so the container keeps its destructor and both children
/// stay on the heap.
#[test]
fn test_reassigned_child_field_keeps_the_children_on_the_heap() {
    let program = analysed(&[LEAF, CONTAINER, REASSIGNED]);
    let placed = Placements::of(&program, "pick");
    let containers = placed.arena_of("P");
    assert!(
        !containers.is_empty(),
        "the control still carries its container out of the iteration: {placed:?}"
    );
    assert!(
        containers.iter().all(|site| site.registers_finalizer),
        "a container whose field is rewritten keeps its destructor: {placed:?}"
    );
    assert!(
        placed.arena_of("W").is_empty(),
        "a rewritten child field keeps its objects on the heap: {placed:?}"
    );
}

/// A container the caller receives is heap-resident with every child it holds.
#[test]
fn test_returned_container_keeps_its_children_on_the_heap() {
    let program = analysed(&[LEAF, CONTAINER, RETURNED]);
    let placed = Placements::of(&program, "build");
    assert!(
        placed.arena.is_empty(),
        "nothing a returned container holds may be bumped: {placed:?}"
    );
    assert_eq!(
        placed.heap_of("W"),
        1,
        "the child is released with its container: {placed:?}"
    );
}

/// A child with a `drop()` of its own is not a leaf: the container is built by
/// its constructor, which allocates the child out of this function's sight.
#[test]
fn test_child_with_a_user_destructor_keeps_the_container_destructor() {
    let program = analysed(&[TRACKED_CONTAINER]);
    let placed = Placements::of(&program, "pick");
    let containers = placed.arena_of("H");
    assert!(
        !containers.is_empty(),
        "the control still carries its container out of the iteration: {placed:?}"
    );
    assert!(
        containers.iter().all(|site| site.registers_finalizer),
        "a container over a child with a destructor registers its own: {placed:?}"
    );
    assert!(
        placed.arena_of("T").is_empty(),
        "the child with a destructor is never an arena object here: {placed:?}"
    );
}

/// A container that also owns a string keeps its destructor, which releases it.
#[test]
fn test_container_holding_a_string_keeps_the_container_destructor() {
    let program = analysed(&[LEAF, STRING_CONTAINER]);
    let placed = Placements::of(&program, "pick");
    let containers = placed.arena_of("S");
    assert!(
        !containers.is_empty(),
        "the control still carries its container out of the iteration: {placed:?}"
    );
    assert!(
        containers.iter().all(|site| site.registers_finalizer),
        "a container that owns a string registers the destructor that frees it: {placed:?}"
    );
    assert!(
        placed.arena_of("W").is_empty(),
        "the child stays beside the destructor that frees the string: {placed:?}"
    );
}
