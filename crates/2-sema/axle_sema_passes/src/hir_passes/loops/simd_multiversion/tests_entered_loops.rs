//! A function whose loop calls an entry on every iteration: it is entered once
//! itself, or its loop moves out of a larger function, and the copy it calls
//! is demanded inline.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{InlineHint, InlineRequest};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{recorder, Subject};

use axle_sema_kernel::pass::Changed;

use super::run;
use super::tests::{
    analysed, copy_name, function, leading_switches, portable_x86, COPY_SUFFIX, ROW_BODY,
};
use crate::hir_passes::transform::Transform;
use crate::tests::analyze_code_without_transforms;

/// The functions `f` calls, a method call resolved to the body it names.
fn resolved_callees(program: &HirProgram, f: &HirFunction) -> Vec<FunctionId> {
    struct Calls<'p> {
        program: &'p HirProgram,
        found: Vec<FunctionId>,
    }
    impl HirVisit for Calls<'_> {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(call) = &expr.kind {
                self.found
                    .extend(self.program.resolve_call_fid(&call.target));
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut calls = Calls {
        program,
        found: Vec::new(),
    };
    calls.visit_block(&f.body);
    calls.found
}

/// A function whose loop calls an entry once per iteration would pay the
/// switch and the call into the copy on every pass: it is entered once instead,
/// and its copy calls the callee's copy, which LLVM inlines at the copy's level.
#[test]
fn test_simd_multiversion_loop_calling_an_entry_is_entered_once() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn sweep(src : f32[], mut dst : f32[]) : void {{
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    if (dst[0] == 0.0) {{ return 0; }}
    return 1;
}}
"
    );
    let mut program = analysed(&src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let sweep = function(&program, "sweep").expect("sweep stays");
    assert_eq!(
        leading_switches(sweep).len(),
        1,
        "the loop's function opens on the switch"
    );
    let sweep_copy = function(&program, &copy_name("sweep")).expect("the caller is copied");
    let row = function(&program, "row").expect("row stays").id;
    let row_copy = function(&program, &copy_name("row"))
        .expect("row is copied")
        .id;
    let called = resolved_callees(&program, sweep_copy);
    assert!(called.contains(&row_copy), "{called:?}");
    assert!(!called.contains(&row), "{called:?}");
}

/// The callee of that loop is a method: its call is pointed at the method's
/// free copy, the receiver passed first as the switch passes it.
#[test]
fn test_simd_multiversion_copy_calls_the_copy_of_a_method() {
    let src = format!(
        "
class Rows {{
    k : f32;
    constructor(k : f32) {{ self.k = k; }}

    pub fn row(self, src : f32[], at : i32) : f32 {{{ROW_BODY}}}
}}

fn sweep(r : Rows, src : f32[], mut dst : f32[]) : void {{
    for (i of 0..4) {{
        dst[i] = r.row(src, i);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(new Rows(1.0), src, mut dst);
    return 0;
}}
"
    );
    let mut program = analysed(&src);
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let method = program
        .functions
        .iter()
        .find(|f| f.kind.self_param().is_some() && f.name.ends_with("row"))
        .expect("the method is lowered");
    let method_copy = function(&program, &copy_name(&method.name))
        .expect("the method is copied")
        .id;
    let sweep_copy = function(&program, &copy_name("sweep")).expect("the caller is copied");
    let called = resolved_callees(&program, sweep_copy);
    assert!(called.contains(&method_copy), "{called:?}");
    assert!(!called.contains(&method.id), "{called:?}");
}

/// A large function moves the loop that enters a copy out, as it moves a loop
/// holding wide work: `main` is not doubled for one loop.
#[test]
fn test_simd_multiversion_loop_calling_an_entry_in_a_large_function_moves_out() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    var counts : i32[] = new i32[8];
    for (i of 0..8) {{
        counts[i] = i % 3;
    }}
    var total : i32 = 0;
    for (i of 0..8) {{
        total = total + counts[i];
    }}
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
    if (dst[0] == 0.0) {{ return total; }}
    if (total < 0) {{ return 2; }}
    return 1;
}}
"
    );
    let mut program = analyze_code_without_transforms(&src, &[Transform::AutoVectorize])
        .expect("the fixture compiles");
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    assert!(
        function(&program, &copy_name("main")).is_none(),
        "main is not copied whole"
    );
    let moved: Vec<&HirFunction> = program
        .functions
        .iter()
        .filter(|f| f.name.starts_with("main$loop") && !f.name.ends_with(COPY_SUFFIX))
        .collect();
    let entering: Vec<&&HirFunction> = moved
        .iter()
        .filter(|f| {
            resolved_callees(&program, f)
                .iter()
                .any(|id| function(&program, "row").is_some_and(|row| row.id == *id))
        })
        .collect();
    assert_eq!(entering.len(), 1, "only the loop calling `row` moves");
    assert!(
        function(&program, &copy_name(&entering[0].name)).is_some(),
        "the moved loop takes the copy"
    );
}

/// A loop calling a function nobody copies is no reason to copy its function.
#[test]
fn test_simd_multiversion_loop_calling_an_uncopied_function_is_not_entered() {
    let src = "
fn plain(at : i32) : i32 {
    return at * 3;
}

fn sweep(mut dst : i32[]) : void {
    for (r of 0..4) {
        dst[r] = plain(r);
    }
}

fn main() : i32 {
    var dst : i32[] = new i32[4];
    sweep(mut dst);
    return dst[1];
}
";
    let mut program = analysed(src);
    assert_eq!(run(&mut program, portable_x86()), Changed::No);
    assert!(function(&program, &copy_name("sweep")).is_none());
}

/// A loop of a copy that calls another copy on every iteration folds it: the
/// cost model prices a body with several uses as if each fold paid for all of
/// it, so only the demand keeps the call out of the loop.
#[test]
fn test_simd_multiversion_copy_called_from_a_copys_loop_is_demanded_inline() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn sweep(src : f32[], mut dst : f32[]) : void {{
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    return 0;
}}
"
    );
    let mut program = analysed(&src);
    let request_before = function(&program, "row")
        .expect("row is lowered")
        .inline_request;
    assert!(
        !request_before.folds_into_every_caller(),
        "the fixture's callee asks nothing of inlining"
    );
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let row_copy = function(&program, &copy_name("row")).expect("row is copied");
    assert_eq!(
        row_copy.inline_request,
        InlineRequest::Demanded,
        "the copy's loop caller demands that LLVM fold it, as the compiler and not the source"
    );
    assert_eq!(
        row_copy.inline_hint,
        InlineHint::Always,
        "the demand reaches the hint codegen reads"
    );
    let row = function(&program, "row").expect("row stays");
    assert_eq!(
        row.inline_request, request_before,
        "the original at the build's level is not demanded"
    );
}

/// A copy on a call cycle is never demanded: `alwaysinline` there is an LLVM
/// error.
#[test]
fn test_simd_multiversion_recursive_copy_is_not_demanded_inline() {
    let src = "
fn row(src : f32[], at : i32, depth : i32) : f32 {
    var s : f32 = 0.0;
    var i : i32 = 0;
    while (i + 8 <= 16) {
        s = s + f32x8.load(src, at + i).fma(f32x8.splat(1.0), f32x8.splat(1.0)).sum();
        i = i + 8;
    }
    if (depth > 0) {
        s = s + row(src, at, depth - 1);
    }
    return s;
}

fn sweep(src : f32[], mut dst : f32[]) : void {
    for (r of 0..4) {
        dst[r] = row(src, r, 2);
    }
}

fn main() : i32 {
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    sweep(src, mut dst);
    return 0;
}
";
    let mut program = analysed(src);
    let before = function(&program, "row").expect("row is lowered");
    let hint_before = before.inline_hint;
    let request_before = before.inline_request;
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let row_copy = function(&program, &copy_name("row")).expect("row is copied");
    assert_eq!(
        row_copy.inline_hint, hint_before,
        "a copy on a call cycle keeps the hint its original had"
    );
    assert_eq!(
        row_copy.inline_request, request_before,
        "a copy on a call cycle is never demanded inline"
    );
}

/// A second outlining round replaces the selection the first made: only the
/// installed one files, so no function carries two lines at one level.
#[test]
fn test_simd_multiversion_second_round_files_one_line_per_function_and_level() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    var counts : i32[] = new i32[8];
    for (i of 0..8) {{
        counts[i] = i % 3;
    }}
    var total : i32 = 0;
    for (i of 0..8) {{
        total = total + counts[i];
    }}
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
    if (dst[0] == 0.0) {{ return total; }}
    if (total < 0) {{ return 2; }}
    return 1;
}}
"
    );
    let mut program = analyze_code_without_transforms(&src, &[Transform::AutoVectorize])
        .expect("the fixture compiles");
    let recording = recorder().expect("a fresh thread is not recording");
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);
    let log = recording.take();

    let mut per_level: HashMap<(FunctionId, bool), usize> = HashMap::new();
    for line in log.iter().filter(|d| d.subject == Subject::CpuLevelCopy) {
        let function = line.function.expect("a copy line names its function");
        let is_v4 = line.detail.starts_with("x86-64-v4 copy:");
        *per_level.entry((function, is_v4)).or_default() += 1;
    }
    assert!(!per_level.is_empty(), "the pass filed nothing: {log:?}");
    for ((function, is_v4), count) in &per_level {
        assert_eq!(
            *count, 1,
            "function {function:?} (v4: {is_v4}) filed {count} lines"
        );
    }
}

/// A function that gave a loop up in the first round and gives another in the
/// second (one that calls an entry the first round could not know) names it
/// after the first: two functions never share a name, which is all a call, a
/// copy and the journal find a function by.
#[test]
fn test_simd_multiversion_second_round_loop_is_named_after_the_first_rounds() {
    let src = format!(
        "
fn row(src : f32[], at : i32) : f32 {{{ROW_BODY}}}

fn main() : i32 {{
    let src : f32[] = new f32[32];
    var dst : f32[] = new f32[4];
    var wide : f32[] = new f32[32];
    var counts : i32[] = new i32[8];
    for (i of 0..8) {{
        counts[i] = i % 3;
    }}
    var total : i32 = 0;
    for (i of 0..8) {{
        total = total + counts[i];
    }}
    for (k of 0..4) {{
        let v : f32x8 = f32x8.load(src, k * 8);
        (v * v).store(wide, k * 8);
    }}
    for (r of 0..4) {{
        dst[r] = row(src, r);
    }}
    if (dst[0] == 0.0) {{ return total; }}
    if (total < 0) {{ return 2; }}
    return 1;
}}
"
    );
    let mut program = analyze_code_without_transforms(&src, &[Transform::AutoVectorize])
        .expect("the fixture compiles");
    assert_eq!(run(&mut program, portable_x86()), Changed::Yes);

    let names: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
    let distinct: HashSet<&str> = names.iter().copied().collect();
    assert_eq!(
        distinct.len(),
        names.len(),
        "a name is minted twice: {names:?}"
    );
    for moved in ["main$loop0", "main$loop1"] {
        assert!(names.contains(&moved), "{moved} is missing: {names:?}");
    }
    assert!(
        names.iter().all(|name| name.matches("$loop").count() <= 1),
        "a moved loop was asked for its own loops: {names:?}"
    );
}
