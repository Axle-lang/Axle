//! The tier an object allocation lands in, read off programs the real front end
//! produced.
//!
//! Three tiers answer one question — how far can this object be reached? — and
//! each test pins one rung of the answer: confined to its block (the frame
//! slot), confined to the function but not its block (the arena), reachable
//! after the function (the heap), or counted on purpose (the shared tier). The
//! escaping shapes are the dangerous half: a wrong promotion hands the caller a
//! pointer into storage the frame has already recycled, with no diagnostic.
//!
//! Every test asserts that the allocation it classifies exists before it
//! asserts where it landed, so a change in the promotion rules cannot turn a
//! test vacuously green.

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirProgram};

use super::analyze_code_uninlined;
use super::tier_probe::{program_with_classes, Placements, Releases, CLASSES};

/// The class every fixture allocates.
const WRAP: &str = "Wrap";

/// How many objects the `once` fixture carries out of its loop iteration.
const CARRIED_OBJECTS: usize = 2;

/// The objects that seed the two carriers the `once` fixture overwrites.
const SEED_OBJECTS: usize = 2;

/// Every object of the `once` fixture the arena holds: a reassigned slot keeps
/// every value it holds in one tier, so the seeds follow the objects that
/// replace them.
const ARENA_OBJECTS: usize = CARRIED_OBJECTS + SEED_OBJECTS;

/// An object only its own block reads.
const BLOCK_LOCAL: &str = "fn f(k : i64) : i64 {
    let b : Wrap = new Wrap(k);
    return b.value;
}
";

/// An object lent to a callee that only reads it.
const LENT_OBJECT: &str = "fn f(k : i64) : i64 {
    let w : Wrap = new Wrap(k);
    return peek(w);
}
";

/// Two objects made in a loop body and kept in locals declared outside it: they
/// leave their block and not their frame. The seeds the carriers start with are
/// overwritten by those objects, so they share their tier.
const ONCE: &str = "fn once(k : i64) : i64 {
    let mut first : Wrap = new Wrap(0);
    let mut second : Wrap = new Wrap(0);
    let mut i : i64 = 0;
    while (i < k) {
        let a : Wrap = new Wrap(i);
        let b : Wrap = new Wrap(i + 1);
        first = a;
        second = b;
        i = i + 1;
    }
    return first.value + second.value;
}
";

const RETURNED_DIRECTLY: &str = "fn make(k : i64) : Wrap { return new Wrap(k); }\n";

const RETURNED_THROUGH_A_LOCAL: &str = "fn make(k : i64) : Wrap {
    let w : Wrap = new Wrap(k);
    return w;
}
";

/// The callee `eat` takes ownership, so the object is its to release.
const GIVEN_TO_AN_OWNING_CALLEE: &str = "fn f(k : i64) : i64 {
    let w : Wrap = new Wrap(k);
    return eat(w);
}
";

const KEPT_BY_A_CONSTRUCTOR: &str = "class Keeper {
    pub(file) held : Wrap;
    constructor(own w : Wrap) { self.held = w; }
}
fn make(k : i64) : Keeper { return new Keeper(new Wrap(k)); }
";

const THROWN: &str = r#"exception Coded {
    message : string;
    code : i32;
    constructor(c : i32, m : string) { self.code = c; self.message = m; }
}
fn f(c : bool) : i64 ! Coded {
    if (c) { throw Coded(1, "bad"); }
    return 7;
}
"#;

const SPAWNED: &str = "fn consume(own w : Wrap) : i64 { return w.value; }
fn f(k : i64) : i64 {
    let w : Wrap = new Wrap(k);
    let t : Future<i64> = spawn consume(w);
    return await t;
}
";

const MOVED_INTO_A_CONTAINER: &str = "fn f() : i32 {
    let l : ArrayList<Wrap> = new ArrayList<Wrap>();
    let mut i : i64 = 0;
    while (i < 3) {
        let mut b : Wrap = new Wrap(i * 10);
        l.add(b);
        i = i + 1;
    }
    return 0;
}
";

const NULLABLE_FIELD: &str = "class Link {
    pub(file) tag : i64;
    pub(file) next : Wrap | null;
}
fn f(k : i64) : i64 {
    let mut l : Link = new Link();
    l.tag = k;
    l.next = new Wrap(k);
    return l.tag;
}
";

/// `q` ends up naming the object `p` made, and `q` is returned.
const LAUNDERED: &str = "fn f(k : i64) : Wrap {
    let p : Wrap = new Wrap(k);
    let mut q : Wrap = new Wrap(0);
    q = p;
    return q;
}
";

const SHARED_ON_PURPOSE: &str = "fn f(k : i64) : i64 {
    let w : Shared<Wrap> = share new Wrap(k);
    return w.value;
}
";

/// The same carrier shape over a class that runs code when it dies.
const GUARDED_ARENA: &str = "class Token {
    pub(file) value : i64;
    constructor(v : i64) { self.value = v; }
    drop() { }
}
fn once(k : i64) : i64 {
    let mut first : Token = new Token(0);
    let mut second : Token = new Token(0);
    let mut i : i64 = 0;
    while (i < k) {
        let a : Token = new Token(i);
        let b : Token = new Token(i + 1);
        first = a;
        second = b;
        i = i + 1;
    }
    return first.value + second.value;
}
";

const GUARDED_LOCAL: &str = "class Guard {
    pub(file) w : i64;
    constructor(w : i64) { self.w = w; }
    drop() { }
}
fn f(k : i64) : i64 {
    let g : Guard = new Guard(k);
    return g.w;
}
";

/// An object that never leaves its block lives in the frame, and a class with
/// nothing to run at its end owes no destructor call for it.
#[test]
fn test_tier_object_confined_to_its_block_is_stack_promoted() {
    let program = program_with_classes(BLOCK_LOCAL);
    let found = Placements::of(&program, "f");
    assert_eq!(
        found.stack_of(WRAP),
        1,
        "the object must exist, or nothing is tested"
    );
    assert_eq!(found.heap_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
    assert_eq!(Releases::of(&program, "f").object_total(), 0);
}

/// A callee that only reads its argument cannot outlive the call, so lending an
/// object does not move it off the frame slot.
#[test]
fn test_tier_object_lent_to_a_borrowing_callee_stays_on_the_stack() {
    let program = program_with_classes(LENT_OBJECT);
    let found = Placements::of(&program, "f");
    assert_eq!(found.stack_of(WRAP), 1);
    assert_eq!(found.heap_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// Objects that leave their block and not the function take the arena, and no
/// path through the function keeps them on the heap. The seeds of the carriers
/// take the arena with them: a slot holds every value it is given in one tier,
/// because the release differs per tier.
#[test]
fn test_tier_object_carried_out_of_its_iteration_reaches_the_arena() {
    let program = program_with_classes(ONCE);
    let found = Placements::of(&program, "once");
    assert_eq!(found.arena_of(WRAP).len(), ARENA_OBJECTS);
    assert_eq!(found.heap_of(WRAP), 0);
    assert_eq!(found.stack_of(WRAP), 0);
}

/// The control the arena case is read against: the same class, returned, is
/// reachable after the frame and stays where the caller can free it.
#[test]
fn test_tier_object_returned_directly_stays_heap() {
    let program = program_with_classes(RETURNED_DIRECTLY);
    let found = Placements::of(&program, "make");
    assert_eq!(found.heap_of(WRAP), 1);
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// Naming the object first changes nothing: the escape follows the object, not
/// the spelling of the `return`.
#[test]
fn test_tier_object_returned_through_a_local_stays_heap() {
    let program = program_with_classes(RETURNED_THROUGH_A_LOCAL);
    let found = Placements::of(&program, "make");
    assert_eq!(found.heap_of(WRAP), 1);
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// An `own` parameter keeps what it is given: promoting the argument would hand
/// the callee a pointer into the caller's frame.
#[test]
fn test_tier_object_given_to_an_owning_callee_stays_heap() {
    let program = program_with_classes(GIVEN_TO_AN_OWNING_CALLEE);
    let found = Placements::of(&program, "f");
    assert_eq!(found.heap_of(WRAP), 1);
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// A container the function returns owns its child, and its destructor frees the
/// child with `free`: neither the frame nor the arena may hold it.
#[test]
fn test_tier_object_kept_by_a_returned_container_stays_heap() {
    let program = program_with_classes(KEPT_BY_A_CONSTRUCTOR);
    let found = Placements::of(&program, "make");
    assert_eq!(found.heap_of(WRAP), 1);
    assert_eq!(found.heap_of("Keeper"), 1);
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// A thrown object crosses the function boundary exactly as a returned one does.
#[test]
fn test_tier_object_thrown_stays_heap() {
    let program = analyze_code_uninlined(THROWN);
    let found = Placements::of(&program, "f");
    assert_eq!(
        found.heap_of("Coded"),
        1,
        "the thrown object must be allocated"
    );
    assert_eq!(found.stack_of("Coded"), 0);
    assert!(found.arena_of("Coded").is_empty());
}

/// A task outlives the frame that launched it.
#[test]
fn test_tier_object_handed_to_a_spawn_stays_heap() {
    let program = program_with_classes(SPAWNED);
    let found = Placements::of(&program, "f");
    assert_eq!(found.heap_of(WRAP), 1);
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// An element moved into a collection lives on inside it past the call; a
/// frame slot reused by every iteration would alias every stored element.
#[test]
fn test_tier_object_moved_into_a_container_stays_heap() {
    let source = [
        "use std::collections::ArrayList;\n",
        CLASSES,
        MOVED_INTO_A_CONTAINER,
    ]
    .concat();
    let program = analyze_code_uninlined(&source);
    let found = Placements::of(&program, "f");
    assert!(
        found.heap_of(WRAP) >= 1,
        "the moved object must be allocated"
    );
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// A nullable owned field is released by the container's destructor, so the
/// object stored there must be one `free` can take back.
#[test]
fn test_tier_object_stored_into_a_nullable_field_stays_heap() {
    let program = program_with_classes(NULLABLE_FIELD);
    let found = Placements::of(&program, "f");
    assert_eq!(
        found.heap_of(WRAP),
        1,
        "the stored object must be allocated"
    );
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// A returned name reaches every object that was ever stored in it, so a
/// reassignment cannot launder an allocation onto the frame.
#[test]
fn test_tier_object_laundered_through_a_reassignment_stays_heap() {
    let program = program_with_classes(LAUNDERED);
    let found = Placements::of(&program, "f");
    assert!(
        found.heap_of(WRAP) >= 1,
        "the returned object must be allocated"
    );
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// A refcounted object is the user's choice of tier: no escape analysis moves it.
#[test]
fn test_tier_object_shared_on_purpose_stays_in_the_shared_tier() {
    let program = program_with_classes(SHARED_ON_PURPOSE);
    let found = Placements::of(&program, "f");
    assert_eq!(found.shared, vec![WRAP.to_string()]);
    assert_eq!(found.stack_of(WRAP), 0);
    assert!(found.arena_of(WRAP).is_empty());
}

/// A class with nothing to run at its end registers nothing with the rewind, so
/// the rewind of a plain-data frame stays a pointer store.
#[test]
fn test_tier_arena_object_of_a_trivial_class_registers_no_finalizer() {
    let program = program_with_classes(ONCE);
    let found = Placements::of(&program, "once");
    let sites = found.arena_of(WRAP);
    assert_eq!(sites.len(), ARENA_OBJECTS);
    assert!(sites.iter().all(|site| !site.registers_finalizer));
}

/// A class with a `drop()` still reaches the arena, carrying the destructor the
/// rewind runs: promoting it without one would silently skip the `drop()`.
#[test]
fn test_tier_arena_object_with_a_drop_registers_a_finalizer() {
    let program = program_with_classes(GUARDED_ARENA);
    let found = Placements::of(&program, "once");
    let sites = found.arena_of("Token");
    assert_eq!(sites.len(), ARENA_OBJECTS);
    assert!(sites.iter().all(|site| site.registers_finalizer));
}

/// A frame slot owes a destructor call only when its class has a destructor:
/// the control to the first test of this file, which owes none.
#[test]
fn test_tier_stack_object_with_a_drop_files_one_destructor_call() {
    let program = program_with_classes(GUARDED_LOCAL);
    let found = Placements::of(&program, "f");
    assert_eq!(
        found.stack_of("Guard"),
        1,
        "the object must live in the frame"
    );
    let releases = Releases::of(&program, "f");
    assert_eq!(releases.stack_dtor, 1);
    assert_eq!(
        releases.drop_object, 0,
        "a frame slot is never handed to `free`"
    );
    assert_eq!(releases.free, 0);
}

/// The runtime mints and owns a stdlib handle, so no rewind may recycle one.
#[test]
fn test_tier_arena_never_holds_a_stdlib_handle_class() {
    struct HandleSites<'p> {
        program: &'p HirProgram,
        arena_sites: usize,
        handle_sites: usize,
    }
    impl HirVisit for HandleSites<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::ArenaAlloc(alloc) = &expr.kind {
                self.arena_sites += 1;
                if self.program.stdlib_handle_classes.contains(&alloc.ty) {
                    self.handle_sites += 1;
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    let program = program_with_classes(ONCE);
    assert!(
        !program.stdlib_handle_classes.is_empty(),
        "the stdlib must declare handle classes, or the test proves nothing"
    );
    let mut scan = HandleSites {
        program: &program,
        arena_sites: 0,
        handle_sites: 0,
    };
    for function in program.iter_user_functions() {
        walk_hir_block(&mut scan, &function.body);
    }
    assert!(scan.arena_sites > 0, "the fixture must reach the arena");
    assert_eq!(scan.handle_sites, 0);
}

/// A class whose `drop()` the program can observe, beside the trivial `Wrap`.
const LOGGED: &str = "class Logged {
    pub(file) v : i64;
    constructor(v : i64) { self.v = v; }
    drop() { self.v = 0; }
}
";

/// `prev = cur` puts two objects with a `drop()` through one slot. Both share
/// the slot's tier, the arena, and each registers its destructor: the rewind
/// drains them newest first, and the store releases nothing, since a release
/// there would run the displaced destructor a second time.
#[test]
fn test_tier_user_drop_object_superseded_by_a_reassignment_shares_the_arena() {
    let program = analyze_code_uninlined(
        &[
            LOGGED,
            "fn f(k : i64) : i64 {
                let mut prev : Logged = new Logged(k);
                let cur : Logged = new Logged(k + 1);
                prev = cur;
                return prev.v;
            }",
        ]
        .concat(),
    );
    let placed = Placements::of(&program, "f");
    assert!(placed.heap.is_empty(), "heap {:?}", placed.heap);
    let sites = placed.arena_of("Logged");
    assert_eq!(sites.len(), 2, "{} arena site(s)", sites.len());
    assert!(sites.iter().all(|site| site.registers_finalizer));
    assert_eq!(Releases::of(&program, "f").object_total(), 0);
}

/// The loop form: each turn's object supersedes the last one stored in the
/// outer local, and the declaration value shares their tier, so every object
/// the slot ever held is in the arena and registered, and the rewind drains
/// them all.
#[test]
fn test_tier_user_drop_object_stored_into_an_outer_local_from_a_loop_shares_the_arena() {
    let program = analyze_code_uninlined(
        &[
            LOGGED,
            "fn f(k : i64) : i64 {
                let mut first : Logged = new Logged(100);
                for (i of 0..k) {
                    let a : Logged = new Logged(i);
                    first = a;
                }
                return first.v;
            }",
        ]
        .concat(),
    );
    let placed = Placements::of(&program, "f");
    assert!(placed.heap.is_empty(), "heap {:?}", placed.heap);
    let sites = placed.arena_of("Logged");
    assert_eq!(sites.len(), 2, "{} arena site(s)", sites.len());
    assert!(sites.iter().all(|site| site.registers_finalizer));
}

/// A loop object stored into an outer local keeps the arena when its class has
/// no `drop()`: each turn bumps its own address, and the rewind reclaims them.
#[test]
fn test_tier_trivial_object_stored_into_an_outer_local_from_a_loop_keeps_the_arena() {
    let program = program_with_classes(
        "fn f(k : i64) : i64 {
            let mut first : Wrap = new Wrap(100);
            for (i of 0..k) {
                let a : Wrap = new Wrap(i);
                first = a;
            }
            return first.value;
        }",
    );
    let placed = Placements::of(&program, "f");
    assert!(
        placed.arena.iter().any(|site| site.class == WRAP),
        "heap {:?}, stack {:?}",
        placed.heap,
        placed.stack
    );
}
