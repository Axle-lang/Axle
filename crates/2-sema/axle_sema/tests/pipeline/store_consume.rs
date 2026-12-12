//! A value parked in a place that outlives the binding it came from is
//! **moved**, and that binding is dead once the store lands.
//!
//! Two shapes reach such a store, and for each of them the store is the only
//! place the transfer is still visible:
//!
//! - `new Class(args)` lowers to an allocation node, not a `Call`. When the
//!   constructor is spliced into the caller, the store it performs
//!   (`w.w = mine`) is what the walk reads; when it is not — a derived class is
//!   kept out of the inline-at-site transform — the argument list is all the
//!   caller's side has left, and the constructor's parameter summary answers
//!   for it.
//! - `place = value` written by hand (`h.w = mine`) is a store and nothing
//!   else: no call, no allocation, no signature to read.
//!
//! The verdict in every case is the rung [`OwnershipFacts::store_consumes`]
//! reads, and only `Keep::Sole` moves. A `Shared`-parking store co-owns, so the
//! caller keeps its reference; a struct is copied, so the caller's binding is
//! untouched. Consuming on either rejects a valid program, which is what a
//! boolean retention fact did.
//!
//! [`OwnershipFacts::store_consumes`]: axle_sema_facts::ownership::retention::OwnershipFacts::store_consumes

use crate::error::ErrorCode;

use super::analyze_code;

/// The spliced constructor: the store it performs is inlined into the caller,
/// and reading the buffer after it is a use-after-move. The block is
/// deliberate — the wrapper is gone by then, so the only live binding the read
/// could be blaming is the caller's own.
#[test]
fn test_store_consume_reading_a_buffer_after_a_spliced_ctor_parked_it_emits_e0501() {
    let result = analyze_code(
        "class Wrapper {
    pub(file) w : i8[];

    constructor(b : i8[]) {
        self.w = b;
    }
}

fn main() : i32 {
    var mine : i8[] = new i8[32];
    mine[0] = 7;
    {
        let w : Wrapper = new Wrapper(mine);
        if (w.w[0] != 7) {
            return 1;
        }
    }
    return mine[0] as i32;
}
",
    );
    let errs = result.expect_err("`mine` is taken by the constructor and read after");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0501),
        "expected E0501 use-after-consume, got {errs:?}"
    );
}

/// The same transfer where the constructor is **called** instead of spliced:
/// the store lives in another function, so the allocation node's argument list
/// is the caller's whole side of it. Deriving from a base keeps the class out
/// of the inline-at-site transform, which is what makes the shape reachable.
#[test]
fn test_store_consume_reading_a_buffer_after_a_called_ctor_parked_it_emits_e0501() {
    let result = analyze_code(
        "class Base {
    pub(derived) tag : i64,

    constructor() {
        self.tag = 0;
    }
}

class Wrapper extends Base {
    pub(file) w : i8[];

    constructor(b : i8[]) {
        super();
        self.w = b;
    }
}

fn main() : i32 {
    var mine : i8[] = new i8[32];
    mine[0] = 7;
    {
        let w : Wrapper = new Wrapper(mine);
        if (w.w[0] != 7) {
            return 1;
        }
    }
    return mine[0] as i32;
}
",
    );
    let errs = result.expect_err("`mine` is taken by the called constructor and read after");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0501),
        "expected E0501 use-after-consume, got {errs:?}"
    );
}

/// The hand-written store: no constructor, no call, just `h.w = mine`. The
/// object's teardown frees the buffer, so the binding it came from is dead once
/// the store lands.
#[test]
fn test_store_consume_reading_a_buffer_after_a_field_store_took_it_emits_e0501() {
    let result = analyze_code(
        "class Holder {
    pub(file) w : i8[];

    constructor(n : i64) {
        self.w = new i8[n];
    }
}

fn main() : i32 {
    var mine : i8[] = new i8[32];
    mine[0] = 7;
    var h : Holder = new Holder(4);
    h.w = mine;
    return mine[0] as i32;
}
",
    );
    let errs = result.expect_err("`mine` is stored into a field and read after");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0501),
        "expected E0501 use-after-consume, got {errs:?}"
    );
}

/// The transfer one indirection out: the buffer is read out of a **field**
/// rather than held in a binding. It is the same move, and the object it left is
/// the one the walk charges — its teardown releases a buffer the wrapper
/// owns, so `h.buf` is read after a free.
#[test]
fn test_store_consume_reading_a_field_after_its_buffer_was_taken_emits_e0501() {
    let result = analyze_code(
        "class Holder {
    pub(file) buf : i8[];

    constructor(n : i64) {
        self.buf = new i8[n];
    }
}

class Wrapper {
    pub(file) w : i8[];

    constructor(b : i8[]) {
        self.w = b;
    }
}

fn main() : i32 {
    var h : Holder = new Holder(8);
    h.buf[0] = 7;
    {
        let w : Wrapper = new Wrapper(h.buf);
        if (w.w[0] != 7) {
            return 1;
        }
    }
    return h.buf[0] as i32;
}
",
    );
    let errs = result.expect_err("`h.buf` is taken by the wrapper and read after");
    assert!(
        errs.iter().any(|e| e.code == ErrorCode::E0501),
        "expected E0501 use-after-consume, got {errs:?}"
    );
}

/// An **element** is not a field, and the difference is the release that is not
/// there: an array's per-slot teardown runs only when nothing outside the
/// binding can reach the objects its slots hold, so `dst[0] = src[0]` leaves the
/// object to neither buffer. Reading `src` afterwards is legal — and charging
/// the store to `src` is what made this shape red.
#[test]
fn test_store_consume_reading_a_buffer_after_an_element_alias_is_clean() {
    let result = analyze_code(
        "class Node {
    pub(file) n : i32;

    constructor(v : i32) {
        self.n = v;
    }
    drop() {}
}

fn main() : i32 {
    var src : Node[] = new Node[1];
    var dst : Node[] = new Node[1];
    src[0] = new Node(4);
    dst[0] = src[0];
    return src[0].n + dst[0].n;
}
",
    );
    assert!(
        result.is_ok(),
        "an element alias abandons the object, it does not release it: {result:?}"
    );
}

/// A `Shared` parked either way is only co-owned: the store incs the refcount
/// and the caller keeps its reference, so both reads are legal. Consuming on
/// the retention bit alone rejects every `Shared`-storing store there is.
#[test]
fn test_store_consume_reading_a_shared_after_a_store_co_owned_it_is_clean() {
    let result = analyze_code(
        "class Leaf {
    pub(file) id : i64;

    constructor(v : i64) {
        self.id = v;
    }
}

class Holder {
    pub(file) leaf : Shared<Leaf>;

    constructor(l : Shared<Leaf>) {
        self.leaf = l;
    }
}

class Spare {
    pub(file) leaf : Shared<Leaf>;

    constructor() {
        self.leaf = share new Leaf(0);
    }
}

fn main() : i32 {
    var p : Shared<Leaf> = share new Leaf(7);
    var h : Holder = new Holder(p);
    var s : Spare = new Spare();
    s.leaf = p;
    return (p.id + h.leaf.id + s.leaf.id) as i32;
}
",
    );
    assert!(result.is_ok(), "a co-owned store takes nothing: {result:?}");
}

/// A struct is **copied** into the slot, so the store duplicates no resource
/// and the caller's binding is untouched. Every call that takes a struct by
/// value stays valid — through the constructor, through a method, and through a
/// hand-written field store alike, because the rung they read is the same one
/// and a fix to any single shape leaves the others rejecting.
#[test]
fn test_store_consume_reading_a_struct_after_a_store_copied_it_is_clean() {
    let result = analyze_code(
        "struct Point {
    pub x : i32;
    pub y : i32;
}

class Board {
    pub(file) at : Point;

    constructor(p : Point) {
        self.at = p;
    }

    pub fn place(mut self, p : Point) : void {
        self.at = p;
    }
}

fn main() : i32 {
    var p : Point = Point { x: 3, y: 4 };
    var b : Board = new Board(p);
    b.place(p);
    b.at = p;
    return p.x + p.y;
}
",
    );
    assert!(result.is_ok(), "a copied value takes nothing: {result:?}");
}

/// A field handed on before a branch that returns is one fault, reported once.
/// The returning arm reports it at its `return`, and the join drops that arm,
/// so the other path still holds the charge when it reaches the next exit.
#[test]
fn test_store_consume_a_field_handed_on_before_a_returning_branch_emits_one_e0502() {
    let result = analyze_code(
        "class Holder {
    pub(file) buf : i8[];

    constructor(n : i64) {
        self.buf = new i8[n];
    }
}

class Wrapper {
    pub(file) w : i8[];

    constructor(b : i8[]) {
        self.w = b;
    }
}

fn main() : i32 {
    var h : Holder = new Holder(8);
    let w : Wrapper = new Wrapper(h.buf);
    var n : i32 = 3;
    if (n > 2) {
        return 0;
    }
    return w.w[0] as i32;
}
",
    );
    let errs = result.expect_err("`h.buf` is handed on while `h` still releases it");
    let e0502 = errs.iter().filter(|e| e.code == ErrorCode::E0502).count();
    assert_eq!(e0502, 1, "one transfer, one diagnostic: {errs:?}");
}

/// The refusal for a read after a store names the store. The text a value
/// consumed by an `own` argument earns says `own` argument, which points the
/// author at a construct the program does not contain.
#[test]
fn test_store_consume_read_after_a_store_names_the_store_not_an_own_argument() {
    let result = analyze_code(
        "class Node {
    pub(file) x : i32;
}

class Holder {
    pub(file) n : Node;

    constructor() {
        self.n = new Node();
    }
}

fn main() : i32 {
    let h : Holder = new Holder();
    let a : Node = new Node();
    h.n = a;
    return a.x;
}
",
    );
    let errs = result.expect_err("`a` was stored into `h.n` and is read after");
    let refusal = errs
        .iter()
        .find(|e| e.code == ErrorCode::E0501)
        .unwrap_or_else(|| panic!("expected E0501, got {errs:?}"));
    assert!(
        refusal.message.contains("stored into another object"),
        "{refusal:?}"
    );
    assert!(!refusal.message.contains("`own` argument"), "{refusal:?}");
}

/// The control: a value an `own` argument consumed keeps the `own` wording.
#[test]
fn test_store_consume_read_after_an_own_argument_keeps_the_own_wording() {
    let result = analyze_code(
        "class Node {
    pub(file) x : i32;
}

fn take(own n : Node) : void {
    drop n;
}

fn main() : i32 {
    let a : Node = new Node();
    take(own a);
    return a.x;
}
",
    );
    let errs = result.expect_err("`a` was consumed by `take` and is read after");
    let refusal = errs
        .iter()
        .find(|e| e.code == ErrorCode::E0501)
        .unwrap_or_else(|| panic!("expected E0501, got {errs:?}"));
    assert!(refusal.message.contains("`own` argument"), "{refusal:?}");
}
