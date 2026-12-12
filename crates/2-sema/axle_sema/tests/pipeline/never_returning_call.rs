//! A call to a runtime entry point that never returns ends the path it is
//! written on, read off programs the real front end produced.
//!
//! The stamp is written while the call is lowered, so the guard-clause
//! narrowing of the `if` that follows sees it; the cases below are the ones a
//! hand-built node cannot show: the callee's identity comes from the catalogue
//! row of the function the name resolved to, not from how the call reads.

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::{analyze_code, user_fn};
use crate::error::ErrorCode;

const BOX: &str = "class Box {\n\
                       pub value : i32;\n\
                       constructor(value : i32) { self.value = value; }\n\
                   }\n";

/// How many calls in `function` are stamped as never returning.
fn never_returning_calls(program: &HirProgram, function: &str) -> usize {
    struct Count {
        calls: usize,
    }
    impl HirVisit for Count {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(call) = &e.kind {
                if call.effect.never_returns() {
                    self.calls += 1;
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut count = Count { calls: 0 };
    count.visit_block(&user_fn(program, function).body);
    count.calls
}

/// The call that ends the guard clause, and the `use` lines its source needs.
struct GuardEnd<'a> {
    call: &'a str,
    imports: &'a str,
}

impl GuardEnd<'_> {
    /// A function whose guard clause ends in this call, then reads the nullable.
    fn source(&self) -> String {
        let GuardEnd { call, imports } = self;
        format!(
            "{imports}{BOX}\
             fn unwrap(x : Box | null) : i32 {{\n\
                 if (x == null) {{ {call}; }}\n\
                 return x.value;\n\
             }}\n"
        )
    }
}

/// **`panicMsg` ends the guard clause**: the read after it is on a proven
/// non-null receiver, and the call carries the stamp.
#[test]
fn test_make_call_guard_ending_in_panic_msg_narrows_nullable() {
    let source = GuardEnd {
        call: "panicMsg(\"null\")",
        imports: "use std::ffi::panic::panicMsg;\n",
    }
    .source();
    let program = analyze_code(&source).expect("the read after the guard clause is proven");
    assert_eq!(never_returning_calls(&program, "unwrap"), 1);
}

/// **`exit` ends the guard clause** likewise.
#[test]
fn test_make_call_guard_ending_in_exit_narrows_nullable() {
    let source = GuardEnd {
        call: "exit(2)",
        imports: "",
    }
    .source();
    let program = analyze_code(&source).expect("the read after the guard clause is proven");
    assert_eq!(never_returning_calls(&program, "unwrap"), 1);
}

/// **A function with a body is never stamped**: `halt` returns control, so the
/// call is not marked and the read after the guard clause stays unproven. A user
/// cannot spell the runtime's own names (`exit` is a prelude name and a second
/// declaration is refused), so the over-reach this guards is a body-bearing
/// function standing where a native binding would.
#[test]
fn test_make_call_user_fn_with_a_body_is_not_stamped() {
    let source = format!(
        "fn halt(code : i32) : void {{}}\n{}",
        GuardEnd {
            call: "halt(2)",
            imports: "",
        }
        .source()
    );
    let errors = analyze_code(&source).expect_err("the guard clause leaves the nullable unproven");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}

/// **A native binding declared below its caller is stamped too**: the stamp is
/// read off the slot pass 1 reserved, not off a body lowered later, so moving
/// the declaration does not change what the guard clause proves.
#[test]
fn test_make_call_native_binding_declared_after_its_caller_is_stamped() {
    let source = format!(
        "{BOX}\
         fn unwrap(x : Box | null) : i32 {{\n\
             if (x == null) {{ die(2); }}\n\
             return x.value;\n\
         }}\n\
         @link(symbol = \"__axle_exit\")\n\
         extern \"C\" fn die(code : i32) : void;\n"
    );
    let program = analyze_code(&source).expect("the read after the guard clause is proven");
    assert_eq!(never_returning_calls(&program, "unwrap"), 1);
}

/// **A diverging first arm does not type the match**: the arm after it does, and
/// a third arm of another type is still compared against that one.
#[test]
fn test_make_call_match_with_a_diverging_first_arm_is_typed_by_the_next_arm() {
    let source = "fn pick(n : i32) : string {\n\
                      return match n {\n\
                          0 => exit(2),\n\
                          1 => \"one\",\n\
                          _ => \"many\",\n\
                      };\n\
                  }\n";
    let program = analyze_code(source).expect("the diverging arm contributes no type");
    assert_eq!(never_returning_calls(&program, "pick"), 1);

    let mismatched = "fn pick(n : i32) : string {\n\
                          return match n {\n\
                              0 => exit(2),\n\
                              1 => \"one\",\n\
                              _ => 3,\n\
                          };\n\
                      }\n";
    let errors = analyze_code(mismatched).expect_err("the third arm disagrees with the second");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}

/// **A wrapper is not inferred**: its body is unknown while its callers are
/// lowered, so ending a guard clause in `die` narrows nothing.
#[test]
fn test_make_call_wrapper_of_panic_msg_is_not_stamped() {
    let source = format!(
        "use std::ffi::panic::panicMsg;\n\
         fn die(message : string) : void {{ panicMsg(message); }}\n{}",
        GuardEnd {
            call: "die(\"null\")",
            imports: "",
        }
        .source()
    );
    let errors = analyze_code(&source).expect_err("a wrapper does not end the path");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}

/// **A null test repeated after the guard is refused**, exactly as after a
/// `return` guard: the guard already proved the nullable non-null, so the
/// second comparison is between a `Box` and `null`.
#[test]
fn test_make_call_null_test_after_exit_guard_is_rejected() {
    let source = format!(
        "{BOX}\
         fn unwrap(x : Box | null) : i32 {{\n\
             if (x == null) {{ exit(2); }}\n\
             if (x == null) {{ exit(3); }}\n\
             return x.value;\n\
         }}\n"
    );
    let errors = analyze_code(&source).expect_err("the repeated null test is redundant");
    assert!(
        errors.iter().any(|e| e.code == ErrorCode::E0001),
        "{errors:?}"
    );
}
