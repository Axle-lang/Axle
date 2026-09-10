//! `axle_runtime` build script.
//!
//! Walks `axle/*.axle`, runs lex + parse + sema + codegen on each
//! source, mangles every function name to its
//! `__axle_runtime_<module>_<symbol>` form, and merges the per-
//! module bitcode into a single `runtime.bc`. The serialised
//! metadata is written to `runtime_meta.bin`. Both blobs land in
//! `$OUT_DIR` and are surfaced through `RUNTIME_BITCODE` /
//! `RUNTIME_METADATA` in `src/lib.rs`.
//!
//! Also compiles each [`NATIVE_IR_LEAVES`] entry to standalone LLVM IR
//! (`emit_native_ir_leaves`) and generates the `RUNTIME_NATIVE_IR` array
//! (`generate_native_ir_registry`) that `src/lib.rs` `include!`s — the single
//! collection `axle_codegen` folds into a user module as
//! `available_externally` so these hot leaves inline at their call sites.

use std::fs;
use std::path::PathBuf;

use axle_hir::query::borrowed_return::returns_receiver_field;

/// Self-contained native hot leaves compiled to inlinable LLVM IR, as
/// `(source relative to the crate, output file in $OUT_DIR, leaf name)`.
/// `axle_codegen` folds each into the user module as `available_externally`
/// and inlines it at its call site. This is the **single** list declaring a
/// native-IR leaf: [`emit_native_ir_leaves`] compiles each entry, and
/// [`generate_native_ir_registry`] emits the matching
/// `RUNTIME_NATIVE_IR: &[(&str, &[u8])]` array `src/lib.rs` `include!`s —
/// so adding a leaf is a one-line edit here; no second list to keep in sync,
/// no per-leaf `include_bytes!` to hand-write.
const NATIVE_IR_LEAVES: &[(&str, &str, &str)] = &[
    (
        "src/mem/shared_obj.rs",
        "runtime_native_alloc.ll",
        "runtime-native-alloc",
    ),
    (
        "src/ffi/marshal/string_free.rs",
        "runtime_native_string.ll",
        "runtime-native-string",
    ),
    (
        "src/ffi/marshal/string_len.rs",
        "runtime_native_string_len.ll",
        "runtime-native-string-len",
    ),
    (
        "src/ffi/marshal/byte_at.rs",
        "runtime_native_string_byte_at.ll",
        "runtime-native-string-byte-at",
    ),
];

/// Self-contained native leaves compiled to LLVM IR that must be folded
/// **out-of-line** (`linkonce_odr`, not `available_externally`) — a real,
/// discardable in-module symbol rather than an inline-only body. Same
/// `(source, output, name)` shape and same standalone-compile constraints as
/// [`NATIVE_IR_LEAVES`], surfaced through `RUNTIME_LINKONCE_IR` in
/// `src/lib.rs`. `strength_reduce` lives here (not in `NATIVE_IR_LEAVES`)
/// because its whole value is a single LICM-hoistable call: `#[inline(never)]`
/// keeps its bounded loop out of the caller's hot loop, and `linkonce_odr`
/// satisfies the reference in-module so the monolithic `libaxle_runtime.a`
/// object is never pulled (which would clash with the folded `runtime.bc`).
const LINKONCE_IR_LEAVES: &[(&str, &str, &str)] = &[(
    "src/strength_reduce.rs",
    "runtime_native_sdiv_magic.ll",
    "runtime-native-sdiv-magic",
)];

/// File name (relative to `$OUT_DIR`) of the generated
/// `RUNTIME_NATIVE_IR` array `src/lib.rs` `include!`s.
const NATIVE_IR_REGISTRY_FILE: &str = "native_ir_registry.rs";

/// Fixed `rustc` flags for the native-IR build: emit textual LLVM IR for a
/// `lib` crate, optimised, `panic=abort` (no landing pads leak in) and
/// assertions off (a clean release-shaped leaf). The `--target` / `-o` pairs
/// carry runtime values and are appended at the call site.
const NATIVE_IR_RUSTC_FLAGS: &[&str] = &[
    "--emit=llvm-ir",
    "--crate-type=lib",
    "--edition=2021",
    "-O",
    "-C",
    "panic=abort",
    "-C",
    "debug-assertions=no",
];

/// `rustc`'s `--target` flag (paired with the host triple at the call site).
const RUSTC_TARGET_FLAG: &str = "--target";

/// `rustc`'s `-o` output flag (paired with the output path at the call site).
const RUSTC_OUTPUT_FLAG: &str = "-o";

fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=native/");
    println!("cargo:rerun-if-changed=build.rs");
    for (src, _, _) in NATIVE_IR_LEAVES.iter().chain(LINKONCE_IR_LEAVES) {
        println!("cargo:rerun-if-changed={}", src);
    }

    if let Err(e) = run_pipeline() {
        panic!("axle_runtime build pipeline failed:\n{}", e);
    }

    emit_native_ir_leaves();
    if let Err(e) = generate_native_ir_registry() {
        panic!("axle_runtime native-IR registry generation failed:\n{}", e);
    }
}

/// Compile each self-contained native hot leaf in [`NATIVE_IR_LEAVES`] to
/// textual LLVM IR for the **host** target, so `axle_codegen` can fold them in
/// as `available_externally` and inline the free-path fast paths
/// (`axle_shared_free`, `axle_string_free`).
///
/// Each module is self-contained (its only external reference is a libc / Rust
/// allocator symbol already resolved from the staticlib), so its IR is a tiny
/// leaf. Built `-C panic=abort` so no personality / landing pads leak in.
///
/// Best-effort: the empty output written by [`run_pipeline`] is left in place
/// if `rustc` is unavailable or a compile fails, so the build still succeeds —
/// the compiler then keeps that leaf's calls out-of-line (a perf difference,
/// never a correctness one).
fn emit_native_ir_leaves() {
    let (Ok(manifest_dir), Ok(out_dir), Ok(target)) = (
        std::env::var("CARGO_MANIFEST_DIR"),
        std::env::var("OUT_DIR"),
        std::env::var("TARGET"),
    ) else {
        return;
    };
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    for (src_rel, out_file, _name) in NATIVE_IR_LEAVES {
        let src = PathBuf::from(&manifest_dir).join(src_rel);
        let out = PathBuf::from(&out_dir).join(out_file);
        emit_one_native_ir(&rustc, &target, &src, &out);
    }
    // Linkonce leaves are pure, out-of-line, LICM-hoistable helpers by
    // contract, but `rustc` stamps every function `memory(inaccessiblemem:
    // write)` (its conservative default / stack-probe effect) — which would
    // make LLVM treat the call as impure and refuse to hoist or CSE it. Rewrite
    // the shipped IR's memory summary to the truth (`memory(none)`) and add the
    // `speculatable` / `willreturn` LICM needs to lift the call past its
    // divisor-eligibility guard into the loop preheader. Sound: the body is
    // pure arithmetic with a bounded loop and no observable effect.
    for (src_rel, out_file, _name) in LINKONCE_IR_LEAVES {
        let src = PathBuf::from(&manifest_dir).join(src_rel);
        let out = PathBuf::from(&out_dir).join(out_file);
        emit_one_native_ir(&rustc, &target, &src, &out);
        purify_pure_leaf_ir(&out);
    }
}

/// Rewrite a pure leaf's `.ll` in place so its function attributes advertise
/// the purity LLVM's LICM / GVN need: replace `rustc`'s conservative
/// `memory(inaccessiblemem: …)` summary with `memory(none) speculatable
/// willreturn`. A no-op (leaving the file untouched) when the file is empty
/// (leaf compile skipped). The NUL terminator [`emit_one_native_ir`] appended
/// is preserved.
///
/// Load-bearing and rustc-version-sensitive: if this replacement silently
/// stopped matching (a future `rustc` phrasing the effect differently), the
/// folded leaf definition would keep its impure summary, LLVM would refuse to
/// hoist the loop-invariant `axle_sdiv_magic` call, and **every** affected
/// division would silently become a per-iteration out-of-line call to the
/// magic recurrence — far slower than the `idiv` it replaced, and invisible to
/// the `-O2`-emits-the-call IR guard (the call is present either way). So this
/// matches the `memory(inaccessiblemem:` *prefix* (any access kind) rather
/// than one exact string, and `cargo:warning`s loudly if a non-empty leaf
/// yields nothing to purify — the signal to re-check the leaf's real effects.
fn purify_pure_leaf_ir(path: &PathBuf) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    // `rustc` stamps a `memory(inaccessiblemem: <access>)` summary (its
    // conservative default / stack-probe effect) on every function in this
    // leaf. Every function here is pure arithmetic, so rewriting each to the
    // truth is sound. Rewrite each `memory(inaccessiblemem: …)` up to its `)`;
    // leave any already-`memory(none)` group untouched.
    let needle = "memory(inaccessiblemem:";
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text.as_str();
    let mut replaced = 0usize;
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        match after.find(')') {
            Some(end) => {
                out.push_str("memory(none) speculatable willreturn");
                rest = &after[end + 1..];
                replaced += 1;
            }
            // No closing paren (malformed) — leave verbatim and stop.
            None => {
                out.push_str(after);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    if !text.trim().is_empty() && replaced == 0 {
        println!(
            "cargo:warning=purify_pure_leaf_ir found no `memory(inaccessiblemem:` in {} — \
             the loop-invariant-divisor magic call will NOT hoist (silent pessimisation). \
             A rustc bump likely changed the effect summary; re-check the leaf's purity.",
            path.display()
        );
    }
    let _ = std::fs::write(path, out);
}

/// Generate the `RUNTIME_NATIVE_IR: &[(&str, &[u8])]` array `src/lib.rs`
/// `include!`s, one `(name, include_bytes!(...))` pair per
/// [`NATIVE_IR_LEAVES`] entry. This is the sole place a leaf's name/bytes
/// pairing is written — `src/lib.rs` carries no hand-written
/// `include_bytes!`, so a leaf added to [`NATIVE_IR_LEAVES`] needs no
/// matching edit anywhere else.
fn generate_native_ir_registry() -> Result<(), String> {
    let out_dir = std::env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "OUT_DIR not set".to_string())?;

    let mut src = String::from(
        "/// Named native-IR leaves this crate produces (generated by `build.rs` from\n\
         /// `NATIVE_IR_LEAVES`). Each entry's bytes are empty when its standalone\n\
         /// `rustc` compile did not run — a documented no-op leaf, never a build failure.\n\
         pub static RUNTIME_NATIVE_IR: &[(&str, &[u8])] = &[\n",
    );
    for (_, out_file, name) in NATIVE_IR_LEAVES {
        src.push_str(&format!(
            "    ({name:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{out_file}\"))),\n"
        ));
    }
    src.push_str("];\n\n");

    src.push_str(
        "/// Named native-IR leaves folded **out-of-line** (`linkonce_odr`), generated\n\
         /// by `build.rs` from `LINKONCE_IR_LEAVES`. Same empty-bytes-is-a-no-op\n\
         /// contract as `RUNTIME_NATIVE_IR`.\n\
         pub static RUNTIME_LINKONCE_IR: &[(&str, &[u8])] = &[\n",
    );
    for (_, out_file, name) in LINKONCE_IR_LEAVES {
        src.push_str(&format!(
            "    ({name:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{out_file}\"))),\n"
        ));
    }
    src.push_str("];\n");

    let registry_path = out_dir.join(NATIVE_IR_REGISTRY_FILE);
    fs::write(&registry_path, src).map_err(|e| format!("write {}: {}", registry_path.display(), e))
}

/// Compile one leaf `src` to textual IR at `out`, then NUL-terminate it.
///
/// Textual LLVM IR (not bitcode): rustc's bitcode encoding — even at the same
/// LLVM version — is rejected by the `parseIR` path inkwell links, whereas
/// textual IR round-trips through `Context::create_module_from_ir` (which
/// asserts a NUL-terminated buffer; rustc's `.ll` ends in a newline, so the
/// terminator is appended once here).
fn emit_one_native_ir(rustc: &str, target: &str, src: &PathBuf, out: &PathBuf) {
    let status = std::process::Command::new(rustc)
        .args(NATIVE_IR_RUSTC_FLAGS)
        .arg(RUSTC_TARGET_FLAG)
        .arg(target)
        .arg(RUSTC_OUTPUT_FLAG)
        .arg(out)
        .arg(src)
        .status();

    match status {
        Ok(s) if s.success() => {
            if let Ok(mut ir) = std::fs::read(out) {
                if ir.last() != Some(&0) {
                    ir.push(0);
                    let _ = std::fs::write(out, ir);
                }
            }
        }
        Ok(s) => println!(
            "cargo:warning=native-IR build of {} exited {} — that leaf's \
             inlining is disabled (correctness unaffected)",
            src.display(),
            s
        ),
        Err(e) => println!(
            "cargo:warning=could not run rustc for {} ({}) — that leaf's \
             inlining is disabled (correctness unaffected)",
            src.display(),
            e
        ),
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
    // Stable paths for the generated `RUNTIME_NATIVE_IR` `include_bytes!`s;
    // overwritten with real LLVM IR by `emit_native_ir_leaves` after this
    // pipeline.
    for (_, out_file, _) in NATIVE_IR_LEAVES.iter().chain(LINKONCE_IR_LEAVES) {
        let native_ir_path = out_dir.join(out_file);
        fs::write(&native_ir_path, b"")
            .map_err(|e| format!("write {}: {}", native_ir_path.display(), e))?;
    }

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
        match parse_to_hir(&path, &module_path) {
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
    module_path: &str,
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
    // Name the module so every type declared here carries its declaration
    // site into the bitcode, the same way each stdlib module does — the blobs
    // are merged, and a bare class name would let LLVM equate two layouts.
    let opts = axle_sema::AnalyzeOptions::for_stdlib().in_module(module_path);
    let hir = axle_sema::analyze_with_opts(&program, opts).map_err(|e| format!("{:?}", e))?;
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

    // Per-module compiles stay at the default `O0` — see the matching
    // comment in `axle_stdlib/build.rs::emit_stdlib_artifacts`: a level
    // above `O0` on the (default) host target stamps `target-cpu` /
    // `target-features` function attributes sourced from the *build*
    // machine (`Compiler::host_tuned_cpu_attrs`), which would bake the
    // CI/build machine's CPU model into the shipped `runtime.bc`. Only the
    // merge below is raised to `-Os`: `merge_bitcodes` never stamps a
    // per-fn target attribute, so its `default<Os>` pass pipeline shrinks
    // the merged blob without that portability hazard.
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
        .with_opt_level(axle_codegen::OptLevel::O3)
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
                // `lang.axle` is where `Exception::getMessage` lives: an Axle
                // body the consumer receives bodiless. Stamp it here, the only
                // place the body exists.
                returns_borrowed_field: returns_receiver_field(f),
            })
            .collect();

        let classes: Vec<HirClassExport> = hir
            .types
            .iter()
            .filter_map(|(_, def)| {
                // Both circuits export through the same class-shaped entry.
                // `is_exception` is what carries the circuit across the crate
                // boundary — `runtime/lang` declares the root of the throwable
                // hierarchy, so dropping exceptions here would leave the user
                // side with no way to tell one from a plain class.
                let empty_type_params: Vec<String> = Vec::new();
                let (name, fields, methods, type_params, is_exception) = match def {
                    HirTypeDef::Class {
                        name,
                        fields,
                        methods,
                        type_params,
                        ..
                    } => (name, fields, methods, type_params, false),
                    HirTypeDef::Exception {
                        name,
                        fields,
                        methods,
                        ..
                    } => (name, fields, methods, &empty_type_params, true),
                    _ => return None,
                };
                {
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
                        is_exception,
                        ..Default::default()
                    })
                }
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
                // The runtime's `.axle` surface declares no module-level
                // constant; the ABI codes it *returns* are the stdlib's to
                // spell, beside the declarations that return them.
                consts: Vec::new(),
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
        T::U8 => R::U8,
        T::U16 => R::U16,
        T::U32 => R::U32,
        T::U64 => R::U64,
        T::F32 => R::F32,
        T::F64 => R::F64,
        T::Bool => R::Bool,
        T::Char => R::Char,
        T::String => R::String,
        T::Unit => R::Void,
        _ => R::Void,
    }
}
