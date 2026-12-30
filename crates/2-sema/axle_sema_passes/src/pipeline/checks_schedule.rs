//! The blocking-check table — the ordered check/transform sequence as data.
//!
//! The blocking checks and the mutating transforms interleaved with them, run in
//! declared order by [`axle_sema_kernel::pass::Pipeline`]. The *mechanism*
//! (declared order, per-step timing, gating, order validation) is the kernel;
//! the *policy* (which steps, in which order, their `requires` edges and their
//! conditional gates) is this table.
//!
//! A check row is built from [`VerifyPass`], whose body takes `&HirProgram`: a
//! check that tried to rewrite the program would not compile. A transform row
//! carries `&mut` and declares what it destroys: nothing, for every row here,
//! since none moves where a binding's storage lives after the drop plan is
//! drawn. A stamp row carries `&mut` and has nothing to destroy by construction.
//!
//! The table runs to its end even after a check has refused: one run reports
//! every check's findings, and the gate that stops the later mutating phases
//! sits after the table, in [`ProgramRun`](super::ProgramRun). A transform here therefore
//! tolerates a program a check already refused, and must not turn that into a
//! second diagnostic about the same fault.
//!
//! Order is authored, never inferred: `requires`
//! (refcount-balance after ownership, drop-insertion before exception
//! propagation, return-widening after return-type) feeds
//! [`Pipeline::try_new`](axle_sema_kernel::pass::Pipeline::try_new) —
//! which rejects a violated order in every build profile — and never a
//! re-sort, so the intermediate HIR the downstream checks observe stays
//! byte-identical.

use axle_common::Profiler;

use axle_hir::program::HirProgram;

use axle_sema_core::options::EntryPoint;
use axle_sema_kernel::error::KernelError;

use axle_sema_kernel::pass::{
    always, no_hook, Changed, FnPass, OrderSpec, PassTier, Pipeline, PipelineEntry, RewritePass,
    ScheduledPass, StampPass, VerifyPass,
};

use crate::pass::facts::{self, FactSet, SemaFact};
use crate::pass::report::report_schedule_error;
use crate::{
    hir_analyses as analyses, hir_checks as checks, hir_passes as transforms, SemanticError,
};

/// Run-time flags that gate conditional steps.
pub(super) struct CheckFlags {
    pub(super) entry_point: EntryPoint,
    pub(super) is_stdlib_module: bool,
}

type CheckEntry = PipelineEntry<HirProgram, Vec<SemanticError>, CheckFlags, FactSet>;

/// A read-only check row: it reads the program and pushes `E0xxx`.
///
/// The body's `&HirProgram` is the whole guarantee — a check cannot reach a
/// `&mut`, so "this row diagnoses and does not rewrite" is enforced by the
/// signature rather than reviewed.
fn check(
    label: &'static str,
    requires: &'static [&'static str],
    run: fn(&HirProgram, &mut Vec<SemanticError>),
) -> CheckEntry {
    row(
        label,
        PassTier::Verify,
        requires,
        Box::new(VerifyPass::new(run)),
    )
}

/// A mutating-transform row interleaved among the checks: it rewrites the HIR
/// and reports nothing.
fn transform(
    label: &'static str,
    requires: &'static [&'static str],
    run: fn(&mut HirProgram),
) -> CheckEntry {
    row(
        label,
        PassTier::Lower,
        requires,
        Box::new(RewritePass::new(run, FactSet::NONE)),
    )
}

/// A row that derives a fact onto the program among the checks: it only adds
/// an answer, so it has nothing to destroy.
fn stamp(
    label: &'static str,
    requires: &'static [&'static str],
    run: fn(&mut HirProgram),
) -> CheckEntry {
    row(
        label,
        PassTier::Lower,
        requires,
        Box::new(StampPass::new(run)),
    )
}

/// The shared row skeleton: unconditional gate, no re-exported labels, no
/// negative edge, no post-run hook.
fn row(
    label: &'static str,
    tier: PassTier,
    requires: &'static [&'static str],
    pass: Box<dyn ScheduledPass<HirProgram, Vec<SemanticError>, FactSet>>,
) -> CheckEntry {
    PipelineEntry {
        label,
        tier,
        requires,
        provides: &[],
        forbids: &[],
        gate: always,
        pass,
        on_ran: no_hook,
    }
}

/// `main_present` runs only for a user binary: off for stdlib modules
/// (they bring no `main`) and for LSP / partial-edit analysis
/// (the entry point is optional).
fn gate_main_present(flags: &CheckFlags) -> bool {
    flags.entry_point.is_required() && !flags.is_stdlib_module
}

/// The blocking sequence, in execution order. The rows built by `transform`
/// rewrite the HIR rather than only diagnosing.
fn blocking_checks(
) -> Result<Pipeline<HirProgram, Vec<SemanticError>, CheckFlags, FactSet>, KernelError> {
    let rows: Vec<CheckEntry> = vec![
        // The window proof: withdraws each store check of a bounded slot the
        // interval interpreter shows to hold. `Lower`, not optional: it reads no
        // optional pass's output, so a program is accepted or refused alike at
        // every optimisation level and in the editor. First, ahead of every
        // transform that could copy or move a checked store.
        transform("window_proof", &[], analyses::range::prove_windows),
        // What the proof left is a store no guard justifies — E0820. A verifier
        // after a `Lower` row, as the tier rules ask.
        check(
            "window_contract",
            &["window_proof"],
            checks::window_contract::check,
        ),
        // Mutating transform: state which `match` payload binders take the
        // scrutinee's union field. Before `ownership`, whose refusal admits
        // exactly the binders this stamp covers.
        transform(
            "payload_binder_move",
            &[],
            transforms::payload_binder_move::run,
        ),
        check("ownership", &[], checks::ownership::check),
        // E0010 judges the reads and the stores the program wrote, so it runs ahead of
        // every transform below: a count given back at a store reads the old value, and
        // `drop_insertion` starts a name declared without a value at null.
        check("flow", &[], checks::flow::check),
        // Names an owned rvalue argument, so release machinery that recognises
        // sole ownership only in initialiser position can reach it. After
        // `ownership`, whose move discipline the binding is read under; before
        // `drop_insertion`, whose vocabulary it widens.
        transform(
            "own_arg_temps",
            &["ownership"],
            transforms::own_arg_temps::run,
        ),
        // Moves a `Shared<T>` parameter the body stores into onto a binding of
        // its own, so its stores balance as a local's. After `ownership`, which
        // judges the body as written; before `param_rc_convention`, which must
        // read the binding's copy as a capture — a `Borrows` parameter sources
        // no count operation — and before `local_nullability`, which stamps it.
        transform(
            "rebound_shared_params",
            &["ownership"],
            transforms::rebound_shared_params::run,
        ),
        // Mutating transform: stamp the per-parameter `Shared<T>` refcount
        // calling convention (`Consumes` default / proven `Borrows`). After
        // `ownership` settled the moves it reads, and before `refcount_balance`,
        // which reads the stamp to skip the co-ownership inc of a `Borrows`
        // slot.
        transform(
            "param_rc_convention",
            &["ownership", "rebound_shared_params"],
            transforms::param_rc_convention::run,
        ),
        // Mutating transform: local nullability — before refcount_balance and
        // drop_insertion, whose refcount nodes read it for their null guard.
        transform(
            "local_nullability",
            &["ownership"],
            transforms::local_nullability::run,
        ),
        // Mutating transform: refcount balancing — after ownership settled the moves.
        transform(
            "refcount_balance",
            &["param_rc_convention", "local_nullability"],
            transforms::refcount_balance::run,
        ),
        // One dispatcher per `(trait, method)` replaces the per-site
        // dispatch switch: after the ownership transforms settled which values a call
        // takes, before `drop_insertion` reads the bodies and before the
        // analyses (which run after this phase) see the call graph. The stdlib
        // build is skipped — its exported generic bodies are re-instantiated in
        // a user program where the dispatcher table does not exist.
        CheckEntry {
            gate: |flags, _| !flags.is_stdlib_module,
            ..transform(
                "shared_trait_call",
                &["refcount_balance"],
                transforms::dispatch::shared_trait_call::run,
            )
        },
        // Mutating transform: drop insertion — the one transform that also
        // pushes errors, which is why it is the one row spelled out rather than
        // built by a helper: its body reaches the sink.
        CheckEntry {
            // The drop plan is available from here on. Published by the row
            // rather than by a statement after the call, so it cannot be the
            // publication somebody forgets — and cleared by any later row that
            // moves a binding's storage, which makes the bit a fact rather
            // than a "did it run" marker.
            on_ran: |p: &mut HirProgram| facts::publish(p, SemaFact::DropPlan),
            ..row(
                transforms::drop_insertion::PASS_NAME,
                PassTier::Lower,
                &["refcount_balance"],
                Box::new(FnPass::new(
                    |p: &mut HirProgram, e: &mut Vec<SemanticError>| {
                        transforms::drop_insertion::run(p, e);
                        Changed::Yes
                    },
                    // It *produces* the plan; a producer destroys nothing by
                    // producing.
                    FactSet::NONE,
                )),
            )
        },
        // One release function per trait replaces the per-site `Trait`
        // switch: after `drop_insertion` placed the statements, before anything
        // reads the body. The stdlib build is skipped — its exported
        // declarations cannot name a dispatcher body the user program lacks.
        CheckEntry {
            gate: |flags, _| !flags.is_stdlib_module,
            ..transform(
                "shared_trait_destroy",
                &["drop_insertion"],
                transforms::dispatch::shared_trait_destroy::run,
            )
        },
        // `exception_check` must observe the cleanups drop insertion
        // synthesised: a generated dtor can throw, and its inserted
        // drop/cleanup edges must be present before exception
        // propagation is verified.
        check(
            "exception_check",
            &["drop_insertion"],
            checks::exception_check::check,
        ),
        check("ctor_field_init", &[], checks::ctor_field_init::check),
        check("return_type", &[], checks::return_type::check),
        // Mutating transform: return widening — after the return types are checked.
        transform(
            "return_widening",
            &["return_type"],
            transforms::return_widening::run,
        ),
        check("range_check", &[], checks::range_check::check),
        check("double_await", &[], checks::double_await::check),
        // E0769 reads the handover stamps the escape pass wrote; it runs after
        // `drop_insertion` (whose synthesized releases it follows) and
        // after double_await for a deterministic diagnostic order.
        check(
            "launch_check",
            &["double_await", "drop_insertion"],
            checks::launch_check::check,
        ),
        // The walk reads the `defer` / `try (…)` closes `drop_insertion` spliced
        // into every exit; before it, those exits would read as leaks.
        check(
            "closeable_check",
            &["drop_insertion"],
            checks::closeable_check::check,
        ),
        // Capturing-closure concurrency gate (E0734). Runs after the
        // other concurrency checks; no hard data dependency.
        check("closure_capture", &[], checks::closure_capture::check),
        // The clause arity is its own row: `trait_conformance` reads the same
        // edges to know which signatures it may not judge, and neither owns the
        // other's diagnostic.
        check("trait_edge_arity", &[], checks::edge_arity::check),
        check("trait_conformance", &[], checks::trait_conformance::check),
        check(
            "trait_qualified_members",
            &[],
            checks::trait_qualified_members::check,
        ),
        check(
            "trait_redeclared_methods",
            &[],
            checks::trait_redeclared_methods::check,
        ),
        check("impl_target_shape", &[], checks::impl_target_shape::check),
        check(
            "impl_unsupported_call",
            &[],
            checks::impl_unsupported_call::check,
        ),
        check("type_circuit", &[], checks::type_circuit::check),
        check("enum_payload", &[], checks::enum_payload::check),
        check("nullable_repr", &[], checks::nullable_repr::check),
        // Whether a `User(id)` is a value type is read off its definition, and
        // while a body lowers a type declared later is still a placeholder.
        check("shared_value_type", &[], checks::shared_value_type::check),
        // Both of its refusals need the finished type table — a field may name
        // a record declared later, and "is this class inherited from" is
        // answered by every *other* declaration — so neither can be a rule at
        // the marked declaration itself.
        check("extern_layout", &[], checks::extern_layout::check),
        // A binding reads its bound symbol (`link_symbol`), stamped at
        // lowering; the catalogue row it is held to is static.
        check("catalogued_import", &[], checks::catalogued_import::check),
        // A foreign caller is not held to a window, so none may cross the C ABI.
        check("bounded_foreign", &[], checks::bounded_foreign::check),
        check(
            "unsupported_features",
            &[],
            checks::unsupported_features::check,
        ),
        // Needs the finished type table for the same reason `extern_layout`
        // does: whether a `User(id)` operand is a `struct` is read off another
        // type's *definition*, and during lowering a type declared later is
        // still a placeholder that answers "struct" for every kind.
        check("aggregate_equality", &[], checks::aggregate_equality::check),
        check(
            "carried_element_ops",
            &[],
            checks::carried_element_ops::check,
        ),
        // A **check** rather than a rule at the call, for the reason the whole
        // phase exists: refusing during lowering aborts before these run, and a
        // `for … of` over an integer — whose untyped binding is what reaches a
        // `println` — would report the print instead of the loop head.
        check("print_args", &[], checks::print_args::check),
        check("allocation_count", &[], checks::allocation_count::check),
        CheckEntry {
            gate: |flags, _| gate_main_present(flags),
            ..check("main_present", &[], checks::main_present::check)
        },
        // Which locals own a native `string`. Last, and on a program a check
        // refused as well, since it rewrites nothing: the coroutine rewrite
        // behind the driver's gate erases the `let x = <native call>` shape
        // this matches, and reads the stamp to free those strings on
        // completion and cancel.
        stamp(
            "ffi_string_ownership",
            &[],
            analyses::ffi_string_ownership::compute,
        ),
    ];
    Pipeline::try_new(rows, Box::new(facts::apply))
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
        Ok(mut table) => {
            table.run(program, errors, flags, prof);
        }
        Err(e) => report_schedule_error(errors, &e),
    }
}

/// The order-relevant face of every blocking-check row, for the whole-pipeline
/// order check in [`super`].
///
/// # Errors
/// Whatever [`blocking_checks`] refuses.
pub(super) fn order_specs() -> Result<Vec<OrderSpec>, KernelError> {
    Ok(blocking_checks()?.order_specs().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declared blocking order — pinned so a reorder or a dropped
    /// step reddens here rather than as a downstream miscompile.
    const EXPECTED_ORDER: &[&str] = &[
        "window_proof",
        "window_contract",
        "payload_binder_move",
        "ownership",
        "flow",
        "own_arg_temps",
        "rebound_shared_params",
        "param_rc_convention",
        "local_nullability",
        "refcount_balance",
        "shared_trait_call",
        "drop_insertion",
        "shared_trait_destroy",
        "exception_check",
        "ctor_field_init",
        "return_type",
        "return_widening",
        "range_check",
        "double_await",
        "launch_check",
        "closeable_check",
        "closure_capture",
        "trait_edge_arity",
        "trait_conformance",
        "trait_qualified_members",
        "trait_redeclared_methods",
        "impl_target_shape",
        "impl_unsupported_call",
        "type_circuit",
        "enum_payload",
        "nullable_repr",
        "shared_value_type",
        "extern_layout",
        "catalogued_import",
        "bounded_foreign",
        "unsupported_features",
        "aggregate_equality",
        "carried_element_ops",
        "print_args",
        "allocation_count",
        "main_present",
        "ffi_string_ownership",
    ];

    #[test]
    fn test_blocking_checks_order_matches_expected_chain() {
        let table = blocking_checks().expect("the authored blocking-check table is well-ordered");
        let labels: Vec<&str> = table.labels().collect();
        assert_eq!(labels, EXPECTED_ORDER);
    }

    #[test]
    fn test_blocking_checks_requires_are_satisfied_by_order() {
        assert!(blocking_checks().is_ok());
    }

    /// `gate_main_present` is the `entry_point required && !is_stdlib_module`
    /// AND — verify all four cells so an inversion of either flag is caught.
    #[test]
    fn test_main_present_gate_matrix() {
        let cases = [
            (EntryPoint::Required, false, true),  // user binary: run
            (EntryPoint::Required, true, false),  // stdlib module: skip
            (EntryPoint::Optional, false, false), // LSP / partial edit: skip
            (EntryPoint::Optional, true, false),  // stdlib + no-main: skip
        ];
        for (entry_point, is_stdlib_module, expected) in cases {
            let flags = CheckFlags {
                entry_point,
                is_stdlib_module,
            };
            assert_eq!(
                gate_main_present(&flags),
                expected,
                "gate_main_present({entry_point:?}, {is_stdlib_module}) must be {expected}"
            );
        }
    }
}
