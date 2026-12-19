//! The placement of a `new T[n]` buffer, held through the real front end.
//!
//! Three passes must read one verdict for a buffer the frame reclaims: the
//! escape stamp that confines it, `drop_insertion` that withholds its release,
//! `alloc_routing` that picks its tier, and `arena_usage` that brackets its
//! frame with a mark and a rewind. Hand-built HIR proves agreement with a model
//! of sema; these fixtures prove it on the bodies sema actually lowers.

use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use crate::tests::analyze_code;

/// One function per placement question, and the callees they lend to or keep
/// with.
const PLACEMENTS: &str = "class Holder {
    pub(file) data : i64[];

    constructor(xs : i64[]) {
        self.data = xs;
    }
}
class Cell {
    pub(file) v : i64;

    constructor(v : i64) {
        self.v = v;
    }
}
fn total(xs : i64[]) : i64 {
    var s : i64 = 0;
    var i : i64 = 0;
    while (i < xs.length) {
        s = s + xs[i];
        i = i + 1;
    }
    return s;
}
fn work(n : i64) : i64 {
    var buf : i64[] = new i64[n];
    var i : i64 = 0;
    while (i < n) {
        buf[i] = i;
        i = i + 1;
    }
    return buf[n - 1];
}
fn lends(n : i64) : i64 {
    var buf : i64[] = new i64[n];
    buf[0] = 7;
    return total(buf);
}
fn keeps(n : i64) : i64 {
    var buf : i64[] = new i64[n];
    let h = new Holder(buf);
    return 0;
}
fn gives(n : i64) : i64[] {
    var buf : i64[] = new i64[n];
    return buf;
}
fn names(n : i64) : i64 {
    var buf : string[] = new string[n];
    return buf.length;
}
fn small() : i64 {
    var buf : i64[] = new i64[16];
    buf[0] = 1;
    return buf[0];
}
fn small_lent() : i64 {
    var buf : i64[] = new i64[16];
    return total(buf);
}
fn looped(n : i64) : i64 {
    var s : i64 = 0;
    var k : i64 = 0;
    while (k < n) {
        var buf : i64[] = new i64[n];
        buf[0] = k;
        s = s + buf[0];
        k = k + 1;
    }
    return s;
}
fn looped_beside_a_kept_cell(n : i64) : i64 {
    var last = new Cell(0);
    var k : i64 = 0;
    while (k < n) {
        var buf : i64[] = new i64[n];
        buf[0] = k;
        last = new Cell(buf[0]);
        k = k + 1;
    }
    return last.v;
}
fn main() : i32 {
    return 0;
}
";

fn program() -> HirProgram {
    analyze_code(PLACEMENTS).expect("the placement fixture compiles")
}

fn function<'p>(program: &'p HirProgram, name: &str) -> &'p HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
}

/// What a body allocates and releases, read off the final HIR.
#[derive(Default)]
struct BufferTrace {
    /// The stamped tier of every `new T[n]` in the body.
    tiers: Vec<HirAllocStrategy>,
    /// How many statements release an array buffer.
    releases: usize,
}

impl BufferTrace {
    fn of(function: &HirFunction) -> Self {
        let mut trace = Self::default();
        trace.visit_block(&function.body);
        trace
    }

    /// The tier of the body's one `new T[n]`.
    fn only_tier(&self) -> HirAllocStrategy {
        assert_eq!(self.tiers.len(), 1, "the fixture allocates one buffer");
        self.tiers[0]
    }
}

impl HirVisit for BufferTrace {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::NewArray(buffer) = &expr.kind {
            self.tiers.push(buffer.strategy);
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if matches!(
            stmt.kind,
            HirStmtKind::Free(_) | HirStmtKind::FreeArray { .. } | HirStmtKind::DropArray { .. }
        ) {
            self.releases += 1;
        }
        walk_hir_stmt(self, stmt);
    }
}

fn tier_of(program: &HirProgram, name: &str) -> HirAllocStrategy {
    BufferTrace::of(function(program, name)).only_tier()
}

fn is_libc(tier: HirAllocStrategy) -> bool {
    matches!(
        tier,
        HirAllocStrategy::LibcUnzeroed | HirAllocStrategy::LibcZeroed
    )
}

/// A runtime count only indexed in its frame is bumped in the arena, its
/// frame is bracketed by a mark and a rewind, and no statement frees it.
#[test]
fn test_confined_dynamic_buffer_is_arena_bumped_released_by_nobody_and_rewound() {
    let program = program();
    let work = function(&program, "work");
    let trace = BufferTrace::of(work);
    assert_eq!(trace.only_tier(), HirAllocStrategy::ArenaBump);
    assert_eq!(trace.releases, 0, "the rewind is the only release");
    assert!(work.uses_arena, "a bumped frame must mark and rewind");
}

/// The control the arena case is read against: a buffer the same body
/// shape frees on the heap still carries its release, so a zero above is the
/// verdict and not a walk that never sees releases.
#[test]
fn test_buffer_of_owning_elements_stays_libc_and_is_released() {
    let program = program();
    let names = function(&program, "names");
    let trace = BufferTrace::of(names);
    assert!(is_libc(trace.only_tier()), "{:?}", trace.only_tier());
    assert!(trace.releases > 0, "a heap buffer owes its release");
    assert!(!names.uses_arena);
}

/// A call that only lends the buffer leaves it in the frame: the arena for a
/// runtime count, the frame slot for a small constant.
#[test]
fn test_buffer_lent_to_a_reading_callee_stays_in_the_frame() {
    let program = program();
    assert_eq!(tier_of(&program, "lends"), HirAllocStrategy::ArenaBump);
    assert_eq!(
        tier_of(&program, "small_lent"),
        HirAllocStrategy::StackAlloca
    );
}

/// A callee that keeps the buffer, a `return`, and a loop whose iteration
/// cannot rewind each keep the heap.
#[test]
fn test_kept_returned_or_unrewound_loop_buffer_stays_libc() {
    let program = program();
    for name in ["keeps", "gives", "looped_beside_a_kept_cell"] {
        let tier = tier_of(&program, name);
        assert!(is_libc(tier), "`{name}` routed to {tier:?}");
    }
    let trace = BufferTrace::of(function(&program, "looped_beside_a_kept_cell"));
    assert!(
        trace.releases > 0,
        "a heap buffer owes its release every turn"
    );
}

/// A loop whose iteration keeps its arena storage rewinds every turn, so the
/// buffer it declares is bumped there, released by nobody, and its function
/// takes the mark the rewinds go back above.
#[test]
fn test_buffer_declared_in_a_rewinding_loop_is_arena_bumped_and_released_by_nobody() {
    let program = program();
    let looped = function(&program, "looped");
    let trace = BufferTrace::of(looped);
    assert_eq!(trace.only_tier(), HirAllocStrategy::ArenaBump);
    assert_eq!(
        trace.releases, 0,
        "the iteration's rewind is the only release"
    );
    assert!(looped.uses_arena, "a bumped frame must mark and rewind");
}

/// A small constant count only indexed in its frame takes a frame slot, not
/// the arena.
#[test]
fn test_confined_small_constant_buffer_takes_a_frame_slot() {
    let program = program();
    let small = function(&program, "small");
    assert_eq!(
        BufferTrace::of(small).only_tier(),
        HirAllocStrategy::StackAlloca
    );
    assert!(!small.uses_arena, "a frame slot needs no rewind");
}
