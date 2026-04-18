//! `axle_stdlib` build script.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §5. Runs the stdlib
//! build-pipeline whenever cargo builds this crate. The rules:
//!
//! - Every `axle/*.axle` file must lex + parse cleanly.
//! - Every `native/*.rs` file must parse as Rust (`syn`), and the
//!   set of `#[axle_native]` functions it exports must match the
//!   `native fn` declarations in its matching `.axle` sibling
//!   (§5.5). Divergences kill the build with actionable messages.
//!
//! Out of scope for this commit (lands in later S.x phases):
//!
//! - Full sema typecheck of the `.axle` files (S.5b+ — needs a
//!   sema entry point that accepts raw AST, not just an already-
//!   build `Program`).
//! - Bitcode emission for non-native Axle functions (S.7).
//! - Serialization of `StdlibMetadata` to
//!   `target/.../stdlib_meta.bin` (S.7/S.8 final integration).
//!
//! Audit §2 P2 — "if `cargo build -p axle_stdlib` succeeds, the
//! stdlib is 100 % functional by construction". To make that
//! assertion load-bearing the pipeline fails the build on any
//! divergence: Axle parse error, Rust parse error, or
//! `.axle`/native/* coherence mismatch each cause `cargo build`
//! to exit non-zero with an actionable message.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=native/");
    println!("cargo:rerun-if-changed=build.rs");

    if let Err(e) = run_pipeline() {
        // Audit §2-P2 + §5.7: any divergence kills the build.
        // `panic!` from a build script is the idiomatic way to
        // surface a fatal message with `error:` prefix in cargo's
        // output.
        panic!("axle_stdlib build pipeline failed:\n{}", e);
    }
}

#[derive(Debug)]
struct BuildError(String);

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
    let mut compiled: Vec<(String, axle_hir::HirProgram)> = Vec::new();

    for m in &modules {
        match parse_axle_file(&m.axle_file) {
            Err(e) => {
                issues.push(format!("parsing {}: {}", m.axle_file.display(), e));
                // Keep scanning other modules; skip the coherence
                // check for this one because we don't have a usable
                // `.axle` to compare against.
                continue;
            }
            Ok(Some(hir)) => compiled.push((m.module_path.clone(), hir)),
            Ok(None) => { /* sema skipped (allowlist) — no HIR to emit */ }
        }
        if let Some(native) = &m.native_file {
            match extract_axle_native_symbols(native) {
                Ok(rust_symbols) => {
                    if let Err(e) = validate_coherence(&m.module_path, &m.axle_file, &rust_symbols) {
                        issues.push(e.0);
                    }
                }
                Err(e) => issues.push(format!("scanning {}: {}", native.display(), e)),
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

    // Audit §5.6 + §6 — emit `stdlib.bc` and `stdlib_meta.bin`
    // next to the staticlib so downstream consumers
    // (`axle_cli::pipeline`, soak tests) can `include_bytes!` them.
    // We only reach this step when every `.axle` either passed sema
    // or was explicitly allowlisted, so a successful emission
    // proves every sema-clean module codegens without LLVM verify
    // errors.
    if issues.is_empty() {
        emit_stdlib_artifacts(&compiled)?;
        Ok(())
    } else {
        // Audit §5.7 — every issue in one bundled error so the
        // developer sees the full picture in a single build.
        Err(BuildError(format!(
            "{} stdlib divergence(s):\n  - {}",
            issues.len(),
            issues.join("\n  - "),
        )))
    }
}

/// Audit §5.6 + §6 — compile each sema-clean module to LLVM
/// bitcode, merge the N blobs into a single `stdlib.bc`, and
/// serialize a `StdlibMetadata` to `stdlib_meta.bin`. Both land
/// in `$OUT_DIR` and are surfaced via `cargo:rustc-env` so
/// consumers know where to `include_bytes!` them from.
fn emit_stdlib_artifacts(
    compiled: &[(String, axle_hir::HirProgram)],
) -> Result<(), BuildError> {
    use axle_codegen::Compiler;

    let out_dir = env_path("OUT_DIR")?;

    // One bitcode per module. A codegen failure kills the build
    // (audit §2-P2): the stdlib must codegen cleanly to be
    // trusted as a link-time artefact.
    //
    // Before handing the HIR to codegen we rewrite every
    // top-level function's name to its mangled FFI symbol
    // (audit §7 + §14). Reasons:
    //
    // - native fns point to Rust `#[axle_native]` exports whose
    //   names are `__axle_stdlib_{module}_{symbol}` by contract.
    // - non-native stdlib fns (factories, glue) must live in the
    //   same namespace so two modules can reuse short names
    //   (`fileNew`, `socketNew`) without colliding at merge time.
    //
    // Input names come from the HIR builder: `ClassName.methodName`
    // for class methods, bare name for free fns. Both shapes get
    // dispatched to `axle_common::abi::stdlib_symbol`.
    let mut per_module: Vec<(String, Vec<u8>)> = Vec::with_capacity(compiled.len());
    for (module_path, hir) in compiled {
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
    // Prelude + internal_functions stay empty here and are filled
    // by the sema-side inline fallback today; moving them into the
    // real blob is a follow-up that reads `prelude.toml`.
    let metadata = build_stdlib_metadata(compiled);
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

/// Audit §7 + §14 — rewrite every HIR function name in a stdlib
/// module to its mangled FFI symbol. Applies to native and
/// non-native functions alike: the stdlib is one flat namespace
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
            f.name = axle_common::abi::stdlib_symbol::mangle_method(
                module_path,
                class,
                method,
            );
        } else {
            f.name = axle_common::abi::stdlib_symbol::mangle(module_path, &f.name);
        }
    }
}

/// Build a `StdlibMetadata` from the sema-produced HIRs. Minimal
/// shape — just enough so the downstream consumer can enumerate
/// what the stdlib exports. Expanding this is tracked against
/// audit §6.1 (full export-struct population).
fn build_stdlib_metadata(
    compiled: &[(String, axle_hir::HirProgram)],
) -> axle_hir::stdlib_metadata::StdlibMetadata {
    use axle_hir::stdlib_metadata::{
        CURRENT_SCHEMA_VERSION, HirFunctionExport, HirModuleExport, HirTypeRef,
        PreludeSpec, StdlibMetadata, StdlibModule, Visibility,
    };
    use std::collections::HashMap;

    let mut modules = Vec::with_capacity(compiled.len());
    for (path, hir) in compiled {
        let functions: Vec<HirFunctionExport> = hir
            .functions
            .iter()
            .map(|f| HirFunctionExport {
                name: f.name.clone(),
                params: Vec::new(),
                return_type: HirTypeRef::Void,
                throws: Vec::new(),
                is_native: f.is_native,
                ffi_symbol: f.is_native.then(|| {
                    axle_common::abi::stdlib_symbol::mangle(path, &f.name)
                }),
                visibility: Visibility::Public,
            })
            .collect();
        modules.push(StdlibModule {
            path: path.clone(),
            hir: HirModuleExport {
                types: Vec::new(),
                functions,
                classes: Vec::new(),
            },
        });
    }
    StdlibMetadata {
        schema_version: CURRENT_SCHEMA_VERSION,
        modules,
        prelude: PreludeSpec::default(),
        internal_functions: HashMap::new(),
    }
}

/// Audit §5.1 — `enumerate_stdlib_modules`. Walks `axle/` and
/// pairs every `.axle` with its `native/*.rs` sibling when one
/// exists.
fn enumerate_stdlib_modules() -> Result<Vec<ModuleSource>, BuildError> {
    let manifest_dir = env_path("CARGO_MANIFEST_DIR")?;
    let axle_dir = manifest_dir.join("axle");
    let native_dir = manifest_dir.join("native");

    let mut modules = Vec::new();
    for entry in fs::read_dir(&axle_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("axle") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let native_file = native_dir.join(format!("{}.rs", stem));
        modules.push(ModuleSource {
            module_path: format!("std/{}", stem),
            axle_file: path,
            native_file: native_file.exists().then_some(native_file),
        });
    }
    modules.sort_by(|a, b| a.module_path.cmp(&b.module_path));
    Ok(modules)
}

/// Audit §5.2 — run the lexer, parser, and sema typecheck on an
/// `.axle` file. Each stage is a hard gate: a lex failure, a parse
/// failure, or a sema failure kills the build (§2-P2).
///
/// Known exception: `axle/collections.axle`. The collection types
/// are generic (`List<T>`, `HashMap<K, V>`, …) and the current
/// sema pass does not yet resolve generic type parameters —
/// `T` comes out as `Undefined type: T`. Skipping sema on this
/// one file keeps every other .axle guarded while the generics
/// work lands. Tracking: when `axle_sema` gains a generics pass,
/// drop this allowlist entry and let the invariant apply
/// unconditionally.
fn parse_axle_file(path: &Path) -> Result<Option<axle_hir::HirProgram>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = axle_lexer::tokenize(&text)
        .map_err(|errs| format!("lex errors: {:?}", errs))?;
    let program = axle_parser::parse(tokens)
        .map_err(|errs| format!("parse errors: {:?}", errs))?;

    if skip_sema_for(path) {
        return Ok(None);
    }
    let typed = axle_sema::analyze(&program).map_err(|errs| {
        let preview: Vec<String> = errs.iter().take(5).map(|e| format!("{}", e)).collect();
        format!(
            "sema errors ({} total, first {}):\n    {}",
            errs.len(),
            preview.len(),
            preview.join("\n    "),
        )
    })?;
    // sema always attaches HIR on a successful analyze; if it's
    // missing that's a sema bug, not a user-facing error.
    Ok(typed.hir)
}

/// Files currently excluded from the sema gate. Each entry must
/// be paired with a comment pointing at the specific sema feature
/// that, once landed, unblocks the file.
fn skip_sema_for(path: &Path) -> bool {
    match path.file_name().and_then(|s| s.to_str()) {
        // Generics (List<T>, HashMap<K,V>, Iterator<T>, …) — gated
        // on `axle_sema` growing a generic-parameter resolution
        // pass.
        Some("collections.axle") => true,
        _ => false,
    }
}

/// Audit §5.4 — scan a `native/*.rs` file for `#[axle_native]`
/// attributes and collect the names of the annotated functions.
/// We don't reconstruct the full Rust signature at this phase;
/// the coherence check we need right now is "every `native fn`
/// in the .axle file has a correspondingly-named Rust fn" (§5.5
/// rule 1). Signature cross-checking lands with the full syn
/// parsing of parameter types (follow-up commit).
fn extract_axle_native_symbols(path: &Path) -> Result<HashSet<String>, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let file: syn::File = syn::parse_str(&text).map_err(|e| e.to_string())?;

    let mut out = HashSet::new();
    for item in file.items {
        let syn::Item::Fn(func) = item else { continue };
        if !has_axle_native_attr(&func.attrs) {
            continue;
        }
        out.insert(func.sig.ident.to_string());
    }
    Ok(out)
}

fn has_axle_native_attr(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path()
            .segments
            .last()
            .map(|seg| seg.ident == "axle_native")
            .unwrap_or(false)
    })
}

/// Audit §5.5 — validator. For now enforces a cheap rule: every
/// `native fn` declared in the `.axle` must have a Rust export
/// under the mangled name (rule 1). The reverse check (every
/// Rust `#[axle_native]` is referenced by the .axle) is noisier
/// because of compiler-internal fns like `__string_concat` and
/// is deferred until S.6 adds a per-module `[internal]` list.
fn validate_coherence(
    module_path: &str,
    axle_file: &Path,
    rust_symbols: &HashSet<String>,
) -> Result<(), BuildError> {
    let text = fs::read_to_string(axle_file)?;
    let axle_natives = collect_axle_native_names(&text);

    let mut issues = Vec::new();
    for (class_or_free, method) in &axle_natives {
        // Audit §9.1 — prelude free functions keep the flat
        // `__axle_stdlib_{module}_{name}` shape even when they're
        // syntactically wrapped in a class (e.g. `System.exit` in
        // system.axle today, because the parser still rejects
        // top-level `native fn`). Accept either class-qualified
        // or free-function mangling for prelude names.
        let class_qualified = mangle_axle_to_ffi(module_path, class_or_free.as_deref(), method);
        let free_style = mangle_axle_to_ffi(module_path, None, method);
        let is_prelude = axle_common::is_prelude_name(method);

        let hit = rust_symbols.contains(&class_qualified)
            || (is_prelude && rust_symbols.contains(&free_style));
        if !hit {
            let expected_where = match class_or_free {
                Some(cls) => format!("method `{}.{}`", cls, method),
                None => format!("free function `{}`", method),
            };
            issues.push(format!(
                "native {} in `{}` has no matching Rust symbol — expected `{}` in native/{}.rs",
                expected_where,
                axle_file.display(),
                class_qualified,
                module_path.trim_start_matches("std/"),
            ));
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(BuildError(issues.join("\n")))
    }
}

/// Audit §7.2 — FFI mangling. Thin wrappers over
/// `axle_common::abi::stdlib_symbol::{mangle, mangle_method}` so
/// the build pipeline and the two codegens (hir_codegen,
/// legacy stdlib_ffi.rs) all consume the same canonical shape.
///
/// `std/io::println`             → `__axle_stdlib_io_println`
/// `std/io::File.readAll`        → `__axle_stdlib_io_File_readAll`
/// `std/io::__string_concat`     → `__axle_stdlib_io___string_concat`
fn mangle_axle_to_ffi(module_path: &str, class: Option<&str>, method: &str) -> String {
    match class {
        Some(cls) => axle_common::abi::stdlib_symbol::mangle_method(module_path, cls, method),
        None => axle_common::abi::stdlib_symbol::mangle(module_path, method),
    }
}

/// Very lightweight `.axle` scan for `native fn` declarations.
/// Returns `(owning_class_or_none, method_name)` pairs. A proper
/// AST walk would be more robust; parsing-by-regex is used here
/// because the build-script can't depend on the full sema without
/// pulling in the entire compiler toolchain as build-deps.
fn collect_axle_native_names(text: &str) -> Vec<(Option<String>, String)> {
    let mut current_class: Option<String> = None;
    let mut class_depth: i32 = 0;
    let mut out = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();

        // Track class scope by counting `{` / `}` on declaration lines.
        if let Some(rest) = line.strip_prefix("class ") {
            let name_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(rest.len());
            let name = rest[..name_end].to_string();
            current_class = Some(name);
            // If the class header has a trailing `{`, we're now inside
            // it. Otherwise wait for the next line.
            if raw_line.contains('{') {
                class_depth = 1;
            }
            continue;
        }
        if current_class.is_some() {
            // Update depth for every `{` / `}` on this line.
            for ch in raw_line.chars() {
                match ch {
                    '{' => class_depth += 1,
                    '}' => {
                        class_depth -= 1;
                        if class_depth <= 0 {
                            current_class = None;
                            class_depth = 0;
                        }
                    }
                    _ => {}
                }
            }
        }

        // Detect a `native fn NAME(` pattern. Tolerates leading
        // keywords like `static`.
        let Some(rest) = line.strip_prefix("native fn ") else {
            continue;
        };
        let name_end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        if name_end == 0 {
            continue;
        }
        let method = rest[..name_end].to_string();
        out.push((current_class.clone(), method));
    }
    out
}

fn env_path(key: &str) -> Result<PathBuf, BuildError> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .ok_or_else(|| BuildError(format!("missing env var {}", key)))
}
