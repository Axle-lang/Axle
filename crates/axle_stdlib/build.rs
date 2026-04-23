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

/// Build a `StdlibMetadata` from the sema-produced HIRs.
/// Populates audit §6.1 / §10.5 data: each function's real
/// signature (params + return type), the prelude list read
/// from `axle/prelude.toml`, and the FFI symbol for every native
/// export. Consumers (sema, codegen) read this instead of the
/// inline fallback once `axle_cli` embeds the bincode blob
/// (audit §6.4).
fn build_stdlib_metadata(
    compiled: &[(String, axle_hir::HirProgram)],
) -> axle_hir::stdlib_metadata::StdlibMetadata {
    use axle_hir::stdlib_metadata::{
        CURRENT_SCHEMA_VERSION, HirClassExport, HirFieldExport, HirFunctionExport,
        HirModuleExport, PreludeSpec, QualifiedName, StdlibMetadata, StdlibModule, Visibility,
    };
    use axle_hir::HirTypeDef;
    use std::collections::HashMap;

    let mut modules = Vec::with_capacity(compiled.len());
    for (path, hir) in compiled {
        let functions: Vec<HirFunctionExport> = hir
            .functions
            .iter()
            .map(|f| HirFunctionExport {
                name: f.name.clone(),
                params: f
                    .params
                    .iter()
                    .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                    .collect(),
                return_type: hir_type_to_ref_with_hir(hir, &f.return_type),
                // `throws` list is `Vec<String>` in the metadata
                // (a bag of type names); mapping full HirType there
                // is deferred until sema exposes exception classes
                // by name.
                throws: Vec::new(),
                is_native: f.is_native,
                ffi_symbol: Some(f.name.clone()),
                visibility: Visibility::Public,
            })
            .collect();

        // Export every `class` declaration so the user-compilation
        // sema can synthesise the type on `import` and resolve
        // `let x : Foo = ...` + method calls. Before this, classes
        // like `AtomicInteger` / `Thread` / `File` / `UnboundedChannel`
        // were defined in the stdlib `.axle` sources but invisible
        // to user code — every imported class name surfaced as
        // `E0014 Undefined type`.
        let classes: Vec<HirClassExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Class {
                    name,
                    fields,
                    base,
                    interfaces,
                    methods,
                    ..
                } => {
                    let export_fields: Vec<HirFieldExport> = fields
                        .iter()
                        .map(|f| HirFieldExport {
                            name: f.name.clone(),
                            ty: hir_type_to_ref_with_hir(hir, &f.ty),
                            visibility: Visibility::Public,
                        })
                        .collect();
                    // Class method names in the stdlib's function
                    // table are mangled as `ClassName.methodName`.
                    // Surface the unqualified method names so the
                    // user-compilation synthesiser can rebuild the
                    // qualified lookup with `format!("{class}.{m}")`.
                    let method_names: Vec<String> = methods
                        .iter()
                        .filter_map(|&mid| hir.functions.get(mid.0 as usize))
                        .map(|f| {
                            f.name
                                .split_once('.')
                                .map(|(_, m)| m.to_string())
                                .unwrap_or_else(|| f.name.clone())
                        })
                        .collect();
                    let extends: Vec<String> = base
                        .iter()
                        .filter_map(|b| type_name_of(hir, *b))
                        .collect();
                    let implements: Vec<String> = interfaces
                        .iter()
                        .filter_map(|i| type_name_of(hir, *i))
                        .collect();
                    Some(HirClassExport {
                        name: name.clone(),
                        fields: export_fields,
                        methods: method_names,
                        extends,
                        implements,
                    })
                }
                HirTypeDef::Struct { .. }
                | HirTypeDef::Enum { .. }
                | HirTypeDef::Interface { .. }
                | HirTypeDef::Alias { .. } => None,
            })
            .collect();

        modules.push(StdlibModule {
            path: path.clone(),
            hir: HirModuleExport {
                types: Vec::new(),
                functions,
                classes,
            },
        });
    }

    // `axle/prelude.toml` is the single source of truth for the
    // prelude + internal-role tables (audit §9.1 + §9.2). The
    // build script parses it once and folds every entry into the
    // metadata — no hardcoded list survives in the Rust source.
    let prelude_toml = load_prelude_toml().unwrap_or_else(|e| {
        panic!(
            "axle_stdlib build pipeline: failed to load axle/prelude.toml: {}",
            e
        )
    });
    let mut prelude = PreludeSpec::default();
    for (name, module) in prelude_toml.free_fns {
        prelude
            .free_functions
            .insert(name.clone(), QualifiedName::new(module, name));
    }
    for (name, module) in prelude_toml.types {
        prelude.types.insert(name, module);
    }

    let mut internal_functions = HashMap::new();
    for (name, module) in &prelude_toml.internals {
        let Some(role) = internal_role_for(name) else {
            panic!(
                "axle_stdlib build pipeline: [internal] entry `{}` has no \
                 corresponding `InternalRole` variant — add one to \
                 `internal_role_for` in build.rs",
                name,
            );
        };
        internal_functions.insert(role, QualifiedName::new(module.clone(), name.clone()));
    }

    StdlibMetadata {
        schema_version: CURRENT_SCHEMA_VERSION,
        modules,
        prelude,
        internal_functions,
    }
}

/// Lower a compile-time `HirType` into the shallow serializable
/// `HirTypeRef` used by `StdlibMetadata`. `User(TypeId)` loses the
/// numeric id (which is session-local) and falls back to an empty
/// name — downstream consumers only care about primitive /
/// pointer / array shapes today.
/// Look up the declared name of a user TypeId inside a HirProgram.
/// Returns `None` for an out-of-range id — callers treat that as
/// "opaque" and downgrade to `Void` in the exported type ref.
fn type_name_of(hir: &axle_hir::HirProgram, id: axle_hir::TypeId) -> Option<String> {
    hir.types
        .get(id.0 as usize)
        .map(|(_, def)| match def {
            axle_hir::HirTypeDef::Class { name, .. }
            | axle_hir::HirTypeDef::Struct { name, .. }
            | axle_hir::HirTypeDef::Interface { name, .. }
            | axle_hir::HirTypeDef::Enum { name, .. }
            | axle_hir::HirTypeDef::Alias { name, .. } => name.clone(),
        })
}

/// Like [`hir_type_to_ref`] but resolves `User(TypeId)` to
/// `HirTypeRef::User(name)` by looking the id up in the HIR. Used
/// for fields/params/returns of exported classes so
/// cross-class references don't collapse to `Void`.
fn hir_type_to_ref_with_hir(
    hir: &axle_hir::HirProgram,
    ty: &axle_hir::HirType,
) -> axle_hir::stdlib_metadata::HirTypeRef {
    use axle_hir::stdlib_metadata::HirTypeRef as R;
    use axle_hir::HirType as T;
    match ty {
        T::User(id) => match type_name_of(hir, *id) {
            Some(name) => R::User(name),
            None => R::Void,
        },
        T::HeapOwned(inner) => R::HeapOwned(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::HeapShared(inner) => R::HeapShared(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Borrow(inner) => R::Borrow(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::ArenaRef(inner, _) => R::ArenaRef(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Nullable(inner) => R::Nullable(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Array { elem, size } => {
            let size = match size {
                axle_hir::ArraySize::Static(n) => Some(*n),
                axle_hir::ArraySize::Dynamic => None,
            };
            R::Array {
                elem: Box::new(hir_type_to_ref_with_hir(hir, elem)),
                size,
            }
        }
        T::Tuple(ts) => R::Tuple(ts.iter().map(|t| hir_type_to_ref_with_hir(hir, t)).collect()),
        T::Range(inner) => R::Range(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::AsyncFuture(inner) => R::AsyncFuture(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        other => hir_type_to_ref(other),
    }
}

fn hir_type_to_ref(ty: &axle_hir::HirType) -> axle_hir::stdlib_metadata::HirTypeRef {
    use axle_hir::stdlib_metadata::HirTypeRef as R;
    use axle_hir::HirType as T;
    match ty {
        T::I8 => R::I8,
        T::I16 => R::I16,
        T::I32 => R::I32,
        T::I64 => R::I64,
        T::F32 => R::F32,
        T::F64 => R::F64,
        T::Bool => R::Bool,
        T::Char => R::Char,
        T::String => R::String,
        T::Unit => R::Void,
        T::HeapOwned(inner) => R::HeapOwned(Box::new(hir_type_to_ref(inner))),
        T::HeapShared(inner) => R::HeapShared(Box::new(hir_type_to_ref(inner))),
        T::Borrow(inner) => R::Borrow(Box::new(hir_type_to_ref(inner))),
        T::ArenaRef(inner, _) => R::ArenaRef(Box::new(hir_type_to_ref(inner))),
        T::Nullable(inner) => R::Nullable(Box::new(hir_type_to_ref(inner))),
        T::Array { elem, size } => {
            let size = match size {
                axle_hir::ArraySize::Static(n) => Some(*n),
                axle_hir::ArraySize::Dynamic => None,
            };
            R::Array {
                elem: Box::new(hir_type_to_ref(elem)),
                size,
            }
        }
        T::Tuple(ts) => R::Tuple(ts.iter().map(hir_type_to_ref).collect()),
        T::Range(inner) => R::Range(Box::new(hir_type_to_ref(inner))),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref(inner))),
        T::AsyncFuture(inner) => R::AsyncFuture(Box::new(hir_type_to_ref(inner))),
        // `User(TypeId)` loses its numeric id at the serialization
        // boundary — the id is session-local — and `Function`
        // signatures are represented structurally elsewhere.
        T::User(_) | T::Function(_) => R::Void,
        // `Error` is a compile-time-only marker; serialize as `Void`
        // so the .bin format stays oblivious to error recovery.
        T::Error => R::Void,
    }
}

/// Parsed `axle/prelude.toml`. Three lists of `(name, module)`
/// tuples, one per declared section.
struct PreludeToml {
    free_fns: Vec<(String, String)>,
    types: Vec<(String, String)>,
    internals: Vec<(String, String)>,
}

/// Read `axle/prelude.toml` and split it by section. Mini-parser
/// on purpose: the build script can't pull the full `toml` crate
/// without adding a dep, and the file format is trivially
/// regular (header + `k = "v"` lines).
fn load_prelude_toml() -> Result<PreludeToml, String> {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| "CARGO_MANIFEST_DIR not set".to_string())?;
    let path = PathBuf::from(manifest_dir).join("axle").join("prelude.toml");
    let text = fs::read_to_string(&path)
        .map_err(|e| format!("{}: {}", path.display(), e))?;
    let mut out = PreludeToml {
        free_fns: Vec::new(),
        types: Vec::new(),
        internals: Vec::new(),
    };
    let mut current: Option<&'static str> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        current = match line {
            "[free_functions]" => Some("free_functions"),
            "[types]" => Some("types"),
            "[internal]" => Some("internal"),
            s if s.starts_with('[') => None,
            _ => {
                // `name = "std/module"` — split on first `=` and
                // strip quotes from both sides.
                if let Some((lhs, rhs)) = line.split_once('=') {
                    let name = lhs.trim().trim_matches('"').to_string();
                    let module = rhs.trim().trim_matches('"').to_string();
                    match current {
                        Some("free_functions") => out.free_fns.push((name, module)),
                        Some("types") => out.types.push((name, module)),
                        Some("internal") => out.internals.push((name, module)),
                        _ => {}
                    }
                }
                current
            }
        };
    }
    Ok(out)
}

/// Map a `[internal]` name (the `__axle_…` intrinsic) to its
/// corresponding `InternalRole`. The set is fixed per audit §9.2;
/// any future intrinsic needs both a TOML entry and a match arm
/// here — the build fails fast if a TOML entry has no
/// corresponding role.
fn internal_role_for(name: &str) -> Option<axle_hir::stdlib_metadata::InternalRole> {
    use axle_hir::stdlib_metadata::InternalRole as R;
    Some(match name {
        "__spawn_task" => R::SpawnTask,
        "__await_future" => R::AwaitFuture,
        "__make_async_future" => R::MakeAsyncFuture,
        "__string_concat" => R::StringConcat,
        "__array_index_get" => R::ArrayIndexGet,
        "__array_index_set" => R::ArrayIndexSet,
        _ => return None,
    })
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

/// Audit §5.2 — run lexer, parser, and sema typecheck on an
/// `.axle` file. Each stage is a hard gate: a lex failure, a parse
/// failure, or a sema failure kills the build (§2-P2).
fn parse_axle_file(path: &Path) -> Result<Option<axle_hir::HirProgram>, String> {
    let _ = path; // kept for future module-context dispatch
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = axle_lexer::tokenize(&text)
        .map_err(|errs| format!("lex errors: {:?}", errs))?;
    let program = axle_parser::parse(tokens)
        .map_err(|errs| format!("parse errors: {:?}", errs))?;
    // Audit v5 Phase M: `analyze_stdlib_module` now returns
    // `HirProgram` directly (the `TypedProgram` wrapper was retired).
    let hir = axle_sema::analyze_stdlib_module(&program).map_err(|errs| {
        let preview: Vec<String> = errs.iter().take(5).map(|e| format!("{}", e)).collect();
        format!(
            "sema errors ({} total, first {}):\n    {}",
            errs.len(),
            preview.len(),
            preview.join("\n    "),
        )
    })?;
    Ok(Some(hir))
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
    let prelude_names: HashSet<String> = load_prelude_toml()
        .map(|p| p.free_fns.into_iter().map(|(n, _)| n).collect())
        .unwrap_or_default();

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
        // Prelude membership comes from `axle/prelude.toml` — the
        // stdlib's own source of truth. Lookup is O(prelude size),
        // i.e. trivial.
        let is_prelude = prelude_names.contains(&method.to_string());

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

/// Collect every `native fn` in an `.axle` file using the real
/// `axle_parser` (audit V4 SUIT R-07). Returns
/// `(owning_class_or_none, method_name)` pairs.
///
/// The previous by-line regex walker was brittle — it missed
/// multi-line signatures, tripped on brace-counting in generics,
/// and duplicated parse logic the compiler already owns. Running
/// the real parser adds ~1 ms per module, which is negligible
/// against the sema + codegen pass each file already does.
fn collect_axle_native_names(text: &str) -> Vec<(Option<String>, String)> {
    let Ok(tokens) = axle_lexer::tokenize(text) else {
        return Vec::new();
    };
    let Ok(program) = axle_parser::parse(tokens) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for decl in &program.declarations {
        match &decl.kind {
            axle_ast::DeclarationKind::Function(f) if f.is_native => {
                out.push((None, f.name.clone()));
            }
            axle_ast::DeclarationKind::Class(c) => {
                for m in &c.members {
                    if let axle_ast::ClassMember::Method(fd) = m {
                        if fd.is_native {
                            out.push((Some(c.name.clone()), fd.name.clone()));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn env_path(key: &str) -> Result<PathBuf, BuildError> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .ok_or_else(|| BuildError(format!("missing env var {}", key)))
}
