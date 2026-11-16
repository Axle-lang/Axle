//! The tier a `new T[n]` buffer lands in, read off programs the real front end
//! produced.
//!
//! One verdict — confined to its frame or not — and one shape — a literal count
//! of plain scalars that fits a slot, or anything else — pick between five
//! placements: the frame slot, the frame's arena, the libc heap, the huge tier
//! and the shared tier. Each test fixes one cell of that table, and the
//! escaping and owning cells are the ones that must never read as confined: a
//! rewind walks no slot, so an owning element placed in the arena is released by
//! nobody, and an escaping buffer placed in a frame dangles in the caller.
//!
//! Every test asserts the buffer exists before it asserts where it landed.

use axle_common::limits::{ARRAY_HEADER_SIZE, HUGE_PAGE_MIN_BYTES, STACK_ALLOC_BYTES_MAX};
use axle_hir::HirAllocStrategy;

use super::tier_probe::{loop_scopes, program_with_classes, Placements, Releases};
use super::user_fn;

/// The byte width of the `i64` element the sized fixtures allocate.
const ELEMENT_BYTES: u64 = 8;

/// A count small enough for any frame slot.
const SMALL_COUNT: u64 = 16;

/// A buffer of a literal count that is only indexed.
const CONSTANT_BUFFER: &str = "fn f() : i64 {
    let mut b : i64[] = new i64[COUNT];
    b[0] = 1;
    return b[0];
}
";

/// The same buffer, handed to the caller.
const RETURNED_CONSTANT_BUFFER: &str = "fn f() : i64[] {
    let mut b : i64[] = new i64[COUNT];
    b[0] = 1;
    return b;
}
";

const DYNAMIC_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    return b[0];
}
";

const RETURNED_DYNAMIC_BUFFER: &str = "fn f(n : i64) : i64[] {
    let mut b : i64[] = new i64[n];
    b[0] = n;
    return b;
}
";

const FLOAT_BUFFER: &str = "fn f(n : i64) : f64 {
    let mut b : f64[] = new f64[n];
    b[0] = 1.5;
    return b[0];
}
";

const STRING_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : string[] = new string[n];
    return b.length;
}
";

const OBJECT_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : Wrap[] = new Wrap[n];
    return b.length;
}
";

const SHARED_ELEMENT_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : Shared<Wrap>[] = new Shared<Wrap>[n];
    return b.length;
}
";

const REBOUND_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 1;
    b = new i64[n + 1];
    return b[0];
}
";

const ALIASED_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 1;
    let c : i64[] = b;
    return c[0];
}
";

const HAND_FREED_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 1;
    let v : i64 = b[0];
    drop b;
    return v;
}
";

const LOOP_DYNAMIC_BUFFER: &str = "fn f(n : i64) : i64 {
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

/// The same buffer, beside an object stored where the next iteration reads it.
const LOOP_BUFFER_BESIDE_A_KEPT_OBJECT: &str = "fn f(n : i64) : i64 {
    let mut s : i64 = 0;
    let mut k : i64 = 0;
    let mut last = new Wrap(0);
    while (k < n) {
        let mut b : i64[] = new i64[n];
        b[0] = k;
        last = new Wrap(b[0]);
        s = s + last.value;
        k = k + 1;
    }
    return s + last.value;
}
";

const LOOP_CONSTANT_BUFFER: &str = "fn f(n : i64) : i64 {
    let mut s : i64 = 0;
    let mut k : i64 = 0;
    while (k < n) {
        let mut b : i64[] = new i64[COUNT];
        b[0] = k;
        s = s + b[0];
        k = k + 1;
    }
    return s;
}
";

/// The callee `total` only reads its buffer; `keep` takes it over.
const CALLEES: &str = "fn total(xs : i64[]) : i64 {
    let mut s : i64 = 0;
    let mut i : i64 = 0;
    while (i < xs.length) {
        s = s + xs[i];
        i = i + 1;
    }
    return s;
}
fn keep(own xs : i64[]) : i64 { return xs[0]; }
class Holder {
    pub(file) data : i64[];
    constructor(xs : i64[]) { self.data = xs; }
}
";

const LENT_DYNAMIC: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 7;
    return total(b);
}
";

const LENT_SMALL: &str = "fn f() : i64 {
    let mut b : i64[] = new i64[16];
    b[0] = 7;
    return total(b);
}
";

const GIVEN_TO_AN_OWNING_CALLEE: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 7;
    return keep(b);
}
";

const KEPT_BY_A_CONSTRUCTOR: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 7;
    let h : Holder = new Holder(b);
    return 0;
}
";

const SPAWNED: &str = "fn f(n : i64) : i64 {
    let mut b : i64[] = new i64[n];
    b[0] = 3;
    let t : Future<i64> = spawn keep(b);
    return await t;
}
";

const SHARED_HANDLE: &str = "fn f(n : i64) : i64 {
    let s : Shared<i64[]> = share new i64[n];
    return s.length;
}
";

/// One buffer only the frame reaches and one it hands out, side by side.
const NEIGHBOURS: &str = "fn f(n : i64) : i64[] {
    let mut tmp : i64[] = new i64[n];
    tmp[0] = 1;
    let mut out : i64[] = new i64[n];
    out[0] = tmp[0];
    return out;
}
";

fn with_count(template: &str, count: u64) -> String {
    template.replace("COUNT", &count.to_string())
}

fn is_libc(tier: HirAllocStrategy) -> bool {
    matches!(
        tier,
        HirAllocStrategy::LibcMalloc | HirAllocStrategy::LibcCalloc
    )
}

/// The count whose region (header plus payload) is exactly the stack cap.
fn cap_count() -> u64 {
    (STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE) / ELEMENT_BYTES
}

/// The count of an `i64` payload at the huge-page threshold.
fn huge_count() -> u64 {
    HUGE_PAGE_MIN_BYTES / ELEMENT_BYTES
}

fn tier_of(source: &str) -> HirAllocStrategy {
    let program = program_with_classes(source);
    Placements::of(&program, "f").only_array()
}

/// A small literal count only indexed in its frame takes a frame slot, which the
/// frame's pop reclaims: nothing frees it and nothing rewinds for it.
#[test]
fn test_tier_array_small_constant_confined_is_a_frame_slot() {
    let program = program_with_classes(&with_count(CONSTANT_BUFFER, SMALL_COUNT));
    assert_eq!(
        Placements::of(&program, "f").only_array(),
        HirAllocStrategy::StackAlloca
    );
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
    assert!(!user_fn(&program, "f").uses_arena);
}

/// The slot's boundary is inclusive: a region exactly at the stack cap still
/// fits it.
#[test]
fn test_tier_array_constant_region_at_the_stack_cap_is_a_frame_slot() {
    let tier = tier_of(&with_count(CONSTANT_BUFFER, cap_count()));
    assert_eq!(tier, HirAllocStrategy::StackAlloca);
}

/// One element past the cap no longer fits a slot, and a confined buffer the
/// slot cannot take is bumped in the frame's arena.
#[test]
fn test_tier_array_constant_one_element_past_the_stack_cap_is_arena_bumped() {
    let tier = tier_of(&with_count(CONSTANT_BUFFER, cap_count() + 1));
    assert_eq!(tier, HirAllocStrategy::ArenaBump);
}

/// A count known only at run time cannot be a slot, and a confined buffer is
/// bumped in the arena whose rewind the function then owes.
#[test]
fn test_tier_array_dynamic_count_confined_is_arena_bumped() {
    let program = program_with_classes(DYNAMIC_BUFFER);
    assert_eq!(
        Placements::of(&program, "f").only_array(),
        HirAllocStrategy::ArenaBump
    );
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
    assert!(user_fn(&program, "f").uses_arena);
}

/// The arena is chosen before the huge tier: a confined region at the huge
/// threshold is a bump, handed back by the rewind, never a mapping.
#[test]
fn test_tier_array_huge_constant_confined_is_arena_bumped() {
    let tier = tier_of(&with_count(CONSTANT_BUFFER, huge_count()));
    assert_eq!(tier, HirAllocStrategy::ArenaBump);
}

/// An escaping buffer at the huge threshold keeps the huge tier, zeroed by the
/// kernel's fresh pages.
#[test]
fn test_tier_array_huge_constant_returned_is_huge_calloc() {
    let tier = tier_of(&with_count(RETURNED_CONSTANT_BUFFER, huge_count()));
    assert_eq!(tier, HirAllocStrategy::HugeCalloc);
}

/// An escaping buffer of a count only known at run time can never be proven
/// huge, so it takes the libc heap.
#[test]
fn test_tier_array_dynamic_count_returned_is_libc() {
    assert!(is_libc(tier_of(RETURNED_DYNAMIC_BUFFER)));
}

/// A returned buffer stays on the heap whatever its size: the frame slot is the
/// size's answer only for a buffer that does not leave.
#[test]
fn test_tier_array_small_constant_returned_is_libc() {
    let tier = tier_of(&with_count(RETURNED_CONSTANT_BUFFER, SMALL_COUNT));
    assert!(is_libc(tier), "routed to {tier:?}");
}

/// A float is a plain scalar like an integer: nothing in its slot needs a
/// release, so the arena takes it.
#[test]
fn test_tier_array_float_elements_are_arena_bumped() {
    assert_eq!(tier_of(FLOAT_BUFFER), HirAllocStrategy::ArenaBump);
}

/// A rewind walks no slot, so a `string` in one would never be released.
#[test]
fn test_tier_array_string_elements_never_reach_the_arena() {
    let program = program_with_classes(STRING_BUFFER);
    let tier = Placements::of(&program, "f").only_array();
    assert!(is_libc(tier), "routed to {tier:?}");
    assert!(Releases::of(&program, "f").array_total() > 0);
    assert!(!user_fn(&program, "f").uses_arena);
}

/// The same rule for an object element: its destructor is a per-slot release.
#[test]
fn test_tier_array_object_elements_never_reach_the_arena() {
    let program = program_with_classes(OBJECT_BUFFER);
    let tier = Placements::of(&program, "f").only_array();
    assert!(is_libc(tier), "routed to {tier:?}");
    assert!(Releases::of(&program, "f").array_total() > 0);
}

/// A counted element is released by a decrement per slot, which only the heap
/// buffer's teardown walk performs.
#[test]
fn test_tier_array_shared_elements_never_reach_the_arena() {
    let program = program_with_classes(SHARED_ELEMENT_BUFFER);
    let tier = Placements::of(&program, "f").only_array();
    assert!(is_libc(tier), "routed to {tier:?}");
    assert!(Releases::of(&program, "f").array_total() > 0);
}

/// A re-bound name no longer proves which buffer it holds at the exit, so
/// neither allocation may be taken for the frame's.
#[test]
fn test_tier_array_rebound_buffer_stays_libc() {
    let program = program_with_classes(REBOUND_BUFFER);
    let found = Placements::of(&program, "f");
    assert!(!found.arrays.is_empty(), "the buffers must exist");
    assert!(
        found.arrays.iter().all(|tier| is_libc(*tier)),
        "{:?}",
        found.arrays
    );
}

/// A second name reaches the storage with a lifetime of its own.
#[test]
fn test_tier_array_aliased_buffer_stays_libc() {
    let tier = tier_of(ALIASED_BUFFER);
    assert!(is_libc(tier), "routed to {tier:?}");
}

/// A hand-written `drop` names the local, and a hand-freed buffer is the
/// allocator's to take back.
#[test]
fn test_tier_array_hand_freed_buffer_stays_libc() {
    let tier = tier_of(HAND_FREED_BUFFER);
    assert!(is_libc(tier), "routed to {tier:?}");
}

/// A loop whose iteration keeps its arena storage to itself rewinds at the end
/// of every turn, so the buffer it declares is bumped there and reclaimed each
/// iteration: the tier and the loop's rewind come out of one verdict.
#[test]
fn test_tier_array_declared_in_a_rewinding_loop_is_arena_bumped() {
    let program = program_with_classes(LOOP_DYNAMIC_BUFFER);
    let tier = Placements::of(&program, "f").only_array();
    assert_eq!(tier, HirAllocStrategy::ArenaBump);
    assert!(user_fn(&program, "f").uses_arena);
    assert_eq!(loop_scopes(&program, "f"), vec![true]);
}

/// The control: an object stored outside the body keeps the loop from
/// rewinding, and an arena bump per iteration would pile up until the function
/// returns, so the buffer keeps the heap, which frees it at each turn's end.
#[test]
fn test_tier_array_declared_in_a_loop_that_cannot_rewind_stays_libc() {
    let program = program_with_classes(LOOP_BUFFER_BESIDE_A_KEPT_OBJECT);
    let tier = Placements::of(&program, "f").only_array();
    assert!(is_libc(tier), "routed to {tier:?}");
    assert_eq!(loop_scopes(&program, "f"), vec![false]);
}

/// The control: a frame slot is one slot however often its declaration runs, so
/// the loop keeps it.
#[test]
fn test_tier_array_small_constant_in_a_loop_keeps_its_frame_slot() {
    let tier = tier_of(&with_count(LOOP_CONSTANT_BUFFER, SMALL_COUNT));
    assert_eq!(tier, HirAllocStrategy::StackAlloca);
}

/// A callee that only reads the buffer leaves it confined: a runtime count is
/// bumped, and a small constant keeps its slot.
#[test]
fn test_tier_array_lent_to_a_reading_callee_stays_confined() {
    let lent = [CALLEES, LENT_DYNAMIC].concat();
    assert_eq!(tier_of(&lent), HirAllocStrategy::ArenaBump);
    let small = [CALLEES, LENT_SMALL].concat();
    assert_eq!(tier_of(&small), HirAllocStrategy::StackAlloca);
}

/// An `own` parameter keeps what it is given.
#[test]
fn test_tier_array_given_to_an_owning_callee_escapes() {
    let tier = tier_of(&[CALLEES, GIVEN_TO_AN_OWNING_CALLEE].concat());
    assert!(is_libc(tier), "routed to {tier:?}");
}

/// A constructor that stores its argument keeps the buffer past the call.
#[test]
fn test_tier_array_kept_by_a_constructor_escapes() {
    let tier = tier_of(&[CALLEES, KEPT_BY_A_CONSTRUCTOR].concat());
    assert!(is_libc(tier), "routed to {tier:?}");
}

/// A task outlives the frame that launched it.
#[test]
fn test_tier_array_launched_by_a_spawn_escapes() {
    let tier = tier_of(&[CALLEES, SPAWNED].concat());
    assert!(is_libc(tier), "routed to {tier:?}");
}

/// A `Shared<T[]>` handle holds its block in the shared tier, whatever size and
/// confinement would route an owned buffer to.
#[test]
fn test_tier_array_held_by_a_shared_handle_takes_the_shared_tier() {
    assert_eq!(tier_of(SHARED_HANDLE), HirAllocStrategy::SharedAlloc);
}

/// The verdict is per buffer: one the frame alone reaches is bumped while its
/// neighbour, which the function returns, keeps the heap.
#[test]
fn test_tier_array_neighbouring_buffers_are_judged_independently() {
    let program = program_with_classes(NEIGHBOURS);
    let found = Placements::of(&program, "f");
    assert_eq!(found.arrays.len(), 2, "both buffers must exist");
    assert_eq!(found.arrays[0], HirAllocStrategy::ArenaBump);
    assert!(is_libc(found.arrays[1]), "routed to {:?}", found.arrays[1]);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
    assert!(user_fn(&program, "f").uses_arena);
}
