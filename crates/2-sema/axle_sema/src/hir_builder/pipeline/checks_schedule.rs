//! The blocking-check schedule — the ordered check/transform sequence as data.
//!
//! Eleven blocking checks plus three interleaved mutating transforms,
//! run in declared order by [`axle_sema_kernel::pass::Schedule`]. The
//! *mechanism* (declared order, per-step timing, gating, order
//! validation) is the kernel; the *policy* (which steps, in which order,
//! their `requires` edges and the one conditional gate) is this table.
//!
//! Order is authored, never inferred: `requires`
//! (refcount-balance after ownership, drop-insertion before exception
//! propagation, return-widening after return-type) feeds
//! [`Schedule::try_new`](axle_sema_kernel::pass::Schedule::try_new) —
//! which rejects a violated order in every build profile — and never a
//! re-sort, so the intermediate HIR the downstream checks observe stays
//! byte-identical.

use crate::hir_shared::schedule_report::report_schedule_error;
use crate::{hir_checks as checks, hir_passes as transforms, SemanticError};
use axle_common::Profiler;
use axle_hir::HirProgram;
use axle_sema_kernel::pass::{always, no_hook, OrderError, PassEntry, Schedule};

/// Run-time flags that gate conditional steps.
pub(super) struct CheckFlags {
    pub(super) require_main: bool,
    pub(super) is_stdlib_module: bool,
}

type CheckEntry = PassEntry<HirProgram, Vec<SemanticError>, CheckFlags>;

/// A blocking step run unconditionally: a read-only check (pushes
/// `E0xxx`) or an interleaved mutating transform (rewrites the HIR). Its
/// `run` closure adapts either shape to the `(program, errors)` sink.
fn step(
    label: &'static str,
    requires: &'static [&'static str],
    run: fn(&mut HirProgram, &mut Vec<SemanticError>),
) -> CheckEntry {
    PassEntry {
        label,
        requires,
        gate: always,
        run,
        on_ran: no_hook,
    }
}

/// `main_present` runs only for a user binary: off for stdlib modules
/// (they bring no `main`) and for LSP / partial-edit analysis
/// (`require_main` is false).
fn gate_main_present(flags: &CheckFlags) -> bool {
    flags.require_main && !flags.is_stdlib_module
}

/// The blocking sequence, in execution order. The three steps flagged as
/// mutating transforms rewrite the HIR rather than only diagnosing.
///
/// # Errors
/// [`OrderError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
fn blocking_checks() -> Result<Schedule<HirProgram, Vec<SemanticError>, CheckFlags>, OrderError> {
    Schedule::try_new(vec![
        step("ownership", &[], |p, e| checks::ownership::check(p, e)),
        // Mutating transform: stamp the per-parameter `Shared<T>` refcount
        // calling convention (`Consumes` default / proven `Borrows`). After
        // ownership settled the moves it reads (own vs borrow, escape shapes)
        // and BEFORE refcount_balance, which reads the stamp to skip the
        // co-ownership inc of a `Borrows` slot.
        step("param_rc_convention", &["ownership"], |p, _e| {
            transforms::param_rc_convention::run(p)
        }),
        // Mutating transform: refcount balancing — after ownership settled the moves.
        step("refcount_balance", &["param_rc_convention"], |p, _e| {
            transforms::refcount_balance::run(p)
        }),
        // Mutating transform: reclaim the old value of an owned single-owner
        // slot before a reassignment overwrites it. After ownership (E0513
        // single-owner fill established) and refcount_balance (refcounted
        // slots left untouched); before drop_insertion, whose scope-exit /
        // destructor frees release the slot's FINAL value — the reclaim
        // releases each SUPERSEDED value, a disjoint set, so no allocation
        // is freed twice.
        step("field_reclaim", &["refcount_balance"], |p, _e| {
            transforms::field_reclaim::run(p)
        }),
        // Mutating transform: drop insertion — the one transform that also pushes errors.
        step("drop_insertion", &["field_reclaim"], |p, e| {
            transforms::drop_insertion::run(p, e)
        }),
        // `exception_check` must observe the cleanups drop insertion
        // synthesised: a generated dtor can throw, and its inserted
        // drop/cleanup edges must be present before exception
        // propagation is verified.
        step("exception_check", &["drop_insertion"], |p, e| {
            checks::exception_check::check(p, e)
        }),
        step("flow", &[], |p, e| checks::flow::check(p, e)),
        step("ctor_field_init", &[], |p, e| {
            checks::ctor_field_init::check(p, e)
        }),
        step("return_type", &[], |p, e| checks::return_type::check(p, e)),
        // Mutating transform: return widening — after the return types are checked.
        step("return_widening", &["return_type"], |p, _e| {
            transforms::return_widening::run(p)
        }),
        step("range_check", &[], |p, e| checks::range_check::check(p, e)),
        step("double_await", &[], |p, e| {
            checks::double_await::check(p, e)
        }),
        // Grouped after double_await for deterministic concurrency
        // diagnostics (no hard data dependency).
        step("async_check", &["double_await"], |p, e| {
            checks::async_check::check(p, e)
        }),
        step("closeable_check", &[], |p, e| {
            checks::closeable_check::check(p, e)
        }),
        // Capturing-closure concurrency gate (E0734). Runs after the
        // other concurrency checks; no hard data dependency.
        step("closure_capture", &[], |p, e| {
            checks::closure_capture::check(p, e)
        }),
        step("trait_conformance", &[], |p, e| {
            checks::trait_conformance::check(p, e)
        }),
        step("type_circuit", &[], |p, e| {
            checks::type_circuit::check(p, e)
        }),
        step("unsupported_features", &[], |p, e| {
            checks::unsupported_features::check(p, e)
        }),
        CheckEntry {
            label: "main_present",
            requires: &[],
            gate: gate_main_present,
            run: |p, e| checks::main_present::check(p, e),
            on_ran: no_hook,
        },
    ])
}

/// Execute the blocking sequence in declared order, skipping the
/// conditional `main_present` step when its gate opts out. A malformed
/// table (a `requires` violation) surfaces as an internal diagnostic in
/// `errors` instead of running out of order.
pub(super) fn run_blocking_checks(
    program: &mut HirProgram,
    errors: &mut Vec<SemanticError>,
    flags: &CheckFlags,
    prof: Option<&Profiler>,
) {
    match blocking_checks() {
        Ok(schedule) => schedule.run(program, errors, flags, prof),
        Err(e) => report_schedule_error(errors, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declared blocking order — pinned so a reorder or a dropped
    /// step reddens here rather than as a downstream miscompile.
    const EXPECTED_ORDER: &[&str] = &[
        "ownership",
        "param_rc_convention",
        "refcount_balance",
        "field_reclaim",
        "drop_insertion",
        "exception_check",
        "flow",
        "ctor_field_init",
        "return_type",
        "return_widening",
        "range_check",
        "double_await",
        "async_check",
        "closeable_check",
        "closure_capture",
        "trait_conformance",
        "type_circuit",
        "unsupported_features",
        "main_present",
    ];

    #[test]
    fn test_blocking_checks_order_matches_expected_chain() {
        let schedule =
            blocking_checks().expect("the authored blocking-check table is well-ordered");
        let labels: Vec<&str> = schedule.labels().collect();
        assert_eq!(labels, EXPECTED_ORDER);
    }

    #[test]
    fn test_blocking_checks_requires_are_satisfied_by_order() {
        assert!(blocking_checks().is_ok());
    }

    /// `gate_main_present` is the `require_main && !is_stdlib_module`
    /// AND — verify all four cells so a future inversion of either flag
    /// is caught (CONV-015).
    #[test]
    fn test_main_present_gate_matrix() {
        let cases = [
            (true, false, true),   // user binary: run
            (true, true, false),   // stdlib module: skip
            (false, false, false), // LSP / partial edit: skip
            (false, true, false),  // stdlib + no-main: skip
        ];
        for (require_main, is_stdlib_module, expected) in cases {
            let flags = CheckFlags {
                require_main,
                is_stdlib_module,
            };
            assert_eq!(
                gate_main_present(&flags),
                expected,
                "gate_main_present({require_main}, {is_stdlib_module}) must be {expected}"
            );
        }
    }
}
