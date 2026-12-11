//! Which functions [`EnumeratedCalls`] admits, on HIR the real front end built.
//!
//! The oracle is a licence to reason from call sites, and every consumer of that
//! licence removes a runtime check with it — so a wrongly-granted licence is an
//! out-of-bounds access, not a lost optimisation. These tests are written against
//! `analyze_code` rather than a hand-built program on purpose: a hand-built
//! fixture would only prove the oracle agrees with the author's model of what
//! sema emits, and it is sema's actual output the oracle has to classify.

use axle_hir::program::HirProgram;

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::tests::analyze_code;

/// The id of the function whose HIR name ends in `suffix`.
fn fid_of(hir: &HirProgram, suffix: &str) -> axle_hir_core::ids::FunctionId {
    hir.functions
        .iter()
        .find(|f| f.name.ends_with(suffix))
        .unwrap_or_else(|| {
            let names: Vec<&str> = hir.functions.iter().map(|f| f.name.as_str()).collect();
            panic!("no function ending in `{suffix}`; have {names:?}")
        })
        .id
}

fn oracle(source: &str) -> (HirProgram, EnumeratedCalls) {
    let hir = analyze_code(source).expect("fixture must analyse");
    let calls = EnumeratedCalls::build(&hir);
    (hir, calls)
}

/// The nominal case: an ordinary method of an ordinary class, in a program with a
/// `main`. Nothing can reach it but the calls a walk finds.
#[test]
fn test_enumerated_calls_plain_method_is_complete() {
    let (hir, calls) = oracle(
        "class Ring { cap : i64;\n\
         pub fn resize(mut self, n : i64) : void { self.cap = n; }\n\
         }\n\
         fn main() : i32 { let r : Ring = new Ring(); r.resize(4); return 0; }",
    );
    assert!(calls.complete(fid_of(&hir, ".resize")));
}

/// A library build sees none of its callers, so no parameter fact may be
/// concluded — the whole set is empty, not merely smaller.
#[test]
fn test_enumerated_calls_without_a_main_admits_nothing() {
    let (hir, calls) = oracle(
        "class Ring { cap : i64;\n\
         pub fn resize(mut self, n : i64) : void { self.cap = n; }\n\
         }",
    );
    assert!(!calls.complete(fid_of(&hir, ".resize")));
}

/// A subclass re-declaring the name makes a call spelled against the base land on
/// either body. **Both** ends are refused: the base's own call sites are not the
/// whole story, and the override is reached through sites naming the base.
#[test]
fn test_enumerated_calls_overridden_method_and_its_ancestor_are_refused() {
    let (hir, calls) = oracle(
        "class Base { pub(file) cap : i64;\n\
         pub fn resize(mut self, n : i64) : void { self.cap = n; }\n\
         }\n\
         class Derived extends Base {\n\
         pub fn resize(mut self, n : i64) : void { self.cap = n + 1; }\n\
         }\n\
         fn main() : i32 { let d : Derived = new Derived(); d.resize(4); return 0; }",
    );
    let overriding = hir
        .functions
        .iter()
        .filter(|f| f.name.ends_with(".resize"))
        .map(|f| f.id)
        .collect::<Vec<_>>();
    assert_eq!(overriding.len(), 2, "both declarations must be present");
    for id in overriding {
        assert!(
            !calls.complete(id),
            "an overridden name is reachable through the base, so neither end is \
             enumerable from its own call sites"
        );
    }
}

/// A function whose identity is taken as a value can be invoked through a
/// binding, at a site naming neither its class nor itself.
#[test]
fn test_enumerated_calls_function_used_as_a_value_is_refused() {
    let (hir, calls) = oracle(
        "fn scale(n : i64) : i64 { return n * 2; }\n\
         fn main() : i32 {\n\
         var f : (i64) => i64 = scale;\n\
         return f(3) as i32;\n\
         }",
    );
    assert!(
        !calls.complete(fid_of(&hir, "scale")),
        "a function bound to a value is called through the value, not by name"
    );
}
