//! The `.axle` front end of the build: lex, parse, sema and codegen of every
//! runtime module, merged into the `runtime.bc` blob.
//!
//! Entry: `axle/*.axle` sources. Exit: `runtime.bc` and `runtime_meta.bin` under
//! `$OUT_DIR` (empty when no module compiled), the empty placeholders of every
//! native-IR leaf, and the `AXLE_RUNTIME_*` rustc-env lines `src/embedded.rs`
//! reads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

use axle_common::abi::runtime_symbol;
use axle_common::target::{Target, TargetFacts};

use axle_ast::declaration::DeclarationKind;
use axle_ast::program::Program;
use axle_ast::types::AxleType;
use axle_hir::program::HirProgram;

use axle_codegen::{Compiler, OptLevel};
use axle_sema::AnalyzeOptions;

use super::metadata;
use super::native_ir::NATIVE_IR_LEAVES;

/// One `.axle` module of the runtime, sema'd, with what the AST alone still
/// remembers.
///
/// `trait_throws` maps `TraitName.method` to the throw type names, and is
/// needed because a runtime trait method may throw a type defined only in the
/// *stdlib* (`Closeable.close() ! IOException`): that forward reference is
/// unresolved at the runtime build and lowers to `HirType::Unit`, losing the
/// name — so the HIR cannot recover it, but the AST still has
/// `Named { name: "IOException" }`.
pub(super) struct RuntimeModule {
    /// The module path the HIR was lowered under (`runtime/<stem>`).
    pub(super) path: String,
    pub(super) hir: HirProgram,
    pub(super) trait_throws: HashMap<String, Vec<String>>,
}

pub(super) fn run_pipeline() -> Result<(), String> {
    let manifest_dir =
        env::var("CARGO_MANIFEST_DIR").map_err(|_| "CARGO_MANIFEST_DIR not set".to_string())?;
    let axle_dir = PathBuf::from(&manifest_dir).join("axle");
    let out_dir = env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "OUT_DIR not set".to_string())?;

    // Always produce the artefact files so `include_bytes!` in
    // src/embedded.rs has stable paths. Empty blobs initially; the
    // codegen branch below overwrites them when modules compile.
    let bc_path = out_dir.join("runtime.bc");
    let meta_path = out_dir.join("runtime_meta.bin");
    fs::write(&bc_path, b"").map_err(|e| format!("write {}: {}", bc_path.display(), e))?;
    fs::write(&meta_path, b"").map_err(|e| format!("write {}: {}", meta_path.display(), e))?;
    // Stable paths for the generated `RUNTIME_NATIVE_IR` / `RUNTIME_LINKONCE_IR`
    // `include_bytes!`s; overwritten with real LLVM IR by
    // `emit_native_ir_leaves` after this pipeline.
    for leaf in NATIVE_IR_LEAVES {
        let native_ir_path = out_dir.join(leaf.output);
        fs::write(&native_ir_path, b"")
            .map_err(|e| format!("write {}: {}", native_ir_path.display(), e))?;
    }

    let target = TargetFacts::from(Target::of_cargo_build_env().map_err(|e| e.to_string())?);
    let mut modules: Vec<String> = Vec::new();
    let mut compiled: Vec<RuntimeModule> = Vec::new();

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

        // Sema is best-effort: runtime class shapes (super-call delegation,
        // base-field inheritance) aren't fully validated by the stdlib-tuned
        // analyser, so a failure warns (`cargo:warning=`) and leaves the
        // bitcode empty rather than failing silently or killing the build.
        match parse_to_hir(&path, &module_path, &target) {
            Ok(module) => compiled.push(module),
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
        let bc_bytes = emit_bitcode(&compiled, &target)?;
        fs::write(&bc_path, &bc_bytes)
            .map_err(|e| format!("write {}: {}", bc_path.display(), e))?;
        let meta_bytes = metadata::emit_metadata(&compiled)?;
        fs::write(&meta_path, &meta_bytes)
            .map_err(|e| format!("write {}: {}", meta_path.display(), e))?;
    }

    Ok(())
}

fn parse_to_hir(
    path: &Path,
    module_path: &str,
    target: &TargetFacts,
) -> Result<RuntimeModule, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = axle_lexer::tokenize(&text).map_err(|e| format!("{:?}", e))?;
    let program = axle_parser::parse(tokens).map_err(|e| format!("{:?}", e))?;
    // Capture trait-method throw names from the AST before sema, where a
    // forward-referenced exception type is still named (post-sema it may be
    // `HirType::Unit`).
    let trait_throws = collect_trait_throws(&program);
    // Name the module so every type declared here carries its declaration
    // site into the bitcode, the same way each stdlib module does — the blobs
    // are merged, and a bare class name would let LLVM equate two layouts.
    let mut opts = AnalyzeOptions::for_stdlib().in_module(module_path);
    opts.target = Some(target.clone());
    let hir = axle_sema::analyze_with_opts(&program, opts).map_err(|e| format!("{:?}", e))?;
    Ok(RuntimeModule {
        path: module_path.to_string(),
        hir,
        trait_throws,
    })
}

/// Collect `TraitName.method → [throw type names]` straight from the AST.
/// Mirrors `axle_stdlib`'s `collect_throws_names` for the trait surface:
/// the runtime metadata export can't read these off the HIR because a
/// forward-referenced throw type (e.g. `Closeable.close() ! IOException`,
/// where `IOException` is a stdlib type) is unresolved at the runtime build.
fn collect_trait_throws(program: &Program) -> HashMap<String, Vec<String>> {
    let mut map = HashMap::new();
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

fn emit_bitcode(compiled: &[RuntimeModule], target: &TargetFacts) -> Result<Vec<u8>, String> {
    // Per-module compiles carry the target's portable baseline CPU
    // (`x86-64` / `generic`), never the *build* machine's: codegen stamps the
    // effective target's baseline at every level, so the shipped `runtime.bc`
    // is not tinted by whichever CPU built it. Only the merge below is raised
    // to `-O3`; `merge_bitcodes` stamps no per-fn attribute, so it shrinks the
    // blob without changing that. `axle_stdlib/build.rs::emit_stdlib_artifacts`
    // carries the same rule.
    let mut per_module: Vec<Vec<u8>> = Vec::with_capacity(compiled.len());
    for module in compiled {
        let mut mangled = module.hir.clone();
        rewrite_runtime_names(&mut mangled, &module.path);
        let bytes = Compiler::new(&module.path)
            .with_target(target.target)
            .compile_hir_to_bitcode(&mangled)
            .map_err(|errs| format!("compile_hir_to_bitcode({}): {:?}", module.path, errs))?;
        per_module.push(bytes);
    }
    let refs: Vec<&[u8]> = per_module.iter().map(|v| v.as_slice()).collect();
    Compiler::new("axle_runtime")
        .with_target(target.target)
        .with_opt_level(OptLevel::O3)
        .merge_bitcodes(&refs)
        .map_err(|errs| format!("merge_bitcodes: {:?}", errs))
}

fn rewrite_runtime_names(hir: &mut HirProgram, module_path: &str) {
    for f in hir.functions.iter_mut() {
        if let Some((class, method)) = f.name.split_once('.') {
            f.name = runtime_symbol::mangle_method(module_path, class, method);
        } else {
            f.name = runtime_symbol::mangle(module_path, &f.name);
        }
    }
}

fn validate_axle(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let tokens = axle_lexer::tokenize(&text)
        .map_err(|errs| format!("{} lex: {:?}", path.display(), errs))?;
    let _program = axle_parser::parse(tokens)
        .map_err(|errs| format!("{} parse: {:?}", path.display(), errs))?;
    Ok(())
}
