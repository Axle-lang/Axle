//! `CheckRegistry` — the ordered blocking-check sequence as data.
//!
//! The eleven blocking checks plus three interleaved mutating
//! transforms each become a [`HirCheck`] adapter; the order is a
//! declared `Vec`, and ordering invariants (refcount-balance after
//! ownership, drop-insertion before exception propagation,
//! return-widening after return-type) are encoded as `requires` edges
//! that a debug `assert_topological` verifies the declared order honours.
//!
//! The registry executes in **declared array order only** — `requires`
//! feeds the assert, never a re-sort: a topological re-order could pick
//! a different valid linearisation and perturb the (otherwise
//! identical) intermediate HIR the downstream checks observe.

use crate::{hir_checks as checks, hir_passes as transforms, SemanticError};
use axle_common::{timed, Profiler};
use axle_hir::HirProgram;

/// Stable identity of each blocking step, used for precondition edges.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(super) enum CheckId {
    Ownership,
    RefcountBalance,
    DropInsertion,
    ExceptionCheck,
    Flow,
    ReturnType,
    ReturnWidening,
    RangeCheck,
    DoubleAwait,
    AsyncCheck,
    CloseableCheck,
    AbstractMethods,
    InterfaceConformance,
    UnsupportedFeatures,
    MainPresent,
}

impl CheckId {
    /// Static label for the `--verbose` per-pass report.
    fn as_str(self) -> &'static str {
        match self {
            CheckId::Ownership => "ownership",
            CheckId::RefcountBalance => "refcount_balance",
            CheckId::DropInsertion => "drop_insertion",
            CheckId::ExceptionCheck => "exception_check",
            CheckId::Flow => "flow",
            CheckId::ReturnType => "return_type",
            CheckId::ReturnWidening => "return_widening",
            CheckId::RangeCheck => "range_check",
            CheckId::DoubleAwait => "double_await",
            CheckId::AsyncCheck => "async_check",
            CheckId::CloseableCheck => "closeable_check",
            CheckId::AbstractMethods => "abstract_methods",
            CheckId::InterfaceConformance => "interface_conformance",
            CheckId::UnsupportedFeatures => "unsupported_features",
            CheckId::MainPresent => "main_present",
        }
    }
}

/// Run-time flags that gate conditional steps.
pub(super) struct CheckFlags {
    pub(super) require_main: bool,
    pub(super) is_stdlib_module: bool,
}

/// A blocking step. The signature is wide enough to host both
/// read-only checks (which only push errors) and the interleaved
/// mutating transforms (which rewrite the program and ignore
/// `errors`, except `drop_insertion` which does both).
trait HirCheck {
    fn id(&self) -> CheckId;
    fn run(&self, program: &mut HirProgram, errors: &mut Vec<SemanticError>);
    /// Steps that must already have run. Used by `assert_topological`
    /// only — NOT to reorder execution.
    fn requires(&self) -> &'static [CheckId] {
        &[]
    }
    /// Conditional skip. Default always runs.
    fn should_run(&self, _flags: &CheckFlags) -> bool {
        true
    }
}

struct Ownership;
impl HirCheck for Ownership {
    fn id(&self) -> CheckId {
        CheckId::Ownership
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::ownership::check(p, e);
    }
}

struct RefcountBalance;
impl HirCheck for RefcountBalance {
    fn id(&self) -> CheckId {
        CheckId::RefcountBalance
    }
    fn run(&self, p: &mut HirProgram, _e: &mut Vec<SemanticError>) {
        transforms::refcount_balance::run(p);
    }
    fn requires(&self) -> &'static [CheckId] {
        &[CheckId::Ownership]
    }
}

struct DropInsertion;
impl HirCheck for DropInsertion {
    fn id(&self) -> CheckId {
        CheckId::DropInsertion
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        transforms::drop_insertion::run(p, e);
    }
    fn requires(&self) -> &'static [CheckId] {
        &[CheckId::RefcountBalance]
    }
}

struct ExceptionCheck;
impl HirCheck for ExceptionCheck {
    fn id(&self) -> CheckId {
        CheckId::ExceptionCheck
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::exception_check::check(p, e);
    }
}

struct Flow;
impl HirCheck for Flow {
    fn id(&self) -> CheckId {
        CheckId::Flow
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::flow::check(p, e);
    }
}

struct ReturnType;
impl HirCheck for ReturnType {
    fn id(&self) -> CheckId {
        CheckId::ReturnType
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::return_type::check(p, e);
    }
}

struct ReturnWidening;
impl HirCheck for ReturnWidening {
    fn id(&self) -> CheckId {
        CheckId::ReturnWidening
    }
    fn run(&self, p: &mut HirProgram, _e: &mut Vec<SemanticError>) {
        transforms::return_widening::run(p);
    }
    fn requires(&self) -> &'static [CheckId] {
        &[CheckId::ReturnType]
    }
}

struct RangeCheck;
impl HirCheck for RangeCheck {
    fn id(&self) -> CheckId {
        CheckId::RangeCheck
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::range_check::check(p, e);
    }
}

struct DoubleAwait;
impl HirCheck for DoubleAwait {
    fn id(&self) -> CheckId {
        CheckId::DoubleAwait
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::double_await::check(p, e);
    }
}

struct AsyncCheck;
impl HirCheck for AsyncCheck {
    fn id(&self) -> CheckId {
        CheckId::AsyncCheck
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::async_check::check(p, e);
    }
    fn requires(&self) -> &'static [CheckId] {
        // The one-shot analysis must see the same natural bodies; no
        // hard data dependency, but keeping it after DoubleAwait
        // groups the concurrency diagnostics deterministically.
        &[CheckId::DoubleAwait]
    }
}

struct CloseableCheck;
impl HirCheck for CloseableCheck {
    fn id(&self) -> CheckId {
        CheckId::CloseableCheck
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::closeable_check::check(p, e);
    }
}

struct AbstractMethods;
impl HirCheck for AbstractMethods {
    fn id(&self) -> CheckId {
        CheckId::AbstractMethods
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::abstract_methods::check(p, e);
    }
}

struct InterfaceConformance;
impl HirCheck for InterfaceConformance {
    fn id(&self) -> CheckId {
        CheckId::InterfaceConformance
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::interface_conformance::check(p, e);
    }
    fn requires(&self) -> &'static [CheckId] {
        // Runs after the abstract-contract pass: an abstract class is
        // exempt here (it builds no RTTI row), and the concrete-subclass
        // override obligation has already been diagnosed upstream.
        &[CheckId::AbstractMethods]
    }
}

struct UnsupportedFeatures;
impl HirCheck for UnsupportedFeatures {
    fn id(&self) -> CheckId {
        CheckId::UnsupportedFeatures
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::unsupported_features::check(p, e);
    }
}

struct MainPresent;
impl HirCheck for MainPresent {
    fn id(&self) -> CheckId {
        CheckId::MainPresent
    }
    fn run(&self, p: &mut HirProgram, e: &mut Vec<SemanticError>) {
        checks::main_present::check(p, e);
    }
    fn should_run(&self, flags: &CheckFlags) -> bool {
        // Off for stdlib modules (the user binary brings its own main)
        // and for LSP / partial-edit analysis (require_main is false).
        flags.require_main && !flags.is_stdlib_module
    }
}

/// The blocking sequence, in execution order. `⟂` marks an
/// interleaved mutating transform.
fn registry() -> Vec<Box<dyn HirCheck>> {
    vec![
        Box::new(Ownership),
        Box::new(RefcountBalance), // ⟂
        Box::new(DropInsertion),   // ⟂
        Box::new(ExceptionCheck),
        Box::new(Flow),
        Box::new(ReturnType),
        Box::new(ReturnWidening), // ⟂
        Box::new(RangeCheck),
        Box::new(DoubleAwait),
        Box::new(AsyncCheck),
        Box::new(CloseableCheck),
        Box::new(AbstractMethods),
        Box::new(InterfaceConformance),
        Box::new(UnsupportedFeatures),
        Box::new(MainPresent),
    ]
}

/// Execute the blocking sequence in declared order, skipping
/// conditional steps that opt out.
pub(super) fn run_blocking_checks(
    program: &mut HirProgram,
    errors: &mut Vec<SemanticError>,
    flags: &CheckFlags,
    prof: Option<&Profiler>,
) {
    let reg = registry();
    #[cfg(debug_assertions)]
    assert_topological(&reg);
    for check in &reg {
        if check.should_run(flags) {
            timed(prof, check.id().as_str(), 2, || check.run(program, errors));
        }
    }
}

/// Verify the declared array order is a valid topological order of the
/// `requires` edges: every precondition of a step has already appeared
/// before it. Catches an accidental reorder in tests rather than as a
/// silent miscompile in production.
#[cfg(debug_assertions)]
fn assert_topological(reg: &[Box<dyn HirCheck>]) {
    let mut seen: Vec<CheckId> = Vec::with_capacity(reg.len());
    for check in reg {
        for req in check.requires() {
            assert!(
                seen.contains(req),
                "check {:?} requires {:?}, which has not run yet",
                check.id(),
                req
            );
        }
        seen.push(check.id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declared `registry()` order is a valid topological order of
    /// every `requires` edge — `assert_topological` must accept it. This
    /// pins the order outside an end-to-end run so a reorder regression
    /// fails here (release builds skip the in-pipeline debug assert).
    #[cfg(debug_assertions)]
    #[test]
    fn test_registry_order_is_topological_ok() {
        assert_topological(&registry());
    }

    /// A reordered registry that places a step before its precondition
    /// must trip `assert_topological` — proving the guard actually
    /// catches an out-of-order sequence (`DropInsertion` requires
    /// `RefcountBalance`, here listed after it).
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "requires")]
    fn test_registry_order_out_of_order_panics() {
        let bad: Vec<Box<dyn HirCheck>> = vec![Box::new(DropInsertion), Box::new(RefcountBalance)];
        assert_topological(&bad);
    }

    /// `MainPresent::should_run` is the `require_main && !is_stdlib_module`
    /// AND — verify all four `(require_main, is_stdlib_module)` cells so a
    /// future inversion of either flag is caught (CONV-015).
    #[test]
    fn test_main_present_should_run_matrix() {
        let cases = [
            (true, false, true),   // user binary: run
            (true, true, false),   // stdlib module: skip (it brings no main)
            (false, false, false), // LSP / partial edit: skip
            (false, true, false),  // stdlib + no-main: skip
        ];
        for (require_main, is_stdlib_module, expected) in cases {
            let flags = CheckFlags {
                require_main,
                is_stdlib_module,
            };
            assert_eq!(
                MainPresent.should_run(&flags),
                expected,
                "MainPresent::should_run({require_main}, {is_stdlib_module}) must be {expected}"
            );
        }
    }

    /// Every non-conditional check defaults to running regardless of
    /// flags — the matrix only gates `MainPresent`.
    #[test]
    fn test_default_checks_always_run() {
        let flags = CheckFlags {
            require_main: false,
            is_stdlib_module: true,
        };
        assert!(Ownership.should_run(&flags));
        assert!(Flow.should_run(&flags));
        assert!(ReturnType.should_run(&flags));
    }
}
