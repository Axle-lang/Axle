//! `axle build` — compile a `.axle` source to the requested artefact
//! (binary / IR / bitcode / asm / object / HIR / AST dump).

use std::fs;
use std::path::Path;

use axle_cli::manifest::Manifest;
use axle_cli::pipeline::{EmitKind, PipelineOptions};
use axle_cli::{build_cache, pipeline, port_audit, project};
use axle_codegen::OptLevel;
use axle_project::{version_req, ActivePorts};

use super::{DEFAULT_OPT_LEVEL, DEFAULT_RELEASE_OPT_LEVEL};

/// What the command line asked a project build to be, before the
/// manifest's `[profile]` table and `[package] axle` requirement get
/// their say.
#[derive(Debug, Default)]
pub(crate) struct BuildIntent {
    /// The optimisation level the user named explicitly (`-O`, or the
    /// legacy `--optimize`). Always wins over any profile.
    pub cli_opt: Option<u8>,
    /// `--release`: `[profile.release]` governs instead of
    /// `[profile.dev]`, and defaults to the release level.
    pub release: bool,
    /// Link libraries the command line supplied, on top of every crate's
    /// own `[link]` section.
    pub extra_libs: Vec<String>,
    /// Library search directories the command line supplied.
    pub extra_paths: Vec<String>,
}

impl BuildIntent {
    /// Fold the manifest's `[profile]` into `opts`, in the order every driver
    /// shares: an explicit `-O` always wins; otherwise the mode's `[profile]`
    /// section; otherwise the mode's default — the plain-build level for a plain
    /// build, the release level for `--release`. The CPU and its features follow
    /// the same order: a flag, else the profile, else the target's portable
    /// baseline that the pipeline applies.
    ///
    /// One owner for what a build and a check both ask, because sema reads the
    /// optimisation level and the machine's vector widths from these options: a
    /// check that skipped the profile would answer about a program nobody builds.
    pub(crate) fn apply_profile(&self, manifest: &Manifest, opts: &mut PipelineOptions) {
        let section = if self.release {
            manifest.profile.release.as_ref()
        } else {
            manifest.profile.dev.as_ref()
        };
        opts.opt_level = OptLevel::from_u8(self.cli_opt.unwrap_or_else(|| {
            section
                .and_then(|s| s.opt_level)
                .unwrap_or_else(|| self.mode_default_level())
        }));
        if opts.target_cpu.is_none() {
            opts.target_cpu = section.and_then(|s| s.target_cpu.clone());
        }
        if opts.target_features.is_none() {
            opts.target_features = section.and_then(|s| s.target_features.clone());
        }
    }

    /// The level the command line settled on: an explicit `-O`, else the
    /// mode's default. A build that reads no manifest — a single file —
    /// compiles at exactly this level.
    pub(crate) fn cli_level(&self) -> u8 {
        self.cli_opt.unwrap_or_else(|| self.mode_default_level())
    }

    /// The level the mode compiles at when nobody named one: the release
    /// level under `--release`, the plain-build default otherwise.
    pub(crate) fn mode_default_level(&self) -> u8 {
        if self.release {
            DEFAULT_RELEASE_OPT_LEVEL
        } else {
            DEFAULT_OPT_LEVEL
        }
    }
}

/// Whether a build may skip itself when the stamp beside its output names the
/// same inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuildCache {
    /// `--incremental`: an up-to-date stamp skips codegen and the link.
    Reuse,
    /// Every build compiles.
    Rebuild,
}

impl BuildCache {
    /// The cache `--incremental` asks for.
    pub(crate) fn of_flag(incremental: bool) -> Self {
        if incremental {
            BuildCache::Reuse
        } else {
            BuildCache::Rebuild
        }
    }
}

pub(crate) fn build_command(
    input: &Path,
    output: &str,
    emit: EmitKind,
    opts: PipelineOptions,
    cache: BuildCache,
) -> Result<(), String> {
    // Resolve local sibling-module imports into one translation unit (a
    // single-file program is returned unchanged); lex / parse errors are
    // printed by the resolver.
    //
    // A file inside a project roots at that project's `src/` and reaches its
    // seams through the port this build compiles; one with no manifest above
    // it keeps the single-file behaviour.
    let files = project::unit_file(input, &opts.target_facts()).map_err(|_| String::new())?;

    // Create the output's parent directory (`-o out/x.ll` with no `out/`)
    // before emitting, mirroring the project build.
    ensure_output_parent(output)?;

    // The cache key is derived from the fully-resolved source (so a sibling
    // edit is seen) plus every codegen-affecting option; a cache hit skips
    // the expensive codegen + link. A miss always rebuilds.
    let cache_key =
        (cache == BuildCache::Reuse).then(|| build_cache::build_key(&files, output, emit, &opts));
    let hit = cached_emit(cache_key.as_deref(), output, || {
        pipeline::compile_emit_unit(&files, output, emit, opts).map_err(|_| String::new())
    })?;

    report(hit);
    Ok(())
}

/// Skip when the stamp beside `output` names this exact `key`; otherwise run
/// `emit` and stamp the result. Returns whether the build was skipped.
///
/// One place for the skip/stamp order, shared by all three build paths: the
/// stamp is written **after** a successful emit, because a stamp recorded
/// beside a failed or absent artefact would name a build that never happened —
/// and this cache's whole contract is that it can cost a needless rebuild but
/// never serve a stale artefact. A stamp that cannot be written forfeits the
/// next skip and nothing else, so it warns rather than failing the build.
fn cached_emit(
    key: Option<&str>,
    output: &str,
    emit: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if let Some(key) = key {
        if build_cache::up_to_date(output, key) {
            return Ok(true);
        }
    }
    emit()?;
    if let Some(key) = key {
        if let Err(e) = build_cache::record(output, key) {
            eprintln!("warning: could not write build cache stamp: {e}");
        }
    }
    Ok(false)
}

/// The one line a finished build prints, in the two words that distinguish a
/// skip from an emit — the only signal a caller has that the cache answered.
fn report(cache_hit: bool) {
    use colored::*;
    if cache_hit {
        println!("{}", "✓ Up to date (cached)".green());
    } else {
        println!("{}", "✓ Build successful".green());
    }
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
        EmitKind::Decisions => format!("{}.decisions", name),
    };
    format!("target/{}", file)
}

/// Create the parent directory of an output artefact (`-o dir/x` with no
/// `dir/`) before emitting. A bare filename has an empty parent and is a
/// no-op. Shared by the single-file and project build paths so the
/// "cannot create" wording lives in one place.
fn ensure_output_parent(out: &str) -> Result<(), String> {
    match Path::new(out).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => fs::create_dir_all(parent)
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
    cache: BuildCache,
    intent: &BuildIntent,
) -> Result<String, String> {
    let manifest = Manifest::load(project_dir)?;

    // Before anything parses: a project pinned to another compiler version
    // would otherwise fail somewhere unhelpful inside sema. The same
    // refusal every compiling driver hands back, in the same words.
    version_req::enforce(
        env!("AXLE_VERSION_STRING"),
        manifest.package.axle.as_deref(),
    )?;

    intent.apply_profile(&manifest, &mut opts);

    // The crate graph: the root package plus every transitive path
    // dependency (and `[workspace]` member), dependency-first.
    let ws = project::load_workspace_with_features(project_dir, &opts.features)
        .map_err(|_| String::new())?;

    // Native libraries: the union over every crate in the build, plus the
    // CLI-supplied extras.
    opts.link_libs = ws
        .crates
        .iter()
        .flat_map(|c| c.libs.iter().cloned())
        .chain(intent.extra_libs.iter().cloned())
        .collect();
    opts.lib_paths = ws
        .crates
        .iter()
        .flat_map(|c| c.lib_paths.iter().cloned())
        .chain(intent.extra_paths.iter().cloned())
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
    let root_ports = ActivePorts::select(root.ports.clone(), &root_facts)
        .map_err(|e| project::describe_ports(&root.manifest_dir, &e))?;
    // The checks that do not need a translation unit, over **every**
    // crate: the crate that declares the ports is usually the dependency
    // — a platform library declares them all, and the program that uses
    // it declares none.
    port_audit::declared_directories(&ws)?;
    port_audit::promised_coverage(&ws)?;

    let hit = if ws.crates.len() == 1 {
        // Single crate, no dependencies — the local-merge path.
        let entry = manifest.entry_path(project_dir);
        let (files, seams) =
            project::unit_with_seams(&entry, &root_ports).map_err(|_| String::new())?;
        port_audit::completeness(root, &root.ports, &seams)?;
        let cache_key =
            (cache == BuildCache::Reuse).then(|| build_cache::build_key(&files, &out, emit, &opts));
        cached_emit(cache_key.as_deref(), &out, || {
            pipeline::compile_emit_unit(&files, &out, emit, opts).map_err(|_| String::new())
        })?
    } else {
        // Multi-crate: each crate keeps its own namespace; sema resolves
        // cross-crate `use` and mangles per-crate symbols.
        let sources = project::resolve_workspace(&ws, &facts).map_err(|_| String::new())?;
        for crate_source in &sources {
            let Some(node) = ws.crates.iter().find(|c| c.id == crate_source.id) else {
                continue;
            };
            port_audit::completeness(node, &crate_source.ports, &crate_source.seams)?;
        }
        // Resolution runs before the cache is consulted so the key is the
        // crate graph as it stands on disk *now*: an edit in any member — not
        // only the root — is seen. Resolving costs a parse per crate; what it
        // guards is codegen and the link.
        let cache_key = (cache == BuildCache::Reuse).then(|| {
            build_cache::workspace_key(
                &sources,
                ws.root,
                &project_dir.to_string_lossy(),
                &out,
                emit,
                &opts,
            )
        });
        cached_emit(cache_key.as_deref(), &out, || {
            pipeline::compile_workspace_emit(&sources, ws.root, &out, emit, &opts)
                .map_err(|_| String::new())
        })?
    };

    report(hit);
    Ok(out)
}
