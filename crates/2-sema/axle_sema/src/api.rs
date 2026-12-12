//! The entry surface of semantic analysis: how a caller configures a run
//! ([`AnalyzeOptions`], [`CrateInput`]) and the three doors that start one —
//! single-crate, recovering (LSP) and workspace.
//!
//! Every door vets the AST through `LoweringOptions::vet_and_select` before a
//! name is registered, and derives both halves of the run from the one
//! [`AnalyzeOptions`] — what the lowering reads and what the passes are asked —
//! so the single-crate and workspace paths cannot disagree about what the
//! caller asked for.

use std::rc::Rc;

use axle_common::target::TargetFacts;
use axle_hir_core::ids::CrateId;

use axle_ast::program::Program;
use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

use axle_sema_core::options::{EntryPoint, OptionalPasses, TrivialInlining, UnreachedBodies};
use axle_sema_lowering::lowering::{
    self, link_libs, CrateFront, DeclaredBindings, Lowering, LoweringOptions,
};
use axle_sema_passes::pipeline::{CrateSymbols, RunRequest};

use crate::driver::SemaPipeline;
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
/// for sema configuration, whichever entry point of this module the caller
/// takes.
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
    /// [`HirProgram::type_modules`](axle_hir::program::HirProgram::type_modules). The
    /// stdlib build is the only caller that has an answer; `None` leaves types
    /// on their bare names, which is what a single-module compilation wants.
    pub module_path: Option<&'a str>,
    /// Whether the trivial-function inliner runs. Disabled by the editor
    /// paths, where the user's `Call` shape matters more than performance:
    /// the inliner substitutes bodies, which would hide the callee from hover
    /// and signature help.
    pub trivial_inlining: TrivialInlining,

    /// What the code this build emits can execute: the lane widths sema plans
    /// loops to, the `@vectorize(width: N)` ceiling (E0292) and whether a
    /// multiply-add may be fused.
    ///
    /// Resolved by the driver from the same target, CPU and feature pair the
    /// emitting `Compiler` stamps on every function, never from the machine
    /// running the compiler (unless `--target-cpu native` says so). The default
    /// is the portable baseline, `SimdCapabilities::baseline`: what a build
    /// with no flag resolves to, and what the editor paths keep so a wider
    /// build machine never changes the shapes they show.
    ///
    /// Sema records it on the program (`HirProgram::planned_simd`) and the
    /// driver refuses to emit for a target that offers less.
    pub simd_capabilities: axle_common::SimdCapabilities,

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
    pub optional_passes: OptionalPasses,

    /// What becomes of a body the entry point cannot reach.
    ///
    /// A build that links a binary drops them once the checks have judged
    /// them: it is the difference between analysing a program and analysing
    /// every library it depends on. Everything that shows a function to a
    /// reader — an IR dump, a check, an editor — keeps them, which is the
    /// default.
    pub unreached_bodies: UnreachedBodies,

    /// Whether a top-level `fn main(): i32 | void` is required. Compilation
    /// keeps it required so a missing entry point is a diagnostic rather than
    /// a late linker failure; the editor paths make it optional because a
    /// source mid-edit naturally lacks `main`.
    pub entry_point: EntryPoint,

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
            trivial_inlining: TrivialInlining::Enabled,
            simd_capabilities: axle_common::SimdCapabilities::baseline(),
            entry_point: EntryPoint::Required,
            profiler: None,
            disabled_transforms: &[],
            optional_passes: OptionalPasses::Enabled,
            unreached_bodies: UnreachedBodies::Kept,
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
    /// that source to, chosen where the check's is (`LoweringOptions::described_annotations`).
    pub fn declaration_annotations(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        self.lowering_options().described_annotations()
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
    pub fn with_optional_passes(mut self, passes: OptionalPasses) -> Self {
        self.optional_passes = passes;
        self
    }

    /// Say what becomes of unreached bodies — see
    /// [`AnalyzeOptions::unreached_bodies`].
    pub fn with_unreached_bodies(mut self, bodies: UnreachedBodies) -> Self {
        self.unreached_bodies = bodies;
        self
    }

    /// Compile a stdlib `.axle` source file. Suppresses `E0014` for
    /// implicit exception types (`IOException`, …) referenced in
    /// `throws` clauses but not declared in the same file.
    pub fn for_stdlib() -> Self {
        Self {
            is_stdlib_module: true,
            entry_point: EntryPoint::Optional,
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
            .with_trivial_inlining(TrivialInlining::Disabled)
            .with_entry_point(EntryPoint::Optional)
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

    /// Builder-style choice for the trivial-function inliner; the editor
    /// disables it so `Call` shapes survive into the analysis result.
    pub fn with_trivial_inlining(mut self, inlining: TrivialInlining) -> Self {
        self.trivial_inlining = inlining;
        self
    }

    /// Builder-style choice for the no-main check; partial-edit analysis
    /// makes it optional so an in-progress source does not drown the
    /// diagnostics view.
    pub fn with_entry_point(mut self, entry_point: EntryPoint) -> Self {
        self.entry_point = entry_point;
        self
    }
}

impl AnalyzeOptions<'_> {
    /// The part of the request lowering reads: whose source this is, under
    /// which module, for which target. The pass tables are asked the rest
    /// ([`Self::run_request`]).
    ///
    /// `stdlib_meta` is not among the fields: it is a table, not a knob, and
    /// it is handed to [`Lowering`] beside them.
    fn lowering_options(&self) -> LoweringOptions {
        LoweringOptions {
            is_stdlib_module: self.is_stdlib_module,
            module_path: self.module_path.map(str::to_string),
            simd_capabilities: self.simd_capabilities,
            target_facts: self.target_facts(),
        }
    }

    /// What this request asks of the pass tables. `crate_symbols` names the
    /// crates of a workspace build; `None` for a build of one crate.
    fn run_request(&self, crate_symbols: Option<Rc<CrateSymbols>>) -> RunRequest {
        RunRequest {
            entry_point: self.entry_point,
            is_stdlib_module: self.is_stdlib_module,
            unreached_bodies: self.unreached_bodies,
            trivial_inlining: self.trivial_inlining,
            optional_passes: self.optional_passes,
            simd_capabilities: self.simd_capabilities,
            disabled_transforms: self.disabled_transforms.to_vec(),
            crate_symbols,
        }
    }
}

/// Every function `program` declares and its compilation under `options`
/// selects, with the `@wait` and `@link` its annotations declare — for a
/// caller holding the AST alone, before anything is lowered.
pub fn declared_bindings(program: &Program, options: &AnalyzeOptions<'_>) -> DeclaredBindings {
    lowering::declared_bindings(program, &options.lowering_options())
}

/// Unified entry point — wired through `crate::analyze_with_opts`.
pub fn build_hir_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let options = opts.lowering_options();
    let (ast, pre_lower_errors) = options.vet_and_select(ast);
    if !pre_lower_errors.is_empty() {
        return Err(pre_lower_errors);
    }
    let libs = link_libs::named_by([&*ast]);
    let lowering = Lowering::of_program(&ast, options, opts.stdlib_meta);
    SemaPipeline::new(lowering, opts.run_request(None), opts.profiler)
        .run()
        .map(|hir| with_link_libs(hir, libs))
}

/// Publish the libraries the selected programs import on `hir`.
///
/// Written once, after the pass schedule, by the entry point that owns the
/// selection, so no pass sees a half-written list.
fn with_link_libs(mut hir: HirProgram, libs: Vec<String>) -> HirProgram {
    hir.set_link_libs(libs);
    hir
}

/// Lower `ast` to HIR, **always** returning the lowered program plus any
/// diagnostics — even when the program does not compile. Read-only tooling
/// (the LSP) uses this so hover / go-to-definition / completion keep
/// working on a mid-edit file. The returned HIR may carry `HirType::Error`
/// nodes and skips the late analysis stamps; never feed it to codegen when
/// the error list is non-empty. See
/// [`crate::driver::SemaPipeline::run_recovering`].
pub fn build_hir_recovering_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> (HirProgram, Vec<SemanticError>) {
    let options = opts.lowering_options();
    let (ast, pre_lower_errors) = options.vet_and_select(ast);
    let libs = link_libs::named_by([&*ast]);
    let lowering = Lowering::of_program(&ast, options, opts.stdlib_meta);
    let (hir, errors) = SemaPipeline::new(lowering, opts.run_request(None), opts.profiler)
        .with_prior_refusals(pre_lower_errors)
        .run_recovering();
    (with_link_libs(hir, libs), errors)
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
    let options = opts.lowering_options();
    let symbols = CrateSymbols {
        names: crates.iter().map(|c| (c.id, c.name.clone())).collect(),
        entry: crates
            .iter()
            .find(|c| c.is_root)
            .map(|c| c.id)
            .unwrap_or(CrateId::ROOT),
    };
    // Every crate is filtered, not only the root: a dependency's
    // `@target` is that dependency's answer to the target being built,
    // and reading it only for the root would compile a library's Windows
    // half into a Linux program.
    let mut selected = Vec::with_capacity(crates.len());
    let mut pre_lower_errors = Vec::new();
    for c in crates {
        let (ast, errors) = options.vet_and_select(&c.program);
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
    let lowering = Lowering::of_workspace(fronts, options, opts.stdlib_meta);
    let request = opts.run_request(Some(Rc::new(symbols)));
    SemaPipeline::new(lowering, request, opts.profiler)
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
        let opts = AnalyzeOptions::default().with_entry_point(EntryPoint::Optional);
        let hir = build_hir_with_opts(&ast, opts).expect("empty program should not error");
        assert!(hir.functions.is_empty());
        assert!(hir.types.is_empty());
        assert!(hir.lambdas.is_empty());
    }

    #[test]
    fn build_hir_rejects_empty_program_when_entry_point_required() {
        let ast = Program::empty(Span::dummy());
        let err = build_hir_with_opts(&ast, AnalyzeOptions::default())
            .expect_err("empty program should error when the entry point is required");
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
                .any(|(name, _)| name == axle_ast::declaration::WAIT)
        };
        assert!(!proposes_wait(AnalyzeOptions::for_user()));
        assert!(proposes_wait(AnalyzeOptions::for_stdlib()));
    }
}
