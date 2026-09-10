//! Stable-side (no-nightly) mirror of the fuzz HIR structural oracle
//! (`crates/axle_fuzz/fuzz_targets/invariants.rs`).
//!
//! The libFuzzer `fuzz_sema` target only runs under the nightly
//! `crates/axle_fuzz` workspace, so its two post-sema invariants —
//!
//! - **I-SEMA-3** — no `HirType::Error` survives on a signature, local,
//!   or expression node once analysis reports zero errors, in a body codegen
//!   emits. A generic class template's body is skipped at pass 3
//!   (`HirFunction::is_template_body`), and `match type` deliberately parks an
//!   `Error` placeholder on an `unsupported "msg"` arm there — selecting that
//!   arm *is* the diagnostic, and the placeholder is what makes an unfolded
//!   selection loud instead of emittable. Ids are checked in those bodies all
//!   the same: an id is program-global, so an identity-keyed analysis that
//!   marked one would stamp an emitted node through a template's;
//! - **I-SEMA-5** — `HirNodeId`s are unique program-wide (codegen
//!   caches, `SpanIndex`, and the unwind-cleanup stamps all key on them);
//!
//! are invisible to a plain `cargo test --workspace`. This module runs
//! the same two checks over every `compile_pass` sample on the stable
//! toolchain, so a regression that reintroduces a duplicate node id or a
//! leaked `HirType::Error` on the real corpus breaks the build without
//! waiting for a scheduled fuzz run.
//!
//! The corpus sweep is a tripwire (the corpus is green, so it passes
//! today); its non-vacuity is proved by `oracle_flags_*`, which plant a
//! violation into a genuinely analysed HIR and assert the checker fires.

use std::collections::HashSet;
use std::sync::OnceLock;
use std::{fs, mem};

use axle_hir::naming;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_function, walk_hir_lambda, HirExpr, HirNodeId,
    HirProgram, HirType, HirVisit, HirVisitMut,
};
use axle_parser::Parser;
use axle_sema::AnalyzeOptions;

use super::support::{collect_axle_files, workspace_root};

/// Merged stdlib + runtime metadata, decoded exactly as the CLI pipeline
/// does (`pipeline::stdlib_metadata`): runtime modules first, then the
/// stdlib modules, so cross-references resolve identically. Cached across
/// samples — re-decoding per file would dominate the wall clock.
fn merged_metadata() -> &'static StdlibMetadata {
    static CELL: OnceLock<StdlibMetadata> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
            .expect("embedded stdlib_meta.bin must decode");
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            if let Ok(runtime) = StdlibMetadata::decode(axle_runtime::RUNTIME_METADATA) {
                let mut modules = runtime.modules;
                modules.extend(mem::take(&mut merged.modules));
                merged.modules = modules;
            }
        }
        merged
    })
}

/// Analyse `source` through the real front-end (lex → parse → sema) with
/// the merged stdlib metadata. Returns the HIR only when every stage is
/// clean — a sample that fails to analyse under these options is simply
/// not subjected to the oracle (the oracle's contract is conditioned on
/// an `Ok` analysis, matching `fuzz_sema`).
fn analyse(source: &str) -> Option<HirProgram> {
    let tokens = axle_lexer::tokenize(source).ok()?;
    let program = Parser::new(tokens).parse_program().ok()?;
    let mut opts = AnalyzeOptions::with_stdlib(merged_metadata());
    opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    axle_sema::analyze_with_opts(&program, opts).ok()
}

/// `true` when `ty` is or wraps `HirType::Error`. Kept structurally
/// identical to the fuzz oracle's `contains_error_type`.
fn contains_error_type(ty: &HirType) -> bool {
    match ty {
        HirType::Error => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Future(inner)
        | HirType::Task(inner)
        | HirType::Range(inner) => contains_error_type(inner),
        HirType::ArenaRef(inner, _) => contains_error_type(inner),
        _ => false,
    }
}

/// Non-panicking mirror of `assert_hir_well_formed`: walks the whole
/// program and returns `Err(<named invariant>)` on the first violation.
/// Returning a `Result` (rather than panicking like the fuzz oracle)
/// lets the non-vacuity tests assert detection without `catch_unwind`.
/// **I-SEMA-6** — a function's receiver is the one its producer *declared*.
///
/// Seven sema passes used to find `self` by comparing a parameter's name
/// against the `self` spelling. `HirFunction::receiver_param` answers from the
/// two declared facts instead (`kind.self_param()`, `self_abi`), which is what
/// the passes read — but the two producers stamp different ones, so "the
/// accessor is complete" is a claim about every function the front end builds,
/// not a property of its three lines.
///
/// Checked against the spelling precisely because the spelling is what the
/// accessor replaced: if some producer ever gives a function a receiver and
/// declares neither fact, the parameter is still going to be called `self`, and
/// this is where that shows up rather than as a `nocapture` on a receiver that
/// is written through.
fn check_receiver_is_declared(f: &axle_hir::HirFunction) -> Option<String> {
    // An async-lowered method has no receiver left to spell: async lowering
    // replaces the whole parameter list with the heap frame, which promoted
    // the receiver to a field like any other parameter. `kind` still names
    // the owning class — the method table is addressed by slot and wants
    // that — so the declaration outlives the parameter it named. Every late
    // reader of `receiver_param` already excludes this shape on
    // `async_frame.is_some()`, which is the property that makes the stale
    // declaration harmless rather than merely unnoticed.
    if f.async_frame.is_some() {
        return None;
    }
    let spelled = f
        .params
        .iter()
        .find(|p| p.name == naming::SELF_PARAM_NAME)
        .map(|p| p.id);
    let declared = f.receiver_param();
    if spelled == declared {
        return None;
    }
    Some(format!(
        "I-SEMA-6: `{}` spells its receiver {:?} but declares {:?} (kind {:?}, self_abi {:?})",
        f.name, spelled, declared, f.kind, f.self_abi
    ))
}

fn check_hir_well_formed(hir: &HirProgram) -> Result<(), String> {
    let mut walker = WellFormed {
        seen_ids: HashSet::new(),
        violation: None,
        check_error_types: true,
        in_fn: String::new(),
    };
    for f in &hir.functions {
        // The signature halves stay unconditional even on a template body: a
        // template method's annotations carry `TypeParam(i)`, never `Error`, so
        // the claim holds there too and is worth keeping strong.
        for p in &f.params {
            if contains_error_type(&p.ty) {
                return Err(format!(
                    "I-SEMA-3: HirType::Error on param `{}` of `{}`",
                    p.name, f.name
                ));
            }
        }
        if contains_error_type(&f.return_type) {
            return Err(format!(
                "I-SEMA-3: HirType::Error on return type of `{}`",
                f.name
            ));
        }
        if let Some(v) = check_receiver_is_declared(f) {
            return Err(v);
        }
        walker.enter(&f.name, !f.is_template_body);
        walk_hir_function(&mut walker, f);
        if let Some(v) = walker.violation.take() {
            return Err(v);
        }
    }
    for lambda in &hir.lambdas {
        walker.enter("<lambda>", true);
        walk_hir_lambda(&mut walker, lambda);
        if let Some(v) = walker.violation.take() {
            return Err(v);
        }
    }
    Ok(())
}

struct WellFormed {
    seen_ids: HashSet<u32>,
    violation: Option<String>,
    /// `false` while walking a body codegen never emits — see the I-SEMA-3
    /// scope in the module docs. Ids are checked either way.
    check_error_types: bool,
    /// The body being walked, so a corpus failure names a function and not
    /// only a node id — a bare id is unsearchable in a 970-sample sweep.
    in_fn: String,
}

impl WellFormed {
    /// Begin a body: name it, and say whether its expression types are in
    /// I-SEMA-3's scope. The single writer of both fields, so a new walk loop
    /// cannot inherit the previous body's answer by omission — it has to say.
    fn enter(&mut self, name: &str, check_error_types: bool) {
        self.in_fn = name.to_string();
        self.check_error_types = check_error_types;
    }
}

impl HirVisit for WellFormed {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.violation.is_none() {
            if !self.seen_ids.insert(expr.id.0) {
                self.violation = Some(format!("I-SEMA-5: duplicate HirNodeId {:?}", expr.id));
            } else if self.check_error_types && contains_error_type(&expr.ty) {
                self.violation = Some(format!(
                    "I-SEMA-3: HirType::Error on expression {:?} in `{}`",
                    expr.id, self.in_fn
                ));
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Every `compile_pass` sample that analyses cleanly must yield a HIR the
/// downstream consumers can trust: unique node ids, no leaked error type.
//
// This sweep is what makes program-global node-id uniqueness a *fact* rather
// than a claim, and the synthesising passes are where it is won: every pass
// that clones an HIR subtree re-stamps it at its single installation point
// (`auto_vectorize`, `array_repeat`, `loop_bounds_hoist`, the generic method
// clone) or mints a fresh id for the node it fabricates (`abs_idiom`,
// `strength_reduce`). Reusing a child's id on a fabricated parent is the shape
// that hides best: the program still runs, and only an identity-keyed analysis
// notices — by reading one node's fact off another.
#[test]
fn compile_pass_corpus_hir_is_well_formed() {
    let root = workspace_root();
    let dir = root.join("tests/samples/compile_pass");
    let files = collect_axle_files(&dir);
    assert!(
        !files.is_empty(),
        "no compile_pass samples found under {}",
        dir.display()
    );
    let mut checked = 0usize;
    for path in &files {
        let Ok(source) = fs::read_to_string(path) else {
            continue;
        };
        if let Some(hir) = analyse(&source) {
            check_hir_well_formed(&hir).unwrap_or_else(|v| panic!("{}: {v}", path.display()));
            checked += 1;
        }
    }
    assert!(
        checked > 0,
        "the oracle ran on zero samples — analysis is failing corpus-wide"
    );
}

/// Replay any committed `fuzz_sema` regression seeds
/// (`crates/axle_fuzz/regression/fuzz_sema/*.axle`) through the same
/// oracle. These are minimised past crashes: they may legitimately fail
/// sema (the oracle only fires on `Ok`), but must never trip a structural
/// invariant again. Empty until a fuzz reproducer is promoted — the test
/// is a no-op sweep in that state, and locks each seed the moment it lands.
#[test]
fn fuzz_sema_regression_seeds_are_well_formed() {
    let root = workspace_root();
    let dir = root.join("crates/axle_fuzz/regression/fuzz_sema");
    if !dir.exists() {
        return;
    }
    for path in &collect_axle_files(&dir) {
        let Ok(source) = fs::read_to_string(path) else {
            continue;
        };
        if let Some(hir) = analyse(&source) {
            check_hir_well_formed(&hir).unwrap_or_else(|v| panic!("{}: {v}", path.display()));
        }
    }
}

/// A mutating visitor that forces the second expression it meets to share
/// the first's `HirNodeId`, fabricating exactly the I-SEMA-5 violation the
/// oracle exists to catch.
struct ForceDuplicateId {
    first: Option<u32>,
    applied: bool,
}

impl HirVisitMut for ForceDuplicateId {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        match self.first {
            None => self.first = Some(expr.id.0),
            Some(first) if !self.applied => {
                expr.id = HirNodeId(first);
                self.applied = true;
            }
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Proves the corpus sweep is not vacuous: an otherwise-clean HIR with a
/// single duplicated node id must be rejected by the checker.
#[test]
fn oracle_flags_duplicate_node_id() {
    let src = "fn main() : i32 { let x : i32 = 1 + 2; return x; }";
    let mut hir = analyse(src).expect("trivial program must analyse");
    assert!(
        check_hir_well_formed(&hir).is_ok(),
        "the pristine control HIR must pass before corruption"
    );
    let mut forcer = ForceDuplicateId {
        first: None,
        applied: false,
    };
    forcer.visit_program(&mut hir);
    assert!(forcer.applied, "the corruptor found fewer than two exprs");
    let err =
        check_hir_well_formed(&hir).expect_err("a duplicated HirNodeId must be flagged (I-SEMA-5)");
    assert!(err.contains("I-SEMA-5"), "wrong invariant reported: {err}");
}

/// Companion non-vacuity proof for I-SEMA-3: a `HirType::Error` planted on
/// a function's return type must be rejected.
#[test]
fn oracle_flags_error_return_type() {
    let src = "fn main() : i32 { return 0; }";
    let mut hir = analyse(src).expect("trivial program must analyse");
    assert!(check_hir_well_formed(&hir).is_ok());
    hir.functions[0].return_type = HirType::Error;
    let err = check_hir_well_formed(&hir)
        .expect_err("a HirType::Error return must be flagged (I-SEMA-3)");
    assert!(err.contains("I-SEMA-3"), "wrong invariant reported: {err}");
}

/// Non-vacuity for the I-SEMA-3 *scope*, not just for the check: exempting
/// template bodies must not exempt anything else. A body codegen emits is the
/// common case, so an `Error` planted on one of its expressions has to be
/// rejected — otherwise a `check_error_types` left false would read as green.
#[test]
fn oracle_flags_error_expression_in_an_emitted_body() {
    let src = "fn main() : i32 { let x : i32 = 1 + 2; return x; }";
    let mut hir = analyse(src).expect("trivial program must analyse");
    assert!(check_hir_well_formed(&hir).is_ok());
    // Planted into `main` by name: the program also carries the synthesised
    // stdlib bodies, and corrupting whichever one happens to come first would
    // not say which body the report is allowed to name.
    let main = hir
        .functions
        .iter_mut()
        .find(|f| f.name == "main")
        .expect("the sample declares `main`");
    assert!(
        !main.is_template_body,
        "`main` must be an emitted body for this test to prove anything"
    );
    let mut planter = PlantErrorType { applied: false };
    planter.visit_block(&mut main.body);
    assert!(planter.applied, "the corruptor found no expression");
    let err = check_hir_well_formed(&hir)
        .expect_err("a HirType::Error on an emitted expression must be flagged (I-SEMA-3)");
    assert!(err.contains("I-SEMA-3"), "wrong invariant reported: {err}");
    assert!(
        err.contains("`main`"),
        "the report must name the body, so a corpus failure is searchable: {err}"
    );
}

/// Forces `HirType::Error` onto the first expression it meets.
struct PlantErrorType {
    applied: bool,
}

impl HirVisitMut for PlantErrorType {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if !self.applied {
            expr.ty = HirType::Error;
            self.applied = true;
        }
        walk_hir_expr_mut(self, expr);
    }
}
