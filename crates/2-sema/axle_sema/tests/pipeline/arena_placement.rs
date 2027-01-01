//! Arena placement through the real front end: an arena object is released by
//! the rewind alone, a lent argument keeps its loop's per-iteration scope, and
//! a closure cannot carry an arena pointer out of the frame.
//!
//! The fixtures are the shape the escape passes promote: an object made in a
//! loop body and kept in a local declared outside it leaves its block but not
//! its frame, which the stack refuses and the arena takes. An object that stays
//! inside its block never gets here, so the arena shape needs a carrier.
//! Every test first asserts that an `ArenaAlloc` was produced, so a change in
//! the promotion rules turns these red instead of vacuously green.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::CtorDisposition;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::query::Probe;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use super::tier_probe::loop_scopes;
use super::{analyze_code, analyze_code_uninlined, user_fn};

const CLASSES: &str = "class Wrap {
    pub(file) value : i64;
    Wrap(v : i64) { self.value = v; }
}
";

/// The object made in the loop is carried out of its iteration by `kept`.
const ONCE: &str = "fn once(k : i64) : i64 {
    var kept : Wrap = new Wrap(0);
    var i : i64 = 0;
    while (i < k) {
        let a : Wrap = new Wrap(i);
        kept = a;
        i = i + 1;
    }
    return kept.value;
}
";

/// The carrier is a local of the outer body, so the object made by the inner
/// loop dies with the outer turn.
const ROUNDS: &str = "fn rounds(n : i64) : i64 {
    var acc : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        var cur : Wrap = new Wrap(0);
        var j : i64 = 0;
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

const LENDING_ROUNDS: &str = "fn peek(w : Wrap) : i64 { return w.value; }
fn rounds(n : i64) : i64 {
    var acc : i64 = 0;
    var i : i64 = 0;
    while (i < n) {
        var cur : Wrap = new Wrap(0);
        var j : i64 = 0;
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

const SCALAR_CAPTURE: &str = "fn make(k : i64) : () => i64 {
    var out : Wrap = new Wrap(0);
    var i : i64 = 0;
    while (i < k) {
        let a : Wrap = new Wrap(i);
        out = a;
        i = i + 1;
    }
    let total : i64 = out.value;
    return () => total;
}
";

const OBJECT_CAPTURE: &str = "fn make(k : i64) : () => i64 {
    let a : Wrap = new Wrap(k);
    return () => a.value;
}
";

/// What a body says about its arena locals: which they are, and which
/// statements release one.
#[derive(Default)]
struct ArenaLocals {
    bound: HashSet<LocalId>,
    released: Vec<LocalId>,
}

impl ArenaLocals {
    fn of(program: &HirProgram, function: &str) -> Self {
        let body = &user_fn(program, function).body;
        let mut found = Self::default();
        walk_hir_block(&mut found, body);
        let mut releases = Releases {
            arena: &found.bound,
            released: Vec::new(),
        };
        walk_hir_block(&mut releases, body);
        found.released = releases.released;
        found
    }
}

impl HirVisit for ArenaLocals {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            let arena = decl.init.as_ref().is_some_and(|init| {
                matches!(init.peel_transparent().kind, HirExprKind::ArenaAlloc(_))
            });
            if arena {
                self.bound.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The release statements naming a local of `arena`.
struct Releases<'a> {
    arena: &'a HashSet<LocalId>,
    released: Vec<LocalId>,
}

impl HirVisit for Releases<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let operand = match &stmt.kind {
            HirStmtKind::DropOwnedObject { ptr, .. } | HirStmtKind::StackDtor { ptr, .. } => {
                Some(ptr)
            }
            HirStmtKind::Free(ptr) => Some(ptr),
            _ => None,
        };
        if let Some(HirExprKind::Local(id)) = operand.map(|e| &e.peel_transparent().kind) {
            if self.arena.contains(id) {
                self.released.push(*id);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

fn program(functions: &str) -> HirProgram {
    analyze_code_uninlined(&format!("{CLASSES}{functions}"))
}

/// The rewind is the release: a function-scope arena local gets no drop, no
/// free and no stack destructor at the exit, or the block would be handed to
/// `libc::free` and recycled by the rewind too.
#[test]
fn test_arena_local_receives_no_release_at_function_exit() {
    let program = program(ONCE);
    let arena = ArenaLocals::of(&program, "once");
    assert!(
        !arena.bound.is_empty(),
        "the carried object must reach the arena, or nothing is tested"
    );
    assert_eq!(arena.released, Vec::<LocalId>::new());
}

/// The same at the end of each iteration, on a loop that rewinds per
/// iteration: the per-iteration scope exit is a release point
/// `drop_insertion` serves, and it must serve nothing to an arena local. The
/// inner loop carries its object out of its own turn and keeps the outer's
/// rewind.
#[test]
fn test_arena_local_receives_no_release_at_iteration_exit() {
    let program = program(ROUNDS);
    let arena = ArenaLocals::of(&program, "rounds");
    assert!(
        !arena.bound.is_empty(),
        "the inner loop's object must reach the arena, or nothing is tested"
    );
    assert_eq!(
        loop_scopes(&program, "rounds"),
        vec![true, false],
        "the outer loop rewinds per iteration"
    );
    assert_eq!(arena.released, Vec::<LocalId>::new());
}

/// An arena object passed to a callee that only reads it and returns a number
/// leaves the loop its per-iteration scope: the callee holds nothing once it
/// returns.
#[test]
fn test_arena_local_lent_to_a_reading_callee_keeps_the_loop_scope() {
    let program = program(LENDING_ROUNDS);
    let arena = ArenaLocals::of(&program, "rounds");
    assert!(
        !arena.bound.is_empty(),
        "the lent object must reach the arena, or nothing is tested"
    );
    assert_eq!(loop_scopes(&program, "rounds"), vec![true, false]);
    assert_eq!(arena.released, Vec::<LocalId>::new());
}

const SPLICED_CONTAINER_SOURCE: &str = "class W { pub v : i32; W(v : i32) { self.v = v; } }
class P { pub a : W; pub n : i32; P(n : i32) { self.a = new W(n); self.n = n; } }
fn pick(k : i32) : i32 {
    var out = new P(1);
    var acc = 0;
    for (i of 0..k) { let p = new P(i); acc = acc + p.a.v; out = p; }
    return acc + out.n + out.a.v;
}
";

/// What each arena allocation of a body says about its constructor.
#[derive(Default)]
struct ArenaSites {
    spliced: usize,
    called_without_arguments: usize,
}

impl HirVisit for ArenaSites {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::ArenaAlloc(site) = &expr.kind {
            match site.ctor {
                CtorDisposition::InlinedAtSite => self.spliced += 1,
                CtorDisposition::Invoked | CtorDisposition::NoConstructor => {
                    if site.args.is_empty() {
                        self.called_without_arguments += 1;
                    }
                }
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// A constructor spliced into a heap site stays spliced when the escape
/// promotion moves the object to the arena: the node's arguments are already
/// consumed, so an arena site that still owed the call would invoke a
/// two-parameter constructor with one.
#[test]
fn test_arena_site_keeps_the_constructor_splice_of_the_heap_site_it_replaces() {
    let program = analyze_code(SPLICED_CONTAINER_SOURCE).expect("the fixture analyses");
    let mut sites = ArenaSites::default();
    walk_hir_block(&mut sites, &user_fn(&program, "pick").body);
    assert!(
        sites.spliced > 0,
        "the loop's container must be spliced and promoted, or nothing is tested"
    );
    assert_eq!(
        sites.called_without_arguments, 0,
        "an arena site with no arguments left must not call its constructor"
    );
}

/// A closure may capture an object only by refusing to compile: this is what
/// lets the frame-escape walk treat a capture as no escape position.
#[test]
fn test_closure_capturing_an_object_local_is_refused_e0731() {
    let codes: Vec<&str> = match analyze_code(&format!("{CLASSES}{OBJECT_CAPTURE}")) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code.stable_id()).collect(),
    };
    assert!(
        codes.contains(&"E0731"),
        "capturing an object must be refused with E0731, got {codes:?}"
    );
}

/// The control: a scalar read out of arena objects and captured by a closure
/// that leaves the frame leaves the objects on the arena, because the capture
/// is a copy.
#[test]
fn test_closure_capturing_a_scalar_leaves_its_source_objects_on_the_arena() {
    let program = program(SCALAR_CAPTURE);
    let arena = ArenaLocals::of(&program, "make");
    assert!(!arena.bound.is_empty());
    assert_eq!(arena.released, Vec::<LocalId>::new());
}

/// An element an object keeps is freed by that object's destructor, so it may not live in
/// the arena, whichever way it is taken out of the literal. One a constructor only reads may.
#[test]
fn test_element_of_a_literal_kept_by_a_constructor_stays_off_the_arena() {
    const HOLDER: &str =
        "class Hand { pub card : Wrap; Hand(own card : Wrap) { self.card = card; } }
class Peek { pub value : i64; Peek(cards : Wrap[2]) { self.value = cards[0].value; } }
@inline(never) fn first(cards : Wrap[2]) : Wrap { return cards[0]; }
@inline(never) fn front(pair : (Wrap, i32)) : Wrap { return pair.0; }
";
    let kept = [
        "new Hand(first([new Wrap(1), new Wrap(2)]))",
        "new Hand(own [new Wrap(1), new Wrap(2)][0])",
        "new Hand(front((new Wrap(1), 2)))",
    ];
    for made in kept {
        let once =
            format!("{HOLDER}fn once() : i64 {{ let hand = {made}; return hand.card.value; }}");
        assert_eq!(arena_allocations(&once), 0, "{made}");
    }
    let lent =
        format!("{HOLDER}fn once() : i64 {{ let peek = new Peek([new Wrap(1), new Wrap(2)]); return peek.value; }}");
    assert!(arena_allocations(&lent) > 0);
}

/// How many objects `once` makes in the arena.
fn arena_allocations(functions: &str) -> usize {
    let program = analyze_code_uninlined(&format!(
        "{CLASSES}{functions}\nfn main() : i32 {{ return 0; }}"
    ));
    let mut found = 0;
    user_fn(&program, "once").body.any_expr(|expr| {
        found += usize::from(matches!(expr.kind, HirExprKind::ArenaAlloc(_)));
        Probe::Descend
    });
    found
}

/// An element a constructor keeps is allocated, however an index or a call reaches it.
#[test]
fn test_element_reached_by_index_or_call_kept_by_a_constructor_stays_off_the_arena() {
    const HOLDER: &str =
        "class Hand { pub card : Wrap; Hand(own card : Wrap) { self.card = card; } }
class Peek { pub value : i64; Peek(cards : Wrap[2]) { self.value = cards[0].value; } }
@inline(never) fn last(cards : Wrap[2]) : Wrap { return cards[1]; }
@inline(never) fn back(pair : (i32, Wrap)) : Wrap { return pair.1; }
";
    let kept = [
        "new Hand(last([new Wrap(1), new Wrap(2)]))",
        "new Hand(own [new Wrap(1), new Wrap(2)][1])",
        "new Hand(back((1, new Wrap(2))))",
    ];
    for made in kept {
        let once =
            format!("{HOLDER}fn once() : i64 {{ let hand = {made}; return hand.card.value; }}");
        assert_eq!(arena_allocations(&once), 0, "{made}");
    }
    let lent =
        format!("{HOLDER}fn once() : i64 {{ let peek = new Peek([new Wrap(1), new Wrap(2)]); return peek.value; }}");
    assert!(arena_allocations(&lent) > 0);
}
