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

use axle_common::target::TargetFacts;
use axle_diagnostics::{SourceMap, Span};

use axle_ast::program::Program;

use axle_lexer::tokenize_with_source;
use axle_project::manifest::Manifest;
use axle_project::unit::workspace_units;
use axle_project::version_req;
use axle_project::workspace::load_workspace;

use axle_sema::{AnalyzeOptions, CrateInput};

use super::{fail, first_seen, CompileFail, Phase, Target, Unit};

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
    let target = Target::of_args(args).map_err(input_fail)?;
    if let Some(src) = args.get("inline").and_then(Value::as_str) {
        return super::compile_once_for(src, "<inline>.axle", without, profiler, &target);
    }
    if let Some(file) = args.get("file").and_then(Value::as_str) {
        let content = fs::read_to_string(file)
            .map_err(|e| input_fail(format!("cannot read file `{file}`: {e}")))?;
        return super::compile_once_for(&content, file, without, profiler, &target);
    }
    if let Some(dir) = args.get("project").and_then(Value::as_str) {
        return compile_project(dir, without, profiler, target);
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
    target: Target,
) -> Result<Unit, CompileFail> {
    let meta = super::stdlib_metadata().ok_or_else(|| CompileFail {
        phase: Phase::Toolchain(
            "embedded stdlib metadata failed to decode — reinstall axle-mcp".to_string(),
        ),
        source: String::new(),
    })?;

    // A check is a compile, and this server compiles in-process: a project
    // pinned to another compiler version is refused here in the same words
    // the CLI refuses it, before anything parses. The server's own package
    // version is the embedded compiler's — they are built and released
    // together.
    let manifest = Manifest::load(Path::new(dir))
        .map_err(|e| input_fail(format!("cannot load project `{dir}`: {e}")))?;
    version_req::enforce(env!("CARGO_PKG_VERSION"), manifest.package.axle.as_deref()).map_err(
        |e| CompileFail {
            phase: Phase::Toolchain(e),
            source: String::new(),
        },
    )?;

    let ws = load_workspace(Path::new(dir))
        .map_err(|e| input_fail(format!("cannot load project `{dir}`: {e:?}")))?;
    // The MCP server answers questions about a build on this machine, so
    // a module tree's ports resolve for the host.
    let sources = workspace_units(&ws, &TargetFacts::host())
        .map_err(|e| input_fail(format!("cannot resolve project `{dir}`: {e:?}")))?;
    let root = ws.root;
    let manifest_libs: Vec<String> = ws
        .crates
        .iter()
        .flat_map(|c| c.libs.iter().cloned())
        .collect();
    // A manifest path is relative to the crate that wrote it; the server's own
    // working directory is nothing the project named.
    let lib_paths = first_seen(ws.crates.iter().flat_map(|c| {
        c.lib_paths
            .iter()
            .map(|p| c.manifest_dir.join(p).to_string_lossy().into_owned())
    }));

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
        }
        crate_inputs.push(CrateInput {
            id: cu.id,
            name: cu.name.clone(),
            deps: cu.deps.clone(),
            is_root: cu.id == root,
            program: Program::new(declarations, span),
        });
    }

    let mut opts = AnalyzeOptions::with_stdlib(meta);
    opts.disabled_transforms = without;
    opts.profiler = profiler;
    opts.simd_capabilities = target.simd_capabilities();
    match axle_sema::analyze_workspace(&crate_inputs, opts) {
        Ok(hir) => {
            // The manifest's `[link]` first, then the libraries the selected
            // AST names — sema derives the second list, so a block `@target`
            // selects away contributes nothing.
            let link_libs = first_seen(
                manifest_libs
                    .into_iter()
                    .chain(hir.link_libs.iter().cloned()),
            );
            Ok(Unit {
                hir,
                source: root_src,
                link_libs,
                lib_paths,
                target,
            })
        }
        Err(errors) => Err(fail(Phase::Sema(errors), &root_src)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::{env, fs, process};

    use serde_json::json;

    use super::*;

    /// A fresh project directory holding `manifest` and `src/main.axle`.
    fn project(tag: &str, manifest: &str, main: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("axle_mcp_{tag}_{}", process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).expect("the temp dir is writable");
        fs::write(dir.join("axle.toml"), manifest).expect("the manifest is writable");
        fs::write(dir.join("src").join("main.axle"), main).expect("the entry is writable");
        dir
    }

    /// A project pinned to another compiler version is refused before
    /// anything parses. The server compiles in-process, so the CLI's
    /// refusal is the server's — and it is a toolchain verdict: the
    /// embedded compiler is the wrong one for this project.
    #[test]
    fn test_compile_input_project_pinned_to_another_version_is_refused_before_parsing() {
        let dir = project(
            "pin",
            "[package]\nname = \"pinned\"\naxle = \">=9.99\"\n",
            "fn main() : void {}\n",
        );
        let fail = match compile_input(&json!({ "project": dir.to_string_lossy() })) {
            Err(f) => f,
            Ok(_) => panic!("a project pinned away must not compile"),
        };
        let Phase::Toolchain(message) = fail.phase else {
            panic!("a pinned-away project is a toolchain refusal, not another phase");
        };
        assert!(
            message.contains("project requires axle >=9.99"),
            "the refusal names the requirement, got: {message}"
        );
    }

    /// A project's link line is the manifest's `[link]` and the program's own
    /// `extern "C" from` blocks together, as the CLI builds it: a unit that
    /// dropped either links a binary with undefined symbols.
    #[test]
    fn test_compile_input_project_carries_manifest_and_source_link_libs() {
        let dir = project(
            "link_libs",
            "[package]\nname = \"linked\"\nversion = \"0.1.0\"\n\n\
             [link]\nlibs = [\"winmm\", \"m\"]\npaths = [\"native/lib\"]\n",
            "extern \"C\" from \"m\" {\n    fn fabs(v : f64) : f64;\n}\n\n\
             fn main() : i32 {\n    return 0;\n}\n",
        );
        let unit = match compile_input(&json!({ "project": dir.to_string_lossy() })) {
            Ok(unit) => unit,
            Err(_) => panic!("the fixture project must compile"),
        };
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(unit.link_libs, vec!["winmm".to_string(), "m".to_string()]);
        assert_eq!(unit.lib_paths.len(), 1, "{:?}", unit.lib_paths);
        let searched = Path::new(&unit.lib_paths[0]);
        assert!(
            searched.is_absolute() && searched.ends_with("native/lib"),
            "a manifest path is resolved against its crate, not the server: {searched:?}"
        );
    }
}
