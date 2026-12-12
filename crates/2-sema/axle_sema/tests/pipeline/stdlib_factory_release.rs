//! Whether a caller releases the object a stdlib factory hands back, read off a
//! program the real front end produced.
//!
//! `Json::parse` allocates the `Json` it returns. The stdlib build proves that
//! from the body; every other program sees a bodiless declaration, so the proof
//! has to travel in the metadata. Counting the release the pass emitted is the
//! observation: the leak is silent at run time.

use axle_hir::program::HirProgram;
use axle_hir::stmt::HirStmtKind;

use super::{analyze_code, count_stmts};

/// How many compiler-inserted object releases the named function's body carries.
fn object_releases(program: &HirProgram, function: &str) -> usize {
    count_stmts(program, function, |kind| {
        matches!(kind, HirStmtKind::DropOwnedObject { .. })
    })
}

const FACTORIES: &str = "use std::text::json::Json;\n\
     class Cell { pub(file) v : i32; constructor() { self.v = 1; } }\n\
     fn parsed() : i32 ! ParseException {\n\
         let j : Json = Json::parse(\"{}\");\n\
         return 0;\n\
     }\n\
     fn make(n : i32) : Cell {\n\
         var c : Cell = new Cell();\n\
         for (i of 0..n) { c.v = c.v + i; }\n\
         return c;\n\
     }\n\
     fn built() : i32 {\n\
         var c : Cell = make(3);\n\
         return 0;\n\
     }\n";

/// **An object a stdlib factory returns is released by the caller that binds it.**
#[test]
fn test_drop_insertion_stdlib_factory_result_is_released_by_the_caller() {
    let program = analyze_code(FACTORIES).expect("the fixture compiles");
    assert_eq!(
        object_releases(&program, "parsed"),
        1,
        "`Json::parse` hands back storage the caller solely owns"
    );
}

/// The control that keeps the count above honest: a factory whose body this
/// compilation reads is released once through the same statement. Its loop
/// keeps it out of line: an inlined `new` is promoted to the stack and releases
/// nothing, which would make the control read zero for the wrong reason.
#[test]
fn test_drop_insertion_visible_factory_result_is_released_once() {
    let program = analyze_code(FACTORIES).expect("the fixture compiles");
    assert_eq!(object_releases(&program, "built"), 1);
}
