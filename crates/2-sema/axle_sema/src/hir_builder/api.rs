//! The entry surface of AST → HIR construction: how a caller configures a run
//! ([`AnalyzeOptions`], [`CrateInput`]) and the three doors that start one —
//! single-crate, recovering (LSP) and workspace.
//!
//! Every door vets the AST through `vet_and_select` before a name is
//! registered, and routes its knobs through `ctx_from_opts` so the single-crate
//! and workspace paths cannot disagree about what the caller asked for. The
//! root re-exports the public items, so `hir_builder::build_hir_with_opts` and
//! `hir_builder::AnalyzeOptions` keep their spelling.

use std::borrow::Cow;

use axle_ast::Program;
use axle_common::target::TargetFacts;
use axle_hir::stdlib_metadata::StdlibMetadata;
use axle_hir::{CrateId, HirProgram};

use super::ctx::{LowerCtx, LoweringOptions};
use super::passes::{annotation_check, link_libs, target_filter};
use super::pipeline::{CrateFront, SemaPipeline};
use crate::{SemanticError, Transform};

/// One crate of a workspace build, handed to [`build_workspace_with_opts`].
/// The CLI parses each crate's merged source into a [`Program`] and
/// supplies the crate identity the workspace resolver assigned.
pub struct CrateInput {
    /// Topological crate id (dependencies carry smaller ids).
    pub id: CrateId,
    /// Package name — used for cross-crate symbol mangling.
    pub name: String,
    /// `(alias, target)` for each direct dependency — the alias a
    /// `use <alias>::…` in this crate resolves against.
    pub deps: Vec<(String, CrateId)>,
    /// `true` for the build's entry crate (the root `bin`). Its symbols
    /// — most importantly `main` — stay unmangled; only dependency crates
    /// are crate-symbol-mangled.
    pub is_root: bool,
    /// The crate's merged AST.
    pub program: Program,
}

/// Options controlling the HIR builder run. Single source of truth
/// for sema configuration; every entry point routes through
/// [`build_hir_with_opts`] (re-exported as
/// [`crate::analyze_with_opts`]).
#[derive(Clone)]
pub struct AnalyzeOptions<'a> {
    /// Real stdlib metadata emitted by `axle_stdlib`'s build
    /// pipeline, or `None` to use the empty fallback (tests /
    /// early bring-up).
    pub stdlib_meta: Option<&'a StdlibMetadata>,
    /// `true` when compiling a stdlib `.axle` source file.
    /// Suppresses `E0014` for exception types like `IOException`
    /// that are referenced in `throws` clauses but not declared as
    /// classes in the same file, and holds the source's annotations to
    /// the stdlib's vocabulary, where `@wait` exists.
    pub is_stdlib_module: bool,
    /// The module path this source declares its types under (`"std/net"`).
    ///
    /// Carried onto every type declared here so a name written into LLVM
    /// metadata still identifies one type after the stdlib's per-module
    /// bitcode blobs are merged — see
    /// [`HirProgram::type_modules`](axle_hir::HirProgram::type_modules). The
    /// stdlib build is the only caller that has an answer; `None` leaves types
    /// on their bare names, which is what a single-module compilation wants.
    pub module_path: Option<&'a str>,
    /// `true` to run the trivial-function inliner. Default `true`
    /// for compilation paths (matches the "compile fast at -O0"
    /// goal). Disabled by LSP / hover / signature-help paths where
    /// preserving the user's `Call` shape matters more than raw
    /// performance — the inliner replaces Calls with substituted
    /// bodies, which would otherwise hide the callee from those
    /// queries.
    pub inline_trivial: bool,

    /// SIMD capabilities of the CPU the compiler itself runs on, parsed
    /// from `inkwell::TargetMachine::get_host_cpu_features()`. Sema reads
    /// this when validating `@vectorize(width: N)`, so a request wider than
    /// the compiling machine executes surfaces as E0292 instead of as IR
    /// this machine cannot run — `--target` names the output and does not
    /// move the cap. `None` falls back to
    /// `SimdCapabilities::baseline()` (SSE2 / NEON 128-bit).
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,

    /// Transforms to run **without**.
    ///
    /// The point is comparison: compiling the same source twice, once without a
    /// pass, is the only way to say what that pass actually bought. Typed
    /// rather than spelled, so a caller cannot name one that does not exist and
    /// get back "this pass changes nothing" — a wrong answer shaped exactly
    /// like a real one. Text arriving from outside resolves through
    /// [`Transform::from_label`] first.
    pub disabled_transforms: &'a [Transform],

    /// Whether the **optional** passes run at all — transforms and analyses
    /// alike.
    ///
    /// `false` is the floor (`-O0`): sema does the work the program's
    /// correctness depends on and stops. It is what makes "is one of my
    /// optimisations doing this" an answerable question, and it is answerable
    /// only if it covers *every* optional pass — a floor that still ran the
    /// bounds-elision analyses could not bisect a bug one of them caused.
    ///
    /// Distinct from [`Self::disabled_transforms`], which names *individual*
    /// passes to drop for attribution. This is the level; that is the bisection
    /// tool. Defaults to `true`, so a caller that never asked keeps the full set.
    pub run_optional_passes: bool,

    /// `true` to require a top-level `fn main(): i32 | void`. The
    /// CLI/codegen path keeps this on so missing-entry-point errors
    /// surface as E0001 instead of late linker failures. LSP /
    /// hover / partial-edit analysis paths flip this off — an
    /// in-progress source mid-edit naturally lacks `main` and
    /// shouldn't flood diagnostics.
    pub require_main: bool,

    /// What this build is compiling for, or `None` for the host.
    ///
    /// The host is what every path that never asked wants: a test, the
    /// LSP, a tool reading a file. Read through
    /// [`AnalyzeOptions::target_facts`], never directly.
    pub target: Option<TargetFacts>,

    /// Optional pass profiler. When `Some`, the orchestrator records
    /// per-pass wall-clock time + process RSS into it (`axle build
    /// --verbose`). `None` — the default for every path except the
    /// verbose CLI — adds no overhead. Borrowed (not owned) so the
    /// L4 driver keeps it and reads the samples after analysis.
    pub profiler: Option<&'a axle_common::Profiler>,
}

impl<'a> Default for AnalyzeOptions<'a> {
    fn default() -> Self {
        Self {
            stdlib_meta: None,
            is_stdlib_module: false,
            module_path: None,
            inline_trivial: true,
            simd_capabilities: None,
            require_main: true,
            profiler: None,
            disabled_transforms: &[],
            run_optional_passes: true,
            target: None,
        }
    }
}

impl<'a> AnalyzeOptions<'a> {
    /// The target with the host fallback applied — the one place `None`
    /// becomes a value, so `@target(…)` and `target::os` cannot read
    /// different facts.
    pub fn target_facts(&self) -> TargetFacts {
        self.target.clone().unwrap_or_else(TargetFacts::host)
    }

    /// Every annotation a source analysed under these options may write, with
    /// its one-line description, for an editor: the vocabulary the check holds
    /// that source to, chosen where the check's is (`LoweringOptions::annotations`).
    pub fn declaration_annotations(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        LoweringOptions::from_analyze(self)
            .annotations()
            .described()
    }

    /// Standard CLI / codegen path: no stdlib metadata, all checks
    /// at their default permissivity, inliner on. Equivalent to
    /// [`AnalyzeOptions::default`] but easier to read at call sites.
    pub fn for_user() -> Self {
        Self::default()
    }

    /// Run without the named transforms — see
    /// [`AnalyzeOptions::disabled_transforms`].
    pub fn with_disabled_transforms(mut self, transforms: &'a [Transform]) -> Self {
        self.disabled_transforms = transforms;
        self
    }

    /// Whether the optional passes run at all — the floor switch.
    ///
    /// `false` is `-O0`: sema does the work the program's correctness depends on
    /// and nothing else. Callers that hold an
    /// [`OptLevel`](axle_codegen::OptLevel) pass its
    /// `enables_hir_transforms()`; the default is `true`, so every caller that
    /// never asked keeps the full set.
    pub fn with_optional_passes(mut self, enabled: bool) -> Self {
        self.run_optional_passes = enabled;
        self
    }

    /// Compile a stdlib `.axle` source file. Suppresses `E0014` for
    /// implicit exception types (`IOException`, …) referenced in
    /// `throws` clauses but not declared in the same file.
    pub fn for_stdlib() -> Self {
        Self {
            is_stdlib_module: true,
            require_main: false,
            ..Self::default()
        }
    }

    /// User program compiled against the deserialised
    /// `stdlib_meta.bin`. Production entry point for `axle_cli`
    /// once the real metadata is loaded.
    pub fn with_stdlib(meta: &'a StdlibMetadata) -> Self {
        Self {
            stdlib_meta: Some(meta),
            ..Self::default()
        }
    }

    /// Stdlib `.axle` source compiled against externally-supplied
    /// metadata (e.g. the runtime metadata when stdlib classes
    /// extend types declared in `axle_runtime/axle/lang.axle`).
    /// Combines `for_stdlib`'s relaxations with `with_stdlib`'s
    /// resolution table so `class IOException extends Exception`
    /// finds `Exception` in `runtime/lang` without the stdlib
    /// having to redeclare it.
    pub fn for_stdlib_with(meta: &'a StdlibMetadata) -> Self {
        Self {
            stdlib_meta: Some(meta),
            ..Self::for_stdlib()
        }
    }

    /// Name the module this source declares its types under — see
    /// [`AnalyzeOptions::module_path`].
    pub fn in_module(mut self, module_path: &'a str) -> Self {
        self.module_path = Some(module_path);
        self
    }

    /// Editor analysis path: user program against the real stdlib
    /// metadata, but with the optimisation-oriented relaxations the LSP
    /// needs in one place. The trivial-function inliner is off (so
    /// `Call` shapes survive for hover / signature-help / goto) and the
    /// missing-`main` check is off (an in-progress buffer naturally
    /// lacks an entry point). The single source of truth for the LSP
    /// preset — handlers call this instead of chaining the toggles.
    pub fn for_lsp(meta: &'a StdlibMetadata) -> Self {
        Self::with_stdlib(meta)
            .with_inline_trivial(false)
            .with_require_main(false)
    }

    /// Like [`Self::for_lsp`], for a document the editor opened inside the
    /// stdlib's own `.axle` source tree, held to the stdlib vocabulary
    /// (`@wait(parks)` included) rather than a program's.
    pub fn for_lsp_stdlib(meta: &'a StdlibMetadata) -> Self {
        Self {
            is_stdlib_module: true,
            ..Self::for_lsp(meta)
        }
    }

    /// Builder-style toggle for the pass profiler. The verbose CLI
    /// path sets this; every other caller leaves it `None`.
    pub fn with_profiler(mut self, profiler: &'a axle_common::Profiler) -> Self {
        self.profiler = Some(profiler);
        self
    }

    /// Builder-style toggle for the trivial-function inliner. LSP
    /// callers set this to `false` so `Call` shapes survive into
    /// the analysis result for hover / signature-help queries.
    pub fn with_inline_trivial(mut self, enabled: bool) -> Self {
        self.inline_trivial = enabled;
        self
    }

    /// Builder-style toggle for the no-main check. LSP / partial-edit
    /// analysis paths set this to `false` so an in-progress source
    /// without a top-level `main` doesn't drown the diagnostics view.
    pub fn with_require_main(mut self, enabled: bool) -> Self {
        self.require_main = enabled;
        self
    }
}

/// Build a [`LowerCtx`] configured from `opts`. Single point where the
/// caller's knobs cross onto the context, so the single-crate and workspace
/// entry points cannot drift: the knobs travel as one [`LoweringOptions`],
/// which arrives whole or fails to compile. `stdlib_meta` is not one of them —
/// it is a table, and it decides which constructor runs.
fn ctx_from_opts(opts: &AnalyzeOptions<'_>) -> LowerCtx {
    let mut ctx = match opts.stdlib_meta {
        Some(m) => LowerCtx::with_stdlib_metadata(m.clone()),
        None => LowerCtx::new(),
    };
    ctx.opts = LoweringOptions::from_analyze(opts);
    ctx
}

/// Unified entry point — wired through `crate::analyze_with_opts`.
pub fn build_hir_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let ctx = ctx_from_opts(&opts);
    let (ast, pre_lower_errors) = vet_and_select(ast, &ctx.opts);
    if !pre_lower_errors.is_empty() {
        return Err(pre_lower_errors);
    }
    let libs = link_libs::named_by([&*ast]);
    build_with_ctx(&ast, ctx, opts.profiler).map(|hir| with_link_libs(hir, libs))
}

/// Publish the libraries the selected programs import on `hir`.
///
/// Written once, after the pass schedule, by the entry point that owns the
/// selection, so no pass sees a half-written list.
fn with_link_libs(mut hir: HirProgram, libs: Vec<String>) -> HirProgram {
    hir.set_link_libs(libs);
    hir
}

/// Refuse any unknown `@<name>`, then drop the declarations this build's target
/// does not select — both before a single name is registered.
///
/// The one door for every entry path, so one source cannot compile to two
/// programs. The vocabulary check reads the *unfiltered* `ast`: a misspelling
/// is wrong on every target. It reads the options lowering reads, so the
/// vocabulary a refusal is judged against and the target a declaration is
/// selected for are the ones every lowering after it sees.
fn vet_and_select<'a>(
    ast: &'a Program,
    options: &LoweringOptions,
) -> (Cow<'a, Program>, Vec<SemanticError>) {
    let mut errors = annotation_check::check(ast, options.annotations());
    let (filtered, target_errors) = target_filter::apply(ast, &options.target_facts);
    errors.extend(target_errors);
    (filtered, errors)
}

fn build_with_ctx(
    ast: &Program,
    ctx: LowerCtx,
    profiler: Option<&axle_common::Profiler>,
) -> Result<HirProgram, Vec<SemanticError>> {
    SemaPipeline::new(ast, ctx, profiler).run()
}

/// Lower `ast` to HIR, **always** returning the lowered program plus any
/// diagnostics — even when the program does not compile. Read-only tooling
/// (the LSP) uses this so hover / go-to-definition / completion keep
/// working on a mid-edit file. The returned HIR may carry `HirType::Error`
/// nodes and skips the late analysis stamps; never feed it to codegen when
/// the error list is non-empty. See
/// [`crate::hir_builder::pipeline::SemaPipeline::run_recovering`].
pub fn build_hir_recovering_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> (HirProgram, Vec<SemanticError>) {
    let ctx = ctx_from_opts(&opts);
    let (ast, mut pre_lower_errors) = vet_and_select(ast, &ctx.opts);
    let libs = link_libs::named_by([&*ast]);
    let (hir, errors) = SemaPipeline::new(&ast, ctx, opts.profiler).run_recovering();
    pre_lower_errors.extend(errors);
    (with_link_libs(hir, libs), pre_lower_errors)
}

/// Workspace entry point — lower N dependency-ordered crates into one
/// [`HirProgram`]. Each crate keeps its own namespace (two crates may
/// declare the same bare name), cross-crate `use <dep>::Item` resolves
/// against the dependencies' `pub` items, and each non-root crate's
/// symbols are crate-mangled so nothing collides at link time.
///
/// `crates` must be dependency-first (the order
/// `axle_cli::project::resolve_workspace` produces). `opts` configures the
/// run exactly as [`build_hir_with_opts`] does for a single crate.
///
/// # Errors
/// The accumulated [`SemanticError`] list when any crate fails to lower.
pub fn build_workspace_with_opts(
    crates: &[CrateInput],
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let ctx = ctx_from_opts(&opts);

    let crate_names = crates.iter().map(|c| (c.id, c.name.clone())).collect();
    let root_bin = crates
        .iter()
        .find(|c| c.is_root)
        .map(|c| c.id)
        .unwrap_or(CrateId::ROOT);
    // Every crate is filtered, not only the root: a dependency's
    // `@target` is that dependency's answer to the target being built,
    // and reading it only for the root would compile a library's Windows
    // half into a Linux program.
    let mut selected = Vec::with_capacity(crates.len());
    let mut pre_lower_errors = Vec::new();
    for c in crates {
        let (ast, errors) = vet_and_select(&c.program, &ctx.opts);
        pre_lower_errors.extend(errors);
        selected.push(ast);
    }
    if !pre_lower_errors.is_empty() {
        return Err(pre_lower_errors);
    }
    let fronts = crates
        .iter()
        .zip(selected.iter())
        .map(|(c, ast)| CrateFront {
            id: c.id,
            deps: c.deps.clone(),
            ast,
        })
        .collect();
    // Every crate's: one binary, one link line.
    let libs = link_libs::named_by(selected.iter().map(|ast| &**ast));
    SemaPipeline::new_workspace(fronts, crate_names, root_bin, ctx, opts.profiler)
        .run()
        .map(|hir| with_link_libs(hir, libs))
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;

    #[test]
    fn build_hir_returns_empty_program_for_empty_ast() {
        // Disable the no-main check — this exercises HIR shape on an
        // empty AST, not the entry-point rule.
        let ast = Program::empty(Span::dummy());
        let opts = AnalyzeOptions::default().with_require_main(false);
        let hir = build_hir_with_opts(&ast, opts).expect("empty program should not error");
        assert!(hir.functions.is_empty());
        assert!(hir.types.is_empty());
        assert!(hir.lambdas.is_empty());
    }

    #[test]
    fn build_hir_rejects_empty_program_when_require_main() {
        let ast = Program::empty(Span::dummy());
        let err = build_hir_with_opts(&ast, AnalyzeOptions::default())
            .expect_err("empty program should error when require_main is on");
        assert!(
            err.iter()
                .any(|e| e.message.contains("no `main` function defined")),
            "expected NoMainFunction diagnostic, got {:?}",
            err
        );
    }

    /// The editor is shown what the check accepts: `@wait` to a stdlib
    /// module, never to a program.
    #[test]
    fn test_declaration_annotations_follow_the_compilation() {
        let proposes_wait = |options: AnalyzeOptions<'_>| {
            options
                .declaration_annotations()
                .any(|(name, _)| name == axle_ast::WAIT)
        };
        assert!(!proposes_wait(AnalyzeOptions::for_user()));
        assert!(proposes_wait(AnalyzeOptions::for_stdlib()));
    }
}
