//! Which functions [`SealedCallees`] seals, on HIR the real front end built.
//!
//! A sealed function is one an entry fact may be concluded for, and the fact removes a
//! runtime check — so a wrongly granted seal is an out-of-bounds access, not a lost
//! optimisation. The cases are the ways a caller list goes incomplete that
//! [`EnumeratedCalls`] cannot see by itself: a caller the consumer never recorded, a
//! symbol C code can reach, an indirect call that opens the whole program.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

use crate::hir_analyses::relational::interproc::call_world::CallWorld;
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::sealed_callees::{RecordedCallers, SealedCallees};
use crate::tests::analyze_code;

/// A callee with a loop (so it is not inlined away) reached through one wrapper.
const WRAPPED_CALL: &str = "fn scale(n : i64) : i64 {\n\
     var t : i64 = 0;\n\
     var i : i64 = 0;\n\
     while (i < n) { t = t + 2; i = i + 1; }\n\
     return t;\n\
     }\n\
     fn wrapper(n : i64) : i64 { return scale(n) + 1; }\n\
     fn main() : i32 { return wrapper(3) as i32; }";

fn fid_of(hir: &HirProgram, suffix: &str) -> FunctionId {
    hir.functions
        .iter()
        .find(|f| f.name.ends_with(suffix))
        .map(|f| f.id)
        .expect("the fixture declares the function")
}

fn sealed_by(hir: &HirProgram, recorded: RecordedCallers<'_>) -> SealedCallees {
    SealedCallees::build(hir, CallWorld::of(hir), &MethodTable::build(hir), recorded)
}

#[test]
fn test_sealed_callees_callee_of_recorded_callers_is_permitted() {
    let hir = analyze_code(WRAPPED_CALL).expect("fixture must analyse");
    let everyone: HashSet<FunctionId> = hir.functions.iter().map(|f| f.id).collect();
    let sealed = sealed_by(&hir, RecordedCallers::Only(&everyone));
    assert!(
        sealed.permits(fid_of(&hir, "scale")),
        "every caller of `scale` is recorded, so its call sites are the whole set"
    );
}

#[test]
fn test_sealed_callees_callee_of_an_unrecorded_caller_is_refused() {
    let hir = analyze_code(WRAPPED_CALL).expect("fixture must analyse");
    // Whichever of the two holds the call after early inlining is the unrecorded one.
    let callers = [fid_of(&hir, "wrapper"), fid_of(&hir, "main")];
    let others: HashSet<FunctionId> = hir
        .functions
        .iter()
        .map(|f| f.id)
        .filter(|id| !callers.contains(id))
        .collect();
    let sealed = sealed_by(&hir, RecordedCallers::Only(&others));
    assert!(
        !sealed.permits(fid_of(&hir, "scale")),
        "`scale` is called from a body the consumer never recorded"
    );
}

#[test]
fn test_sealed_callees_exported_function_is_refused() {
    let hir = analyze_code(
        "extern \"C\" fn axle_add(a : i32, b : i32) : i32 { return a + b; }\n\
         fn main() : i32 { return axle_add(1, 2); }",
    )
    .expect("fixture must analyse");
    let sealed = sealed_by(&hir, RecordedCallers::EveryBody);
    assert!(
        sealed.is_first_order(),
        "the control: nothing else opens this program"
    );
    assert!(
        !sealed.permits(fid_of(&hir, "axle_add")),
        "C code outside this compilation can call an exported function"
    );
}

#[test]
fn test_sealed_callees_indirect_call_opens_the_whole_program() {
    let hir = analyze_code(
        "fn scale(n : i64) : i64 { return n * 2; }\n\
         fn other(n : i64) : i64 { return n + 1; }\n\
         fn main() : i32 {\n\
         let f : (i64) => i64 = scale;\n\
         return f(3) as i32 + other(1) as i32;\n\
         }",
    )
    .expect("fixture must analyse");
    let sealed = sealed_by(&hir, RecordedCallers::EveryBody);
    assert!(!sealed.is_first_order());
    assert!(
        !sealed.permits(fid_of(&hir, "other")),
        "an indirect call anywhere stands the interprocedural tier down as one piece"
    );
}

#[test]
fn test_sealed_callees_library_without_main_seals_nothing() {
    let hir = analyze_code("fn scale(n : i64) : i64 { return n * 2; }").expect("must analyse");
    let sealed = sealed_by(&hir, RecordedCallers::EveryBody);
    assert!(!sealed.is_first_order());
    assert!(!sealed.permits(fid_of(&hir, "scale")));
}
