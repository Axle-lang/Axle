//! Twisted placement cases for array buffers and loop arenas: the shapes the plain
//! tier suites do not reach (loops with break and continue, early returns, two
//! exits, owning elements, buffers handed to owning callees, reassignment, and
//! the size boundaries). Every expectation is read from the decision-journal and
//! drop-insertion docs; none is copied from what the compiler prints. A failing
//! test here names a placement or release that contradicts those docs.
//!
//! Read through the real front end: the allocation nodes are found in the analysed
//! program and the journal is asked about those nodes only.

use axle_common::limits::{ARRAY_HEADER_SIZE, HUGE_PAGE_MIN_BYTES, STACK_ALLOC_BYTES_MAX};
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::HirAllocStrategy;
use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

use super::tier_probe::{
    loop_scopes, program_with_classes, released_arena_locals, Placements, Releases, CLASSES,
};
use super::{analyze_code, user_fn};

/// The byte width of the `i64` element every sized fixture allocates.
const ELEMENT_BYTES: u64 = 8;

/// A count that fits any frame slot.
const SMALL_COUNT: u64 = 16;

/// A count of zero, the degenerate allocation.
const ZERO_COUNT: u64 = 0;

/// The fill of a repeat that the zero tier serves (`calloc` or the zeroed huge tier).
const ZERO_FILL: &str = "0";

/// A non-zero fill, which keeps the buffer off the zeroed tiers.
const NONZERO_FILL: &str = "5";

/// The element types a confined buffer may hold without any owned resource.
const PLAIN_ELEMENT_TYPES: [&str; 4] = ["bool", "char", "f32", "i8"];

/// Where a `new T[n]` in a loop body is cleared by its turn, with a `break` out.
const BREAK_IN_LOOP: &str = "fn f(n : i64) : i64 {
    var s : i64 = 0;
    var k : i64 = 0;
    while (k < n) {
        var b : i64[] = new i64[n];
        b[0] = k;
        if (k > 2) { break; }
        s = s + b[0];
        k = k + 1;
    }
    return s;
}
";

/// The same loop, leaving the turn by `continue` before the buffer is read.
const CONTINUE_IN_LOOP: &str = "fn f(n : i64) : i64 {
    var s : i64 = 0;
    var k : i64 = 0;
    while (k < n) {
        var b : i64[] = new i64[n];
        b[0] = k;
        k = k + 1;
        if (k > 2) { continue; }
        s = s + b[0];
    }
    return s;
}
";

/// A confined buffer that a branch returns from before the fall-through.
const EARLY_RETURN_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = n;
    if (n > 3) { return b[0]; }
    return 0;
}
";

/// The frame-slot buffer of [`SMALL_COUNT`] with the same early return.
const EARLY_RETURN_FRAME_SLOT: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[COUNT];
    b[0] = n;
    if (n > 3) { return b[0]; }
    return 0;
}
";

/// An owning-element buffer released on two different exits.
const STRING_TWO_EXITS: &str = "fn f(n : i64) : i64 {
    var b : string[] = new string[n];
    if (n > 3) { return b.length; }
    return b.length;
}
";

/// A buffer returned to the caller, of a count that fits a frame slot.
const RETURNED_CONSTANT_BUFFER: &str = "fn f() : i64[] {
    var b : i64[] = new i64[COUNT];
    b[0] = 1;
    return b;
}
";

const RETURNED_DYNAMIC_BUFFER: &str = "fn f(n : i64) : i64[] {
    var b : i64[] = new i64[n];
    b[0] = n;
    return b;
}
";

/// A buffer released by a hand `drop` and never by the scope exit.
const HAND_DROPPED_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 1;
    let v : i64 = b[0];
    drop b;
    return v;
}
";

/// A buffer read through a second local.
const ALIASED_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 1;
    let c : i64[] = b;
    return c[0];
}
";

/// A buffer only measured and indexed, with no store back into the loop.
const LENT_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 7;
    return total(b);
}
";

/// A buffer declared before a loop and indexed inside it.
const OUTER_BUFFER_IN_LOOP: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    var s : i64 = 0;
    var k : i64 = 0;
    while (k < n) {
        b[k] = k;
        s = s + b[k];
        k = k + 1;
    }
    return s;
}
";

/// Buffers declared in the two branches of one conditional.
const BRANCH_BUFFERS: &str = "fn f(n : i64) : i64 {
    var s : i64 = 0;
    if (n > 0) {
        var b : i64[] = new i64[n];
        b[0] = 1;
        s = b[0];
    } else {
        var c : i64[] = new i64[n];
        c[0] = 2;
        s = c[0];
    }
    return s;
}
";

/// A buffer declared in an inner loop, inside an outer loop.
const NESTED_LOOP_BUFFER: &str = "fn f(n : i64) : i64 {
    var s : i64 = 0;
    var k : i64 = 0;
    while (k < n) {
        var j : i64 = 0;
        while (j < n) {
            var b : i64[] = new i64[n];
            b[0] = j;
            s = s + b[0];
            j = j + 1;
        }
        k = k + 1;
    }
    return s;
}
";

/// A buffer declared in a loop body, the same shape the existing suites use.
const LOOP_BODY_BUFFER: &str = "fn f(n : i64) : i64 {
    var s : i64 = 0;
    var k : i64 = 0;
    while (k < n) {
        var b : i64[] = new i64[n];
        b[0] = k;
        s = s + b[0];
        k = k + 1;
    }
    return s;
}
";

/// A buffer rebound to a second, longer allocation.
const REBOUND_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 1;
    b = new i64[n + 1];
    return b[0];
}
";

/// The three allocation forms in one body: a dynamic buffer, a constant-count
/// buffer and a repeat.
const THREE_FORMS: &str = "fn f(n : i64) : i64 {
    var a : i64[] = new i64[n];
    var c : i64[] = new i64[16];
    var r : i64[600] = i64[600](5);
    a[0] = 1;
    c[0] = 2;
    r[0] = 3;
    return a[0] + c[0] + r[0];
}
";

/// A buffer the frame passes to a constructor that keeps it in a field.
const CONSTRUCTOR_KEEPS_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 7;
    let h : Holder = new Holder(b);
    return 0;
}
";

/// A buffer handed to a callee that takes ownership of it.
const GIVEN_TO_OWNING_CALLEE: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 7;
    return keep(own b);
}
";

/// A buffer handed to a spawned task that takes ownership of it.
const SPAWNED_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : i64[] = new i64[n];
    b[0] = 3;
    let t : Future<i64> = spawn keep(own b);
    return await t;
}
";

/// A confined buffer of the element type substituted for `ELEM`, only measured.
const ELEMENT_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : ELEM[] = new ELEM[n];
    return b.length;
}
";

const STRING_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : string[] = new string[n];
    return b.length;
}
";

const OBJECT_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : Wrap[] = new Wrap[n];
    return b.length;
}
";

const SHARED_ELEMENT_BUFFER: &str = "fn f(n : i64) : i64 {
    var b : Shared<Wrap>[] = new Shared<Wrap>[n];
    return b.length;
}
";

/// A fixed-size repeat whose value and count are substituted per test.
const REPEAT_FIXTURE: &str = "fn f(n : i64) : i64 {
    var b : i64[COUNT] = i64[COUNT](VALUE);
    b[0] = n;
    return b[0];
}
";

/// The callees the escape cases hand the buffer to, with a `Holder` that keeps its
/// argument. The same shapes the tier suites use.
const CALLEES: &str = "fn total(xs : i64[]) : i64 {
    var s : i64 = 0;
    var i : i64 = 0;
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

/// The source with `COUNT` replaced by a literal count.
fn with_count(template: &str, count: u64) -> String {
    template.replace("COUNT", &count.to_string())
}

/// The repeat fixture at a literal count and fill.
fn repeat_source(count: u64, fill: &str) -> String {
    REPEAT_FIXTURE
        .replace("COUNT", &count.to_string())
        .replace("VALUE", fill)
}

/// The count whose region (header plus payload) is exactly the stack cap.
fn stack_region_cap_count() -> u64 {
    (STACK_ALLOC_BYTES_MAX - ARRAY_HEADER_SIZE) / ELEMENT_BYTES
}

/// The count of an `i64` payload at the huge-page floor.
fn huge_floor_count() -> u64 {
    HUGE_PAGE_MIN_BYTES / ELEMENT_BYTES
}

/// Every `NewArray` and `ArrayRepeat` of `f`, found by walking its HIR.
struct AllocationNodes {
    found: Vec<HirNodeId>,
}

impl HirVisit for AllocationNodes {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::NewArray(array) => self.found.push(array.count.id),
            HirExprKind::ArrayRepeat { .. } => self.found.push(expr.id),
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The allocation nodes of `f`, and the tier journal lines filed for them.
struct Filed {
    nodes: Vec<HirNodeId>,
    lines: Vec<Decision>,
}

/// Analyse `source` under a recorder and keep the lines filed for `f`'s allocations.
fn filed(source: &str) -> Filed {
    let recording = recorder().expect("a fresh thread is not recording");
    let program = analyze_code(source).expect("the fixture compiles");
    let journal = recording.take();
    let mut walk = AllocationNodes { found: Vec::new() };
    walk_hir_block(&mut walk, &user_fn(&program, "f").body);
    let nodes = walk.found;
    let lines = journal
        .into_iter()
        .filter(|decision| decision.subject == Subject::AllocationTier)
        .filter(|decision| decision.node.is_some_and(|node| nodes.contains(&node)))
        .collect();
    Filed { nodes, lines }
}

/// Whether a journal outcome says a tier was applied.
fn is_applied(outcome: &Outcome) -> bool {
    matches!(outcome, Outcome::Applied(_) | Outcome::PassChangedProgram)
}

/// The refusals among `lines`, by blocker.
fn blockers(lines: &[Decision]) -> Vec<Blocker> {
    lines
        .iter()
        .filter_map(|line| match line.outcome {
            Outcome::Declined(blocker) => Some(blocker),
            Outcome::Applied(_) | Outcome::PassChangedProgram => None,
        })
        .collect()
}

/// Every allocation of `f` files at most one applied tier and at most one frame
/// refusal beside it: a second line is a duplicate, a third is a double decision.
fn assert_one_tier_line_per_allocation(source: &str, expected: usize) {
    let filed = filed(source);
    assert_eq!(filed.nodes.len(), expected, "allocation nodes of f");
    for node in &filed.nodes {
        let mine: Vec<&Decision> = filed
            .lines
            .iter()
            .filter(|line| line.node == Some(*node))
            .collect();
        let applied = mine.iter().filter(|line| is_applied(&line.outcome)).count();
        assert!(applied <= 1, "two applied tiers for one node: {mine:?}");
        assert!(
            (1..=2).contains(&mine.len()),
            "a tier line and at most one refusal: {mine:?}"
        );
    }
}

/// The single tier `f` gives its one `new T[n]`.
fn only_tier(program: &HirProgram) -> HirAllocStrategy {
    Placements::of(program, "f").only_array()
}

/// Storage the frame or an arena reclaims, which no release statement may free.
fn is_frame_or_arena(tier: HirAllocStrategy) -> bool {
    matches!(
        tier,
        HirAllocStrategy::StackAlloca | HirAllocStrategy::ArenaBump
    )
}

/// The placement and release facts of `f` that a recorder must not change.
fn fingerprint(program: &HirProgram) -> String {
    format!(
        "{:?} {:?} {:?}",
        Placements::of(program, "f"),
        loop_scopes(program, "f"),
        Releases::of(program, "f"),
    )
}

// ── Journal: exactly one tier line per allocation node ─────────────────────────

#[test]
fn test_tier_twisted_journal_loop_body_buffer_files_one_applied_line() {
    let source = LOOP_BODY_BUFFER;
    assert_one_tier_line_per_allocation(source, 1);
    let lines = filed(source).lines;
    let [only] = lines.as_slice() else {
        panic!("one line for a confined loop buffer: {lines:?}");
    };
    assert_eq!(only.outcome, Outcome::Applied(Reason::FrameConfinedBuffer));
    assert!(only.detail.contains("ArenaBump"), "{}", only.detail);
}

#[test]
fn test_tier_twisted_journal_nested_loop_buffer_files_one_line() {
    assert_one_tier_line_per_allocation(NESTED_LOOP_BUFFER, 1);
}

#[test]
fn test_tier_twisted_journal_branch_buffers_file_one_line_each() {
    assert_one_tier_line_per_allocation(BRANCH_BUFFERS, 2);
}

#[test]
fn test_tier_twisted_journal_reassigned_buffer_files_one_line_per_allocation() {
    assert_one_tier_line_per_allocation(REBOUND_BUFFER, 2);
}

#[test]
fn test_tier_twisted_journal_three_forms_in_one_body_file_one_line_each() {
    assert_one_tier_line_per_allocation(THREE_FORMS, 3);
}

#[test]
fn test_tier_twisted_journal_constructor_fed_buffer_files_one_line() {
    let source = [CALLEES, CONSTRUCTOR_KEEPS_BUFFER].concat();
    assert_one_tier_line_per_allocation(&source, 1);
}

// ── Journal: refusals name what escapes, and every refusal names a repair ───────

#[test]
fn test_tier_twisted_journal_returned_constant_buffer_declines_the_frame() {
    let source = with_count(RETURNED_CONSTANT_BUFFER, SMALL_COUNT);
    let blocked = blockers(&filed(&source).lines);
    assert!(
        blocked.contains(&Blocker::EscapesFrame),
        "a returned buffer outlives its frame: {blocked:?}"
    );
    assert!(
        !blocked.contains(&Blocker::SizeNotStatic),
        "a constant count is static: {blocked:?}"
    );
}

#[test]
fn test_tier_twisted_journal_buffer_kept_by_a_constructor_declines_the_frame() {
    let source = [CALLEES, CONSTRUCTOR_KEEPS_BUFFER].concat();
    let blocked = blockers(&filed(&source).lines);
    assert!(
        blocked.contains(&Blocker::EscapesFrame),
        "a field keeps the buffer past the frame: {blocked:?}"
    );
}

#[test]
fn test_tier_twisted_journal_owning_elements_never_read_as_confined() {
    let sources = [
        STRING_BUFFER.to_string(),
        [CLASSES, OBJECT_BUFFER].concat(),
        [CLASSES, SHARED_ELEMENT_BUFFER].concat(),
    ];
    for source in sources {
        let lines = filed(&source).lines;
        assert!(
            !lines
                .iter()
                .any(|line| line.outcome == Outcome::Applied(Reason::FrameConfinedBuffer)),
            "an owning element placed in the frame or arena is released by nobody: {lines:?}"
        );
    }
}

#[test]
fn test_tier_twisted_journal_every_refusal_names_a_repair() {
    let sources = [
        RETURNED_DYNAMIC_BUFFER.to_string(),
        with_count(RETURNED_CONSTANT_BUFFER, SMALL_COUNT),
        [CALLEES, CONSTRUCTOR_KEEPS_BUFFER].concat(),
        [CALLEES, GIVEN_TO_OWNING_CALLEE].concat(),
        STRING_BUFFER.to_string(),
    ];
    let mut seen = 0usize;
    for source in sources {
        for blocker in blockers(&filed(&source).lines) {
            seen += 1;
            assert!(
                !blocker.what_would_unblock().is_empty(),
                "{blocker:?} names no repair"
            );
        }
    }
    assert!(seen > 0, "the fixtures must refuse at least once");
}

#[test]
fn test_tier_twisted_journal_lent_buffer_is_still_confined() {
    let source = [CALLEES, LENT_BUFFER].concat();
    let lines = filed(&source).lines;
    let [only] = lines.as_slice() else {
        panic!("one line for a lent buffer: {lines:?}");
    };
    assert_eq!(only.outcome, Outcome::Applied(Reason::FrameConfinedBuffer));
    assert!(!blockers(&lines).contains(&Blocker::EscapesFrame));
}

// ── Placement and release: exits, owners and sizes ─────────────────────────────

#[test]
fn test_tier_twisted_release_arena_buffer_in_loop_with_break_gets_no_release() {
    let program = program_with_classes(BREAK_IN_LOOP);
    assert_eq!(only_tier(&program), HirAllocStrategy::ArenaBump);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
    assert!(released_arena_locals(&program, "f").is_empty());
}

#[test]
fn test_tier_twisted_release_arena_buffer_in_loop_with_continue_gets_no_release() {
    let program = program_with_classes(CONTINUE_IN_LOOP);
    assert_eq!(only_tier(&program), HirAllocStrategy::ArenaBump);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
    assert!(released_arena_locals(&program, "f").is_empty());
}

#[test]
fn test_tier_twisted_release_arena_buffer_with_early_return_gets_no_release() {
    let program = program_with_classes(EARLY_RETURN_BUFFER);
    assert_eq!(only_tier(&program), HirAllocStrategy::ArenaBump);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
}

#[test]
fn test_tier_twisted_release_frame_slot_buffer_with_early_return_gets_no_release() {
    let program = program_with_classes(&with_count(EARLY_RETURN_FRAME_SLOT, SMALL_COUNT));
    assert_eq!(only_tier(&program), HirAllocStrategy::StackAlloca);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
}

#[test]
fn test_tier_twisted_release_returned_buffer_is_not_freed_by_its_function() {
    let program = program_with_classes(&with_count(RETURNED_CONSTANT_BUFFER, SMALL_COUNT));
    let tier = only_tier(&program);
    assert!(
        matches!(
            tier,
            HirAllocStrategy::LibcUnzeroed | HirAllocStrategy::LibcZeroed
        ),
        "a returned buffer takes the heap, not {tier:?}"
    );
    assert_eq!(
        Releases::of(&program, "f").array_total(),
        0,
        "the caller owns a returned buffer"
    );
}

#[test]
fn test_tier_twisted_release_heap_string_buffer_is_freed_on_each_exit() {
    let program = program_with_classes(STRING_TWO_EXITS);
    assert_eq!(
        Releases::of(&program, "f").array_total(),
        2,
        "one element-walking release per exit edge"
    );
}

#[test]
fn test_tier_twisted_release_hand_dropped_buffer_is_heap_and_freed_once() {
    let program = program_with_classes(HAND_DROPPED_BUFFER);
    let tier = only_tier(&program);
    assert!(
        !is_frame_or_arena(tier),
        "a hand-dropped buffer cannot be rewound: {tier:?}"
    );
    assert_eq!(Releases::of(&program, "f").array_total(), 1);
}

#[test]
fn test_tier_twisted_release_huge_zeroed_buffer_at_the_floor_frees_through_huge_tier() {
    let source = repeat_source(huge_floor_count(), ZERO_FILL);
    let program = program_with_classes(&source);
    assert_eq!(
        Releases::of(&program, "f").huge_free_sizes,
        vec![huge_floor_count() * ELEMENT_BYTES]
    );
    let lines = filed(&source).lines;
    assert!(
        lines.iter().any(|line| line.detail.contains("HugeZeroed")),
        "the zeroed floor takes the zeroed huge tier: {lines:?}"
    );
}

#[test]
fn test_tier_twisted_release_huge_nonzero_buffer_at_the_floor_frees_through_huge_tier() {
    let source = repeat_source(huge_floor_count(), NONZERO_FILL);
    let program = program_with_classes(&source);
    assert_eq!(
        Releases::of(&program, "f").huge_free_sizes,
        vec![huge_floor_count() * ELEMENT_BYTES]
    );
    let lines = filed(&source).lines;
    assert!(
        lines
            .iter()
            .any(|line| line.detail.contains("HugeUnzeroed")),
        "the non-zero floor takes the huge tier: {lines:?}"
    );
}

#[test]
fn test_tier_twisted_release_buffer_one_below_the_huge_floor_stays_libc() {
    let source = repeat_source(huge_floor_count() - 1, ZERO_FILL);
    let program = program_with_classes(&source);
    assert!(
        Releases::of(&program, "f").huge_free_sizes.is_empty(),
        "one element under the floor is a libc buffer"
    );
    assert!(!filed(&source)
        .lines
        .iter()
        .any(|line| line.detail.contains("Huge")));
}

#[test]
fn test_tier_twisted_placement_stack_cap_plus_one_becomes_an_arena_bump() {
    let program =
        program_with_classes(&with_count(CONSTANT_TEMPLATE, stack_region_cap_count() + 1));
    let tier = only_tier(&program);
    assert_eq!(
        tier,
        HirAllocStrategy::ArenaBump,
        "one element past the stack cap leaves the frame slot"
    );
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
}

#[test]
fn test_tier_twisted_placement_zero_count_buffer_is_a_frame_slot() {
    let program = program_with_classes(&with_count(CONSTANT_TEMPLATE, ZERO_COUNT));
    assert_eq!(only_tier(&program), HirAllocStrategy::StackAlloca);
    assert_eq!(Releases::of(&program, "f").array_total(), 0);
}

#[test]
fn test_tier_twisted_placement_element_types_confined_are_arena_bumps() {
    for element in PLAIN_ELEMENT_TYPES {
        let program = program_with_classes(&ELEMENT_BUFFER.replace("ELEM", element));
        assert_eq!(
            only_tier(&program),
            HirAllocStrategy::ArenaBump,
            "{element}"
        );
        assert_eq!(Releases::of(&program, "f").array_total(), 0, "{element}");
    }
}

#[test]
fn test_tier_twisted_placement_owning_elements_never_in_frame_or_arena() {
    let sources = [
        STRING_BUFFER.to_string(),
        OBJECT_BUFFER.to_string(),
        SHARED_ELEMENT_BUFFER.to_string(),
    ];
    for source in sources {
        let tier = only_tier(&program_with_classes(&source));
        assert!(!is_frame_or_arena(tier), "{source}: {tier:?}");
    }
}

#[test]
fn test_tier_twisted_placement_escaping_buffers_never_in_frame_or_arena() {
    let sources = [
        RETURNED_DYNAMIC_BUFFER.to_string(),
        [CALLEES, GIVEN_TO_OWNING_CALLEE].concat(),
        [CALLEES, SPAWNED_BUFFER].concat(),
        [CALLEES, CONSTRUCTOR_KEEPS_BUFFER].concat(),
    ];
    for source in sources {
        let tier = only_tier(&program_with_classes(&source));
        assert!(!is_frame_or_arena(tier), "{source}: {tier:?}");
    }
}

#[test]
fn test_tier_twisted_placement_aliased_buffer_never_in_frame_or_arena() {
    let tier = only_tier(&program_with_classes(ALIASED_BUFFER));
    assert!(
        !is_frame_or_arena(tier),
        "a second binding reaches the buffer, so no rewind may reclaim it: {tier:?}"
    );
}

#[test]
fn test_tier_twisted_placement_loop_body_buffer_scopes_its_loop() {
    let program = program_with_classes(LOOP_BODY_BUFFER);
    assert_eq!(loop_scopes(&program, "f"), vec![true]);
    assert_eq!(only_tier(&program), HirAllocStrategy::ArenaBump);
    assert_eq!(released_arena_locals(&program, "f").len(), 0);
}

#[test]
fn test_tier_twisted_placement_outer_buffer_in_loop_leaves_the_loop_unscoped() {
    let program = program_with_classes(OUTER_BUFFER_IN_LOOP);
    assert_eq!(
        loop_scopes(&program, "f"),
        vec![false],
        "the loop allocates nothing, so nothing is rewound per turn"
    );
    assert_eq!(only_tier(&program), HirAllocStrategy::ArenaBump);
}

#[test]
fn test_tier_twisted_placement_inner_loop_buffer_scopes_only_the_inner_loop() {
    let program = program_with_classes(NESTED_LOOP_BUFFER);
    let scopes = loop_scopes(&program, "f");
    assert_eq!(scopes.len(), 2, "outer then inner: {scopes:?}");
    assert!(scopes[1], "the inner turn rewinds: {scopes:?}");
}

#[test]
fn test_tier_twisted_stamp_is_unchanged_by_recording_for_array_fixtures() {
    let sources = [
        with_count(CONSTANT_TEMPLATE, SMALL_COUNT),
        LOOP_BODY_BUFFER.to_string(),
        RETURNED_DYNAMIC_BUFFER.to_string(),
        BREAK_IN_LOOP.to_string(),
        [CALLEES, CONSTRUCTOR_KEEPS_BUFFER].concat(),
    ];
    for source in sources {
        let quiet = fingerprint(&program_with_classes(&source));
        let recording = recorder().expect("a fresh thread is not recording");
        let noisy = fingerprint(&program_with_classes(&source));
        let journal = recording.take();
        assert!(
            !journal.is_empty(),
            "the recorder must have filed something"
        );
        assert_eq!(quiet, noisy, "{source}");
    }
}

/// A constant-count buffer that is only indexed, with its count still to fill.
const CONSTANT_TEMPLATE: &str = "fn f() : i64 {
    var b : i64[] = new i64[COUNT];
    b[0] = 1;
    return b[0];
}
";
