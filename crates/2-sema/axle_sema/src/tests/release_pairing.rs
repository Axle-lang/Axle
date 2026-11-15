//! Who releases an allocation, and who brackets a frame with an arena, read off
//! programs the real front end produced.
//!
//! An exit code sees one direction only: a double free crashes, a leak does not.
//! These tests count the statements instead, so both directions are separated.
//! Arena storage is reclaimed by the rewind alone and owes no release at any
//! exit; a heap allocation owes exactly one on every path that leaves its scope;
//! and a function rewinds if and only if its own body bumps the arena.
//!
//! The loop half reads the per-iteration verdict: a loop rewinds each turn only
//! when every arena value of its body is dead by the turn's end.

use axle_common::limits::HUGE_PAGE_MIN_BYTES;
use axle_hir::HirAllocStrategy;

use super::tier_probe::{
    arena_locals, loop_scopes, program_with_classes, released_arena_locals, Placements, Releases,
};
use super::user_fn;

/// The byte width of the `i64` element the sized fixtures allocate.
const ELEMENT_BYTES: u64 = 8;

/// A release on the early-return path and one on the final path.
const TWO_EXIT_PATHS: usize = 2;

/// A release where the body breaks out and one where the iteration ends.
const BREAK_AND_ITERATION_END: usize = 2;

/// A frame-scoped object the stack refuses: it is made in a loop body and kept
/// in a local that outlives the iteration, so it reaches the arena and stays in
/// its frame.
const ONCE: &str = "fn once(k : i64) : i64 {
    let mut kept : Wrap = new Wrap(0);
    let mut i : i64 = 0;
    while (i < k) {
        let a : Wrap = new Wrap(i);
        kept = a;
        i = i + 1;
    }
    return kept.value;
}
";

const ONCE_WITH_EARLY_RETURN: &str = "fn once(k : i64) : i64 {
    let mut kept : Wrap = new Wrap(0);
    let mut i : i64 = 0;
    while (i < k) {
        let a : Wrap = new Wrap(i);
        kept = a;
        i = i + 1;
    }
    if (k > 3) { return kept.value; }
    return kept.value + 1;
}
";

const ARENA_OBJECTS_WITH_BREAK: &str = "fn rounds(n : i64) : i64 {
    let mut kept : Wrap = new Wrap(0);
    let mut i : i64 = 0;
    while (i < n) {
        let a : Wrap = new Wrap(i);
        if (a.value > n) { break; }
        kept = a;
        i = i + 1;
    }
    return kept.value;
}
";

const ARENA_BUFFER_WITH_EARLY_RETURN: &str = "fn f(n : i64, c : bool) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    if (c) { return b[0]; }
    return b[0] + 1;
}
";

const HEAP_BUFFER_WITH_EARLY_RETURN: &str = "fn f(n : i64, c : bool) : i64 {
    let mut b : string[] = new string[n];
    if (c) { return 1; }
    return b.length;
}
";

/// A loop-body buffer a second name reaches, so it keeps the heap and its release.
const LOOP_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut s : i64 = 0;
    let mut k : i64 = 0;
    while (k < n) {
        let mut b : i64[] = new i64[n];
        b[0] = k;
        let pinned : i64[] = b;
        s = s + b[0];
        k = k + 1;
    }
    return s;
}
";

/// The same buffer reached by its own name alone: the iteration keeps it.
const LOOP_ARENA_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut s : i64 = 0;
    let mut k : i64 = 0;
    while (k < n) {
        let mut b : i64[] = new i64[n];
        b[0] = k;
        s = s + b[0];
        k = k + 1;
    }
    return s;
}
";

const LOOP_BUFFER_WITH_BREAK: &str = "fn f(n : i64) : i64 {
    let mut i : i64 = 0;
    while (i < n) {
        let mut b : i64[] = new i64[n];
        b[0] = i;
        let pinned : i64[] = b;
        if (b[0] > 3) { break; }
        i = i + 1;
    }
    return i;
}
";

/// A headerless `T[N](v)` buffer: the one array shape whose release is stamped
/// with its tier, since a dynamic `T[]` is released through the runtime's own
/// mapping record instead.
const HUGE_LOOP_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut s : i64 = 0;
    let mut k : i64 = 0;
    while (k < n) {
        let mut b = i64[COUNT](0 as i64);
        b[0] = k;
        s = s + b[0];
        k = k + 1;
    }
    return s;
}
";

const HEAP_OBJECT: &str = "fn single() : i64 {
    let x : Wrap = hand_back(new Wrap(1));
    return x.value;
}
fn early(c : bool) : i64 {
    let x : Wrap = hand_back(new Wrap(1));
    if (c) { return 1; }
    return x.value;
}
fn scan(n : i64) : i64 {
    let mut i : i64 = 0;
    while (i < n) {
        let x : Wrap = hand_back(new Wrap(i));
        if (x.value > 3) { break; }
        i = i + 1;
    }
    return i;
}
";

const STACK_ONLY: &str = "fn f(k : i64) : i64 {
    let b : Wrap = new Wrap(k);
    return b.value;
}
";

const LIBC_BUFFER_ONLY: &str = "fn f(n : i64) : i64[] {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    return b;
}
";

const CALLS_AN_ARENA_FUNCTION: &str = "fn caller(n : i64) : i64 { return once(n); }\n";

/// The carrier is a local of the outer body and the carried object is made in
/// the inner loop: the object dies with the outer turn.
const ROUNDS: &str = "fn rounds(n : i64) : i64 {
    let mut acc : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        let mut cur : Wrap = new Wrap(0);
        let mut j : i64 = 0;
        while (j < n) {
            let w : Wrap = new Wrap(j);
            cur = w;
            j = j + 1;
        }
        acc = acc + cur.value;
        i = i + 1;
    }
    return acc;
}
";

const LENDING_ROUNDS: &str = "fn rounds(n : i64) : i64 {
    let mut acc : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        let mut cur : Wrap = new Wrap(0);
        let mut j : i64 = 0;
        while (j < n) {
            let w : Wrap = new Wrap(j);
            cur = w;
            j = j + 1;
        }
        acc = acc + peek(cur);
        i = i + 1;
    }
    return acc;
}
";

const FOR_OF_ROUNDS: &str = "fn rounds(n : i64) : i64 {
    let mut acc : i64 = 0;
    for (i of 0..n) {
        let mut cur : Wrap = new Wrap(0);
        for (j of 0..n) {
            let w : Wrap = new Wrap(j);
            cur = w;
        }
        acc = acc + cur.value;
    }
    return acc;
}
";

/// The arena value `a` is carried into `prev`, which outlives the iteration.
const STORED_OUTSIDE: &str = "fn rounds(n : i64) : i64 {
    let mut acc : i64 = 0;
    let mut prev : Wrap = new Wrap(0);
    let mut i : i64 = 0;
    while (i < n) {
        let a : Wrap = new Wrap(i);
        let b : Wrap = new Wrap(i + 1);
        let p : Pair = new Pair(a, b);
        acc = acc + p.n;
        prev = a;
        i = i + 1;
    }
    return acc + prev.value;
}
";

/// The object is carried through a local of the middle body, a nested loop's
/// own scope: the outer loop cannot tell that write from one leaving the turn,
/// so only the middle loop rewinds.
const NESTED_ROUNDS: &str = "fn grid(n : i64) : i64 {
    let mut acc : i64 = 0;
    for (i of 0..n) {
        for (j of 0..n) {
            let mut cur : Wrap = new Wrap(0);
            for (m of 0..n) {
                let w : Wrap = new Wrap(m);
                cur = w;
            }
            acc = acc + cur.value;
        }
    }
    return acc;
}
";

const PLAIN_LOOP: &str = "fn count(n : i64) : i64 {
    let mut acc : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        acc = acc + i;
        i = i + 1;
    }
    return acc;
}
";

const SIBLING_LOOPS: &str = "fn both(n : i64) : i64 {
    let mut acc : i64 = 0;
    let mut i : i64 = 0;
    while (i < n) {
        let mut cur : Wrap = new Wrap(0);
        let mut j : i64 = 0;
        while (j < n) {
            let w : Wrap = new Wrap(j);
            cur = w;
            j = j + 1;
        }
        acc = acc + cur.value;
        i = i + 1;
    }
    let mut q : i64 = 0;
    while (q < n) {
        acc = acc + q;
        q = q + 1;
    }
    return acc;
}
";

/// The rewind is the release of an arena object: a statement naming one hands
/// the block to `free` and the rewind recycles it a second time.
#[test]
fn test_release_arena_object_has_none_on_either_path_of_an_early_return() {
    let program = program_with_classes(ONCE_WITH_EARLY_RETURN);
    assert!(
        !arena_locals(&program, "once").is_empty(),
        "the objects must reach the arena, or nothing is tested"
    );
    assert!(released_arena_locals(&program, "once").is_empty());
}

/// The same on the path that leaves a loop early.
#[test]
fn test_release_arena_object_has_none_on_a_break_path() {
    let program = program_with_classes(ARENA_OBJECTS_WITH_BREAK);
    assert!(
        !arena_locals(&program, "rounds").is_empty(),
        "the loop's objects must reach the arena, or nothing is tested"
    );
    assert!(released_arena_locals(&program, "rounds").is_empty());
}

/// An arena buffer is reclaimed by the rewind at every exit: no statement frees
/// it on either return.
#[test]
fn test_release_arena_buffer_has_none_on_any_exit() {
    let program = program_with_classes(ARENA_BUFFER_WITH_EARLY_RETURN);
    assert_eq!(arena_locals(&program, "f").len(), 1);
    assert!(released_arena_locals(&program, "f").is_empty());
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
}

/// A heap buffer owes exactly one release on each path that leaves it: the
/// control the two tests above are read against.
#[test]
fn test_release_heap_buffer_has_one_release_per_exit_path() {
    let program = program_with_classes(HEAP_BUFFER_WITH_EARLY_RETURN);
    assert!(Placements::of(&program, "f").arena.is_empty());
    assert_eq!(Releases::of(&program, "f").array_total(), TWO_EXIT_PATHS);
}

/// A heap buffer declared in a loop body is freed once at the end of its
/// iteration.
#[test]
fn test_release_loop_body_buffer_is_released_once_per_iteration() {
    let program = program_with_classes(LOOP_BUFFER);
    assert_eq!(Placements::of(&program, "f").arrays.len(), 1);
    assert_eq!(Releases::of(&program, "f").array_total(), 1);
}

/// The path that breaks out of the iteration needs its own release.
#[test]
fn test_release_loop_body_buffer_is_released_on_the_break_path_too() {
    let program = program_with_classes(LOOP_BUFFER_WITH_BREAK);
    assert_eq!(Placements::of(&program, "f").arrays.len(), 1);
    assert_eq!(
        Releases::of(&program, "f").array_total(),
        BREAK_AND_ITERATION_END
    );
}

/// A buffer the huge tier mapped is unmapped by a release that carries the exact
/// size, since only the tier that allocated it can free it.
#[test]
fn test_release_huge_buffer_carries_the_size_of_its_mapping() {
    let count = HUGE_PAGE_MIN_BYTES / ELEMENT_BYTES;
    let source = HUGE_LOOP_BUFFER.replace("COUNT", &count.to_string());
    let program = program_with_classes(&source);
    let expected = count * ELEMENT_BYTES;
    assert_eq!(Releases::of(&program, "f").huge_free_sizes, vec![expected]);
}

/// A heap object owes exactly one release when its scope ends on the only path.
#[test]
fn test_release_heap_object_has_one_release_on_a_single_path() {
    let program = program_with_classes(HEAP_OBJECT);
    assert_eq!(Placements::of(&program, "single").heap_of("Wrap"), 1);
    assert_eq!(Releases::of(&program, "single").object_total(), 1);
}

/// One release per path: an early return does not share the release of the
/// path that falls through.
#[test]
fn test_release_heap_object_has_one_release_per_exit_path() {
    let program = program_with_classes(HEAP_OBJECT);
    assert_eq!(Placements::of(&program, "early").heap_of("Wrap"), 1);
    assert_eq!(
        Releases::of(&program, "early").object_total(),
        TWO_EXIT_PATHS
    );
}

/// A loop body that breaks releases where it breaks and where the iteration
/// ends, never twice on one path.
#[test]
fn test_release_heap_object_in_a_loop_is_released_on_break_and_at_iteration_end() {
    let program = program_with_classes(HEAP_OBJECT);
    assert!(Placements::of(&program, "scan").heap_of("Wrap") >= 1);
    assert_eq!(
        Releases::of(&program, "scan").object_total(),
        BREAK_AND_ITERATION_END
    );
}

/// A frame slot is popped with the frame, so no release statement names it.
#[test]
fn test_release_stack_object_of_a_trivial_class_files_nothing() {
    let program = program_with_classes(STACK_ONLY);
    assert_eq!(Placements::of(&program, "f").stack_of("Wrap"), 1);
    let releases = Releases::of(&program, "f");
    assert_eq!(releases.object_total(), 0);
    assert_eq!(releases.array_total(), 0);
}

/// A function rewinds exactly when its body bumps the arena: a buffer is enough.
#[test]
fn test_uses_arena_is_set_for_a_function_holding_an_arena_buffer() {
    let program = program_with_classes(ARENA_BUFFER_WITH_EARLY_RETURN);
    assert!(!arena_locals(&program, "f").is_empty());
    assert!(user_fn(&program, "f").uses_arena);
}

/// An arena object is enough as well.
#[test]
fn test_uses_arena_is_set_for_a_function_holding_arena_objects() {
    let program = program_with_classes(ONCE);
    assert!(!arena_locals(&program, "once").is_empty());
    assert!(user_fn(&program, "once").uses_arena);
}

/// A frame slot needs no mark and no rewind.
#[test]
fn test_uses_arena_is_unset_for_a_function_holding_only_a_frame_slot() {
    let program = program_with_classes(STACK_ONLY);
    assert_eq!(Placements::of(&program, "f").stack_of("Wrap"), 1);
    assert!(!user_fn(&program, "f").uses_arena);
}

/// A buffer the function returns lives on the heap, and the function pays
/// nothing for an arena it never touches.
#[test]
fn test_uses_arena_is_unset_for_a_function_holding_only_a_heap_buffer() {
    let program = program_with_classes(LIBC_BUFFER_ONLY);
    assert_eq!(Placements::of(&program, "f").arrays.len(), 1);
    assert!(Placements::of(&program, "f").arena.is_empty());
    assert!(!user_fn(&program, "f").uses_arena);
}

/// The mark belongs to the function that bumps: its caller inherits the bump
/// position and rewinds to nothing of its own.
#[test]
fn test_uses_arena_is_unset_for_the_caller_of_an_arena_function() {
    let program = program_with_classes(&[ONCE, CALLS_AN_ARENA_FUNCTION].concat());
    assert!(user_fn(&program, "once").uses_arena);
    assert!(!user_fn(&program, "caller").uses_arena);
}

/// A loop whose arena objects die with the turn rewinds each turn, and the
/// objects still owe no release. The inner loop carries its object into a local
/// of the outer body, so it keeps the outer's rewind.
#[test]
fn test_loop_scope_is_per_iteration_when_arena_values_die_with_the_turn() {
    let program = program_with_classes(ROUNDS);
    assert!(!arena_locals(&program, "rounds").is_empty());
    assert_eq!(loop_scopes(&program, "rounds"), vec![true, false]);
    assert!(released_arena_locals(&program, "rounds").is_empty());
}

/// Lending an arena object to a callee that keeps nothing leaves the scope.
#[test]
fn test_loop_scope_is_per_iteration_when_arena_values_are_only_lent() {
    let program = program_with_classes(LENDING_ROUNDS);
    assert!(!arena_locals(&program, "rounds").is_empty());
    assert_eq!(loop_scopes(&program, "rounds"), vec![true, false]);
}

/// A `for` loop over a range is stamped by the same rule as a `while`.
#[test]
fn test_loop_scope_is_per_iteration_for_a_range_loop() {
    let program = program_with_classes(FOR_OF_ROUNDS);
    assert!(!arena_locals(&program, "rounds").is_empty());
    assert_eq!(loop_scopes(&program, "rounds"), vec![true, false]);
}

/// A value carried into a local that outlives the turn would be recycled while
/// the next turn still reads it, so the loop keeps the function's rewind alone.
#[test]
fn test_loop_scope_is_refused_when_an_arena_value_is_stored_into_an_outer_local() {
    let program = program_with_classes(STORED_OUTSIDE);
    assert!(
        !arena_locals(&program, "rounds").is_empty(),
        "the loop's objects must reach the arena, or nothing is tested"
    );
    assert_eq!(loop_scopes(&program, "rounds"), vec![false]);
}

/// The middle loop owns the carrier and rewinds per turn; the outer loop
/// refuses, because a write into a nested loop's local is not provably confined
/// to its own turn, and the innermost loop carries the object out of its turn.
#[test]
fn test_loop_scope_of_nested_loops_is_decided_per_loop() {
    let program = program_with_classes(NESTED_ROUNDS);
    assert!(!arena_locals(&program, "grid").is_empty());
    assert_eq!(loop_scopes(&program, "grid"), vec![false, true, false]);
}

/// A loop that allocates nothing in the arena has no scope to rewind.
#[test]
fn test_loop_scope_is_unset_when_the_body_allocates_nothing_in_the_arena() {
    let program = program_with_classes(PLAIN_LOOP);
    assert!(arena_locals(&program, "count").is_empty());
    assert_eq!(loop_scopes(&program, "count"), vec![false]);
}

/// A loop-body buffer on the heap bumps nothing, so the loop has nothing to
/// rewind.
#[test]
fn test_loop_scope_is_unset_for_a_loop_whose_buffer_is_heap() {
    let program = program_with_classes(LOOP_BUFFER);
    assert_eq!(Placements::of(&program, "f").arrays.len(), 1);
    assert_eq!(loop_scopes(&program, "f"), vec![false]);
}

/// The unpinned twin: the buffer is bumped in the arena, the loop rewinds every
/// turn, and no statement releases what the rewind reclaims.
#[test]
fn test_loop_scope_rewinds_a_loop_whose_buffer_lives_in_the_arena() {
    let program = program_with_classes(LOOP_ARENA_BUFFER);
    assert_eq!(
        Placements::of(&program, "f").only_array(),
        HirAllocStrategy::ArenaBump
    );
    assert_eq!(loop_scopes(&program, "f"), vec![true]);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
}

/// Two loops of one body are stamped on their own contents: the plain sibling
/// does not inherit its neighbour's verdict.
#[test]
fn test_loop_scope_of_sibling_loops_is_stamped_independently() {
    let program = program_with_classes(SIBLING_LOOPS);
    assert!(!arena_locals(&program, "both").is_empty());
    assert_eq!(loop_scopes(&program, "both"), vec![true, false, false]);
}
