//! Layer: L4 — Handlers.
//!
//! Unifies the three input shapes an agent can hand a compile tool —
//! `{inline}` a snippet, `{file}` a single `.axle`, or `{project}` a
//! directory with an `axle.toml` — into one analysed [`Unit`]. Inline and
//! file route through [`super::compile_once`]; project mirrors the CLI's
//! `load_workspace → workspace_units → analyze_workspace` chain.
//!
//! Entry: `compile_input(args)` reads the request's JSON arguments and
//! returns the analysed HIR or a [`CompileFail`].

use std::fs;
use std::path::Path;

use serde_json::Value;

use axle_ast::Program;
use axle_common::target::TargetFacts;
use axle_diagnostics::{SourceMap, Span};

use axle_lexer::tokenize_with_source;
use axle_project::{load_workspace, workspace_units};
use axle_sema::{AnalyzeOptions, CrateInput};

use super::{fail, CompileFail, Phase, Unit};

/// Build a `TOOL`-class input failure (bad path / missing argument).
fn input_fail(message: String) -> CompileFail {
    CompileFail {
        phase: Phase::Input {
            code: "E_BAD_INPUT".to_string(),
            message,
        },
        source: String::new(),
    }
}

/// Resolve the request's `input` into an analysed [`Unit`]. Exactly one
/// of `inline` / `file` / `project` must be present.
pub fn compile_input(args: &Value) -> Result<Unit, CompileFail> {
    compile_input_profiled(args, None)
}

/// [`compile_input`], reporting into a caller's profiler.
///
/// Every tool resolves its input here, including the ones that also want the
/// pass order. A tool reading `inline` itself would advertise `file` and
/// `project` in its schema — `input_props` puts them there — and silently
/// compile nothing when given one.
pub fn compile_input_profiled(
    args: &Value,
    profiler: Option<&axle_common::Profiler>,
) -> Result<Unit, CompileFail> {
    compile_input_with(args, &[], profiler)
}

/// [`compile_input`] with the transforms `without` left out — for a tool that
/// reads the program as the author wrote it rather than as it was rewritten.
pub fn compile_input_without(
    args: &Value,
    without: &[axle_sema::Transform],
) -> Result<Unit, CompileFail> {
    compile_input_with(args, without, None)
}

fn compile_input_with(
    args: &Value,
    without: &[axle_sema::Transform],
    profiler: Option<&axle_common::Profiler>,
) -> Result<Unit, CompileFail> {
    if let Some(src) = args.get("inline").and_then(Value::as_str) {
        return super::compile_once_profiled(src, "<inline>.axle", without, profiler);
    }
    if let Some(file) = args.get("file").and_then(Value::as_str) {
        let content = fs::read_to_string(file)
            .map_err(|e| input_fail(format!("cannot read file `{file}`: {e}")))?;
        return super::compile_once_profiled(&content, file, without, profiler);
    }
    if let Some(dir) = args.get("project").and_then(Value::as_str) {
        return compile_project(dir, without, profiler);
    }
    Err(input_fail(
        "input must specify one of `inline`, `file`, or `project`".to_string(),
    ))
}

/// Compile a multi-crate project directory into one merged HIR, capturing
/// typed diagnostics against the offending crate's source.
fn compile_project(
    dir: &str,
    without: &[axle_sema::Transform],
    profiler: Option<&axle_common::Profiler>,
) -> Result<Unit, CompileFail> {
    let meta = super::stdlib_metadata().ok_or_else(|| CompileFail {
        phase: Phase::Toolchain(
            "embedded stdlib metadata failed to decode — reinstall axle-mcp".to_string(),
        ),
        source: String::new(),
    })?;

    let ws = load_workspace(Path::new(dir))
        .map_err(|e| input_fail(format!("cannot load project `{dir}`: {e:?}")))?;
    // The MCP server answers questions about a build on this machine, so
    // a module tree's ports resolve for the host.
    let sources = workspace_units(&ws, &TargetFacts::host())
        .map_err(|e| input_fail(format!("cannot resolve project `{dir}`: {e:?}")))?;
    let root = ws.root;

    let mut crate_inputs = Vec::with_capacity(sources.len());
    let mut root_src = String::new();
    // One map for the whole workspace: a fresh one per crate hands them
    // all `SourceId(0)`, and two files' spans stop being tellable apart.
    let mut source_map = SourceMap::new();
    for cu in &sources {
        let ids: Vec<_> = cu
            .files
            .iter()
            .map(|f| source_map.add_file(f.path.clone(), f.original.clone()))
            .collect();
        // The import walk is post-order, so a crate's entry is its *last*
        // file — the one the author named, and the text a diagnostic with
        // no file of its own frames against.
        let span = ids
            .last()
            .map(|id| Span::with_source(*id, 0, 0))
            .unwrap_or_else(|| Span::new(0, 0));
        if cu.id == root {
            if let Some(entry) = cu.files.last() {
                root_src = entry.original.clone();
            }
        }

        let mut declarations = Vec::new();
        let mut link_libs = Vec::new();
        for (f, id) in cu.files.iter().zip(&ids) {
            let tokens = match tokenize_with_source(&f.sema_source, *id) {
                Ok(t) => t,
                Err(errors) => return Err(fail(Phase::Lex(errors), &f.original)),
            };
            let mut program = match axle_parser::parse(tokens) {
                Ok(p) => p,
                Err(errors) => return Err(fail(Phase::Parse(errors), &f.original)),
            };
            declarations.append(&mut program.declarations);
            link_libs.extend(program.link_libs);
        }
        crate_inputs.push(CrateInput {
            id: cu.id,
            name: cu.name.clone(),
            deps: cu.deps.clone(),
            is_root: cu.id == root,
            program: Program::with_link_libs(declarations, span, link_libs),
        });
    }

    let mut opts = AnalyzeOptions::with_stdlib(meta);
    opts.disabled_transforms = without;
    opts.profiler = profiler;
    opts.simd_capabilities = Some(axle_codegen::host_simd_capabilities());
    match axle_sema::analyze_workspace(&crate_inputs, opts) {
        Ok(hir) => Ok(Unit {
            hir,
            source: root_src,
        }),
        Err(errors) => Err(fail(Phase::Sema(errors), &root_src)),
    }
}
