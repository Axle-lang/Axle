//! One property: **a program `axle check` accepts is a program a build gets past codegen with.**
//!
//! `check` stops after sema, and so do the language server and the MCP `axle_check`; a
//! program sema accepts and codegen refuses is therefore invisible to them, and the first build
//! reports an internal error for source that checked clean. This sweep generates one small
//! program per (type shape, construct) pair, asks `check`, and for each one it accepts requires
//! the program to lower to LLVM IR at `-O0` as codegen emits it and at `-O2` after the LLVM
//! pipeline. A construct a type cannot go through must be refused by `check` with a diagnostic;
//! it is never allowed to survive to codegen.
//!
//! It fails in both directions, like the IR floor. A program that diverges and is not listed in
//! [`KNOWN_DIVERGENCES`] is a new hole; a listed program that now agrees is a stale row to
//! delete. The table is empty when nothing known is open: a row is an open defect, never a
//! tolerated shape.
//!
//! The corpus is the product of the two tables below; a shape or a construct added there is
//! covered at once. Programs are generated in memory, written under a per-process scratch
//! directory, and built through the same permit ceiling the other sweeps use.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, process};

use axle_cli::pipeline::{analyze_capturing, AnalysisOutcome};
use axle_codegen::OptLevel;

use crate::parallel::parallel_map;
use crate::support::{emit_ir, emit_ir_raw, live_log};

/// The declarations every generated program starts with: the value shapes (a plain struct,
/// one owning a string and a buffer, one nesting another, one holding a class, one holding an
/// enum), a payload-free and a payload enum, a class and a generic class.
const PRELUDE: &str = r##"use std::collections::{ArrayList, HashMap, HashSet};
struct P { x : i32; y : i32; }
struct S { name : string; buf : i32[]; }
struct Q { p : P; k : i32; }
struct W { c : C; }
struct G { e : E; k : i32; }
enum E { A, B }
enum EP { N(i32), M(string) }
class C { pub n : i32; constructor() { self.n = 0; } }
class Box<T> { pub v : T; constructor(v : T) { self.v = v; } }
"##;

/// One row per type shape a construct is instantiated with.
struct Shape {
    /// The name the program is filed under.
    name: &'static str,
    /// The type as written in source.
    spelling: &'static str,
    /// An expression of that type.
    value: &'static str,
    /// Statements the value expression needs before it.
    setup: &'static str,
}

#[rustfmt::skip]
const SHAPES: &[Shape] = &[
    Shape { name: "i32", spelling: r##"i32"##, value: r##"1"##, setup: r##""## },
    Shape { name: "i64", spelling: r##"i64"##, value: r##"1"##, setup: r##""## },
    Shape { name: "u8", spelling: r##"u8"##, value: r##"1"##, setup: r##""## },
    Shape { name: "bool", spelling: r##"bool"##, value: r##"true"##, setup: r##""## },
    Shape { name: "char", spelling: r##"char"##, value: r##"'a'"##, setup: r##""## },
    Shape { name: "f64", spelling: r##"f64"##, value: r##"1.5"##, setup: r##""## },
    Shape { name: "string", spelling: r##"string"##, value: r##""s" + "t""##, setup: r##""## },
    Shape { name: "structP", spelling: r##"P"##, value: r##"P { x: 1, y: 2 }"##, setup: r##""## },
    Shape { name: "structS", spelling: r##"S"##, value: r##"S { name: "a" + "b", buf: new i32[2] }"##, setup: r##""## },
    Shape { name: "structQ", spelling: r##"Q"##, value: r##"Q { p: P { x: 1, y: 2 }, k: 3 }"##, setup: r##""## },
    Shape { name: "structW", spelling: r##"W"##, value: r##"W { c: new C() }"##, setup: r##""## },
    Shape { name: "structG", spelling: r##"G"##, value: r##"G { e: E::A, k: 1 }"##, setup: r##""## },
    Shape { name: "enumE", spelling: r##"E"##, value: r##"E::A"##, setup: r##""## },
    Shape { name: "enumEP", spelling: r##"EP"##, value: r##"EP::N(3)"##, setup: r##""## },
    Shape { name: "tuple", spelling: r##"(i32, i32)"##, value: r##"(1, 2)"##, setup: r##""## },
    Shape { name: "arr3", spelling: r##"i32[3]"##, value: r##"[1, 2, 3]"##, setup: r##""## },
    Shape { name: "dynarr", spelling: r##"i32[]"##, value: r##"new i32[3]"##, setup: r##""## },
    Shape { name: "arrP", spelling: r##"P[]"##, value: r##"new P[2]"##, setup: r##""## },
    Shape { name: "sarrP", spelling: r##"P[2]"##, value: r##"[P { x: 1, y: 2 }, P { x: 3, y: 4 }]"##, setup: r##""## },
    Shape { name: "class", spelling: r##"C"##, value: r##"new C()"##, setup: r##""## },
    Shape { name: "boxP", spelling: r##"Box<P>"##, value: r##"new Box<P>(P { x: 1, y: 2 })"##, setup: r##""## },
    Shape { name: "boxI", spelling: r##"Box<i32>"##, value: r##"new Box<i32>(1)"##, setup: r##""## },
    Shape { name: "sharedC", spelling: r##"Shared<C>"##, value: r##"share new C()"##, setup: r##""## },
    Shape { name: "weakC", spelling: r##"Weak<C>"##, value: r##"downgrade sh0"##, setup: r##"let sh0 = share new C();"## },
    Shape { name: "fn", spelling: r##"(i32) => i32"##, value: r##"(x : i32) => x + 1"##, setup: r##""## },
    Shape { name: "nullI", spelling: r##"i32 | null"##, value: r##"1"##, setup: r##""## },
    Shape { name: "nullStr", spelling: r##"string | null"##, value: r##""s""##, setup: r##""## },
    Shape { name: "nullC", spelling: r##"C | null"##, value: r##"new C()"##, setup: r##""## },
    Shape { name: "nullP", spelling: r##"P | null"##, value: r##"P { x: 1, y: 2 }"##, setup: r##""## },
    Shape { name: "nullS", spelling: r##"S | null"##, value: r##"S { name: "a" + "b", buf: new i32[2] }"##, setup: r##""## },
    Shape { name: "nullArr", spelling: r##"i32[] | null"##, value: r##"new i32[2]"##, setup: r##""## },
];

/// One row per place a value of a shape can go; `{T}`, `{mk}` and `{pre}` are the shape's
/// spelling, value and setup.
struct Construct {
    name: &'static str,
    template: &'static str,
}

#[rustfmt::skip]
const CONSTRUCTS: &[Construct] = &[
    Construct { name: "share", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let s = share a; return 0; }"## },
    Construct { name: "param_borrow", template: r##"fn f(x : {T}) : void { }
fn main() : i32 { {pre} let a : {T} = {mk}; f(a); return 0; }"## },
    Construct { name: "param_mut", template: r##"fn f(mut x : {T}) : void { }
fn main() : i32 { {pre} var a : {T} = {mk}; f(a); return 0; }"## },
    Construct { name: "param_own", template: r##"fn f(own x : {T}) : void { }
fn main() : i32 { {pre} let a : {T} = {mk}; f(a); return 0; }"## },
    Construct { name: "own_ret", template: r##"fn f(own x : {T}) : {T} { return x; }
fn main() : i32 { {pre} let a : {T} = {mk}; let b = f(a); return 0; }"## },
    Construct { name: "ret", template: r##"fn f() : {T} { {pre} return {mk}; }
fn main() : i32 { let a = f(); return 0; }"## },
    Construct { name: "ret_ternary", template: r##"fn f(c : bool) : {T} { {pre} return c ? {mk} : {mk}; }
fn main() : i32 { let a = f(true); return 0; }"## },
    Construct { name: "let_copy", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let b = a; return 0; }"## },
    Construct { name: "class_field", template: r##"class H { pub v : {T}; constructor() { {pre} self.v = {mk}; } }
fn main() : i32 { let h = new H(); return 0; }"## },
    Construct { name: "field_store", template: r##"class H { pub v : {T}; constructor() { {pre} self.v = {mk}; } pub fn set(mut self, x : {T}) : void { self.v = x; } }
fn main() : i32 { {pre} let h = new H(); h.set({mk}); return 0; }"## },
    Construct { name: "struct_field", template: r##"struct HS { pub v : {T}; }
fn main() : i32 { {pre} let h = HS { v: {mk} }; return 0; }"## },
    Construct { name: "array_elem", template: r##"fn main() : i32 { {pre} var xs = new ({T})[2]; xs[0] = {mk}; return 0; }"## },
    Construct { name: "array_read", template: r##"fn main() : i32 { {pre} var xs = new ({T})[2]; xs[0] = {mk}; let y = xs[0]; return 0; }"## },
    Construct { name: "eq", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let b : {T} = {mk}; if (a == b) { return 1; } return 0; }"## },
    Construct { name: "match_wild", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; return match a { _ => 0 }; }"## },
    Construct { name: "match_bind", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; return match a { v => 0 }; }"## },
    Construct { name: "spawn", template: r##"fn f(x : {T}) : i32 { return 1; }
fn main() : i32 ! IllegalStateException { {pre} let a : {T} = {mk}; let t = spawn f(a); let r = await t; return 0; }"## },
    Construct { name: "lambda", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let f = () => a; return 0; }"## },
    Construct { name: "drop", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; drop a; return 0; }"## },
    Construct { name: "defer", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; defer println("x"); return 0; }"## },
    Construct { name: "generic_id", template: r##"fn id<U>(v : U) : U { return v; }
fn main() : i32 { {pre} let a : {T} = {mk}; let b = id(a); return 0; }"## },
    Construct { name: "box_generic", template: r##"fn main() : i32 { {pre} let b = new Box<{T}>({mk}); let v = b.v; return 0; }"## },
    Construct { name: "arraylist", template: r##"fn main() : i32 { {pre} let l = new ArrayList<{T}>(); l.add({mk}); return 0; }"## },
    Construct { name: "arraylist_get", template: r##"fn main() : i32 { {pre} let l = new ArrayList<{T}>(); l.add({mk}); let v = l.get(0); return 0; }"## },
    Construct { name: "arraylist_idx", template: r##"fn main() : i32 { {pre} let l = new ArrayList<{T}>(); l.add({mk}); let i = l.indexOf({mk}); return 0; }"## },
    Construct { name: "arraylist_nest", template: r##"fn main() : i32 { {pre} let l = new ArrayList<ArrayList<{T}>>(); return 0; }"## },
    Construct { name: "hashmap", template: r##"fn main() : i32 { {pre} let m = new HashMap<string, {T}>(); m.put("k", {mk}); return 0; }"## },
    Construct { name: "hashmap_get", template: r##"fn main() : i32 { {pre} let m = new HashMap<string, {T}>(); m.put("k", {mk}); let v = m.get("k"); return 0; }"## },
    Construct { name: "hashset", template: r##"fn main() : i32 { {pre} let m = new HashSet<{T}>(); m.add({mk}); return 0; }"## },
    Construct { name: "forof", template: r##"fn main() : i32 { {pre} let xs : ({T})[] = new ({T})[2]; for (x of xs) { } return 0; }"## },
    Construct { name: "coalesce", template: r##"fn main() : i32 { {pre} let a : ({T}) | null = null; let b = a ?? {mk}; return 0; }"## },
    Construct { name: "tuple_pair", template: r##"fn main() : i32 { {pre} let p = ({mk}, 1); return 0; }"## },
    Construct { name: "static_arr", template: r##"fn main() : i32 { {pre} let a : ({T})[2] = [{mk}, {mk}]; return 0; }"## },
    Construct { name: "ternary", template: r##"fn main() : i32 { {pre} let c = true; let a : {T} = c ? {mk} : {mk}; return 0; }"## },
    Construct { name: "print", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; println(a); return 0; }"## },
    Construct { name: "interp", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let s = `v=${a}`; return 0; }"## },
    Construct { name: "try_throw", template: r##"exception X { constructor() { super("x"); } }
fn f() : {T} ! X { {pre} return {mk}; }
fn main() : i32 { let a = f() catch e { return 1; }; return 0; }"## },
    Construct { name: "while_assign", template: r##"fn main() : i32 { {pre} var a : {T} = {mk}; var i = 0; while (i < 2) { a = {mk}; i = i + 1; } return 0; }"## },
    Construct { name: "if_null", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; if (a != null) { return 1; } return 0; }"## },
    Construct { name: "match_int", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; return match a { 1 => 1, _ => 0 }; }"## },
    Construct { name: "match_char", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; return match a { 'a' => 1, _ => 0 }; }"## },
    Construct { name: "match_bool", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; return match a { true => 1, _ => 0 }; }"## },
    Construct { name: "match_str", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; return match a { "s" => 1, _ => 0 }; }"## },
    Construct { name: "order", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; if (a < a) { return 1; } return 0; }"## },
    Construct { name: "order_null", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; if (a < null) { return 1; } return 0; }"## },
    Construct { name: "index", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let v = a[0]; return 0; }"## },
    Construct { name: "index_store", template: r##"fn main() : i32 { {pre} var a : {T} = {mk}; a[0] = a[0]; return 0; }"## },
    Construct { name: "arraylist_contains", template: r##"fn main() : i32 { {pre} let l = new ArrayList<{T}>(); l.add({mk}); if (l.contains({mk})) { return 1; } return 0; }"## },
    Construct { name: "arraylist_sort", template: r##"fn main() : i32 { {pre} let l = new ArrayList<{T}>(); l.add({mk}); l.sort(); return 0; }"## },
    Construct { name: "hashset_contains", template: r##"fn main() : i32 { {pre} let m = new HashSet<{T}>(); m.add({mk}); if (m.contains({mk})) { return 1; } return 0; }"## },
    Construct { name: "hashmap_key", template: r##"fn main() : i32 { {pre} let m = new HashMap<{T}, i32>(); m.put({mk}, 1); return 0; }"## },
    Construct { name: "neg", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let b = -a; return 0; }"## },
    Construct { name: "not", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let b = !a; return 0; }"## },
    Construct { name: "arith", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let b = a + a; return 0; }"## },
    Construct { name: "compound", template: r##"fn main() : i32 { {pre} var a : {T} = {mk}; a += a; return 0; }"## },
    Construct { name: "cast_i64", template: r##"fn main() : i32 { {pre} let a : {T} = {mk}; let b = a as i64; return 0; }"## },
    Construct { name: "shadow_loop", template: r##"fn main() : i32 { {pre} var i = 0; while (i < 3) { let a : {T} = {mk}; i = i + 1; } return 0; }"## },
];

/// Programs `check` accepts and a build refuses, each an open defect named by its
/// `<construct>__<shape>` program. Empty unless a divergence is known and not yet fixed.
const KNOWN_DIVERGENCES: &[&str] = &[];

/// One generated program.
struct Program {
    name: String,
    source: String,
}

/// Every (shape, construct) pair as a program.
fn corpus() -> Vec<Program> {
    let mut programs = Vec::with_capacity(SHAPES.len() * CONSTRUCTS.len());
    for shape in SHAPES {
        for construct in CONSTRUCTS {
            let body = construct
                .template
                .replace("{T}", shape.spelling)
                .replace("{mk}", shape.value)
                .replace("{pre}", shape.setup);
            programs.push(Program {
                name: format!("{}__{}", construct.name, shape.name),
                source: format!("{PRELUDE}{body}"),
            });
        }
    }
    programs
}

/// Which lowering refused a program `check` accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leg {
    /// `-O0`, the module as codegen emits it.
    Raw,
    /// `-O2`, the module after the LLVM pipeline.
    Optimised,
}

/// What the two questions answered for one program.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// `check` refused it: the diagnostic is the answer.
    CheckRefused,
    /// `check` accepted it and both lowerings succeeded.
    Built,
    /// `check` accepted it and a lowering did not.
    BuildRefused(Leg),
}

/// Judge one program's `outcome` against `known`, the table of open defects.
///
/// `Err` is a sentence naming what to do: a divergence nobody listed is a hole to close, and a
/// listed program that agrees is a row to delete.
fn judge(name: &str, outcome: &Outcome, known: &[&str]) -> Result<(), String> {
    let listed = known.contains(&name);
    match (outcome, listed) {
        (Outcome::CheckRefused | Outcome::Built, false) => Ok(()),
        (Outcome::BuildRefused(_), true) => Ok(()),
        (Outcome::BuildRefused(leg), false) => Err(format!(
            "{name}: `check` accepts it and the {leg:?} lowering refuses it; refuse the shape in \
             sema or fix codegen"
        )),
        (Outcome::CheckRefused | Outcome::Built, true) => Err(format!(
            "{name}: listed in KNOWN_DIVERGENCES but `check` and the build now agree; delete the row"
        )),
    }
}

/// Put `program` on disk, where the IR emitters read their input.
fn write_program(dir: &Path, program: &Program) -> PathBuf {
    let path = dir.join(format!("{}.axle", program.name));
    fs::write(&path, &program.source).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    path
}

/// Ask `check`, then both lowerings.
fn observe(dir: &Path, program: &Program) -> Outcome {
    let path = write_program(dir, program);
    let analysed = analyze_capturing(&program.source, &path.to_string_lossy());
    if !matches!(analysed, AnalysisOutcome::Passed) {
        return Outcome::CheckRefused;
    }
    if emit_ir_raw(&path, OptLevel::O0).is_err() {
        return Outcome::BuildRefused(Leg::Raw);
    }
    if emit_ir(&path, OptLevel::O2).is_err() {
        return Outcome::BuildRefused(Leg::Optimised);
    }
    Outcome::Built
}

static SCRATCH_SERIAL: AtomicU64 = AtomicU64::new(0);

/// The share of the corpus `check` must accept for the sweep to mean anything. Well
/// under what it accepts today, and well above the few programs a broken prelude
/// would let through.
const MIN_ACCEPTED_PERCENT: usize = 25;

/// Every program `check` accepts lowers; every program that does not lower is refused by
/// `check`.
#[test]
#[ignore = "whole-corpus sweep: lowers every generated program at -O0 and -O2; run with `cargo test -p axle_cli --test integration -- --ignored`"]
fn every_program_check_accepts_lowers_to_ir() {
    let dir = env::temp_dir().join(format!(
        "axle_check_build_agreement_{}_{}",
        process::id(),
        SCRATCH_SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir).expect("create the scratch directory");

    let programs = corpus();
    let outcomes = parallel_map(&programs, |program| observe(&dir, program));
    let _ = fs::remove_dir_all(&dir);

    let mut failures = Vec::new();
    let mut accepted = 0;
    for (program, outcome) in programs.iter().zip(&outcomes) {
        accepted += usize::from(*outcome != Outcome::CheckRefused);
        if let Err(sentence) = judge(&program.name, outcome, KNOWN_DIVERGENCES) {
            live_log(&sentence);
            failures.push(sentence);
        }
    }
    live_log(&format!(
        "check/build agreement: {} programs, {accepted} accepted by check",
        programs.len()
    ));
    // A sweep where check refuses almost everything agrees with the build by
    // vacuity: if the prelude stopped passing sema, every program would be
    // `CheckRefused` and the empty failure list would certify nothing.
    assert!(
        accepted * 100 >= programs.len() * MIN_ACCEPTED_PERCENT,
        "only {accepted} of {} programs passed check; the corpus no longer exercises the build",
        programs.len()
    );
    assert!(
        failures.is_empty(),
        "{} program(s) where `check` and the build disagree:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The corpus is a product of the two tables, one program per pair, each with a distinct name
/// the known-divergence table can address.
#[test]
fn test_corpus_has_one_distinctly_named_program_per_pair() {
    let programs = corpus();
    assert_eq!(programs.len(), SHAPES.len() * CONSTRUCTS.len());
    let mut names: Vec<&str> = programs.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), programs.len());
}

/// No placeholder survives into a generated program.
#[test]
fn test_corpus_programs_have_no_unfilled_placeholder() {
    for program in corpus() {
        for placeholder in ["{T}", "{mk}", "{pre}"] {
            assert!(
                !program.source.contains(placeholder),
                "{}: `{placeholder}` left in the source",
                program.name
            );
        }
    }
}

/// A divergence nobody listed fails; a listed one that agrees fails too. Without the second
/// row the table could only ever grow.
#[test]
fn test_judge_fails_in_both_directions() {
    let diverges = Outcome::BuildRefused(Leg::Raw);
    assert!(judge("p", &diverges, &[]).is_err());
    assert!(judge("p", &diverges, &["p"]).is_ok());
    assert!(judge("p", &Outcome::Built, &["p"]).is_err());
    assert!(judge("p", &Outcome::CheckRefused, &["p"]).is_err());
    assert!(judge("p", &Outcome::Built, &[]).is_ok());
    assert!(judge("p", &Outcome::CheckRefused, &[]).is_ok());
}

/// The programs the sweep exists to catch are inside the corpus, so a renamed construct cannot
/// silently empty the coverage of a family.
#[test]
fn test_corpus_covers_the_value_and_container_families() {
    let names: Vec<String> = corpus().into_iter().map(|p| p.name).collect();
    for wanted in [
        "own_ret__arr3",
        "generic_id__sarrP",
        "spawn__arr3",
        "hashset__enumE",
        "arraylist__nullC",
        "own_ret__enumEP",
        "eq__fn",
        "share__structP",
        "hashmap_get__nullP",
    ] {
        assert!(
            names.iter().any(|n| n == wanted),
            "{wanted} is not generated"
        );
    }
}
