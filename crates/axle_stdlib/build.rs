//! `axle_stdlib` build script. Runs the stdlib build pipeline
//! whenever cargo builds this crate.
//!
//! Rules:
//!
//! - Every `axle/*.axle` file must lex + parse cleanly, pass sema,
//!   and emit valid bitcode.
//! - Every `native/*.rs` file must parse as Rust (`syn`), and the
//!   set of `#[axle_native]` functions it exports must match the
//!   `native fn` declarations in its matching `.axle` sibling.
//!
//! Contract: if `cargo build -p axle_stdlib` succeeds, the stdlib
//! is functional by construction. Any divergence (Axle parse error,
//! Rust parse error, `.axle`/native/* coherence mismatch) causes
//! `cargo build` to exit non-zero with an actionable message.
//!
//! Split into per-concern submodules under [`build_modules`]
//! (audit V2 phase 3 #15):
//!
//! * [`build_modules::metadata`]    — HIR → `StdlibMetadata`
//!   serialization, prelude TOML parsing, internal-role mapping.
//! * [`build_modules::native_scan`] — Rust-side `#[axle_native]`
//!   extraction + cross-checking against `.axle` declarations.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Per-module map: HIR-visible function name → declared `throws`
/// class names. Built from the **AST** (where `throws` entries are
/// plain identifiers) rather than the sema'd HIR, because each
/// stdlib module is compiled in isolation — a cross-module
/// exception class like `NoSuchElementException` (in `std/lang`)
/// can't be resolved while compiling `collections.axle`, so the HIR
/// `throws` list degrades to `HirType::Error`. The names survive in
/// the AST and are re-resolved on the user-compilation side.
type ModuleThrows = HashMap<String, Vec<String>>;

#[path = "build_modules/metadata.rs"]
mod metadata;
#[path = "build_modules/native_scan.rs"]
mod native_scan;

fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=native/");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_modules/");

    if let Err(e) = run_pipeline() {
        // Any divergence kills the build. `panic!` from a build
        // script is the idiomatic way to surface a fatal message
        // with cargo's `error:` prefix.
        panic!("axle_stdlib build pipeline failed:\n{}", e);
    }
}

#[derive(Debug)]
pub(crate) struct BuildError(pub(crate) String);

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<std::io::Error> for BuildError {
    fn from(e: std::io::Error) -> Self {
        BuildError(e.to_string())
    }
}

impl From<String> for BuildError {
    fn from(s: String) -> Self {
        BuildError(s)
    }
}

impl From<&str> for BuildError {
    fn from(s: &str) -> Self {
        BuildError(s.to_string())
    }
}

/// One `(axle/io.axle, native/io.rs)` pairing discovered by the
/// enumerator.
#[derive(Debug)]
struct ModuleSource {
    module_path: String,
    axle_file: PathBuf,
    native_file: Option<PathBuf>,
}

fn run_pipeline() -> Result<(), BuildError> {
    let modules = enumerate_stdlib_modules()?;
    let mut issues: Vec<String> = Vec::new();
    let mut compiled: Vec<(String, axle_hir::HirProgram, ModuleThrows)> = Vec::new();

    for m in &modules {
        match parse_axle_file(&m.axle_file) {
            Err(e) => {
                issues.push(format!("parsing {}: {}", m.axle_file.display(), e));
                // Keep scanning other modules; skip the coherence
                // check for this one because we don't have a usable
                // `.axle` to compare against.
                continue;
            }
            Ok((hir, throws)) => compiled.push((m.module_path.clone(), hir, throws)),
        }
        if let Some(native) = &m.native_file {
            // A module's `native fn`s may be satisfied by symbols in
            // its direct `.rs` pair OR by any sibling `.rs` in the
            // same group dir — e.g. generic instantiations for
            // `axle/collections/collections.axle` live in
            // `native/collections/generic.rs`. The FFI namespace
            // (`__axle_stdlib_{stem}_…`) prevents cross-module
            // collisions, so the broader scan stays safe.
            let mut rust_symbols = HashSet::new();
            let to_scan = native_files_for(native);
            for path in &to_scan {
                match native_scan::extract_axle_native_symbols(path) {
                    Ok(syms) => rust_symbols.extend(syms),
                    Err(e) => issues.push(format!("scanning {}: {}", path.display(), e)),
                }
            }
            if let Err(e) =
                native_scan::validate_coherence(&m.module_path, &m.axle_file, &rust_symbols)
            {
                issues.push(e.0);
            }
        }
    }

    // Heartbeat so `cargo build -v` shows the pipeline ran.
    println!(
        "cargo:rustc-env=AXLE_STDLIB_MODULES={}",
        modules
            .iter()
            .map(|m| m.module_path.as_str())
            .collect::<Vec<_>>()
            .join(",")
    );

    // Emit `stdlib.bc` and `stdlib_meta.bin` next to the staticlib
    // so downstream consumers (`axle_cli::pipeline`, soak tests)
    // can `include_bytes!` them.
    if issues.is_empty() {
        emit_stdlib_artifacts(&compiled)?;
        Ok(())
    } else {
        Err(BuildError(format!(
            "{} stdlib divergence(s):\n  - {}",
            issues.len(),
            issues.join("\n  - "),
        )))
    }
}

/// Compile each sema-clean module to LLVM bitcode, merge the N
/// blobs into a single `stdlib.bc`, and serialize `StdlibMetadata`
/// to `stdlib_meta.bin`. Both land in `$OUT_DIR` and are surfaced
/// via `cargo:rustc-env` so consumers know where to
/// `include_bytes!` them from.
fn emit_stdlib_artifacts(
    compiled: &[(String, axle_hir::HirProgram, ModuleThrows)],
) -> Result<(), BuildError> {
    use axle_codegen::Compiler;

    let out_dir = env_path("OUT_DIR")?;

    // One bitcode per module. A codegen failure kills the build:
    // the stdlib must codegen cleanly to be trusted as a link-time
    // artefact.
    //
    // Before handing the HIR to codegen we rewrite every top-level
    // function's name to its mangled FFI symbol. Reasons:
    //
    // - native fns point to Rust `#[axle_native]` exports whose
    //   names are `__axle_stdlib_{module}_{symbol}` by contract.
    // - non-native stdlib fns (factories, glue) must live in the
    //   same namespace so two modules can reuse short names
    //   (`fileNew`, `socketNew`) without colliding at merge time.
    let mut per_module: Vec<(String, Vec<u8>)> = Vec::with_capacity(compiled.len());
    for (module_path, hir, _throws) in compiled {
        let mut mangled = hir.clone();
        rewrite_stdlib_names(&mut mangled, module_path);
        let bytes = Compiler::new(module_path)
            .compile_hir_to_bitcode(&mangled)
            .map_err(|errs| {
                let preview: Vec<String> =
                    errs.iter().take(3).map(|e| format!("{:?}", e)).collect();
                BuildError(format!(
                    "compile_hir_to_bitcode({}) failed ({} errors): {}",
                    module_path,
                    errs.len(),
                    preview.join(" | "),
                ))
            })?;
        per_module.push((module_path.clone(), bytes));
    }
    let refs: Vec<&[u8]> = per_module.iter().map(|(_, v)| v.as_slice()).collect();
    let merged = Compiler::new("axle_stdlib")
        .merge_bitcodes(&refs)
        .map_err(|errs| BuildError(format!("merge_bitcodes failed: {:?}", errs)))?;
    println!(
        "cargo:rustc-env=AXLE_STDLIB_BC_MODULES={}",
        per_module
            .iter()
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>()
            .join(","),
    );
    let bc_path = out_dir.join("stdlib.bc");
    fs::write(&bc_path, &merged)
        .map_err(|e| BuildError(format!("write {}: {}", bc_path.display(), e)))?;
    println!("cargo:rustc-env=AXLE_STDLIB_BC_PATH={}", bc_path.display());

    // Metadata — minimal but typed. Each module gets its function
    // names, flagged `is_native` where the FFI symbol is known.
    let metadata = metadata::build_stdlib_metadata(compiled);
    let meta_bytes = bincode::serialize(&metadata)
        .map_err(|e| BuildError(format!("serialize stdlib metadata: {}", e)))?;
    let meta_path = out_dir.join("stdlib_meta.bin");
    fs::write(&meta_path, &meta_bytes)
        .map_err(|e| BuildError(format!("write {}: {}", meta_path.display(), e)))?;
    println!(
        "cargo:rustc-env=AXLE_STDLIB_META_PATH={}",
        meta_path.display()
    );

    Ok(())
}

/// Rewrite every HIR function name in a stdlib module to its
/// mangled FFI symbol. Applies to native and non-native functions
/// alike: the stdlib is one flat namespace
/// (`__axle_stdlib_{module}_*`) at link time.
///
/// Input shapes (as emitted by `hir_builder::function`):
/// - `ClassName.method` — a class method (with implicit `self`
///   parameter). Mangled via `stdlib_symbol::mangle_method`.
/// - bare name — a top-level free function or factory. Mangled
///   via `stdlib_symbol::mangle`.
fn rewrite_stdlib_names(hir: &mut axle_hir::HirProgram, module_path: &str) {
    for f in hir.functions.iter_mut() {
        if let Some((class, method)) = f.name.split_once('.') {
            f.name = axle_common::abi::stdlib_symbol::mangle_method(module_path, class, method);
        } else {
            f.name = axle_common::abi::stdlib_symbol::mangle(module_path, &f.name);
        }
    }
}

/// Walk `axle/` recursively and pair every `.axle` with its
/// `native/<group>/<stem>.rs` sibling. The on-disk layout groups
/// modules by domain (`axle/text/`, `axle/io/`, `axle/system/`, …)
/// so the source tree stays navigable; the user-visible module
/// path stays `std/<stem>` regardless of group, which keeps the
/// FFI mangling and the prelude / metadata schemas unchanged.
fn enumerate_stdlib_modules() -> Result<Vec<ModuleSource>, BuildError> {
    let manifest_dir = env_path("CARGO_MANIFEST_DIR")?;
    let axle_dir = manifest_dir.join("axle");
    let native_dir = manifest_dir.join("native");

    let mut modules = Vec::new();
    walk_axle_dir(&axle_dir, &native_dir, &mut modules)?;
    modules.sort_by(|a, b| a.module_path.cmp(&b.module_path));
    Ok(modules)
}

fn walk_axle_dir(
    axle_dir: &Path,
    native_dir: &Path,
    out: &mut Vec<ModuleSource>,
) -> Result<(), BuildError> {
    for entry in fs::read_dir(axle_dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            walk_axle_dir(&path, native_dir, out)?;
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("axle") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // Native pair lives at `native/<group>/<stem>.rs` where
        // `<group>` mirrors the `.axle`'s parent dir name (relative
        // to `axle/`). The user-facing module path also mirrors the
        // group, so `axle/text/regex.axle` → `std/text/regex`. Files
        // directly under `axle/` keep the legacy flat form
        // (`std/<stem>`, `native/<stem>.rs`).
        let group = path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .filter(|g| *g != "axle");
        let native_file = match group {
            Some(g) => native_dir.join(g).join(format!("{}.rs", stem)),
            None => native_dir.join(format!("{}.rs", stem)),
        };
        // When the stem matches the group name, collapse the path:
        // `axle/concurrent/concurrent.axle` is the umbrella module
        // for the `concurrent` group, reachable as `std/concurrent`.
        // Sub-modules in the same group (e.g. `axle/io/path.axle`)
        // keep the full `std/<group>/<stem>` spelling.
        let module_path = match group {
            Some(g) if g == stem => format!("std/{}", g),
            Some(g) => format!("std/{}/{}", g, stem),
            None => format!("std/{}", stem),
        };
        out.push(ModuleSource {
            module_path,
            axle_file: path,
            native_file: native_file.exists().then_some(native_file),
        });
    }
    Ok(())
}

/// Run lexer, parser, and sema typecheck on an `.axle` file. Each
/// stage is a hard gate: any failure kills the build.
///
/// Sema sees runtime metadata so cross-crate references like
/// `class IOException extends Exception` (where `Exception` lives
/// in `axle_runtime/axle/lang.axle`) resolve cleanly.
fn parse_axle_file(path: &Path) -> Result<(axle_hir::HirProgram, ModuleThrows), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = axle_lexer::tokenize(&text).map_err(|errs| format!("lex errors: {:?}", errs))?;
    let program = axle_parser::parse(tokens).map_err(|errs| format!("parse errors: {:?}", errs))?;
    // Capture `throws` class names from the AST before sema — see
    // `ModuleThrows`.
    let throws = collect_throws_names(&program);
    let runtime_meta = runtime_metadata();
    let opts = match runtime_meta {
        Some(m) => axle_sema::AnalyzeOptions::for_stdlib_with(m),
        None => axle_sema::AnalyzeOptions::for_stdlib(),
    };
    let hir = axle_sema::analyze_with_opts(&program, opts).map_err(|errs| {
        let preview: Vec<String> = errs.iter().take(5).map(|e| format!("{}", e)).collect();
        format!(
            "sema errors ({} total, first {}):\n    {}",
            errs.len(),
            preview.len(),
            preview.join("\n    "),
        )
    })?;
    Ok((hir, throws))
}

/// Walk a parsed `.axle` AST and collect each function's declared
/// `throws` class names, keyed by the HIR-visible function name:
/// free functions under their bare name, class methods under
/// `"Class.method"` (matching `HirFunctionExport.name`).
fn collect_throws_names(program: &axle_ast::Program) -> ModuleThrows {
    use axle_ast::{AxleType, ClassMember, DeclarationKind};

    fn throw_names(throws: &[AxleType]) -> Vec<String> {
        throws
            .iter()
            .filter_map(|t| match t {
                AxleType::Named { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    let mut map = ModuleThrows::new();
    for decl in &program.declarations {
        match &decl.kind {
            DeclarationKind::Function(f) => {
                if !f.throws.is_empty() {
                    map.insert(f.name.clone(), throw_names(&f.throws));
                }
            }
            DeclarationKind::Class(c) => {
                for member in &c.members {
                    if let ClassMember::Method(m) = member {
                        if !m.throws.is_empty() {
                            map.insert(format!("{}.{}", c.name, m.name), throw_names(&m.throws));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    map
}

/// One-shot loader for `axle_runtime::RUNTIME_METADATA`. Returns
/// `None` when the runtime ships no classes (empty blob). Cached
/// so repeated `parse_axle_file` calls don't redeserialise the
/// same bytes.
fn runtime_metadata() -> Option<&'static axle_hir::stdlib_metadata::StdlibMetadata> {
    use std::sync::OnceLock;
    static CELL: OnceLock<Option<axle_hir::stdlib_metadata::StdlibMetadata>> = OnceLock::new();
    CELL.get_or_init(|| {
        if axle_runtime::RUNTIME_METADATA.is_empty() {
            return None;
        }
        bincode::deserialize::<axle_hir::stdlib_metadata::StdlibMetadata>(
            axle_runtime::RUNTIME_METADATA,
        )
        .ok()
    })
    .as_ref()
}

/// All `.rs` files whose `#[axle_native]` symbols may satisfy
/// `native fn`s in the same module group. Always includes `path`
/// itself; for files inside a group dir (`native/<group>/foo.rs`),
/// also returns every other `.rs` in that dir.
fn native_files_for(path: &Path) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    if let Some(dir) = path.parent() {
        if let Ok(entries) = fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p == path {
                    continue;
                }
                let is_rs = p.extension().and_then(|s| s.to_str()) == Some("rs");
                let is_mod = p.file_stem().and_then(|s| s.to_str()) == Some("mod");
                if is_rs && !is_mod {
                    out.push(p);
                }
            }
        }
    }
    out
}

fn env_path(key: &str) -> Result<PathBuf, BuildError> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .ok_or_else(|| BuildError(format!("missing env var {}", key)))
}
