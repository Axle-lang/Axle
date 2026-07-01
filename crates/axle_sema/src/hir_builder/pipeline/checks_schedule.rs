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
//! [`Schedule::validate_order`](axle_sema_kernel::pass::Schedule::validate_order)
//! — a debug tripwire — and never a re-sort, so the intermediate HIR the
//! downstream checks observe stays byte-identical.

use crate::{hir_checks as checks, hir_passes as transforms, SemanticError};
use axle_common::Profiler;
use axle_hir::HirProgram;
use axle_sema_kernel::pass::{always, no_hook, PassEntry, Schedule};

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
fn blocking_checks() -> Schedule<HirProgram, Vec<SemanticError>, CheckFlags> {
    Schedule::new(vec![
        step("ownership", &[], |p, e| checks::ownership::check(p, e)),
        // Mutating transform: refcount balancing — after ownership settled the moves.
        step("refcount_balance", &["ownership"], |p, _e| {
            transforms::refcount_balance::run(p)
        }),
        // Mutating transform: drop insertion — the one transform that also pushes errors.
        step("drop_insertion", &["refcount_balance"], |p, e| {
            transforms::drop_insertion::run(p, e)
        }),
        step("exception_check", &[], |p, e| {
            checks::exception_check::check(p, e)
        }),
        step("flow", &[], |p, e| checks::flow::check(p, e)),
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
        step("trait_conformance", &[], |p, e| {
            checks::trait_conformance::check(p, e)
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
/// conditional `main_present` step when its gate opts out.
pub(super) fn run_blocking_checks(
    program: &mut HirProgram,
    errors: &mut Vec<SemanticError>,
    flags: &CheckFlags,
    prof: Option<&Profiler>,
) {
    blocking_checks().run(program, errors, flags, prof);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declared blocking order — pinned so a reorder or a dropped
    /// step reddens here rather than as a downstream miscompile.
    const EXPECTED_ORDER: &[&str] = &[
        "ownership",
        "refcount_balance",
        "drop_insertion",
        "exception_check",
        "flow",
        "return_type",
        "return_widening",
        "range_check",
        "double_await",
        "async_check",
        "closeable_check",
        "trait_conformance",
        "unsupported_features",
        "main_present",
    ];

    #[test]
    fn test_blocking_checks_order_matches_expected_chain() {
        let labels: Vec<&str> = blocking_checks().labels().collect();
        assert_eq!(labels, EXPECTED_ORDER);
    }

    #[test]
    fn test_blocking_checks_requires_are_satisfied_by_order() {
        assert!(blocking_checks().validate_order().is_ok());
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
