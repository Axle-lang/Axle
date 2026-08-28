//! Strict error-model checks: under the strict model (user code) EVERY
//! thrown / propagated throwable — checked *or* unchecked — must be
//! declared in the enclosing `!` error set or caught (E0005). There is
//! no unchecked exemption: `throw ArithmeticException(...)` obliges the
//! function to witness it. These fire under [`super::analyze_code`]
//! (the fragment harness runs the user path, which is strict). The
//! surface syntax (`!`, `?`, `catch`) and runtime behaviour are
//! exercised by the `tests/samples/compile_pass/exceptions/` corpus.

use super::analyze_code;

fn has_code(errors: &[crate::SemanticError], code: &str) -> bool {
    errors.iter().any(|e| e.code.stable_id() == code)
}

/// A thrown exception that is neither declared in `!` nor caught is
/// rejected — even an unchecked one (`ArithmeticException`). The
/// caller must witness every throw.
#[test]
fn test_throw_undeclared_uncaught_rejected_strict() {
    let src = "fn risky(n : i32) : i32 { throw ArithmeticException(\"x\"); }";
    let errors = analyze_code(src).expect_err("an undeclared throw must be rejected");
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
    let r = analyze_code(src);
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
    let r = analyze_code(src);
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
exception NetError : IOException { constructor(m : string) { super(m); } }
fn inner() : i32 ! NetError { throw NetError(\"x\"); }
fn outer() : i32 ! NetError { return inner()?; }";
    assert!(
        analyze_code(src).is_ok(),
        "a `?`-acknowledged, declared fallible call must be accepted"
    );
}

/// Propagating a callee's exception WITHOUT declaring it in the
/// caller's `!` set (nor catching) is rejected.
#[test]
fn test_propagated_call_undeclared_rejected_strict() {
    let src = "\
exception NetError : IOException { constructor(m : string) { super(m); } }
fn inner() : i32 ! NetError { throw NetError(\"x\"); }
fn outer() : i32 { return inner(); }";
    let errors = analyze_code(src).expect_err("undeclared propagation must be rejected");
    assert!(
        has_code(&errors, "E0005"),
        "expected E0005 for undeclared propagation, got: {errors:?}"
    );
}

/// The same source, on both sides of the stdlib seam.
///
/// The error model used to be the stdlib's alone to relax: an unchecked
/// exception could be raised by a stdlib function that declared nothing, while
/// the identical call in user code was E0005. The asymmetry ran the wrong way
/// — the code with the least licence to let an undeclared exception escape is
/// the code every user program calls — and what it hid did not surface at the
/// stdlib build but at run time, in the caller, as an exception no `catch` was
/// written for.
///
/// The pair is the assertion: rejecting it in user mode alone would still pass
/// if the stdlib went lenient again, and asserting only the stdlib half would
/// not say the two agree.
#[test]
fn test_undeclared_unchecked_throw_is_rejected_on_both_sides_of_the_stdlib_seam() {
    let src = "fn risky(n : i32) : i32 { throw ArithmeticException(\"x\"); }";

    let user = analyze_code(src).expect_err("user mode must reject an undeclared throw");
    assert!(
        has_code(&user, "E0005"),
        "expected E0005 in user mode, got: {user:?}"
    );

    let stdlib =
        super::analyze_stdlib_module(src).expect_err("stdlib mode must reject it identically");
    assert!(
        has_code(&stdlib, "E0005"),
        "expected E0005 in stdlib mode, got: {stdlib:?}"
    );
}

/// And the propagation half, which is the shape the ledger entry was written
/// from: a stdlib function calling a sibling that raises, declaring nothing.
#[test]
fn test_undeclared_propagation_is_rejected_in_a_stdlib_module_too() {
    let src = "\
fn inner() : i32 { throw ArithmeticException(\"x\"); }
fn outer() : i32 { return inner(); }";
    let errors = super::analyze_stdlib_module(src)
        .expect_err("a stdlib module must witness what it propagates");
    assert!(
        has_code(&errors, "E0005"),
        "expected E0005 for undeclared propagation in a stdlib module, got: {errors:?}"
    );
}

/// An exception name a stdlib module cannot resolve is an error, not a
/// silence.
///
/// The name used to degrade to `Unit` whenever the source was stdlib-mode.
/// A `Unit` in an `!` set carries no class id, so `exception_check` had
/// nothing to compare and skipped it — the contract was written, accepted,
/// and enforced against nothing. The degradation survives only where the
/// declaration provably cannot be found: the runtime's own `.axle` sources,
/// compiled before the stdlib that declares `IOException` exists. This
/// harness passes real metadata, so it is on the rejecting side.
#[test]
fn test_unresolvable_exception_in_a_stdlib_module_is_reported() {
    let src = "fn f() : i32 ! NoSuchException { return 0; }";
    let errors = super::analyze_stdlib_module(src)
        .expect_err("an unresolvable throwable name must be reported");
    assert!(
        has_code(&errors, "E0014"),
        "expected E0014 for an unresolvable throwable name, got: {errors:?}"
    );
}

/// And the name that *is* resolvable still resolves — the rejection above is
/// not the whole list going dark.
#[test]
fn test_a_declared_stdlib_exception_still_resolves_in_a_stdlib_module() {
    let src = "fn f() : i32 ! IOException { throw IOException(\"x\"); }";
    assert!(
        super::analyze_stdlib_module(src).is_ok(),
        "a stdlib module must still name a real stdlib exception"
    );
}
