//! The arena matrix, finalizers: an arena object whose class has a `drop()` runs
//! it exactly once, in LIFO order, at the rewind of the scope that owns it, on
//! every way out of that scope.
//!
//! A rewind reclaims chunks as raw bytes, so the runtime keeps a list of what
//! asked for a destructor and drains it down to the scope's mark before it
//! recycles anything. The list is the whole mechanism: an exit path that skips the
//! drain loses a `drop()`, one that drains twice runs it twice, and a drain that
//! runs oldest first reads a neighbour already torn down.
//!
//! Each scenario writes its objects' digits into a shared log through `Tag`, so
//! the exit code is the whole sequence and a reordering changes it. The objects
//! reach the arena through the shape that is neither stack nor heap: a local
//! reassigned from a loop it outlives, read back each round. Every case first
//! states that premise — the owning function registers its objects and drains them
//! — so a red from an object that fell to the stack is told apart from a red in
//! the drain.
//!
//! Allocation order is registration order, and the drain runs the other way: an
//! object created `1, 2, 3` finalizes `3, 2, 1`.

use super::arena_matrix_support::assert_arena_finalizers;

/// Objects `Tag(1)`, `Tag(2)`, `Tag(3)`, `Tag(4)` registered in that order and
/// drained at the function's exit: `4, 3, 2, 1` appends to `4321`.
#[test]
fn test_arena_finalizer_drains_lifo_at_function_exit() {
    assert_arena_finalizers(
        "am_fin_function_exit",
        4321,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Tag = new Tag(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 4) {
        acc = acc + prev.v;
        prev = new Tag(i, log);
        i = i + 1;
    }
}
"#,
    );
}

/// A `break` leaves the loop with the objects still registered: they are drained
/// by the function's rewind, once. The loop breaks before `Tag(4)` exists, so
/// `Tag(1)`, `Tag(2)`, `Tag(3)` drain as `3, 2, 1`: `321`.
#[test]
fn test_arena_finalizer_runs_once_after_a_break() {
    assert_arena_finalizers(
        "am_fin_break",
        321,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Tag = new Tag(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 5) {
        if (i == 4) { break; }
        acc = acc + prev.v;
        prev = new Tag(i, log);
        i = i + 1;
    }
}
"#,
    );
}

/// A `continue` skips one construction and nothing else. `i` steps `2, 3, 4, 5`;
/// `3` continues, so the objects are `Tag(1)`, `Tag(2)`, `Tag(4)`, `Tag(5)` and
/// drain as `5, 4, 2, 1`: `5421`.
#[test]
fn test_arena_finalizer_runs_once_per_object_across_a_continue() {
    assert_arena_finalizers(
        "am_fin_continue",
        5421,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Tag = new Tag(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 1;
    while (i < 5) {
        i = i + 1;
        if (i == 3) { continue; }
        acc = acc + prev.v;
        prev = new Tag(i, log);
    }
}
"#,
    );
}

/// A `return` from inside the loop takes the exit chain: the drain runs, the
/// value read before it is intact. `arena_work(log, 4)` builds `Tag(1)`, `Tag(2)`,
/// `Tag(3)`, returns `prev.v = 3` at `i == 4`, and drains as `3, 2, 1`: `321`.
/// The check of the returned `3` adds nothing when right.
#[test]
fn test_arena_finalizer_runs_once_on_an_early_return() {
    assert_arena_finalizers(
        "am_fin_early_return",
        321,
        "arena_work",
        r#"
@inline(never)
fn arena_work(log : Shared<Log>, stop : i32) : i32 {
    let mut prev : Tag = new Tag(1, log);
    let mut i : i32 = 2;
    while (i <= 6) {
        if (i == stop) { return prev.v; }
        prev = new Tag(i, log);
        i = i + 1;
    }
    return prev.v;
}

fn scenario(mut log : Shared<Log>) : void {
    let r : i32 = arena_work(log, 4);
    expect_eq(log, r, 3);
}
"#,
    );
}

/// A throw crossing the frame takes the unwind edge of the same chain: `arena_risky`
/// builds `Tag(1)`, `Tag(2)`, `Tag(3)` and throws, the caller catches, and the
/// drain has run `3, 2, 1` by then: `321`. The exception object is released too,
/// which the harness's tally at `O0` holds.
#[test]
fn test_arena_finalizer_runs_once_when_a_throw_is_caught_by_the_caller() {
    assert_arena_finalizers(
        "am_fin_throw_to_caller",
        321,
        "arena_risky",
        r#"
exception Boom : RuntimeException {
    constructor(m : string) { super(m); }
}

@inline(never)
fn arena_risky(log : Shared<Log>) : void ! Boom {
    let mut prev : Tag = new Tag(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 3) {
        acc = acc + prev.v;
        prev = new Tag(i, log);
        i = i + 1;
    }
    throw Boom("x");
}

fn scenario(log : Shared<Log>) : void {
    try { arena_risky(log); } catch e : Boom { }
}
"#,
    );
}

/// A throw caught inside the loop body leaves the frame running: five objects,
/// `Tag(1)` to `Tag(5)`, each live until the function's rewind, drained as
/// `5, 4, 3, 2, 1`: `54321`. `maybe` throws for even `i`, twice (`2`, `4`), so
/// `arena_work` answers `2 + prev.v = 2 + 5 = 7`.
#[test]
fn test_arena_finalizer_runs_once_per_object_when_a_throw_is_caught_in_the_loop() {
    assert_arena_finalizers(
        "am_fin_catch_in_loop",
        54321,
        "arena_work",
        r#"
exception Boom : RuntimeException {
    constructor(m : string) { super(m); }
}

@inline(never)
fn maybe(i : i32) : void ! Boom {
    if (i % 2 == 0) { throw Boom("x"); }
}

@inline(never)
fn arena_work(log : Shared<Log>) : i32 {
    let mut prev : Tag = new Tag(1, log);
    let mut caught : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 5) {
        prev = new Tag(i, log);
        try { maybe(i); } catch e : Boom { caught = caught + 1; }
        i = i + 1;
    }
    return caught + prev.v;
}

fn scenario(mut log : Shared<Log>) : void {
    let r : i32 = arena_work(log);
    expect_eq(log, r, 7);
}
"#,
    );
}

/// A throw caught by a `try` that encloses the loop in the same frame must not
/// rewind early: the handler and the code after it still read the objects.
/// `i == 4` throws, so the objects are `Tag(1)`, `Tag(2)`, `Tag(3)`; `arena_work`
/// answers `caught + prev.v = 1 + 3 = 4` and the drain at its exit is
/// `3, 2, 1`: `321`.
#[test]
fn test_arena_finalizer_waits_for_the_frame_when_the_try_encloses_the_loop() {
    assert_arena_finalizers(
        "am_fin_catch_outside_loop",
        321,
        "arena_work",
        r#"
exception Boom : RuntimeException {
    constructor(m : string) { super(m); }
}

@inline(never)
fn arena_work(log : Shared<Log>) : i32 {
    let mut prev : Tag = new Tag(1, log);
    let mut caught : i32 = 0;
    let mut i : i32 = 2;
    try {
        while (i <= 5) {
            if (i == 4) { throw Boom("x"); }
            prev = new Tag(i, log);
            i = i + 1;
        }
    } catch e : Boom { caught = caught + 1; }
    return caught + prev.v;
}

fn scenario(mut log : Shared<Log>) : void {
    let r : i32 = arena_work(log);
    expect_eq(log, r, 4);
}
"#,
    );
}

/// A destructor with owned fields: `Owner` has no `drop()` of its own, its
/// synthesised destructor releases the `Tag` it built in its constructor, and
/// that `Tag`'s `drop()` is what writes the digit. The owners drain `3, 2, 1`, so
/// the inner tags do too: `321`. Run in creation order it would read `123`.
#[test]
fn test_arena_finalizer_releases_the_owned_fields_of_each_object_in_order() {
    assert_arena_finalizers(
        "am_fin_owned_fields",
        321,
        "scenario",
        r#"
class Owner {
    inner : Tag;
    constructor(v : i32, log : Shared<Log>) { self.inner = new Tag(v, log); }
    pub fn id(self) : i32 { return self.inner.v; }
}

fn scenario(log : Shared<Log>) : void {
    let mut prev : Owner = new Owner(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 3) {
        acc = acc + prev.id();
        prev = new Owner(i, log);
        i = i + 1;
    }
}
"#,
    );
}

/// The owned child arrives as a constructor argument and stays on the heap while
/// its container is the arena's: the container's registered teardown releases it,
/// once. Containers `Cage(1)`, `Cage(2)`, `Cage(3)` drain `3, 2, 1`: `321`.
#[test]
fn test_arena_finalizer_releases_a_heap_child_handed_to_an_arena_container() {
    assert_arena_finalizers(
        "am_fin_heap_child",
        321,
        "scenario",
        r#"
class Cage {
    inner : Tag;
    constructor(own t : Tag) { self.inner = t; }
    pub fn id(self) : i32 { return self.inner.v; }
}

fn scenario(log : Shared<Log>) : void {
    let mut prev : Cage = new Cage(new Tag(1, log));
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 3) {
        acc = acc + prev.id();
        prev = new Cage(new Tag(i, log));
        i = i + 1;
    }
}
"#,
    );
}

/// A `Shared<Node>` created every round beside the arena `Tag`s balances on its
/// own schedule: each round's handle is the last one and its `drop()` adds `1` at
/// the end of that round, while the tags wait for the function's rewind.
/// Rounds `i = 2, 3, 4` add `1` three times, then the tags drain `4, 3, 2, 1`:
/// `3 -> 34 -> 343 -> 3432 -> 34321`.
#[test]
fn test_arena_finalizer_leaves_a_shared_handle_made_each_round_to_its_own_release() {
    assert_arena_finalizers(
        "am_fin_shared_each_round",
        34321,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Tag = new Tag(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 4) {
        let s : Shared<Node> = share new Node(i, log);
        acc = acc + prev.v + s.v;
        prev = new Tag(i, log);
        i = i + 1;
    }
}
"#,
    );
}

/// The count alone: four `Node`s, each `drop()` adds one, so the log reads `4` —
/// not `3` (a skipped object, typically the declaration's value) and not `8` (a
/// second drain).
#[test]
fn test_arena_finalizer_runs_exactly_once_per_object() {
    assert_arena_finalizers(
        "am_fin_exactly_once",
        4,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Node = new Node(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 4) {
        acc = acc + prev.v;
        prev = new Node(i, log);
        i = i + 1;
    }
}
"#,
    );
}

/// The value moves through a body-local before it is parked: `cur` is declared in
/// the loop and published to `prev`, so the registered object is the one `prev`
/// ends up holding, and each is drained once whichever name reaches it. Objects
/// `Tag(1)` to `Tag(4)` drain `4, 3, 2, 1`: `4321`.
#[test]
fn test_arena_finalizer_follows_the_object_through_a_body_local_alias() {
    assert_arena_finalizers(
        "am_fin_body_local_alias",
        4321,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut prev : Tag = new Tag(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 4) {
        let cur : Tag = new Tag(i, log);
        acc = acc + prev.v;
        prev = cur;
        i = i + 1;
    }
}
"#,
    );
}

/// A derived class drains its own `drop()` before its base's, per object, and the
/// objects drain newest first. `Sub(id)` writes `id` then `7`: ids `1, 2, 3` drain
/// as `3 7 2 7 1 7`: `372717`.
#[test]
fn test_arena_finalizer_runs_the_derived_drop_then_the_base_drop_per_object() {
    assert_arena_finalizers(
        "am_fin_derived_then_base",
        372717,
        "scenario",
        r#"
class Base {
    pub log : Shared<Log>;
    constructor(log : Shared<Log>) { self.log = log; }
    drop() { self.log.n = self.log.n * 10 + 7; }
}

class Sub : Base {
    pub id : i32;
    constructor(id : i32, log : Shared<Log>) { super(log); self.id = id; }
    drop() { self.log.n = self.log.n * 10 + self.id; }
}

fn scenario(log : Shared<Log>) : void {
    let mut prev : Sub = new Sub(1, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 3) {
        acc = acc + prev.id;
        prev = new Sub(i, log);
        i = i + 1;
    }
}
"#,
    );
}

/// One list serves every class: the drain interleaves two classes in the exact
/// reverse of allocation order. Registered: `Tag(1)`, `Node(0)`, `Tag(2)`,
/// `Node(2)`, `Tag(3)`, `Node(3)`. Drained newest first from `0`:
/// `Node` `+1 = 1`, `Tag(3)` `13`, `Node` `14`, `Tag(2)` `142`, `Node` `143`,
/// `Tag(1)` `1431`.
#[test]
fn test_arena_finalizer_interleaves_two_classes_in_reverse_allocation_order() {
    assert_arena_finalizers(
        "am_fin_two_classes",
        1431,
        "scenario",
        r#"
fn scenario(log : Shared<Log>) : void {
    let mut t : Tag = new Tag(1, log);
    let mut m : Node = new Node(0, log);
    let mut acc : i32 = 0;
    let mut i : i32 = 2;
    while (i <= 3) {
        acc = acc + t.v + m.v;
        t = new Tag(i, log);
        m = new Node(i, log);
        i = i + 1;
    }
}
"#,
    );
}
