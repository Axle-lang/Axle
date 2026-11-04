use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, InlineHint};

use crate::Transform;

fn function<'p>(program: &'p HirProgram, name: &str) -> Option<&'p HirFunction> {
    program.functions.iter().find(|f| f.name == name)
}

/// Whether `f`'s body allocates an array.
fn allocates(f: &HirFunction) -> bool {
    struct Seen(bool);
    impl HirVisit for Seen {
        fn visit_expr(&mut self, e: &HirExpr) {
            if matches!(e.kind, HirExprKind::MallocArray(_)) {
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
    constructor() { self.bytes = malloc<u8>(4); self.length = 0; }
    pub fn reserve(mut self, count : i32) : void {
        let mut needed : i32 = self.length + count;
        if (needed <= self.bytes.length) {
            return;
        }
        let mut grown : u8[] = malloc<u8>(needed * 2);
        for (i of 0..self.length) {
            grown[i] = self.bytes[i];
        }
        self.bytes = grown;
    }
}
fn main() : i32 {
    let mut s : Sink = new Sink();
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
        "let mut grown : u8[] = malloc<u8>(needed * 2);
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
        "let mut grown : u8[] = malloc<u8>(needed * 2);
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
    assert_eq!(tail.self_abi, axle_hir::SelfAbiKind::Pointer);
}

const BRANCHES: &str = "class Buf {
    pub data : i32[];
    pub used : i32;
    constructor() { self.data = malloc<i32>(2); self.used = 0; }
    pub fn ensure(mut self, extra : i32) : void {
        let want : i32 = self.used + extra;
        if (want > (self.data.length as i32)) {
            let mut bigger : i32[] = malloc<i32>(want * 2);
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
        let mut xs : i32[] = malloc<i32>(base);
        for (k of 0..base) {
            xs[k] = fill;
        }
        return 0;
    }
}
fn main() : i32 {
    let mut b : Buf = new Buf();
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
        "let mut grown : u8[] = malloc<u8>(needed * 2);",
        "needed = needed + 1;
        let mut grown : u8[] = malloc<u8>(needed * 2);",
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
    let mut hit : i32 = 0;
    if (b) {
        let mut buf : u8[] = malloc<u8>(64);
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
        "exception Boom : IOException {{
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
                "malloc<u8>(needed * 2)",
                "malloc<u8>(check(needed * 2))"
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
        .replace("malloc<u8>", "malloc<T>")
        .replace("let mut grown : u8[]", "let mut grown : T[]")
        .replace("new Sink()", "new Sink<u8>()")
        .replace("let mut s : Sink", "let mut s : Sink<u8>");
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
            "let mut needed : i32 = self.length + count;",
            "let mut needed : i32 = self.length + count;
        let spare : u8[] = malloc<u8>(1);",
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
    let mut p : Pair = Pair { a: 0, b: 0 };
    if (n > 0) {
        let mut xs : i32[] = malloc<i32>(n);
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
