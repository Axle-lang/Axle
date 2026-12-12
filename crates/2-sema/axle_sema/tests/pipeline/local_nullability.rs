//! `local_nullability`, read off programs the real front end produced: the inc
//! and dec of one binding are built by passes a hand-written fixture skips.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::PointerNullability;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirFunction;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::analyze_code_without_transforms;

const CELL: &str = "class Cell {\n\
                        pub(file) v : i32;\n\
                        constructor(v : i32) { self.v = v; }\n\
                    }\n";

fn function(source: &str, name: &str) -> HirFunction {
    let program = analyze_code_without_transforms(&format!("{CELL}{source}"), &[])
        .expect("the fixture compiles");
    program
        .functions
        .into_iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("no function named {name}"))
}

fn stamp(f: &HirFunction, local: &str) -> PointerNullability {
    f.locals
        .iter()
        .find(|l| l.name == local)
        .unwrap_or_else(|| panic!("no local named {local}"))
        .nullability
}

/// The guard every `RefcountDec` over a bare read of `local` carries.
fn dec_guards(f: &HirFunction, local: &str) -> Vec<PointerNullability> {
    struct Decs(LocalId, Vec<PointerNullability>);
    impl HirVisit for Decs {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::RefcountDec {
                nullability, inner, ..
            } = &e.kind
            {
                if matches!(inner.kind, HirExprKind::Local(id) if id == self.0) {
                    self.1.push(*nullability);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let id = f
        .locals
        .iter()
        .find(|l| l.name == local)
        .unwrap_or_else(|| panic!("no local named {local}"))
        .id;
    let mut decs = Decs(id, Vec::new());
    decs.visit_block(&f.body);
    decs.1
}

/// The guard every `RefcountInc` over a bare read of `local` carries.
fn inc_guards(f: &HirFunction, local: &str) -> Vec<PointerNullability> {
    struct Incs(LocalId, Vec<PointerNullability>);
    impl HirVisit for Incs {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::RefcountInc {
                nullability, inner, ..
            } = &e.kind
            {
                if matches!(inner.kind, HirExprKind::Local(id) if id == self.0) {
                    self.1.push(*nullability);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let id = f
        .locals
        .iter()
        .find(|l| l.name == local)
        .unwrap_or_else(|| panic!("no local named {local}"))
        .id;
    let mut incs = Incs(id, Vec::new());
    incs.visit_block(&f.body);
    incs.1
}

/// The guard every `RefcountInc` over a bare read of `param` carries.
fn param_inc_guards(f: &HirFunction, param: &str) -> Vec<PointerNullability> {
    struct Incs(ParamId, Vec<PointerNullability>);
    impl HirVisit for Incs {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::RefcountInc {
                nullability, inner, ..
            } = &e.kind
            {
                if matches!(inner.kind, HirExprKind::Param(id) if id == self.0) {
                    self.1.push(*nullability);
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let id = f
        .params
        .iter()
        .find(|p| p.name == param)
        .unwrap_or_else(|| panic!("no param named {param}"))
        .id;
    let mut incs = Incs(id, Vec::new());
    incs.visit_block(&f.body);
    incs.1
}

/// Every `Capture::nullability` a function's own `Closure` nodes carry, in
/// closure-then-capture order.
fn capture_nullabilities(f: &HirFunction) -> Vec<PointerNullability> {
    struct Captures(Vec<PointerNullability>);
    impl HirVisit for Captures {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Closure(c) = &e.kind {
                self.0.extend(c.captures.iter().map(|cap| cap.nullability));
            }
            walk_hir_expr(self, e);
        }
    }
    let mut captures = Captures(Vec::new());
    captures.visit_block(&f.body);
    captures.0
}

/// Without the guard, the scope-exit dec writes the count at `-16` off a null.
#[test]
fn test_local_nullability_element_bound_local_keeps_its_guard() {
    let f = function(
        "fn walk(cells : Shared<Cell>[]) : i32 {\n\
             var seen : i32 = 0;\n\
             for (i of 0..4) {\n\
                 var x : Shared<Cell> = cells[i];\n\
                 seen = seen + 1;\n\
             }\n\
             return seen;\n\
         }\n",
        "walk",
    );
    assert_eq!(stamp(&f, "x"), PointerNullability::MaybeNull);
    let guards = dec_guards(&f, "x");
    assert!(!guards.is_empty(), "the binding is released at scope exit");
    assert!(guards.iter().all(|g| *g == PointerNullability::MaybeNull));
}

/// The co-owning inc and the scope-exit dec of one binding carry the same guard.
#[test]
fn test_local_nullability_element_bound_local_inc_guards_equal_dec_guards() {
    let f = function(
        "fn copy(cells : Shared<Cell>[]) : i32 {\n\
             var x : Shared<Cell> = cells[0];\n\
             let y : Shared<Cell> = x;\n\
             return 0;\n\
         }\n",
        "copy",
    );
    let inc = inc_guards(&f, "x");
    let dec = dec_guards(&f, "x");
    assert!(!inc.is_empty(), "y's declaration aliases x, so x is inc'd");
    assert!(!dec.is_empty(), "x is released at its own scope exit");
    assert_eq!(inc, vec![PointerNullability::MaybeNull]);
    assert_eq!(dec, vec![PointerNullability::MaybeNull]);
}

/// A fresh allocation's release still skips the guard.
#[test]
fn test_local_nullability_fresh_allocation_is_non_null() {
    let f = function(
        "fn fresh() : i32 {\n\
             var a : Shared<Cell> = share new Cell(3);\n\
             return 0;\n\
         }\n",
        "fresh",
    );
    assert_eq!(stamp(&f, "a"), PointerNullability::NonNull);
    let guards = dec_guards(&f, "a");
    assert!(!guards.is_empty(), "the binding is released at scope exit");
    assert!(guards.iter().all(|g| *g == PointerNullability::NonNull));
}

/// Why the stamp is a fixpoint, not a per-initialiser reading.
#[test]
fn test_local_nullability_copy_of_element_bound_local_is_maybe_null() {
    let f = function(
        "fn copy(cells : Shared<Cell>[]) : i32 {\n\
             var x : Shared<Cell> = cells[0];\n\
             let y : Shared<Cell> = x;\n\
             return 0;\n\
         }\n",
        "copy",
    );
    assert_eq!(stamp(&f, "y"), PointerNullability::MaybeNull);
}

/// A later reassignment from a slot demotes a local its initialiser alone
/// would have proved.
#[test]
fn test_local_nullability_reassignment_from_a_slot_demotes_the_local() {
    let f = function(
        "fn rebind(cells : Shared<Cell>[]) : i32 {\n\
             var z : Shared<Cell> = share new Cell(1);\n\
             z = cells[0];\n\
             return 0;\n\
         }\n",
        "rebind",
    );
    assert_eq!(stamp(&f, "z"), PointerNullability::MaybeNull);
}

/// The callee may `return cells[i];`, so trusting the return type is wrong.
#[test]
fn test_local_nullability_call_result_is_maybe_null() {
    let f = function(
        "fn at(cells : Shared<Cell>[], i : i64) : Shared<Cell> {\n\
             return cells[i];\n\
         }\n\
         fn call_result(cells : Shared<Cell>[]) : i32 {\n\
             var x : Shared<Cell> = at(cells, 1);\n\
             return 0;\n\
         }\n",
        "call_result",
    );
    assert_eq!(stamp(&f, "x"), PointerNullability::MaybeNull);
    let guards = dec_guards(&f, "x");
    assert!(!guards.is_empty(), "the binding is released at scope exit");
    assert!(guards.iter().all(|g| *g == PointerNullability::MaybeNull));
}

/// The caller may pass `keep(cells[1])`: neither the alias nor the inc over the
/// bare `Param` may claim non-null from the type.
#[test]
fn test_local_nullability_param_copy_is_maybe_null() {
    let f = function(
        "fn keep(c : Shared<Cell>) : i32 {\n\
             let d : Shared<Cell> = c;\n\
             return 0;\n\
         }\n",
        "keep",
    );
    assert_eq!(stamp(&f, "d"), PointerNullability::MaybeNull);
    assert_eq!(
        param_inc_guards(&f, "c"),
        vec![PointerNullability::MaybeNull],
        "the alias inc over the bare Param must keep the guard too"
    );
}

/// A `Ternary` is proven only when every arm is.
#[test]
fn test_local_nullability_ternary_with_one_element_arm_is_maybe_null() {
    let f = function(
        "fn ternary_arm(cells : Shared<Cell>[], flag : bool) : i32 {\n\
             var a : Shared<Cell> = share new Cell(1);\n\
             var t : Shared<Cell> = flag ? a : cells[0];\n\
             return 0;\n\
         }\n",
        "ternary_arm",
    );
    assert_eq!(stamp(&f, "t"), PointerNullability::MaybeNull);
}

/// `d as Shared<Animal>` inherits `d`'s proof: a cast never changes where the
/// pointer came from.
#[test]
fn test_local_nullability_cast_of_element_bound_local_is_maybe_null() {
    let f = function(
        "class Animal {\n\
             pub(file) legs : i32;\n\
             constructor(legs : i32) { self.legs = legs; }\n\
         }\n\
         class Dog extends Animal {\n\
             barks : i32;\n\
             constructor(barks : i32) { super(4); self.barks = barks; }\n\
         }\n\
         fn cast_case(dogs : Shared<Dog>[]) : i32 {\n\
             let d : Shared<Dog> = dogs[0];\n\
             var a : Shared<Animal> = d as Shared<Animal>;\n\
             return 0;\n\
         }\n",
        "cast_case",
    );
    assert_eq!(stamp(&f, "a"), PointerNullability::MaybeNull);
}

/// Anything may store through `&x`, so its values cannot be enumerated.
#[test]
fn test_local_nullability_address_taken_local_is_maybe_null() {
    let f = function(
        "fn addr() : i32 {\n\
             var x : Shared<Cell> = share new Cell(1);\n\
             var p = &x;\n\
             return 0;\n\
         }\n",
        "addr",
    );
    assert_eq!(stamp(&f, "x"), PointerNullability::MaybeNull);
}

/// A `let` with no initialiser starts zeroed, so the scan treats it as opaque
/// whatever is stored later. A `Shared<T>` binding cannot be declared bare —
/// its first store releases the old value, which E0010 refuses to read — so
/// the rule is held on a binding shape the language admits.
#[test]
fn test_local_nullability_uninitialised_let_is_maybe_null() {
    let f = function(
        "fn no_init(seed : i32) : i32 {\n\
             var x : i32;\n\
             x = seed;\n\
             return x;\n\
         }\n",
        "no_init",
    );
    assert_eq!(stamp(&f, "x"), PointerNullability::MaybeNull);
}

/// The scan cannot read what a compound write stores, so it demotes.
#[test]
fn test_local_nullability_compound_write_is_maybe_null() {
    let f = function(
        "fn compound() : i32 {\n\
             var n : i32 = 0;\n\
             n += 1;\n\
             return n;\n\
         }\n",
        "compound",
    );
    assert_eq!(stamp(&f, "n"), PointerNullability::MaybeNull);
}

/// The `for-of` desugar binds its element as `let v = arr[i];` would.
#[test]
fn test_local_nullability_for_of_element_binding_is_maybe_null() {
    let f = function(
        "fn for_of_element(cells : Shared<Cell>[]) : i32 {\n\
             var seen : i32 = 0;\n\
             for (c of cells) {\n\
                 seen = seen + 1;\n\
             }\n\
             return seen;\n\
         }\n",
        "for_of_element",
    );
    assert_eq!(stamp(&f, "c"), PointerNullability::MaybeNull);
}

/// Two fresh locals reassigned from each other: only a greatest fixpoint
/// proves the cycle; a least one never starts.
#[test]
fn test_local_nullability_mutual_reassignment_of_fresh_allocations_stays_non_null() {
    let f = function(
        "fn cycle() : i32 {\n\
             var a : Shared<Cell> = share new Cell(1);\n\
             var b : Shared<Cell> = share new Cell(2);\n\
             a = b;\n\
             b = a;\n\
             return 0;\n\
         }\n",
        "cycle",
    );
    assert_eq!(stamp(&f, "a"), PointerNullability::NonNull);
    assert_eq!(stamp(&f, "b"), PointerNullability::NonNull);
}

/// A capture of an element-bound local is typed `HeapShared(_)`; its inc and
/// env-teardown dec must read the source's proof, not that type.
#[test]
fn test_local_nullability_closure_capture_of_element_bound_local_is_maybe_null() {
    let f = function(
        "fn make(cells : Shared<Cell>[]) : () => i32 {\n\
             var x : Shared<Cell> = cells[0];\n\
             return () => x.v;\n\
         }\n",
        "make",
    );
    assert_eq!(
        capture_nullabilities(&f),
        vec![PointerNullability::MaybeNull]
    );
}

/// A by-value capture cannot write its source back, so a fresh allocation
/// stays proven, and the capture's inc and env-teardown dec inherit the proof.
#[test]
fn test_local_nullability_closure_capture_of_fresh_allocation_is_non_null() {
    let f = function(
        "fn make() : () => i32 {\n\
             var x : Shared<Cell> = share new Cell(9);\n\
             return () => x.v;\n\
         }\n",
        "make",
    );
    assert_eq!(
        stamp(&f, "x"),
        PointerNullability::NonNull,
        "a by-value capture leaves its source's proof standing"
    );
    assert_eq!(capture_nullabilities(&f), vec![PointerNullability::NonNull]);
}
