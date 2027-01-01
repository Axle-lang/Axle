//! Layer: L4 — Handlers — user entry points.
//! Depends on: axle_hir (L1), axle_hir_exports (L1), axle_hir_core (L0), axle_lexer (L2), axle_parser (L2), axle_sema (L2), axle_stdlib (L3), axle_runtime (L3).
//!
//! The fixture harness the semantic-analysis crates test through: source text
//! in, the analysed program or its diagnostics out, through the whole front
//! end and against the shipped stdlib metadata.
//!
//! A crate below `axle_sema` cannot run the pipeline it is a part of, and a
//! pass tested on hand-built HIR alone is tested against a model of the
//! lowering. Each of them takes this crate as a dev-dependency instead. Entry:
//! Axle source. Exit: `HirProgram` and `SemanticError`, the types every one of
//! those crates shares.

use axle_hir_core::verdict::ArrayElementCleanup;

use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::HirVisit;
use axle_hir_exports::StdlibMetadata;

use axle_lexer::tokenize;
use axle_parser::parse;

use axle_sema::{
    analyze_recovering, analyze_with_opts, AnalyzeOptions, EntryPoint, ErrorCode, HirProgram,
    SemanticError, SemanticResult, Transform,
};

/// The one function the fixture declares under `name`, or a panic naming every
/// candidate.
///
/// A whole-program scan by name is ambiguous, and silently so: the analysed
/// program carries the stdlib's synthesised native stubs (bodiless,
/// `is_native`), and the first hit — taken by a `find` — is whichever was pushed
/// first, not the fixture's. `iter_user_functions` drops every native by
/// construction, and an ambiguous name is refused loudly rather than resolved to
/// one of its candidates.
pub fn user_fn<'a>(program: &'a HirProgram, name: &str) -> &'a HirFunction {
    let candidates: Vec<&HirFunction> = program
        .iter_user_functions()
        .filter(|f| f.name == name)
        .collect();
    assert!(
        candidates.len() == 1,
        "{} user functions named `{name}`: {:?}",
        candidates.len(),
        candidates.iter().map(|f| f.span).collect::<Vec<_>>()
    );
    candidates[0]
}

/// How many statements of the named function's body, at any depth, `counted`
/// accepts — the observation the release tests make, since a leak and a
/// double free are both silent in an exit code the corpus machines return.
pub fn count_stmts(
    program: &HirProgram,
    function: &str,
    counted: impl Fn(&HirStmtKind) -> bool,
) -> usize {
    struct Count<F> {
        counted: F,
        n: usize,
    }
    impl<F: Fn(&HirStmtKind) -> bool> HirVisit for Count<F> {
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

/// How many array releases (`FreeArray`) `function` holds in `source`, which needs no
/// `main` of its own.
pub fn array_releases_in(function: &str, source: &str) -> usize {
    let program = analyze_code_uninlined(&format!("{source}fn main() : i32 {{ return 0; }}\n"));
    count_stmts(&program, function, |kind| {
        matches!(kind, HirStmtKind::FreeArray { .. })
    })
}

/// A class whose constructor calls a method of its own, which only writes the
/// receiver's fields: the call lends `self` and keeps no copy of it. The tests
/// that ask what the constructor retains and where its allocation lives append
/// their own entry code.
pub const SELF_CALLING_TABLE: &str = "class Table {
    vals : i32[];
    Table(n : i32) {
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
pub struct FreeArrays {
    /// Releases whose `element_cleanup` releases each slot first.
    pub walking: usize,
    /// Releases that free the buffer alone.
    pub bare: usize,
}

impl FreeArrays {
    /// The releases of the user function `name`.
    pub fn of(program: &HirProgram, name: &str) -> Self {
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
pub fn stdlib_metadata() -> &'static StdlibMetadata {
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

pub fn analyze_code(source: &str) -> SemanticResult<HirProgram> {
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

/// The codes the front end refuses `source` with, one per diagnostic, in the
/// order the pipeline reports them. Empty for an accepted source and for one
/// that does not lex or parse, so an assertion of an exact refusal fails on a
/// fixture that never reached the checks.
pub fn refusals(source: &str) -> Vec<ErrorCode> {
    match analyze_code(source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|error| error.code).collect(),
    }
}

/// Whether the front end accepts `source`. A source that does not parse is
/// not accepted, so an acceptance twin cannot pass on a fixture that never
/// reached the checks.
pub fn accepts(source: &str) -> bool {
    analyze_code(source).is_ok()
}

/// Every stable diagnostic code `source` raises through the whole front end;
/// empty when it lowers clean.
pub fn raised_codes(source: &str) -> Vec<&'static str> {
    match analyze_code(source) {
        Ok(_) => Vec::new(),
        Err(errors) => errors.iter().map(|e| e.code.stable_id()).collect(),
    }
}

/// [`analyze_code`] with the named transforms left out, so the pass under test
/// sees the fixture as written — more durable than a fixture hand-picked to
/// slip past a transform whose reach may grow.
pub fn analyze_code_without_transforms(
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
pub fn analyze_code_uninlined(source: &str) -> HirProgram {
    let tokens = tokenize(source).expect("the fixture lexes");
    let program = parse(tokens).expect("the fixture parses");
    analyze_with_opts(&program, AnalyzeOptions::for_lsp(stdlib_metadata()))
        .expect("fixture must analyse")
}

/// [`analyze_code`] for a program that is expected **not** to compile: the
/// lowered HIR comes back beside the diagnostics, so a test can read what a
/// pass wrote into the program on the way to the error.
pub fn analyze_code_recovering(source: &str) -> (HirProgram, Vec<SemanticError>) {
    let tokens = tokenize(source).expect("the fixture lexes");
    let program = parse(tokens).expect("the fixture parses");
    analyze_recovering(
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
pub fn analyze_stdlib_module(source: &str) -> SemanticResult<HirProgram> {
    let tokens = tokenize(source).map_err(|_| vec![])?;
    let program = parse(tokens).map_err(|_| vec![])?;
    analyze_with_opts(&program, AnalyzeOptions::for_stdlib_with(stdlib_metadata()))
}
