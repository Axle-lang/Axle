use axle_hir_core::verdict::InlineHint;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::hir_analyses::effects::body_stamps;
use crate::Transform;

fn function<'p>(program: &'p HirProgram, name: &str) -> Option<&'p HirFunction> {
    program.functions.iter().find(|f| f.name == name)
}

/// Whether `f`'s body allocates an array.
fn allocates(f: &HirFunction) -> bool {
    struct Seen(bool);
    impl HirVisit for Seen {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::NewArray(_)) {
                self.0 = true;
            }
            walk_hir_expr(self, e);
        }
    }
    let mut seen = Seen(false);
    seen.visit_block(&f.body);
    seen.0
}

/// Whether `f`'s body calls the function named `callee`.
fn calls(program: &HirProgram, f: &HirFunction, callee: &str) -> bool {
    struct Seen<'p> {
        program: &'p HirProgram,
        callee: &'p str,
        found: bool,
    }
    impl HirVisit for Seen<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                if let HirCallTarget::Function(fid) = c.target {
                    if self.program.function(fid).name == self.callee {
                        self.found = true;
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut seen = Seen {
        program,
        callee,
        found: false,
    };
    seen.visit_block(&f.body);
    seen.found
}

const GROWABLE: &str = "class Sink {
    pub bytes : u8[];
    pub length : i32;
    constructor() { self.bytes = new u8[4]; self.length = 0; }
    pub fn reserve(mut self, count : i32) : void {
        var needed : i32 = self.length + count;
        if (needed <= self.bytes.length) {
            return;
        }
        var grown : u8[] = new u8[needed * 2];
        for (i of 0..self.length) {
            grown[i] = self.bytes[i];
        }
        self.bytes = grown;
    }
}
fn main() : i32 {
    var s : Sink = new Sink();
    s.reserve(9);
    return s.length;
}
";

/// The growth tail after the fits-already guard leaves `reserve`: the caller
/// keeps the test and a call, the new function holds the allocation and is
/// kept out of line.
#[test]
fn test_branch_outline_growth_tail_leaves_its_caller() {
    let program = crate::tests::analyze_code(GROWABLE).expect("the fixture compiles");
    let reserve = function(&program, "Sink.reserve").expect("the method exists");
    let tail = function(&program, "Sink.reserve$tail").expect("the tail was split out");
    assert!(!allocates(reserve), "the caller no longer allocates");
    assert!(calls(&program, reserve, "Sink.reserve$tail"));
    assert!(allocates(tail), "the allocation moved with the tail");
    assert_eq!(tail.inline_hint, InlineHint::Never);
}

/// A region that loops nowhere and allocates nothing, or one that returns
/// early, stays where it is.
#[test]
fn test_branch_outline_light_or_returning_region_stays() {
    let light = GROWABLE.replace(
        "var grown : u8[] = new u8[needed * 2];
        for (i of 0..self.length) {
            grown[i] = self.bytes[i];
        }
        self.bytes = grown;",
        "self.length = needed;",
    );
    let program = crate::tests::analyze_code(&light).expect("the fixture compiles");
    assert!(
        function(&program, "Sink.reserve$tail").is_none(),
        "nothing heavy to move"
    );

    let early = GROWABLE.replace(
        "self.bytes = grown;",
        "if (needed > 64) { return; }
        self.bytes = grown;",
    );
    let program = crate::tests::analyze_code(&early).expect("the fixture compiles");
    assert!(
        function(&program, "Sink.reserve$tail").is_none(),
        "a region that returns cannot leave"
    );
}

/// A branch that loops without allocating is the function's work, not its
/// slow path: moved out, it would lose the facts its checks were elided on.
#[test]
fn test_branch_outline_loop_without_allocation_stays() {
    let src = GROWABLE.replace(
        "var grown : u8[] = new u8[needed * 2];
        for (i of 0..self.length) {
            grown[i] = self.bytes[i];
        }
        self.bytes = grown;",
        "for (i of 0..self.length) {
            self.bytes[i] = 0 as u8;
        }",
    );
    let program = crate::tests::analyze_code(&src).expect("the fixture compiles");
    assert!(
        function(&program, "Sink.reserve$tail").is_none(),
        "a loop alone stays"
    );
}

/// The split function declares the receiver it takes, so the receiver's facts
/// are read off it as off the method it left.
#[test]
fn test_branch_outline_tail_declares_its_receiver() {
    let program = crate::tests::analyze_code(GROWABLE).expect("the fixture compiles");
    let tail = function(&program, "Sink.reserve$tail").expect("the tail was split out");
    assert_eq!(tail.receiver_param(), tail.params.first().map(|p| p.id));
    assert_eq!(tail.self_abi, axle_hir_core::verdict::SelfAbiKind::Pointer);
}

/// What each function's template, arena and raise-set stamps say, in table order.
#[derive(Debug, PartialEq)]
struct BodyStamps {
    name: String,
    is_template_body: bool,
    uses_arena: bool,
    uses_arena_finalizers: bool,
    may_throw: bool,
}

fn body_stamps_of(program: &HirProgram) -> Vec<BodyStamps> {
    program
        .functions
        .iter()
        .map(|f| BodyStamps {
            name: f.name.clone(),
            is_template_body: f.is_template_body,
            uses_arena: f.uses_arena,
            uses_arena_finalizers: f.uses_arena_finalizers,
            may_throw: f.may_throw(),
        })
        .collect()
}

/// The stamps `run` leaves standing after a split are the ones a derivation from
/// the split bodies gives. The reader after it trusts them without deriving, so
/// this is the check on the claim that a split function holds the default stamps
/// and its caller lost only code.
#[test]
fn test_branch_outline_stamps_after_a_split_match_a_fresh_derivation() {
    let mut program = crate::tests::analyze_code_without_transforms(
        GROWABLE,
        &[Transform::BranchOutline, Transform::SimdMultiversion],
    )
    .expect("the fixture compiles");
    super::run(&mut program);
    assert!(
        function(&program, "Sink.reserve$tail").is_some(),
        "the fixture must split, or the comparison proves nothing"
    );
    assert!(program.body_stamps_are_fresh());
    let standing = body_stamps_of(&program);
    body_stamps::recompute(&mut program);
    assert_eq!(standing, body_stamps_of(&program));
}

const BRANCHES: &str = "class Buf {
    pub data : i32[];
    pub used : i32;
    constructor() { self.data = new i32[2]; self.used = 0; }
    pub fn ensure(mut self, extra : i32) : void {
        let want : i32 = self.used + extra;
        if (want > (self.data.length as i32)) {
            var bigger : i32[] = new i32[want * 2];
            for (k of 0..self.used) {
                bigger[k] = self.data[k];
            }
            self.data = bigger;
        }
    }
}
fn sized(n : i32, fill : i32) : i32 {
    let base : i32 = n + 1;
    if (n < 0) {
        return 0;
    } else {
        var xs : i32[] = new i32[base];
        for (k of 0..base) {
            xs[k] = fill;
        }
        return 0;
    }
}
fn main() : i32 {
    var b : Buf = new Buf();
    b.ensure(5);
    return sized(3, 1);
}
";

/// The `then` block of a top-level `if` leaves as a unit: it reads the
/// receiver and a local declared before the `if`, and both arrive as
/// parameters — the receiver first, declared as the receiver.
#[test]
fn test_branch_outline_then_block_takes_receiver_and_earlier_local() {
    let program = crate::tests::analyze_code(BRANCHES).expect("the fixture compiles");
    let tail = function(&program, "Buf.ensure$tail").expect("the growth branch was split out");
    let names: Vec<&str> = tail.params.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(
        names,
        ["self", "want"],
        "receiver first, then the local it reads"
    );
    assert_eq!(tail.receiver_param(), tail.params.first().map(|p| p.id));
    let ensure = function(&program, "Buf.ensure").expect("the method exists");
    assert!(!allocates(ensure), "the caller keeps only the test");
}

/// A branch holding a `return` does not leave, even when it allocates: the
/// caller would lose the exit.
#[test]
fn test_branch_outline_branch_that_returns_stays() {
    let program = crate::tests::analyze_code(BRANCHES).expect("the fixture compiles");
    assert!(
        function(&program, "sized$tail").is_none(),
        "an else branch ending in `return` must stay"
    );
}

/// A region that writes a local the caller declared: the write would land in
/// the new function's copy and the caller would read the old value.
#[test]
fn test_branch_outline_region_writing_an_outer_local_stays() {
    let src = GROWABLE.replace(
        "var grown : u8[] = new u8[needed * 2];",
        "needed = needed + 1;
        var grown : u8[] = new u8[needed * 2];",
    );
    let program = crate::tests::analyze_code(&src).expect("the fixture compiles");
    assert!(
        function(&program, "Sink.reserve$tail").is_none(),
        "a write to an outer local must keep the region"
    );
}

/// A region that writes an outer local it never reads back: passed by value,
/// the write lands in the new function's copy and the caller keeps the old
/// value. The control below drops the write and splits, so the refusal is the
/// write and not some other clause of the region gate.
#[test]
fn test_branch_outline_region_writing_an_outer_local_it_never_reads_stays() {
    let src = "fn f(b : bool) : i32 {
    var hit : i32 = 0;
    if (b) {
        var buf : u8[] = new u8[64];
        buf[0] = 0 as u8;
        hit = 1;
    }
    return hit;
}
fn main() : i32 {
    return f(true);
}
";
    let program = crate::tests::analyze_code(src).expect("the fixture compiles");
    assert!(
        function(&program, "f$tail").is_none(),
        "a write to an outer local the region never reads must keep it in place"
    );

    let control = src.replace("        hit = 1;\n", "");
    let program = crate::tests::analyze_code(&control).expect("the control compiles");
    assert!(
        function(&program, "f$tail").is_some(),
        "without the write the same branch is an admitted region"
    );
}

/// The pass takes its own `may_throw` verdicts: with `licm` — the other
/// transform that computes them early — switched off, a callee that raises
/// still keeps the region where it is.
#[test]
fn test_branch_outline_throwing_callee_stays_without_licm() {
    let src = format!(
        "exception Boom extends IOException {{
    constructor(message : string) {{
        super(message);
    }}
}}
fn check(n : i32) : i32 ! Boom {{
    if (n > 1000) {{ throw Boom(\"too many\"); }}
    return n;
}}
{}",
        GROWABLE
            .replace(
                "pub fn reserve(mut self, count : i32) : void {",
                "pub fn reserve(mut self, count : i32) : void ! Boom {"
            )
            .replace(
                "new u8[needed * 2]",
                "new u8[check(needed * 2)]"
            )
            .replace(
                "s.reserve(9);\n    return s.length;",
                "try {\n        s.reserve(9);\n    } catch e : Boom {\n        return 1;\n    }\n    return s.length;"
            )
    );
    let program = crate::tests::analyze_code_without_transforms(&src, &[Transform::Licm])
        .expect("the fixture compiles");
    assert!(
        function(&program, "Sink.reserve$tail").is_none(),
        "a body that may throw is not split, whichever transforms ran before"
    );
}

/// The pass takes its own template verdicts: a generic template body is never
/// split, `licm` or not.
#[test]
fn test_branch_outline_generic_template_body_stays_without_licm() {
    let src = GROWABLE
        .replace("class Sink {", "class Sink<T> {")
        .replace("pub bytes : u8[];", "pub bytes : T[];")
        .replace("new u8[", "new T[")
        .replace("var grown : u8[]", "var grown : T[]")
        .replace("new Sink()", "new Sink<u8>()")
        .replace("var s : Sink", "var s : Sink<u8>");
    let program = crate::tests::analyze_code_without_transforms(&src, &[Transform::Licm])
        .expect("the fixture compiles");
    let split_from_template = program.functions.iter().any(|f| {
        f.split_from
            .and_then(|parent| program.try_function(parent))
            .is_some_and(|parent| parent.is_template_body)
    });
    assert!(
        !split_from_template,
        "a template body carries unsubstituted type parameters and cannot be split"
    );
}

/// A region reading an outer local that owns something: passed by value, the
/// new function would hold a second owner of the same buffer.
#[test]
fn test_branch_outline_region_reading_an_owning_outer_local_stays() {
    let src = GROWABLE
        .replace(
            "var needed : i32 = self.length + count;",
            "var needed : i32 = self.length + count;
        let spare : u8[] = new u8[1];",
        )
        .replace(
            "self.bytes = grown;",
            "grown[0] = spare[0];
        self.bytes = grown;",
        );
    let program = crate::tests::analyze_code(&src).expect("the fixture compiles");
    assert!(
        function(&program, "Sink.reserve$tail").is_none(),
        "an owning outer local must keep the region"
    );
}

/// A `then` block storing into a field of a value struct the caller declared:
/// passed by value, the store would land in the new function's copy, and the
/// caller would read the field unchanged after the `if`.
#[test]
fn test_branch_outline_then_block_writing_a_field_of_an_outer_value_stays() {
    let src = "struct Pair {
    a : i32;
    b : i32;
}
fn grow(n : i32) : i32 {
    var p : Pair = Pair { a: 0, b: 0 };
    if (n > 0) {
        var xs : i32[] = new i32[n];
        for (k of 0..n) {
            xs[k] = k;
        }
        p.a = xs[n - 1];
    }
    return p.a;
}
fn main() : i32 {
    return grow(4);
}
";
    let program = crate::tests::analyze_code(src).expect("the fixture compiles");
    assert!(
        function(&program, "grow$tail").is_none(),
        "a field store into an outer value must keep the region"
    );
}

/// A buffer the frame alone reaches lives in the frame's arena, and a function
/// that uses its arena is no split candidate. The `pinned` alias in the
/// neighbouring fixtures names the buffer as a whole value and keeps it on the
/// heap, which is why those regions split.
#[test]
fn test_branch_outline_region_allocating_a_frame_confined_buffer_stays() {
    let src = "fn grow(n : i32) : void {
    if (n > 0) {
        var xs : i32[] = new i32[n];
        xs[0] = 1;
    }
}
fn main() : i32 {
    grow(4);
    return 0;
}
";
    let program = crate::tests::analyze_code(src).expect("the fixture compiles");
    assert!(
        function(&program, "grow$tail").is_none(),
        "an arena buffer belongs to its frame, so the region keeps it"
    );
}

/// A `then` block holding a `return` one level down: the return leaves the
/// function from inside the region, so the region cannot move. The control drops
/// that inner guard and the same branch splits. The allocation is aliased so it
/// stays on the heap, where a region may carry it out.
const NESTED_RETURN: &str = "fn grow(n : i32) : void {
    if (n > 0) {
        if (n > 100) {
            return;
        }
        var xs : i32[] = new i32[n];
        xs[0] = 1;
        let pinned : i32[] = xs;
    }
}
fn main() : i32 {
    grow(4);
    return 0;
}
";

#[test]
fn test_branch_outline_branch_with_a_nested_return_stays() {
    let program = crate::tests::analyze_code(NESTED_RETURN).expect("the fixture compiles");
    assert!(
        function(&program, "grow$tail").is_none(),
        "a return one level down leaves the function from inside the region"
    );
    let plain = NESTED_RETURN.replace(
        "        if (n > 100) {\n            return;\n        }\n",
        "",
    );
    let program = crate::tests::analyze_code(&plain).expect("the control compiles");
    assert!(
        function(&program, "grow$tail").is_some(),
        "without the inner return the same branch leaves its caller"
    );
}

/// An `else` block that allocates and captures nothing leaves like a `then`
/// block: the caller keeps the test and a call, the new function the allocation.
const ELSE_BRANCH: &str = "fn pick(n : i32) : i32 {
    var out : i32 = 0;
    if (n < 0) {
        out = 1;
    } else {
        var xs : i32[] = new i32[n];
        xs[0] = 2;
        let pinned : i32[] = xs;
    }
    return out;
}
fn main() : i32 {
    return pick(3);
}
";

#[test]
fn test_branch_outline_else_block_that_allocates_leaves_its_caller() {
    let program = crate::tests::analyze_code(ELSE_BRANCH).expect("the fixture compiles");
    let tail = function(&program, "pick$tail").expect("the else block was split out");
    assert!(allocates(tail), "the allocation moved with the else block");
    let pick = function(&program, "pick").expect("the function exists");
    assert!(!allocates(pick), "the caller keeps only the call");
}

/// A `then` block that stores into a parameter it also reads: passed by value,
/// the store would land in the new function's copy. The control removes the
/// store and the `mut` that only the store justified.
const PARAM_WRITE: &str = "struct Size { n : i32; }
fn size_param(mut s : Size) : i32 {
    if (s.n > 0) {
        var xs : i32[] = new i32[s.n];
        xs[0] = 1;
        let pinned : i32[] = xs;
        s.n = 0;
    }
    return s.n;
}
fn main() : i32 {
    var s = Size { n: 4 };
    return size_param(mut s);
}
";

#[test]
fn test_branch_outline_region_writing_a_parameter_stays() {
    let program = crate::tests::analyze_code(PARAM_WRITE).expect("the fixture compiles");
    assert!(
        function(&program, "size_param$tail").is_none(),
        "a write to a caller parameter must keep the region"
    );
    let control = PARAM_WRITE
        .replace("mut s : Size", "s : Size")
        .replace("size_param(mut s)", "size_param(s)")
        .replace("        s.n = 0;\n", "");
    let program = crate::tests::analyze_code(&control).expect("the control compiles");
    assert!(
        function(&program, "size_param$tail").is_some(),
        "without the store the parameter is only read and the region leaves"
    );
}

/// A body past the inline hint threshold is never folded into its callers, so
/// nothing is kept small by splitting it: the region stays. The short body is the
/// control, and it splits.
const SIZED_BODY: &str = "fn grow(n : i32) : i32 {
    var acc : i32 = 0;
FILLER    if (n > 0) {
        var xs : i32[] = new i32[n];
        xs[0] = acc;
        let pinned : i32[] = xs;
    }
    return acc;
}
fn main() : i32 {
    return grow(4);
}
";

#[test]
fn test_branch_outline_body_past_the_inline_hint_size_stays() {
    let filler = "    acc = acc + n;\n";
    let over = SIZED_BODY.replace(
        "FILLER",
        &filler.repeat(axle_common::limits::INLINE_HINT_STMT_THRESHOLD + 2),
    );
    let program = crate::tests::analyze_code(&over).expect("the fixture compiles");
    assert!(
        function(&program, "grow$tail").is_none(),
        "a body past the inline hint threshold is not a split candidate"
    );
    let under = SIZED_BODY.replace("FILLER", filler);
    let program = crate::tests::analyze_code(&under).expect("the control compiles");
    assert!(
        function(&program, "grow$tail").is_some(),
        "a small body with the same branch splits"
    );
}

/// Running the pass over its own output moves nothing more: the caller's remaining
/// region is a call, which is not allocation work.
#[test]
fn test_branch_outline_second_run_splits_nothing_more() {
    let mut program = crate::tests::analyze_code(GROWABLE).expect("the fixture compiles");
    let before = program.functions.len();
    super::run(&mut program);
    assert_eq!(
        program.functions.len(),
        before,
        "a second run must not split the split function again"
    );
    let reserve = function(&program, "Sink.reserve").expect("the method exists");
    assert!(!allocates(reserve), "the caller still keeps only the test");
}
