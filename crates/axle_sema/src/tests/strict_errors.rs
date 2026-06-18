//! Strict error-model checks: under the strict model (user code) EVERY
//! thrown / propagated throwable — checked *or* unchecked — must be
//! declared in the enclosing `!` error set or caught (E0005). There is
//! no unchecked exemption: `throw ArithmeticException(...)` obliges the
//! function to witness it. These fire under [`super::analyze_code_strict`]
//! (the fragment harness runs the user path, which is strict). The
//! surface syntax (`!`, `?`, `catch`) and runtime behaviour are
//! exercised by the `tests/samples/compile_pass/exceptions/` corpus.

use super::analyze_code_strict;

fn has_code(errors: &[crate::SemanticError], code: &str) -> bool {
    errors.iter().any(|e| e.code.stable_id() == code)
}

/// A thrown exception that is neither declared in `!` nor caught is
/// rejected — even an unchecked one (`ArithmeticException`). The
/// caller must witness every throw.
#[test]
fn test_throw_undeclared_uncaught_rejected_strict() {
    let src = "fn risky(n : i32) : i32 { throw ArithmeticException(\"x\"); }";
    let errors = analyze_code_strict(src).expect_err("an undeclared throw must be rejected");
    assert!(
        has_code(&errors, "E0005"),
        "expected E0005 for an unwitnessed throw, got: {errors:?}"
    );
}

/// Declaring the thrown exception in the `!` error set satisfies the
/// rule — unchecked exceptions are now declarable (no E0001 ban).
#[test]
fn test_throw_declared_in_error_set_accepted_strict() {
    let src = "fn risky(n : i32) : i32 ! ArithmeticException { throw ArithmeticException(\"x\"); }";
    let r = analyze_code_strict(src);
    assert!(
        r.is_ok(),
        "a declared throw must be accepted, got: {:?}",
        r.err()
    );
}

/// Catching the thrown exception locally also satisfies the rule
/// without any `!` declaration on the function.
#[test]
fn test_throw_caught_locally_accepted_strict() {
    let src = "\
fn risky(n : i32) : i32 {
    try {
        throw ArithmeticException(\"x\");
    } catch e : ArithmeticException {
        return 0;
    }
}";
    let r = analyze_code_strict(src);
    assert!(
        r.is_ok(),
        "a locally-caught throw must be accepted, got: {:?}",
        r.err()
    );
}

/// A user exception (checked family) is declarable in `!` and a
/// `?`-propagated call to a function declaring it is accepted.
#[test]
fn test_fallible_call_with_question_accepted_strict() {
    let src = "\
exception NetError extends IOException { constructor(m : string) { super(m); } }
fn inner() : i32 ! NetError { throw NetError(\"x\"); }
fn outer() : i32 ! NetError { return inner()?; }";
    assert!(
        analyze_code_strict(src).is_ok(),
        "a `?`-acknowledged, declared fallible call must be accepted"
    );
}

/// Propagating a callee's exception WITHOUT declaring it in the
/// caller's `!` set (nor catching) is rejected.
#[test]
fn test_propagated_call_undeclared_rejected_strict() {
    let src = "\
exception NetError extends IOException { constructor(m : string) { super(m); } }
fn inner() : i32 ! NetError { throw NetError(\"x\"); }
fn outer() : i32 { return inner(); }";
    let errors = analyze_code_strict(src).expect_err("undeclared propagation must be rejected");
    assert!(
        has_code(&errors, "E0005"),
        "expected E0005 for undeclared propagation, got: {errors:?}"
    );
}
