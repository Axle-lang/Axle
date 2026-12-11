//! Integration tests for the sema pipeline.
//!
//! Split by theme:
//! - [`core`] — happy paths + localized error paths across inference,
//!   type-checking, binary ops, scopes, calls, return types, control
//!   flow, mutability, declarations, globals, variadics, strings,
//!   arrays, nested declarations, imports, error messages.
//! - [`error_cases`] — "intentional error" programs where the assertion
//!   is `result.is_err()`. Reading this file tells you what sema
//!   actively rejects.
//! - [`invariants`] — structural invariants on the typed program
//!   (every lowered expression carries a resolved type, span collisions
//!   don't leak, …).

use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::visitor::{self, HirVisit};
use axle_hir::{ArrayElementCleanup, HirFunction, HirStmt, HirStmtKind};

use axle_lexer::tokenize;
use axle_parser::parse;

use crate::error::SemanticError;
use crate::{analyze_with_opts, AnalyzeOptions, EntryPoint, HirProgram, SemanticResult, Transform};

/// The one function the fixture declares under `name`, or a panic naming every
/// candidate.
///
/// A whole-program scan by name is ambiguous, and silently so: the analysed
/// program carries the stdlib's synthesised native stubs (bodiless,
/// `is_native`), and the first hit — taken by a `find` — is whichever was pushed
/// first, not the fixture's. `iter_user_functions` drops every native by
/// construction, and an ambiguous name is refused loudly rather than resolved to
/// one of its candidates.
pub(super) fn user_fn<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
    let candidates: Vec<&HirFunction> = program
        .iter_user_functions()
        .filter(|f| f.name == name)
        .collect();
    match candidates.as_slice() {
        [f] => f,
        [] => panic!("no user function named `{name}`"),
        many => panic!(
            "{} user functions named `{name}`: {:?}",
            many.len(),
            many.iter()
                .map(|f| (f.name.as_str(), f.span))
                .collect::<Vec<_>>()
        ),
    }
}

/// How many statements of the named function's body, at any depth, `counted`
/// accepts — the observation the release tests make, since a leak and a
/// double free are both silent in an exit code the corpus machines return.
pub(super) fn count_stmts(
    program: &HirProgram,
    function: &str,
    counted: fn(&HirStmtKind) -> bool,
) -> usize {
    struct Count {
        counted: fn(&HirStmtKind) -> bool,
        n: usize,
    }
    impl HirVisit for Count {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if (self.counted)(&stmt.kind) {
                self.n += 1;
            }
            visitor::walk_hir_stmt(self, stmt);
        }
    }
    let f = user_fn(program, function);
    let mut count = Count { counted, n: 0 };
    visitor::walk_hir_block(&mut count, &f.body);
    count.n
}

/// A class whose constructor calls a method of its own, which only writes the
/// receiver's fields: the call lends `self` and keeps no copy of it. The tests
/// that ask what the constructor retains and where its allocation lives append
/// their own entry code.
pub(super) const SELF_CALLING_TABLE: &str = "class Table {
    vals : i32[];
    constructor(n : i32) {
        self.vals = new i32[n as i64];
        for (i of 0..n) { self.fill(i); }
    }
    fn fill(mut self, i : i32) : void { self.vals[i as i64] = i; }
    pub fn at(self, i : i32) : i32 { return self.vals[i as i64]; }
}
";

/// The `FreeArray` releases of one function's body, split by whether they walk
/// the slots of the buffer they free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FreeArrays {
    /// Releases whose `element_cleanup` releases each slot first.
    pub walking: usize,
    /// Releases that free the buffer alone.
    pub bare: usize,
}

impl FreeArrays {
    /// The releases of the user function `name`.
    pub(super) fn of(program: &HirProgram, name: &str) -> Self {
        let bare = count_stmts(program, name, |kind| {
            matches!(
                kind,
                HirStmtKind::FreeArray {
                    element_cleanup: ArrayElementCleanup::None,
                    ..
                }
            )
        });
        let all = count_stmts(program, name, |kind| {
            matches!(kind, HirStmtKind::FreeArray { .. })
        });
        Self {
            walking: all - bare,
            bare,
        }
    }
}

/// Deserialise the embedded stdlib metadata once per test run so
/// `analyze_code` mirrors the real compilation pipeline (Console
/// auto-loaded, `[builtin_classes]` mapping live, …). Without
/// this, tests calling `Console::println(x)` etc. fail with
/// `Undefined variable: Console` because the prelude is empty.
///
/// The runtime modules go first — the merge the CLI performs — so the
/// throwable root (`Exception`, declared in `axle_runtime/axle/lang.axle`)
/// resolves when a fixture declares an `exception`.
fn stdlib_metadata() -> &'static StdlibMetadata {
    use std::sync::OnceLock;

    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
            .expect("test harness: stdlib_meta.bin failed to deserialise");
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
                let mut modules = runtime.modules;
                modules.extend(std::mem::take(&mut meta.modules));
                meta.modules = modules;
            }
        }
        meta
    })
}

pub(super) fn analyze_code(source: &str) -> SemanticResult<HirProgram> {
    let tokens = tokenize(source).map_err(|_| vec![])?;
    let program = parse(tokens).map_err(|_| vec![])?;
    // Most fixtures are fragments (a class, a non-`main` free fn,
    // a single statement) — enabling the no-main check here would
    // force every test to embed a stub `main`. The HIR-builder
    // tests cover that path explicitly.
    analyze_with_opts(
        &program,
        AnalyzeOptions::with_stdlib(stdlib_metadata()).with_entry_point(EntryPoint::Optional),
    )
}

/// Every stable diagnostic code `source` raises through the whole front end;
/// empty when it lowers clean.
pub(super) fn raised_codes(source: &str) -> Vec<&'static str> {
    match analyze_code(source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code.stable_id()).collect(),
    }
}

/// [`analyze_code`] with the named transforms left out, so the pass under test
/// sees the fixture as written — more durable than a fixture hand-picked to
/// slip past a transform whose reach may grow.
pub(super) fn analyze_code_without_transforms(
    source: &str,
    disabled: &[Transform],
) -> SemanticResult<HirProgram> {
    let tokens = tokenize(source).map_err(|_| vec![])?;
    let program = parse(tokens).map_err(|_| vec![])?;
    analyze_with_opts(
        &program,
        AnalyzeOptions::with_stdlib(stdlib_metadata())
            .with_entry_point(EntryPoint::Optional)
            .with_disabled_transforms(disabled),
    )
}

/// [`analyze_code`] with trivial-function inlining off — the LSP's preset.
///
/// A fixture whose call exists only to *have* a parameter loses it otherwise:
/// a callee small enough to inline is spliced into the caller and the call
/// node, with the argument the test came to read, is gone.
pub(super) fn analyze_code_uninlined(source: &str) -> HirProgram {
    let tokens = tokenize(source).expect("the fixture lexes");
    let program = parse(tokens).expect("the fixture parses");
    analyze_with_opts(&program, AnalyzeOptions::for_lsp(stdlib_metadata()))
        .expect("fixture must analyse")
}

/// [`analyze_code`] for a program that is expected **not** to compile: the
/// lowered HIR comes back beside the diagnostics, so a test can read what a
/// pass wrote into the program on the way to the error.
pub(super) fn analyze_code_recovering(source: &str) -> (HirProgram, Vec<SemanticError>) {
    let tokens = tokenize(source).expect("the fixture lexes");
    let program = parse(tokens).expect("the fixture parses");
    crate::analyze_recovering(
        &program,
        AnalyzeOptions::with_stdlib(stdlib_metadata()).with_entry_point(EntryPoint::Optional),
    )
}

/// Analyse `source` as a **stdlib module** — the other side of the seam
/// [`analyze_code`] compiles.
///
/// The two differ in what a stdlib source is allowed to *name* (a `__`
/// identifier, a prelude name, an exception class declared across the crate
/// boundary). The `!`/`?` error model is one contract, not two, and
/// `strict_errors::…_holds_in_a_stdlib_module_too` is what says so.
pub(super) fn analyze_stdlib_module(source: &str) -> SemanticResult<HirProgram> {
    let tokens = tokenize(source).map_err(|_| vec![])?;
    let program = parse(tokens).map_err(|_| vec![])?;
    analyze_with_opts(&program, AnalyzeOptions::for_stdlib_with(stdlib_metadata()))
}

mod accessor_coalesce;
mod arena_placement;
mod arena_spliced_children;
mod array_literal_element_width;
mod async_argument_release;
mod async_handle_move;
mod auto_vectorize_const_global_bound;
mod bound_locals;
mod bounded_divisor;
mod bounds_hoist_adversarial;
mod call_grants;
mod cast_range;
mod core;
mod departing_release;
mod drop_clears_the_field;
mod drop_places;
mod drop_refusals;
mod enum_payload_coercion;
mod enumerated_calls;
mod error_cases;
mod escape_stamp;
mod extern_layout;
mod field_inline;
mod for_of_iteration;
mod generic_application;
mod global_const_folding;
mod guard_narrowing;
mod hir_dump;
mod implicit_float_to_int;
mod int_literal_ranges;
mod invariants;
mod local_generation;
mod local_nullability;
mod loop_hoist_displaced;
mod loop_hoist_purity;
mod match_scrutinee_release;
mod method_return_summary;
mod nesting_limits;
mod never_returning_call;
mod nullable_owner_release;
mod nullable_return_lift;
mod object_sharing;
mod ownership_soundness_refusals;
mod ownership_verbs;
mod param_alias_release;
mod param_passing;
mod pipeline_gating;
mod reach;
mod reach_dependencies;
mod relational_array_param_len;
mod relational_class_invariant_stamp;
mod relational_constructor_solves;
mod relational_consume;
mod relational_interproc;
mod relational_invariant;
mod relational_unsat_state;
mod relational_whole_program;
mod relational_write_shape;
mod release_pairing;
mod release_shapes_soundness;
mod same_frame_try_release;
mod sealed_callees;
mod short_trip_loops;
mod site_constructor;
mod slot_widening;
mod stdlib_factory_release;
mod store_consume;
mod store_verdicts;
mod strict_errors;
mod string_concat_fresh;
mod super_call_self_attrs;
mod tail_release_order;
mod tier_decisions_arrays;
mod tier_decisions_objects;
mod tier_probe;
mod unsafe_block_scope;
mod value_gestures;
mod workspace;
mod workspace_traits;
