//! Which bodies a binary build keeps, read off a program the real front end
//! produced.
//!
//! The pass is an over-approximation, and its two directions fail differently:
//! a body kept for nothing costs compile time, a body dropped by mistake is an
//! undefined symbol at the link. These tests hold the second direction, one
//! per way a body is reached **without a call to it being written** — a trait
//! arm, a destructor, a function taken as a value — and the first by its
//! simplest case.

use axle_hir::program::{HirFunction, HirProgram};
use axle_hir_core::verdict::Reach;
use axle_lexer::tokenize;
use axle_parser::parse;

use axle_sema::{analyze_with_opts, AnalyzeOptions, UnreachedBodies};

use super::{analyze_code, stdlib_metadata};

/// Analyse `source` the way a build that links a binary does.
fn analyze_for_a_binary(source: &str) -> HirProgram {
    let tokens = tokenize(source).expect("the fixture lexes");
    let program = parse(tokens).expect("the fixture parses");
    analyze_with_opts(
        &program,
        AnalyzeOptions::with_stdlib(stdlib_metadata())
            .with_unreached_bodies(UnreachedBodies::Dropped),
    )
    .expect("the fixture compiles")
}

fn function<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
    program
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
}

fn reach_of(program: &HirProgram, name: &str) -> Reach {
    function(program, name).reach
}

const CALLED_AND_NOT: &str = "fn used() : i32 { return 1; }
 fn unused() : i32 { return 2; }
 fn main() : i32 { return used(); }
";

#[test]
fn test_reach_function_no_path_runs_is_stamped_and_loses_its_body() {
    let program = analyze_for_a_binary(CALLED_AND_NOT);

    assert_eq!(reach_of(&program, "used"), Reach::Reached);
    assert_eq!(reach_of(&program, "main"), Reach::Reached);
    let unused = function(&program, "unused");
    assert_eq!(unused.reach, Reach::Unreached);
    assert!(
        unused.body.stmts.is_empty() && unused.body.result.is_none(),
        "an unreached function carries no body a later pass could analyse"
    );
}

/// A run that shows functions to a reader keeps every one of them.
#[test]
fn test_reach_inspection_run_keeps_every_body() {
    let program = analyze_code(CALLED_AND_NOT).expect("the fixture compiles");

    assert_eq!(reach_of(&program, "unused"), Reach::Reached);
    assert!(!function(&program, "unused").body.stmts.is_empty());
}

/// With no entry point every function may be somebody's entry.
#[test]
fn test_reach_program_without_an_entry_point_drops_nothing() {
    let tokens = tokenize("fn lonely() : i32 { return 2; }\n").expect("the fixture lexes");
    let parsed = parse(tokens).expect("the fixture parses");
    let program = analyze_with_opts(
        &parsed,
        AnalyzeOptions::with_stdlib(stdlib_metadata())
            .with_entry_point(axle_sema::EntryPoint::Optional)
            .with_unreached_bodies(UnreachedBodies::Dropped),
    )
    .expect("the fixture compiles");

    assert_eq!(reach_of(&program, "lonely"), Reach::Reached);
}

/// A call through a trait can run any implementer's body: the arm of the one
/// nothing constructs here is kept with the one that is, because the dispatch
/// names both. A trait nothing mentions keeps nothing.
#[test]
fn test_reach_trait_call_keeps_every_implementer_and_an_unmentioned_trait_none() {
    let program = analyze_for_a_binary(
        "trait Shape { fn area(self) : i64; }
         trait Idle { fn rest(self) : i64; }
         class Square : Shape {
             side : i64;
             constructor(side : i64) { self.side = side; }
             pub fn area(self) : i64 { return self.side * self.side; }
         }
         class Strip : Shape {
             length : i64;
             constructor(length : i64) { self.length = length; }
             pub fn area(self) : i64 { return self.length; }
         }
         class Sleeper : Idle {
             constructor() { }
             pub fn rest(self) : i64 { return 0; }
         }
         fn measure(shape : Shape) : i64 { return shape.area(); }
         fn main() : i32 {
             let square : Square = new Square(3);
             return measure(square) as i32;
         }
",
    );

    assert_eq!(reach_of(&program, "Square.area"), Reach::Reached);
    assert_eq!(reach_of(&program, "Strip.area"), Reach::Reached);
    assert_eq!(reach_of(&program, "Sleeper.rest"), Reach::Unreached);
}

/// A destructor is run by a release the compiler inserts, and what it calls
/// is reached through it.
#[test]
fn test_reach_destructor_of_a_released_object_keeps_what_it_calls() {
    let program = analyze_for_a_binary(
        "fn record(code : i64) : void { }
         fn never() : void { }
         class Guard {
             code : i64;
             constructor(code : i64) { self.code = code; }
             drop() { record(self.code); }
         }
         fn main() : i32 {
             let guard : Guard = new Guard(7);
             return 0;
         }
",
    );

    assert_eq!(reach_of(&program, "record"), Reach::Reached);
    assert_eq!(reach_of(&program, "never"), Reach::Unreached);
}

/// A function handed over as a value is called by whoever receives it.
#[test]
fn test_reach_function_taken_as_a_value_is_kept() {
    let program = analyze_for_a_binary(
        "fn twice(x : i32) : i32 { return x * 2; }
         fn thrice(x : i32) : i32 { return x * 3; }
         fn apply(f : (i32) => i32, x : i32) : i32 { return f(x); }
         fn main() : i32 { return apply(twice, 4); }
",
    );

    assert_eq!(reach_of(&program, "twice"), Reach::Reached);
    assert_eq!(reach_of(&program, "thrice"), Reach::Unreached);
}

/// Instances of one generic class share the invariant derived on the first of
/// them. An instance only unreached code constructs has no constructor body
/// left to derive it from, so it must not be the one that stands for the
/// others: the instance the program runs would lose every bounds proof that
/// rests on the invariant.
#[test]
fn test_reach_unreached_generic_instance_does_not_stand_for_its_siblings() {
    let program = analyze_for_a_binary(
        "use std::collections::ArrayList;
         fn never() : i64 {
             let narrow : ArrayList<i32> = new ArrayList<i32>();
             narrow.add(1);
             return narrow.size();
         }
         fn main() : i32 {
             let wide : ArrayList<i64> = new ArrayList<i64>();
             wide.add(2);
             return wide.size() as i32;
         }
",
    );

    assert_eq!(reach_of(&program, "never"), Reach::Unreached);
    let instances_with_an_invariant = program
        .types
        .iter()
        .filter(|(_, def)| def.name().starts_with("ArrayList"))
        .filter(|(id, _)| {
            program
                .class_invariants
                .get(id)
                .is_some_and(|edges| !edges.is_empty())
        })
        .count();
    assert!(
        instances_with_an_invariant > 0,
        "the list `main` builds keeps the invariant its bounds proofs rest on"
    );
}

/// A constructor runs at every allocation that names it, so a helper it calls
/// is reached through the allocation, though `main` never writes that call.
/// Dropping it would leave the constructor's call to a body the link lacks.
#[test]
fn test_reach_function_called_only_by_a_constructor_is_kept() {
    let program = analyze_for_a_binary(
        "fn helper() : i32 { let k : i32 = 3; return k; }
class Holder {
    pub(file) n : i32;
    constructor() { self.n = helper(); }
}
fn main() : i32 {
    let h : Holder = new Holder();
    return h.n;
}
",
    );

    assert_eq!(reach_of(&program, "helper"), Reach::Reached);
}

/// The closure starts at the entry and follows calls, not names: a function
/// only an unreached function calls is unreached as well. Following the call
/// out of a body nothing runs would keep code the program can never reach.
#[test]
fn test_reach_callee_of_an_unreached_function_is_dropped_too() {
    let program = analyze_for_a_binary(
        "fn leaf() : i32 { let k : i32 = 4; return k; }
fn orphan() : i32 { let k : i32 = leaf(); return k; }
fn main() : i32 { return 0; }
",
    );

    assert_eq!(reach_of(&program, "orphan"), Reach::Unreached);
    assert_eq!(reach_of(&program, "leaf"), Reach::Unreached);
}

/// The positive twin of the case above: a chain the entry calls is kept to its
/// last link, because the closure follows each reached body's calls in turn.
#[test]
fn test_reach_chain_called_from_the_entry_is_kept_to_its_last_link() {
    let program = analyze_for_a_binary(
        "fn leaf() : i32 { let k : i32 = 4; return k; }
fn middle() : i32 { let k : i32 = leaf(); return k; }
fn main() : i32 { return middle(); }
",
    );

    assert_eq!(reach_of(&program, "middle"), Reach::Reached);
    assert_eq!(reach_of(&program, "leaf"), Reach::Reached);
}

/// A constructor of a class no allocation names is never run, so the helper it
/// calls is unreached too; the constructor's edges are followed only from a
/// reached allocation.
#[test]
fn test_reach_helper_of_a_never_allocated_constructor_is_dropped() {
    let program = analyze_for_a_binary(
        "fn helper() : i32 { let k : i32 = 3; return k; }
class Holder {
    pub(file) n : i32;
    constructor() { self.n = helper(); }
}
fn main() : i32 { return 0; }
",
    );

    assert_eq!(reach_of(&program, "helper"), Reach::Unreached);
}
