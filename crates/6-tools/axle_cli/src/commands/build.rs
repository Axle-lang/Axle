//! `axle build` — compile a `.axle` source to the requested artefact
//! (binary / IR / bitcode / asm / object / HIR / AST dump).

use axle_cli::manifest::Manifest;
use axle_cli::pipeline;
use axle_cli::pipeline::{EmitKind, PipelineOptions};
use std::path::Path;

pub(crate) fn build_command(
    input: &Path,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
    incremental: bool,
) -> Result<(), String> {
    // Resolve local sibling-module imports into one translation unit
    // (a single-file program is returned unchanged). Lex / parse errors
    // in any module are printed by the resolver itself.
    // Named directly, but resolved as what it is: a file inside a project
    // roots at that project's `src/` and reaches its seams through the
    // port this build compiles. A file with no manifest above it keeps the
    // single-file behaviour it always had.
    let source =
        axle_cli::project::resolve_file(input, &opts.target_facts()).map_err(|_| String::new())?;

    let path = input
        .to_str()
        .ok_or_else(|| format!("Input path is not valid UTF-8: {}", input.display()))?
        .to_string();

    // Create the output's parent directory (`-o out/x.ll` with no `out/`)
    // before emitting, mirroring the project build.
    ensure_output_parent(output)?;

    // The cache key is derived from the fully-resolved source (so a sibling
    // edit is seen) plus every codegen-affecting option; a cache hit skips
    // the expensive codegen + link. A miss always rebuilds.
    let cache_key =
        incremental.then(|| axle_cli::build_cache::build_key(&source, &path, output, emit, &opts));
    if let Some(key) = &cache_key {
        if axle_cli::build_cache::up_to_date(output, key) {
            use colored::*;
            println!("{}", "✓ Up to date (cached)".green());
            return Ok(());
        }
    }

    pipeline::compile_emit_with_opts(&source, &path, output, emit, opts)
        .map_err(|_| String::new())?;

    if let Some(key) = &cache_key {
        if let Err(e) = axle_cli::build_cache::record(output, key) {
            eprintln!("warning: could not write build cache stamp: {e}");
        }
    }

    use colored::*;
    println!("{}", "✓ Build successful".green());
    Ok(())
}

/// Default artefact path for a project build: `target/<name>` with the
/// platform/emit-appropriate extension.
fn default_project_output(name: &str, emit: EmitKind) -> String {
    let file = match emit {
        EmitKind::Binary => {
            if cfg!(windows) {
                format!("{}.exe", name)
            } else {
                name.to_string()
            }
        }
        EmitKind::Llvm => format!("{}.ll", name),
        EmitKind::LlvmRaw => format!("{}.raw.ll", name),
        EmitKind::Bitcode => format!("{}.bc", name),
        EmitKind::Asm => format!("{}.s", name),
        EmitKind::Object => {
            if cfg!(windows) {
                format!("{}.obj", name)
            } else {
                format!("{}.o", name)
            }
        }
        EmitKind::Hir => format!("{}.hir", name),
        EmitKind::Ast => format!("{}.ast", name),
        EmitKind::Header => format!("{}.h", name),
    };
    format!("target/{}", file)
}

/// Create the parent directory of an output artefact (`-o dir/x` with no
/// `dir/`) before emitting. A bare filename has an empty parent and is a
/// no-op. Shared by the single-file and project build paths so the
/// "cannot create" wording lives in one place.
fn ensure_output_parent(out: &str) -> Result<(), String> {
    match Path::new(out).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create output directory {}: {}", parent.display(), e)),
        _ => Ok(()),
    }
}

/// Build a project described by `<project_dir>/axle.toml`: merge the
/// entry and every dependency's sources into one unit, link the
/// manifest's `[link]` libraries (plus any from the CLI), and emit to
/// `target/`. Returns the artefact path.
pub(crate) fn build_project_command(
    project_dir: &Path,
    output: Option<String>,
    emit: EmitKind,
    mut opts: PipelineOptions,
    extra_libs: Vec<String>,
    extra_paths: Vec<String>,
    incremental: bool,
) -> Result<String, String> {
    let manifest = Manifest::load(project_dir)?;

    // The crate graph: the root package plus every transitive path
    // dependency (and `[workspace]` member), dependency-first.
    let ws = axle_cli::project::load_workspace_with_features(project_dir, &opts.features)
        .map_err(|_| String::new())?;

    // Native libraries: the union over every crate in the build, plus the
    // CLI-supplied extras.
    opts.link_libs = ws
        .crates
        .iter()
        .flat_map(|c| c.libs.iter().cloned())
        .chain(extra_libs)
        .collect();
    opts.lib_paths = ws
        .crates
        .iter()
        .flat_map(|c| c.lib_paths.iter().cloned())
        .chain(extra_paths)
        .collect();

    let out = output.unwrap_or_else(|| {
        project_dir
            .join(default_project_output(&manifest.package.name, emit))
            .to_string_lossy()
            .to_string()
    });
    ensure_output_parent(&out)?;

    // The root crate's one active port. Selected here rather than inside
    // the resolver because R2 / R3 are questions about the *manifest* —
    // they have an answer before any file is read, and a build that
    // cannot name its port should say so before it parses anything.
    let facts = opts.target_facts();
    let root = ws
        .crates
        .iter()
        .find(|c| c.id == ws.root)
        .ok_or_else(|| "the workspace has no root crate".to_string())?;
    let root_facts = facts.clone().with_features(root.features.clone());
    let root_ports = axle_project::ActivePorts::select(root.ports.clone(), &root_facts)
        .map_err(|e| axle_cli::project::describe_ports(&root.manifest_dir, &e))?;
    // The checks that do not need a translation unit, over **every**
    // crate: the crate that declares the ports is usually the dependency
    // — a platform library declares them all, and the program that uses
    // it declares none.
    axle_cli::port_audit::declared_directories(&ws)?;
    axle_cli::port_audit::promised_coverage(&ws)?;

    if ws.crates.len() == 1 {
        // Single crate, no dependencies — the legacy local-merge path,
        // byte-for-byte identical to before the workspace machinery.
        let entry = manifest.entry_path(project_dir);
        let (source, seams) = axle_cli::project::resolve_with_seams(&entry, &root_ports)
            .map_err(|_| String::new())?;
        axle_cli::port_audit::completeness(root, &root.ports, &seams)?;
        let path = entry.to_string_lossy().to_string();

        // Incremental caching covers the single-crate path (one resolved
        // source feeds the key). The multi-crate path is not yet wired —
        // its key would need every crate's merged source folded in.
        let cache_key = incremental
            .then(|| axle_cli::build_cache::build_key(&source, &path, &out, emit, &opts));
        if let Some(key) = &cache_key {
            if axle_cli::build_cache::up_to_date(&out, key) {
                use colored::*;
                println!("{}", "✓ Up to date (cached)".green());
                return Ok(out);
            }
        }

        pipeline::compile_emit_with_opts(&source, &path, &out, emit, opts)
            .map_err(|_| String::new())?;

        if let Some(key) = &cache_key {
            if let Err(e) = axle_cli::build_cache::record(&out, key) {
                eprintln!("warning: could not write build cache stamp: {e}");
            }
        }
    } else {
        // Multi-crate: each crate keeps its own namespace; sema resolves
        // cross-crate `use` and mangles per-crate symbols.
        let sources =
            axle_cli::project::resolve_workspace(&ws, &facts).map_err(|_| String::new())?;
        for crate_source in &sources {
            let Some(node) = ws.crates.iter().find(|c| c.id == crate_source.id) else {
                continue;
            };
            axle_cli::port_audit::completeness(node, &crate_source.ports, &crate_source.seams)?;
        }
        pipeline::compile_workspace_emit(&sources, ws.root, &out, emit, &opts)
            .map_err(|_| String::new())?;
    }

    use colored::*;
    println!("{}", "✓ Build successful".green());
    Ok(out)
}
