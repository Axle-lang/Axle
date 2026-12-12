//! `for (x of it)` over a class that speaks an iteration protocol, end to end:
//! the loop is written as an ordinary `while` over the class's own methods, the
//! element is typed by what those methods return, and a `: Iterator<T>` clause
//! is held to its type argument.
//!
//! Each program here was refused with E0517 while `for-of` accepted only ranges
//! and arrays, so every `Ok` below is the assertion that fails without the
//! desugar.

use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema::Transform;

use super::{analyze_code, analyze_code_without_transforms};
use crate::error::ErrorCode;

/// A user iterator: `hasNext` guards `next`, which advances the counter.
const COUNTER: &str = "\
class Counter {
    i : i32;
    n : i32;
    constructor(n : i32) { self.i = 0; self.n = n; }
    pub fn hasNext(self) : bool { return self.i < self.n; }
    pub fn next(mut self) : i32 { self.i = self.i + 1; return self.i; }
}
";

#[derive(Default)]
struct LoopShapes {
    whiles: usize,
    for_ofs: usize,
}

impl HirVisit for LoopShapes {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::While(_) => self.whiles += 1,
            HirStmtKind::ForOf(_) => self.for_ofs += 1,
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

fn main_loop_shapes(hir: &HirProgram) -> LoopShapes {
    let main = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture declares main");
    let mut shapes = LoopShapes::default();
    for stmt in &main.body.stmts {
        shapes.visit_stmt(stmt);
    }
    shapes
}

/// The iterator protocol lowers to a `while`, not to a `Range` loop: no
/// `ForOf` node survives for codegen to be taught about.
#[test]
fn test_for_of_user_iterator_lowers_to_a_while_loop() {
    let src = format!(
        "{COUNTER}
         fn main() : i32 {{
             var total : i32 = 0;
             var c : Counter = new Counter(3);
             for x of c {{ total = total + x; }}
             return total;
         }}"
    );
    let hir = analyze_code_without_transforms(&src, &[Transform::InlineTrivial])
        .expect("an iterator class is iterable");
    let shapes = main_loop_shapes(&hir);
    assert_eq!(shapes.for_ofs, 0, "no Range loop is minted for an iterator");
    assert!(shapes.whiles >= 1, "the iteration is a while loop");
}

/// A computed iterable is evaluated once into the loop's own binding.
#[test]
fn test_for_of_call_result_iterator_is_accepted() {
    let src = format!(
        "{COUNTER}
         fn make(n : i32) : Counter {{ return new Counter(n); }}
         fn main() : i32 {{
             var total : i32 = 0;
             for x of make(4) {{ total = total + x; }}
             return total;
         }}"
    );
    analyze_code(&src).expect("a call-result iterator is bound once and iterated");
}

/// A loop written above the class it iterates still resolves: the protocol is
/// read from the method tables registered before any body is lowered.
#[test]
fn test_for_of_iterator_class_declared_after_the_loop_is_accepted() {
    let src = format!(
        "fn main() : i32 {{
             var total : i32 = 0;
             var c : Counter = new Counter(3);
             for x of c {{ total = total + x; }}
             return total;
         }}
         {COUNTER}"
    );
    analyze_code(&src).expect("declaration order does not decide iterability");
}

/// A name list binds the elements of a tuple an iterator returns.
#[test]
fn test_for_of_iterator_destructures_a_tuple_element() {
    let src = "
        class Pairs {
            i : i32;
            constructor() { self.i = 0; }
            pub fn hasNext(self) : bool { return self.i < 2; }
            pub fn next(mut self) : (i32, i32) { self.i = self.i + 1; return (self.i, self.i); }
        }
        fn main() : i32 {
            var total : i32 = 0;
            var p : Pairs = new Pairs();
            for [a, b] of p { total = total + a + b; }
            return total;
        }";
    analyze_code(src).expect("a destructuring pattern binds the tuple an iterator returns");
}

/// Listing the stdlib trait with the argument the class's `next` returns
/// conforms; the contract's `T` is the `i32` the class wrote.
#[test]
fn test_iterator_clause_with_matching_argument_conforms() {
    let src = "
        use std::collections::Iterator;
        class Counter : Iterator<i32> {
            i : i32;
            constructor() { self.i = 0; }
            pub fn hasNext(self) : bool { return self.i < 3; }
            pub fn next(mut self) : i32 { self.i = self.i + 1; return self.i; }
        }
        fn main() : i32 {
            var total : i32 = 0;
            var c : Counter = new Counter();
            for x of c { total = total + x; }
            return total;
        }";
    let hir = analyze_code(src).expect("`: Iterator<i32>` over `next() : i32` conforms");
    assert!(
        hir.trait_edge_args
            .iter()
            .any(|edge| edge.args == vec![HirType::I32]),
        "the clause's `i32` is recorded on the program: {:?}",
        hir.trait_edge_args
    );
}

/// The same class listed at `string` is the mismatch the argument exists to
/// expose.
#[test]
fn test_iterator_clause_with_mismatching_argument_is_refused() {
    let src = "
        use std::collections::Iterator;
        class Counter : Iterator<string> {
            i : i32;
            constructor() { self.i = 0; }
            pub fn hasNext(self) : bool { return self.i < 3; }
            pub fn next(mut self) : i32 { self.i = self.i + 1; return self.i; }
        }";
    let errors = analyze_code(src).expect_err("`next() : i32` does not honour `Iterator<string>`");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0029),
        "{errors:?}"
    );
}

/// `ArrayList` is walked by its slot cursor.
#[test]
fn test_for_of_array_list_is_accepted() {
    let src = "
        use std::collections::ArrayList;
        fn main() : i32 {
            var xs : ArrayList<i32> = new ArrayList<i32>();
            xs.add(1);
            xs.add(2);
            var total : i32 = 0;
            for x of xs { total = total + x; }
            return total;
        }";
    analyze_code(src).expect("an ArrayList declares the slot cursor");
}

/// `HashSet` and `HashMap` (over its keys) are walked the same way.
#[test]
fn test_for_of_hash_containers_are_accepted() {
    let src = "
        use std::collections::HashMap;
        use std::collections::HashSet;
        fn main() : i32 {
            var s : HashSet<i32> = new HashSet<i32>();
            s.add(1);
            var m : HashMap<i32, i32> = new HashMap<i32, i32>();
            m.put(2, 3);
            var total : i32 = 0;
            for x of s { total = total + x; }
            for k of m { total = total + k; }
            return total;
        }";
    analyze_code(src).expect("HashSet and HashMap declare the slot cursor");
}

/// A class that declares only half of a protocol iterates nothing: the guard
/// without the step (and the reverse) is refused with the diagnostic that names
/// the protocols.
#[test]
fn test_for_of_half_a_protocol_is_refused() {
    let src = "
        class Guard {
            constructor() { }
            pub fn hasNext(self) : bool { return false; }
        }
        fn main() : void {
            var g : Guard = new Guard();
            for x of g { }
        }";
    let errors = analyze_code(src).expect_err("`hasNext` alone is not an iterator");
    assert!(
        errors
            .iter()
            .any(|e| e.code == ErrorCode::E0517 && e.message.contains("iteration protocol")),
        "{errors:?}"
    );
}

fn assert_refused_as_not_iterable(src: &str, why: &str) {
    let errors = analyze_code(src).expect_err(why);
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0517),
        "{why}: {errors:?}"
    );
}

/// A method of the right name and the wrong shape is not a protocol method:
/// `next(self, k : i32)` cannot be called as `next()`, so recognising it would
/// hand the loop a call that fails with a diagnostic about a call nobody wrote.
#[test]
fn test_for_of_method_of_the_wrong_shape_is_not_a_protocol() {
    const BOOL_BODY: &str = "return false;";
    const INT_BODY: &str = "return 0;";
    for (guard, guard_body, step, step_body) in [
        (
            "hasNext(self) : bool",
            BOOL_BODY,
            "next(self, k : i32) : i32",
            INT_BODY,
        ),
        (
            "hasNext(self, k : i32) : bool",
            BOOL_BODY,
            "next(self) : i32",
            INT_BODY,
        ),
        (
            "hasNext(self) : i32",
            INT_BODY,
            "next(self) : i32",
            INT_BODY,
        ),
        ("hasNext(self) : bool", BOOL_BODY, "next(self) : void", ""),
    ] {
        let src = format!(
            "class Odd {{
                 constructor() {{ }}
                 pub fn {guard} {{ {guard_body} }}
                 pub fn {step} {{ {step_body} }}
             }}
             fn main() : void {{
                 var o : Odd = new Odd();
                 for x of o {{ }}
             }}"
        );
        assert_refused_as_not_iterable(&src, &format!("`{guard}` / `{step}`"));
    }
}

/// A `T | null` iterable is refused before recognition: the calls the loop
/// writes would be made on a receiver that may not be there.
#[test]
fn test_for_of_nullable_iterable_is_refused() {
    let src = format!(
        "{COUNTER}
         fn count(c : Counter | null) : i32 {{
             var n : i32 = 0;
             for x of c {{ n = n + 1; }}
             return n;
         }}"
    );
    assert_refused_as_not_iterable(&src, "a nullable iterator is not narrowed by the loop");
}

/// A trait-typed iterator dispatches through the contract, which cannot name
/// the element type.
#[test]
fn test_for_of_trait_typed_iterator_is_refused() {
    let src = "
        trait Source {
            fn hasNext(self) : bool;
            fn next(self) : i32;
        }
        fn drain(s : Source) : i32 {
            var n : i32 = 0;
            for x of s { n = n + x; }
            return n;
        }";
    assert_refused_as_not_iterable(src, "a trait-typed receiver is not recognised");
}

/// A `@vectorize` on a protocol loop is refused by name, not dropped.
#[test]
fn test_for_of_vectorize_on_a_protocol_loop_is_refused() {
    let src = format!(
        "{COUNTER}
         fn main() : i32 {{
             var c : Counter = new Counter(3);
             var total : i32 = 0;
             @vectorize
             for x of c {{ total = total + x; }}
             return total;
         }}"
    );
    let errors = analyze_code(&src).expect_err("no vector directive applies to a while");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0292),
        "{errors:?}"
    );
}

/// A bare `: Iterator` on a generic trait counts zero arguments where one is
/// declared.
#[test]
fn test_bare_clause_on_a_generic_trait_is_refused() {
    let src = "
        use std::collections::Iterator;
        class Counter : Iterator {
            pub fn hasNext(self) : bool { return false; }
            pub fn next(self) : i32 { return 0; }
        }";
    let errors = analyze_code(src).expect_err("`Iterator` declares one type parameter");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}

/// The slot protocol is written with its cursor: the loop declares the
/// compiler-named cursor and slot beside the author's bindings.
#[test]
fn test_for_of_slot_protocol_declares_its_cursor() {
    let src = "
        use std::collections::ArrayList;
        fn main() : i32 {
            let xs : ArrayList<i32> = new ArrayList<i32>();
            var total : i32 = 0;
            for x of xs { total = total + x; }
            return total;
        }";
    let hir = analyze_code_without_transforms(src, &[Transform::InlineTrivial])
        .expect("an ArrayList is iterable");
    let main = hir
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("the fixture declares main");
    for name in [naming::FOR_CURSOR_LOCAL, naming::FOR_SLOT_LOCAL] {
        assert!(
            main.locals.iter().any(|l| l.name == name),
            "`{name}` is declared: {:?}",
            main.locals.iter().map(|l| &l.name).collect::<Vec<_>>()
        );
    }
}

/// The array form and the protocol form accept the same shapes of iterable
/// where both can: a parameter and a local binding.
#[test]
fn test_for_of_array_and_protocol_accept_the_same_iterable_forms() {
    let src = format!(
        "{COUNTER}
         fn sumArray(xs : i32[]) : i32 {{
             var t : i32 = 0;
             for x of xs {{ t = t + x; }}
             return t;
         }}
         fn sumCounter(mut c : Counter) : i32 {{
             var t : i32 = 0;
             for x of c {{ t = t + x; }}
             return t;
         }}
         fn main() : i32 {{
             let local : i32[] = [1, 2];
             var c : Counter = new Counter(2);
             var t : i32 = 0;
             for x of local {{ t = t + x; }}
             for x of c {{ t = t + x; }}
             return t + sumArray(local) + sumCounter(mut c);
         }}"
    );
    analyze_code(&src).expect("a parameter and a local iterate in both forms");
}

/// A range held in a variable is walked by two loops, one per range operator,
/// each lowering the body: a mistake in the body is still reported once.
#[test]
fn test_for_of_held_range_reports_a_body_error_once() {
    let errors = analyze_code(
        "fn main() : i32 {
            let r = 0..3;
            for (i of r) {
                let s : string = i;
            }
            return 0;
        }",
    )
    .expect_err("a string slot refuses an i32");
    let mismatches = errors.iter().filter(|e| e.code == ErrorCode::E0001).count();
    assert_eq!(mismatches, 1, "{errors:?}");
}
