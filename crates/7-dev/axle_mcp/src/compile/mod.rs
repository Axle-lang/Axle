//! Layer: L4 — Handlers.
//!
//! The compile core shared by every tool. Mirrors the CLI's
//! `run_analysis_pipeline` but **captures typed diagnostics** instead of
//! printing them to stderr, and **keeps the HIR** so the introspection
//! tools can read it. [`compile_once`] is lex→parse→sema; [`make_compiler`]
//! configures a codegen [`Compiler`] with the same stdlib/runtime bitcode
//! the `axle` CLI links.
//!
//! Entry: [`compile_input`] (in [`input`]) resolves an inline/file/project
//! request into a [`Unit`] (analysed HIR + source for diagnostics) or a
//! [`CompileFail`] that renders itself into an [`Envelope`].

pub mod diag;
mod input;
mod target;

use std::mem;
use std::path::PathBuf;
use std::sync::OnceLock;

pub use input::{compile_input, compile_input_profiled, compile_input_without};
pub use target::Target;

use axle_diagnostics::SourceMap;

use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

use axle_lexer::tokenize_with_source;

use axle_sema::AnalyzeOptions;

use axle_codegen::{Compiler, DefaultLinkage, OptLevel};

use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;

/// Successful compilation of one unit of Axle input, reduced to what the
/// introspection and emit tools need.
pub struct Unit {
    /// The fully analysed program — every shape decision already stamped.
    pub hir: HirProgram,
    /// Source text the spans index into, for rendering later diagnostics.
    pub source: String,
    /// The libraries a binary built from the unit links, in first-seen order:
    /// every crate's manifest `[link] libs`, then the ones the program's own
    /// `extern "C" from "…"` blocks name — the CLI's union. Dropping one turns
    /// a declared import into an undefined symbol.
    pub link_libs: Vec<String>,
    /// The manifest `[link] paths` of every crate, searched for `link_libs`,
    /// each resolved against the directory of the crate that wrote it.
    pub lib_paths: Vec<String>,
    /// The target sema planned for; every emit of this unit uses the same one.
    pub target: Target,
}

impl Unit {
    /// A codegen compiler for the target this unit was analysed for.
    pub fn compiler(&self, name: &str, opt: OptLevel) -> Compiler {
        self.target.compiler(name, opt)
    }

    /// `compiler` with the unit's libraries and search paths on its link line —
    /// the one step every emit that links a binary takes before it links.
    pub fn link_into(&self, compiler: Compiler) -> Compiler {
        let compiler = self
            .link_libs
            .iter()
            .fold(compiler, |c, lib| c.with_link_lib(lib.clone()));
        self.lib_paths
            .iter()
            .fold(compiler, |c, dir| c.with_lib_path(dir.clone()))
    }
}

/// `libs` with each name kept once, at its first position.
fn first_seen(libs: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for lib in libs {
        if !kept.contains(&lib) {
            kept.push(lib);
        }
    }
    kept
}

/// The phase at which compilation failed, with its typed payload.
pub enum Phase {
    /// Input resolution failed (missing file, bad project) — `TOOL` class.
    Input {
        /// The stable error code the envelope reports.
        code: String,
        /// What went wrong, for the agent.
        message: String,
    },
    /// The embedded stdlib metadata is unreadable — `TOOLCHAIN` class.
    Toolchain(String),
    /// Lexing failed.
    Lex(Vec<axle_lexer::LexError>),
    /// Parsing failed.
    Parse(Vec<axle_parser::ParseError>),
    /// Sema rejected the program.
    Sema(Vec<axle_sema::SemanticError>),
}

/// A compilation failure plus the source context to render it.
pub struct CompileFail {
    /// The phase that failed and its errors.
    pub phase: Phase,
    /// The text the error spans index into.
    pub source: String,
}

impl CompileFail {
    /// Render this failure into the universal envelope: diagnostics for
    /// the code-level phases, and a three-class error record so the agent
    /// knows whether to fix its code, its call, or the environment.
    pub fn into_envelope(self) -> Envelope {
        let CompileFail { phase, source } = self;
        match phase {
            Phase::Input { code, message } => Envelope::new(Verdict::Fail, message.clone())
                .with_error(ErrorInfo::tool(code, message)),
            Phase::Toolchain(message) => Envelope::new(Verdict::Broken, message.clone())
                .with_error(ErrorInfo::toolchain("E_STDLIB_META", message)),
            Phase::Lex(errors) => {
                let diagnostics = diag::from_lex(&errors, &source);
                Envelope::new(Verdict::Fail, format!("{} lexing error(s)", errors.len()))
                    .with_diagnostics(diagnostics)
                    .with_error(ErrorInfo::domain("LEX", "source does not tokenize"))
            }
            Phase::Parse(errors) => {
                let diagnostics = diag::from_parse(&errors, &source);
                Envelope::new(Verdict::Fail, format!("{} parse error(s)", errors.len()))
                    .with_diagnostics(diagnostics)
                    .with_error(ErrorInfo::domain("PARSE", "source does not parse"))
            }
            Phase::Sema(errors) => {
                let codes: Vec<String> =
                    errors.iter().take(3).map(|e| e.code.to_string()).collect();
                let summary = format!("{} semantic error(s): {}", errors.len(), codes.join(", "));
                let first_code = errors
                    .first()
                    .map(|e| e.code.to_string())
                    .unwrap_or_else(|| "E".to_string());
                let (diagnostics, total) =
                    diag::cap(diag::from_sema(&errors, &source), diag::MAX_DIAGNOSTICS);
                let truncated = diagnostics.len() < total;
                Envelope::new(Verdict::Fail, summary)
                    .with_diagnostics(diagnostics)
                    .truncated(truncated)
                    .with_error(ErrorInfo::domain(
                        first_code,
                        "the Axle code is rejected by sema",
                    ))
            }
        }
    }

    /// One line naming the phase that failed — what a matrix cell reports
    /// instead of a whole diagnostic set it has no room to print.
    pub fn summary_line(self) -> String {
        self.into_envelope().summary
    }

    /// The set of diagnostic codes this failure carries — the `Exxxx`
    /// codes for a sema failure, or a phase tag for the others. Drives
    /// `axle_expect_fail`'s comparison.
    pub fn codes(&self) -> Vec<String> {
        match &self.phase {
            Phase::Input { code, .. } => vec![code.clone()],
            Phase::Toolchain(_) => vec!["E_TOOLCHAIN".to_string()],
            Phase::Lex(_) => vec!["LEX".to_string()],
            Phase::Parse(_) => vec!["PARSE".to_string()],
            Phase::Sema(errors) => errors.iter().map(|e| e.code.to_string()).collect(),
        }
    }
}

/// Build a [`CompileFail`] for a code-level phase.
pub(crate) fn fail(phase: Phase, source: &str) -> CompileFail {
    CompileFail {
        phase,
        source: source.to_string(),
    }
}

/// The embedded stdlib (+ runtime) metadata, decoded once. `None` when a blob
/// is corrupt, which surfaces upstream as a `TOOLCHAIN` error and not a panic.
fn stdlib_metadata() -> Option<&'static StdlibMetadata> {
    static CELL: OnceLock<Option<StdlibMetadata>> = OnceLock::new();
    CELL.get_or_init(|| {
        let mut merged = StdlibMetadata::decode_checked(axle_stdlib::STDLIB_METADATA).ok()?;
        // Empty runtime metadata means "no runtime classes"; a non-empty blob
        // that fails to decode is corrupt.
        if !axle_runtime::RUNTIME_METADATA.is_empty() {
            let runtime = StdlibMetadata::decode_checked(axle_runtime::RUNTIME_METADATA).ok()?;
            let mut runtime_modules = runtime.modules;
            runtime_modules.extend(mem::take(&mut merged.modules));
            merged.modules = runtime_modules;
        }
        Some(merged)
    })
    .as_ref()
}

/// Run lex → parse → sema on a single source string, capturing typed
/// diagnostics. The stdlib metadata is wired as the CLI wires it and sema
/// plans against the SIMD baseline, which is what a flag-less `axle build`
/// resolves to, so results match it.
pub fn compile_once(source: &str, path: &str) -> Result<Unit, CompileFail> {
    compile_once_without(source, path, &[])
}

/// [`compile_once`], with the named transforms turned off.
///
/// The A/B knob: the only way to say what a pass bought is to compile the same
/// source without it. The plain entry point routes through here with an empty
/// slice, so the two paths cannot drift.
pub fn compile_once_without(
    source: &str,
    path: &str,
    without: &[axle_sema::Transform],
) -> Result<Unit, CompileFail> {
    compile_once_profiled(source, path, without, None)
}

/// [`compile_once_without`], reporting into a caller's profiler.
///
/// The profiler is what `axle_trace` reads for the pass order.
pub fn compile_once_profiled(
    source: &str,
    path: &str,
    without: &[axle_sema::Transform],
    profiler: Option<&axle_common::Profiler>,
) -> Result<Unit, CompileFail> {
    compile_once_for(source, path, without, profiler, &Target::default())
}

/// [`compile_once_profiled`] planned for `target`.
pub fn compile_once_for(
    source: &str,
    path: &str,
    without: &[axle_sema::Transform],
    profiler: Option<&axle_common::Profiler>,
    target: &Target,
) -> Result<Unit, CompileFail> {
    let meta = match stdlib_metadata() {
        Some(m) => m,
        None => {
            return Err(fail(
                Phase::Toolchain(
                    "embedded stdlib metadata failed to decode — reinstall axle-mcp".to_string(),
                ),
                source,
            ))
        }
    };

    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());

    let tokens = match tokenize_with_source(source, source_id) {
        Ok(t) => t,
        Err(errors) => return Err(fail(Phase::Lex(errors), source)),
    };
    let program = match axle_parser::parse(tokens) {
        Ok(p) => p,
        Err(errors) => return Err(fail(Phase::Parse(errors), source)),
    };

    let mut opts = AnalyzeOptions::with_stdlib(meta);
    opts.disabled_transforms = without;
    opts.profiler = profiler;
    opts.simd_capabilities = target.simd_capabilities();
    match axle_sema::analyze_with_opts(&program, opts) {
        Ok(hir) => {
            // The libraries the link line owes are a fact of the selected AST,
            // derived by sema — a block `@target` selects away names none.
            let link_libs = first_seen(hir.link_libs.iter().cloned());
            Ok(Unit {
                hir,
                source: source.to_string(),
                link_libs,
                lib_paths: Vec::new(),
                target: target.clone(),
            })
        }
        Err(errors) => Err(fail(Phase::Sema(errors), source)),
    }
}

/// A codegen [`Compiler`] carrying the same stdlib + runtime bitcode and the
/// same inlinable runtime leaves the `axle` CLI links for a build with no
/// target flags, so IR and binaries this server produces match the CLI's.
pub fn make_compiler(name: &str, opt: OptLevel) -> Compiler {
    Target::default().compiler(name, opt)
}

/// `compiler` carrying the embedded stdlib and runtime, as the CLI links them.
fn with_runtime(compiler: Compiler) -> Compiler {
    compiler
        .with_internal_linkage_default(DefaultLinkage::Internal)
        .with_extra_bitcode(axle_stdlib::STDLIB_BITCODE)
        .with_extra_bitcode(axle_runtime::RUNTIME_BITCODE)
        .with_native_ir_leaves(axle_runtime::RUNTIME_NATIVE_IR)
        .with_linkonce_ir_leaves(axle_runtime::RUNTIME_LINKONCE_IR)
        .with_vector_kernel_leaves(axle_runtime::RUNTIME_VECTOR_KERNEL_IR)
}

/// Render a codegen failure as a `DOMAIN` envelope with capped, structured
/// diagnostics. Shared by every emit path so the shape (and the cap) lives
/// once.
pub fn codegen_fail(errors: &[axle_codegen::CodegenError], source: &str) -> Envelope {
    let (diagnostics, total) = diag::cap(diag::from_codegen(errors, source), diag::MAX_DIAGNOSTICS);
    let truncated = diagnostics.len() < total;
    Envelope::new(Verdict::Fail, format!("{total} codegen error(s)"))
        .with_diagnostics(diagnostics)
        .truncated(truncated)
        .with_error(ErrorInfo::domain(
            "CODEGEN",
            "codegen failed on this program",
        ))
}

/// Run lex + parse only, returning the AST for the `axle_ast` view.
/// Diagnostics are captured, not printed.
pub fn parse_only(source: &str, path: &str) -> Result<axle_ast::program::Program, CompileFail> {
    let mut source_map = SourceMap::new();
    let source_id = source_map.add_file(PathBuf::from(path), source.to_string());
    let tokens = tokenize_with_source(source, source_id)
        .map_err(|errors| fail(Phase::Lex(errors), source))?;
    axle_parser::parse(tokens).map_err(|errors| fail(Phase::Parse(errors), source))
}
