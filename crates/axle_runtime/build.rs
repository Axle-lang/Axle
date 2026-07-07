//! `axle_runtime` build script.
//!
//! Walks `axle/*.axle`, runs lex + parse + sema + codegen on each
//! source, mangles every function name to its
//! `__axle_runtime_<module>_<symbol>` form, and merges the per-
//! module bitcode into a single `runtime.bc`. The serialised
//! metadata is written to `runtime_meta.bin`. Both blobs land in
//! `$OUT_DIR` and are surfaced through `RUNTIME_BITCODE` /
//! `RUNTIME_METADATA` in `src/lib.rs`.

use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=native/");
    println!("cargo:rerun-if-changed=build.rs");

    if let Err(e) = run_pipeline() {
        panic!("axle_runtime build pipeline failed:\n{}", e);
    }
}

fn run_pipeline() -> Result<(), String> {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR")
        .map_err(|_| "CARGO_MANIFEST_DIR not set".to_string())?;
    let axle_dir = PathBuf::from(&manifest_dir).join("axle");
    let out_dir = std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "OUT_DIR not set".to_string())?;

    // Always produce the artefact files so `include_bytes!` in
    // src/lib.rs has stable paths. Empty blobs initially; the
    // codegen branch below overwrites them when modules compile.
    let bc_path = out_dir.join("runtime.bc");
    let meta_path = out_dir.join("runtime_meta.bin");
    fs::write(&bc_path, b"").map_err(|e| format!("write {}: {}", bc_path.display(), e))?;
    fs::write(&meta_path, b"").map_err(|e| format!("write {}: {}", meta_path.display(), e))?;

    let mut modules: Vec<String> = Vec::new();
    // Each entry carries the module path, its sema'd HIR, and an
    // AST-sourced `TraitName.method → [throw names]` map. The map is
    // needed because a runtime trait method may throw a type defined only
    // in the *stdlib* (`Closeable.close() ! IOException`); that forward
    // reference is unresolved at the runtime build and lowers to
    // `HirType::Unit`, losing the name — so the HIR can't recover it, but
    // the AST still has `Named { name: "IOException" }`.
    #[allow(clippy::type_complexity)]
    let mut compiled: Vec<(
        String,
        axle_hir::HirProgram,
        std::collections::HashMap<String, Vec<String>>,
    )> = Vec::new();

    let entries = match fs::read_dir(&axle_dir) {
        Ok(it) => it,
        Err(_) => {
            println!("cargo:rustc-env=AXLE_RUNTIME_MODULES=");
            return Ok(());
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("axle") {
            continue;
        }
        let stem = match path.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        validate_axle(&path)?;
        let module_path = format!("runtime/{}", stem);
        modules.push(module_path.clone());

        // Sema is best-effort here — runtime class shapes use
        // patterns the stdlib-tuned analyser doesn't fully
        // validate (super-call delegation, base-field
        // inheritance). A failure leaves the bitcode empty rather
        // than killing the build — but it is surfaced as a
        // `cargo:warning=` so a genuine syntax/sema error in a
        // runtime `.axle` isn't silently swallowed into a distant
        // linker error.
        match parse_to_hir(&path) {
            Ok((hir, trait_throws)) => compiled.push((module_path, hir, trait_throws)),
            Err(e) => println!(
                "cargo:warning=axle_runtime: `{}` skipped (sema best-effort): {}",
                stem, e
            ),
        }
    }

    modules.sort();
    println!("cargo:rustc-env=AXLE_RUNTIME_MODULES={}", modules.join(","));
    println!("cargo:rustc-env=AXLE_RUNTIME_BC_PATH={}", bc_path.display());
    println!(
        "cargo:rustc-env=AXLE_RUNTIME_META_PATH={}",
        meta_path.display()
    );

    if !compiled.is_empty() {
        let bc_bytes = emit_bitcode(&compiled)?;
        fs::write(&bc_path, &bc_bytes)
            .map_err(|e| format!("write {}: {}", bc_path.display(), e))?;
        let meta_bytes = emit_metadata(&compiled)?;
        fs::write(&meta_path, &meta_bytes)
            .map_err(|e| format!("write {}: {}", meta_path.display(), e))?;
    }

    Ok(())
}

#[allow(clippy::type_complexity)]
fn parse_to_hir(
    path: &std::path::Path,
) -> Result<
    (
        axle_hir::HirProgram,
        std::collections::HashMap<String, Vec<String>>,
    ),
    String,
> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = axle_lexer::tokenize(&text).map_err(|e| format!("{:?}", e))?;
    let program = axle_parser::parse(tokens).map_err(|e| format!("{:?}", e))?;
    // Capture trait-method throw names from the AST before sema, where a
    // forward-referenced exception type is still named (post-sema it may be
    // `HirType::Unit`).
    let trait_throws = collect_trait_throws(&program);
    let hir = axle_sema::analyze_with_opts(&program, axle_sema::AnalyzeOptions::for_stdlib())
        .map_err(|e| format!("{:?}", e))?;
    Ok((hir, trait_throws))
}

/// Collect `TraitName.method → [throw type names]` straight from the AST.
/// Mirrors `axle_stdlib`'s `collect_throws_names` for the trait surface:
/// the runtime metadata export can't read these off the HIR because a
/// forward-referenced throw type (e.g. `Closeable.close() ! IOException`,
/// where `IOException` is a stdlib type) is unresolved at the runtime build.
fn collect_trait_throws(
    program: &axle_ast::Program,
) -> std::collections::HashMap<String, Vec<String>> {
    use axle_ast::{AxleType, DeclarationKind};
    let mut map = std::collections::HashMap::new();
    for decl in &program.declarations {
        if let DeclarationKind::Trait(t) = &decl.kind {
            for m in &t.methods {
                let names: Vec<String> = m
                    .throws
                    .iter()
                    .filter_map(|ty| match ty {
                        AxleType::Named { name, .. } => Some(name.clone()),
                        _ => None,
                    })
                    .collect();
                if !names.is_empty() {
                    map.insert(format!("{}.{}", t.name, m.name), names);
                }
            }
        }
    }
    map
}

#[allow(clippy::type_complexity)]
fn emit_bitcode(
    compiled: &[(
        String,
        axle_hir::HirProgram,
        std::collections::HashMap<String, Vec<String>>,
    )],
) -> Result<Vec<u8>, String> {
    use axle_codegen::Compiler;

    let mut per_module: Vec<Vec<u8>> = Vec::with_capacity(compiled.len());
    for (module_path, hir, _trait_throws) in compiled {
        let mut mangled = hir.clone();
        rewrite_runtime_names(&mut mangled, module_path);
        let bytes = Compiler::new(module_path)
            .compile_hir_to_bitcode(&mangled)
            .map_err(|errs| format!("compile_hir_to_bitcode({}): {:?}", module_path, errs))?;
        per_module.push(bytes);
    }
    let refs: Vec<&[u8]> = per_module.iter().map(|v| v.as_slice()).collect();
    Compiler::new("axle_runtime")
        .merge_bitcodes(&refs)
        .map_err(|errs| format!("merge_bitcodes: {:?}", errs))
}

fn rewrite_runtime_names(hir: &mut axle_hir::HirProgram, module_path: &str) {
    for f in hir.functions.iter_mut() {
        if let Some((class, method)) = f.name.split_once('.') {
            f.name = axle_common::abi::runtime_symbol::mangle_method(module_path, class, method);
        } else {
            f.name = axle_common::abi::runtime_symbol::mangle(module_path, &f.name);
        }
    }
}

#[allow(clippy::type_complexity)]
fn emit_metadata(
    compiled: &[(
        String,
        axle_hir::HirProgram,
        std::collections::HashMap<String, Vec<String>>,
    )],
) -> Result<Vec<u8>, String> {
    use axle_hir::stdlib_metadata::{
        HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
        HirTraitMethodExport, StdlibMetadata, StdlibModule, Visibility, CURRENT_SCHEMA_VERSION,
    };
    use axle_hir::HirTypeDef;

    let mut out_modules = Vec::with_capacity(compiled.len());
    for (path, hir, trait_throws) in compiled {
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
                param_names: f.params.iter().map(|p| p.name.clone()).collect(),
                return_type: hir_type_to_ref_with_hir(hir, &f.return_type),
                throws: Vec::new(),
                is_native: f.is_native,
                is_static: matches!(f.kind, axle_hir::HirFunctionKind::StaticMethod { .. }),
                ffi_symbol: Some(f.name.clone()),
                link_name: f.link_name.clone(),
                visibility: Visibility::Public,
                doc: None,
                // Runtime exports are native FFI shims — no carried body.
                generic_body: None,
                generic_body_refs: None,
            })
            .collect();

        let classes: Vec<HirClassExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Class {
                    name,
                    fields,
                    methods,
                    type_params,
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
                    // Drop the constructor (`<Class>::__ctor`) —
                    // the user-compilation sema synthesises it
                    // through `register_synthetic_ctor` directly,
                    // not from `class.methods`. Leaving it would
                    // re-trigger an `<Class>.__ctor` lookup that
                    // has no entry in `module.functions`.
                    let method_names: Vec<String> = methods
                        .iter()
                        .filter_map(|&mid| hir.functions.get(mid.0 as usize))
                        .filter(|f| !f.name.ends_with(axle_hir::naming::CTOR_SUFFIX))
                        .filter(|f| f.name != axle_hir::naming::CTOR_NAME)
                        .map(|f| {
                            f.name
                                .split_once('.')
                                .map(|(_, m)| m.to_string())
                                .unwrap_or_else(|| f.name.clone())
                        })
                        .collect();
                    // A runtime-discovered class carries only its name, fields,
                    // methods, and generics; the inheritance / ctor / doc slots
                    // are filled by the authoritative metadata pass, so they
                    // take their defaults here rather than restating each empty.
                    Some(HirClassExport {
                        name: name.clone(),
                        fields: export_fields,
                        methods: method_names,
                        generic_params: type_params.clone(),
                        ..Default::default()
                    })
                }
                _ => None,
            })
            .collect();

        let traits: Vec<HirTraitExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| match def {
                HirTypeDef::Trait {
                    name,
                    methods,
                    extends,
                    ..
                } => {
                    let method_exports: Vec<HirTraitMethodExport> = methods
                        .iter()
                        .map(|m| HirTraitMethodExport {
                            name: m.name.clone(),
                            params: m
                                .params
                                .iter()
                                .filter(|p| p.name != axle_hir::naming::SELF_PARAM_NAME)
                                .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                                .collect(),
                            return_type: hir_type_to_ref_with_hir(hir, &m.return_type),
                            // Prefer the AST-sourced throw names: a
                            // forward-referenced type (a stdlib exception a
                            // runtime trait names, e.g. `IOException`) is
                            // `HirType::Unit` post-sema, so the HIR filter
                            // below would drop it. Fall back to the HIR for
                            // any method the AST map didn't cover.
                            throws: trait_throws
                                .get(&format!("{}.{}", name, m.name))
                                .cloned()
                                .unwrap_or_else(|| {
                                    m.throws
                                        .iter()
                                        .filter_map(|t| match t {
                                            axle_hir::HirType::User(id) => hir
                                                .types
                                                .get(id.0 as usize)
                                                .and_then(|(_, d)| match d {
                                                    HirTypeDef::Class { name, .. }
                                                    | HirTypeDef::Trait { name, .. } => {
                                                        Some(name.clone())
                                                    }
                                                    _ => None,
                                                }),
                                            _ => None,
                                        })
                                        .collect()
                                }),
                            // Runtime-level traits (`Closeable`) carry no default
                            // bodies; the stdlib build owns the default-graft path
                            // (`axle_stdlib::build_modules::metadata`).
                            default_body: None,
                            default_body_refs: None,
                        })
                        .collect();
                    let extends_names: Vec<String> = extends
                        .iter()
                        .filter_map(|id| {
                            hir.types.get(id.0 as usize).and_then(|(_, d)| match d {
                                HirTypeDef::Trait { name, .. } => Some(name.clone()),
                                _ => None,
                            })
                        })
                        .collect();
                    Some(HirTraitExport {
                        name: name.clone(),
                        methods: method_exports,
                        extends: extends_names,
                    })
                }
                _ => None,
            })
            .collect();

        out_modules.push(StdlibModule {
            path: path.clone(),
            hir: HirModuleExport {
                types: Vec::new(),
                functions,
                classes,
                traits,
            },
        });
    }

    let mut m = StdlibMetadata::empty();
    m.schema_version = CURRENT_SCHEMA_VERSION;
    m.modules = out_modules;
    m.encode().map_err(|e| format!("serialize: {}", e))
}

fn validate_axle(path: &std::path::Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let tokens = axle_lexer::tokenize(&text)
        .map_err(|errs| format!("{} lex: {:?}", path.display(), errs))?;
    let _program = axle_parser::parse(tokens)
        .map_err(|errs| format!("{} parse: {:?}", path.display(), errs))?;
    Ok(())
}

fn type_name_of(hir: &axle_hir::HirProgram, id: axle_hir::TypeId) -> Option<String> {
    hir.types.get(id.0 as usize).map(|(_, def)| match def {
        axle_hir::HirTypeDef::Class { name, .. }
        | axle_hir::HirTypeDef::Exception { name, .. }
        | axle_hir::HirTypeDef::Struct { name, .. }
        | axle_hir::HirTypeDef::Trait { name, .. }
        | axle_hir::HirTypeDef::Enum { name, .. }
        | axle_hir::HirTypeDef::Alias { name, .. } => name.clone(),
    })
}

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
        T::Tuple(ts) => R::Tuple(
            ts.iter()
                .map(|t| hir_type_to_ref_with_hir(hir, t))
                .collect(),
        ),
        T::Range(inner) => R::Range(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Task(inner) => R::Task(Box::new(hir_type_to_ref_with_hir(hir, inner))),
        T::Future(inner) => R::Future(Box::new(hir_type_to_ref_with_hir(hir, inner))),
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
        _ => R::Void,
    }
}
