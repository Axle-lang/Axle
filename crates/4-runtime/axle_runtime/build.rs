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
//! Also compiles each [`NATIVE_IR_LEAVES`] row to standalone LLVM IR
//! (`emit_native_ir_leaves`) and generates the `RUNTIME_NATIVE_IR` /
//! `RUNTIME_LINKONCE_IR` arrays (`generate_native_ir_registry`) that
//! `src/lib.rs` `include!`s — the single collection `axle_codegen` folds into a
//! user module so these hot leaves inline at their call sites.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use axle_ast::{AxleType, DeclarationKind, Program};
use axle_common::abi::runtime_symbol;
use axle_common::target::{Arch, Platform, TargetFacts};
use axle_hir::query::borrowed_return::returns_receiver_field;
use axle_hir::stdlib_metadata::{
    HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
    HirTraitMethodExport, HirTypeRef, StdlibMetadata, StdlibModule, Visibility,
    CURRENT_SCHEMA_VERSION,
};
use axle_hir::{
    naming, ArraySize, FunctionId, HirFunctionKind, HirProgram, HirType, HirTypeDef, TypeId,
};

use axle_codegen::{Compiler, OptLevel, TargetSpec};
use axle_sema::AnalyzeOptions;

/// One self-contained leaf the runtime ships as standalone LLVM IR, so the
/// consumer folds it into the user module instead of crossing the opaque
/// `libaxle_runtime.a` boundary. Each module is self-contained — its only
/// external reference is a libc / Rust allocator symbol already resolved from
/// the staticlib — so its IR is a tiny leaf, built `-C panic=abort` so no
/// personality / landing pads leak in.
struct NativeIrLeaf {
    /// The module to compile, relative to the crate root.
    source: &'static str,
    /// The `.ll` it lands in, under `$OUT_DIR`.
    output: &'static str,
    /// The name the generated registry publishes it under.
    name: &'static str,
    /// How the consumer's module carries it.
    folding: LeafFolding,
}

/// How a native leaf is folded into the consumer's module — the one axis on
/// which two leaves differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeafFolding {
    /// `available_externally`: an inline-only body. The real definition stays
    /// in `libaxle_runtime.a`, so a call LLVM leaves un-inlined resolves there;
    /// the import emits no competing symbol.
    Inline,
    /// `linkonce_odr`: a real, discardable in-module symbol. For a leaf whose
    /// whole value is one call LLVM must hoist out of the caller's loop:
    /// `linkonce_odr` satisfies the reference in-module, so the monolithic
    /// `libaxle_runtime.a` object — which would clash with the folded
    /// `runtime.bc` — is never pulled.
    OutOfLine,
}

/// Every native-IR leaf. This is the **single** list declaring one:
/// [`emit_native_ir_leaves`] compiles each row, and
/// [`generate_native_ir_registry`] publishes the matching
/// `RUNTIME_NATIVE_IR` / `RUNTIME_LINKONCE_IR` array `src/lib.rs`
/// `include!`s — so adding a leaf is one row here, with no second list to keep
/// in sync and no per-leaf `include_bytes!` to hand-write.
///
/// `strength_reduce` is the lone out-of-line row: `#[inline(never)]` keeps its
/// bounded loop out of the caller's hot loop, so it has to be a real call
/// rather than an inline-only body.
const NATIVE_IR_LEAVES: &[NativeIrLeaf] = &[
    NativeIrLeaf {
        source: "src/mem/shared/shared_obj.rs",
        output: "runtime_native_alloc.ll",
        name: "runtime-native-alloc",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/ffi/marshal/string_free.rs",
        output: "runtime_native_string.ll",
        name: "runtime-native-string",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/ffi/marshal/string_len.rs",
        output: "runtime_native_string_len.ll",
        name: "runtime-native-string-len",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/ffi/marshal/byte_at.rs",
        output: "runtime_native_string_byte_at.ll",
        name: "runtime-native-string-byte-at",
        folding: LeafFolding::Inline,
    },
    NativeIrLeaf {
        source: "src/strength_reduce.rs",
        output: "runtime_native_sdiv_magic.ll",
        name: "runtime-native-sdiv-magic",
        folding: LeafFolding::OutOfLine,
    },
];

/// The leaves carried the given way, in table order.
fn leaves(folding: LeafFolding) -> impl Iterator<Item = &'static NativeIrLeaf> {
    NATIVE_IR_LEAVES
        .iter()
        .filter(move |leaf| leaf.folding == folding)
}

/// File name (relative to `$OUT_DIR`) of the generated registry — both
/// `RUNTIME_NATIVE_IR` and `RUNTIME_LINKONCE_IR` — `src/lib.rs` `include!`s.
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

/// `rustc`'s target flag, named rather than spelled at the call site so the
/// triple the leaf is built for reads as what it is. A leaf whose IR came from
/// another target's layout is not foldable into this module.
const RUSTC_TARGET_FLAG: &str = "--target";

/// `rustc`'s output-path flag, paired with the one above.
const RUSTC_OUTPUT_FLAG: &str = "-o";

fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=native/");
    println!("cargo:rerun-if-changed=build.rs");
    for leaf in NATIVE_IR_LEAVES {
        println!("cargo:rerun-if-changed={}", leaf.source);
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
/// textual LLVM IR for the **host** target, so `axle_codegen` can fold it in —
/// as `available_externally` for the inline rows, out-of-line for the rest —
/// and inline the free-path fast paths (`axle_shared_free`,
/// `axle_string_free`).
///
/// Best-effort: the empty output written by [`run_pipeline`] is left in place
/// if `rustc` is unavailable or a compile fails, so the build still succeeds —
/// the compiler then keeps that leaf's calls out-of-line (a perf difference,
/// never a correctness one).
fn emit_native_ir_leaves() {
    let (Ok(manifest_dir), Ok(out_dir), Ok(target)) = (
        env::var("CARGO_MANIFEST_DIR"),
        env::var("OUT_DIR"),
        env::var("TARGET"),
    ) else {
        return;
    };
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    for leaf in NATIVE_IR_LEAVES {
        let src = PathBuf::from(&manifest_dir).join(leaf.source);
        let out = PathBuf::from(&out_dir).join(leaf.output);
        emit_one_native_ir(&rustc, &target, &src, &out);
        if leaf.folding == LeafFolding::OutOfLine {
            purify_pure_leaf_ir(&out);
        }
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
fn purify_pure_leaf_ir(path: &Path) {
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    // `rustc` stamps a conservative `memory(inaccessiblemem: <access>)` on
    // every function in this leaf; all are pure arithmetic, so rewrite each
    // up to its `)` and leave any `memory(none)` group untouched.
    const IMPURE: &str = "memory(inaccessiblemem:";
    let mut out = String::with_capacity(text.len() + 64);
    let mut rest = text.as_str();
    let mut replaced = 0usize;
    while let Some((before, after)) = rest.split_once(IMPURE) {
        out.push_str(before);
        // No closing paren (malformed) — keep the remainder verbatim and stop.
        let Some((_, after_group)) = after.split_once(')') else {
            out.push_str(IMPURE);
            out.push_str(after);
            rest = "";
            break;
        };
        out.push_str("memory(none) speculatable willreturn");
        rest = after_group;
        replaced += 1;
    }
    out.push_str(rest);
    if !text.trim().is_empty() && replaced == 0 {
        println!(
            "cargo:warning=purify_pure_leaf_ir found no `{IMPURE}` in {} — \
             the loop-invariant-divisor magic call will NOT hoist (silent pessimisation). \
             A rustc bump likely changed the effect summary; re-check the leaf's purity.",
            path.display()
        );
    }
    // A write that silently failed would leave the leaf impure — the same
    // silent pessimisation the warning above exists to catch, so it says so too
    // rather than being dropped.
    if let Err(e) = fs::write(path, out) {
        println!(
            "cargo:warning=purify_pure_leaf_ir could not rewrite {} ({}) — \
             the loop-invariant-divisor magic call will NOT hoist (silent pessimisation).",
            path.display(),
            e
        );
    }
}

/// Generate the registry `src/lib.rs` `include!`s: one array per
/// [`LeafFolding`], each a `(name, include_bytes!(…))` pair per leaf.
fn generate_native_ir_registry() -> Result<(), String> {
    let out_dir = env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "OUT_DIR not set".to_string())?;

    let src = format!(
        "{}{}",
        registry_array(
            "RUNTIME_NATIVE_IR",
            "Named native-IR leaves this crate produces (generated by `build.rs` from\n\
             `NATIVE_IR_LEAVES`). Each entry's bytes are empty when its standalone\n\
             `rustc` compile did not run — a documented no-op leaf, never a build failure.",
            LeafFolding::Inline,
        ),
        registry_array(
            "RUNTIME_LINKONCE_IR",
            "Named native-IR leaves folded **out-of-line** (`linkonce_odr`), generated\n\
             by `build.rs` from `NATIVE_IR_LEAVES`. Same empty-bytes-is-a-no-op\n\
             contract as `RUNTIME_NATIVE_IR`.",
            LeafFolding::OutOfLine,
        ),
    );

    let registry_path = out_dir.join(NATIVE_IR_REGISTRY_FILE);
    fs::write(&registry_path, src).map_err(|e| format!("write {}: {}", registry_path.display(), e))
}

/// The generated text of one registry array: `doc` re-commented line by line,
/// the `pub static`, then one `(name, include_bytes!(…))` row per leaf carried
/// this way. A row is published even when its standalone compile did not run —
/// the bytes are then empty, a documented no-op leaf rather than a build
/// failure. `src/lib.rs` hand-writes no `include_bytes!`, so a leaf's
/// name-to-bytes pairing is written here and nowhere else.
fn registry_array(static_name: &str, doc: &str, folding: LeafFolding) -> String {
    let mut src = String::new();
    for line in doc.lines() {
        src.push_str("/// ");
        src.push_str(line);
        src.push('\n');
    }
    src.push_str(&format!(
        "pub static {static_name}: &[(&str, &[u8])] = &[\n"
    ));
    for leaf in leaves(folding) {
        src.push_str(&format!(
            "    ({:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{}\"))),\n",
            leaf.name, leaf.output
        ));
    }
    src.push_str("];\n\n");
    src
}

/// Compile one leaf `src` to textual IR at `out`, then NUL-terminate it.
///
/// Textual LLVM IR (not bitcode): rustc's bitcode encoding — even at the same
/// LLVM version — is rejected by the `parseIR` path inkwell links, whereas
/// textual IR round-trips through `Context::create_module_from_ir` (which
/// asserts a NUL-terminated buffer; rustc's `.ll` ends in a newline, so the
/// terminator is appended once here).
fn emit_one_native_ir(rustc: &str, target: &str, src: &Path, out: &Path) {
    let status = Command::new(rustc)
        .args(NATIVE_IR_RUSTC_FLAGS)
        .arg(RUSTC_TARGET_FLAG)
        .arg(target)
        .arg(RUSTC_OUTPUT_FLAG)
        .arg(out)
        .arg(src)
        .status();

    match status {
        Ok(s) if s.success() => {
            if let Ok(mut ir) = fs::read(out) {
                if ir.last() != Some(&0) {
                    ir.push(0);
                    // The consumer parses this buffer with
                    // `create_module_from_ir`, which asserts the terminator, so a
                    // failed write here surfaces there as a parse failure — say
                    // where it really happened.
                    if let Err(e) = fs::write(out, ir) {
                        println!(
                            "cargo:warning=could not NUL-terminate {} ({}) — its folded body \
                             will fail to parse",
                            out.display(),
                            e
                        );
                    }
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

/// One `.axle` module of the runtime, sema'd, with what the AST alone still
/// remembers.
///
/// `trait_throws` maps `TraitName.method` to the throw type names, and is
/// needed because a runtime trait method may throw a type defined only in the
/// *stdlib* (`Closeable.close() ! IOException`): that forward reference is
/// unresolved at the runtime build and lowers to `HirType::Unit`, losing the
/// name — so the HIR cannot recover it, but the AST still has
/// `Named { name: "IOException" }`.
struct RuntimeModule {
    /// The module path the HIR was lowered under (`runtime/<stem>`).
    path: String,
    hir: HirProgram,
    trait_throws: HashMap<String, Vec<String>>,
}

fn run_pipeline() -> Result<(), String> {
    let manifest_dir =
        env::var("CARGO_MANIFEST_DIR").map_err(|_| "CARGO_MANIFEST_DIR not set".to_string())?;
    let axle_dir = PathBuf::from(&manifest_dir).join("axle");
    let out_dir = env::var_os("OUT_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| "OUT_DIR not set".to_string())?;

    // Always produce the artefact files so `include_bytes!` in
    // src/lib.rs has stable paths. Empty blobs initially; the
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

    let target = blob_target()?;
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
        let meta_bytes = emit_metadata(&compiled)?;
        fs::write(&meta_path, &meta_bytes)
            .map_err(|e| format!("write {}: {}", meta_path.display(), e))?;
    }

    Ok(())
}

/// The target `runtime.bc` is compiled for: the one cargo builds this crate
/// for, never the machine running this script. A cross-built compiler embeds
/// the blob, and one compiled for the build host carries that host's triple,
/// layout and `@target(…)` selection into every program it compiles.
fn blob_target() -> Result<TargetFacts, String> {
    let os = env::var(CARGO_TARGET_OS).map_err(|_| format!("{} not set", CARGO_TARGET_OS))?;
    let arch = env::var(CARGO_TARGET_ARCH).map_err(|_| format!("{} not set", CARGO_TARGET_ARCH))?;
    Ok(TargetFacts::new(
        Platform::of_rust_target_os(&os),
        Arch::of_rust_target_arch(&arch),
    ))
}

/// Cargo's `target_os` of the crate being built, handed to its build script.
const CARGO_TARGET_OS: &str = "CARGO_CFG_TARGET_OS";
/// Cargo's `target_arch` of the crate being built, handed to its build script.
const CARGO_TARGET_ARCH: &str = "CARGO_CFG_TARGET_ARCH";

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
    let spec = TargetSpec::new(target.os, target.arch);
    // Per-module compiles stay at `O0`: above it codegen stamps `target-cpu`
    // / `target-features` from the *build* machine (`host_tuned_cpu_attrs`),
    // baking that CPU into the shipped `runtime.bc`. Only the merge below is
    // `-Os` — `merge_bitcodes` stamps no per-fn attribute, so it shrinks the
    // blob without that hazard; `axle_stdlib/build.rs::emit_stdlib_artifacts`
    // carries the same rule.
    let mut per_module: Vec<Vec<u8>> = Vec::with_capacity(compiled.len());
    for module in compiled {
        let mut mangled = module.hir.clone();
        rewrite_runtime_names(&mut mangled, &module.path);
        let bytes = Compiler::new(&module.path)
            .with_target(spec.clone())
            .compile_hir_to_bitcode(&mangled)
            .map_err(|errs| format!("compile_hir_to_bitcode({}): {:?}", module.path, errs))?;
        per_module.push(bytes);
    }
    let refs: Vec<&[u8]> = per_module.iter().map(|v| v.as_slice()).collect();
    Compiler::new("axle_runtime")
        .with_target(spec)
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

fn emit_metadata(compiled: &[RuntimeModule]) -> Result<Vec<u8>, String> {
    let mut metadata = StdlibMetadata::empty();
    metadata.schema_version = CURRENT_SCHEMA_VERSION;
    metadata.modules = compiled.iter().map(module_export).collect();
    metadata.encode().map_err(|e| format!("serialize: {}", e))
}

/// One module's exported surface — its functions, classes and traits — as the
/// metadata blob the consumer reads the runtime's `.axle` API off.
fn module_export(module: &RuntimeModule) -> StdlibModule {
    let hir = &module.hir;
    StdlibModule {
        path: module.path.clone(),
        hir: HirModuleExport {
            types: Vec::new(),
            functions: exported_functions(hir),
            classes: hir
                .types
                .iter()
                .filter_map(|(_, def)| class_export(hir, def))
                .collect(),
            traits: hir
                .types
                .iter()
                .filter_map(|(_, def)| trait_export(hir, def, &module.trait_throws))
                .collect(),
            // The runtime's `.axle` surface declares no module-level constant;
            // the ABI codes it *returns* are the stdlib's to spell, beside the
            // declarations that return them.
            consts: Vec::new(),
        },
    }
}

fn exported_functions(hir: &HirProgram) -> Vec<HirFunctionExport> {
    hir.functions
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
            is_static: matches!(f.kind, HirFunctionKind::StaticMethod { .. }),
            ffi_symbol: Some(f.name.clone()),
            link_symbol: f.link_symbol.clone(),
            visibility: Visibility::Public,
            doc: None,
            // Runtime exports are native FFI shims — no carried body.
            generic_body: None,
            generic_body_refs: None,
            // `lang.axle` is where `Exception::getMessage` lives: an Axle body
            // the consumer receives bodiless. Stamp it here, the only place the
            // body exists.
            returns_borrowed_field: returns_receiver_field(f),
            returns_fresh_alloc: *f.returns_fresh_alloc,
        })
        .collect()
}

/// The class-shaped export of a runtime type.
///
/// A `class` and an `exception` export through the same entry; `is_exception`
/// is what carries the distinction across the crate boundary — `runtime/lang`
/// declares the root of the throwable hierarchy, so dropping exceptions here
/// would leave the user side with no way to tell one from a plain class.
fn class_export(hir: &HirProgram, def: &HirTypeDef) -> Option<HirClassExport> {
    let no_type_params: Vec<String> = Vec::new();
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
        } => (name, fields, methods, &no_type_params, true),
        _ => return None,
    };
    Some(HirClassExport {
        name: name.clone(),
        fields: fields
            .iter()
            .map(|f| HirFieldExport {
                name: f.name.clone(),
                ty: hir_type_to_ref_with_hir(hir, &f.ty),
                visibility: Visibility::Public,
            })
            .collect(),
        methods: exported_method_names(hir, methods),
        generic_params: type_params.clone(),
        is_exception,
        // A runtime-discovered class carries only its name, fields, methods and
        // generics; the inheritance / ctor / doc slots are filled by the
        // authoritative metadata pass, so they take their defaults rather than
        // restating each empty.
        ..Default::default()
    })
}

/// The method names a runtime class exports: its own, minus the constructor.
///
/// The user-compilation sema synthesises `<Class>::__ctor` through
/// `register_synthetic_ctor` rather than reading it out of `class.methods`, so
/// exporting the runtime's would re-trigger an `<Class>.__ctor` lookup with no
/// entry in `module.functions`.
fn exported_method_names(hir: &HirProgram, methods: &[FunctionId]) -> Vec<String> {
    methods
        .iter()
        .filter_map(|id| hir.functions.get(id.0 as usize))
        .filter(|f| !f.name.ends_with(naming::CTOR_SUFFIX) && f.name != naming::CTOR_NAME)
        .map(|f| {
            f.name
                .split_once('.')
                .map_or_else(|| f.name.clone(), |(_, method)| method.to_string())
        })
        .collect()
}

/// The trait-shaped export of a runtime type, `None` when it is not a trait.
fn trait_export(
    hir: &HirProgram,
    def: &HirTypeDef,
    trait_throws: &HashMap<String, Vec<String>>,
) -> Option<HirTraitExport> {
    let HirTypeDef::Trait {
        name,
        methods,
        extends,
        ..
    } = def
    else {
        return None;
    };
    Some(HirTraitExport {
        name: name.clone(),
        methods: methods
            .iter()
            .map(|m| HirTraitMethodExport {
                name: m.name.clone(),
                params: m
                    .params
                    .iter()
                    .filter(|p| p.name != naming::SELF_PARAM_NAME)
                    .map(|p| hir_type_to_ref_with_hir(hir, &p.ty))
                    .collect(),
                return_type: hir_type_to_ref_with_hir(hir, &m.return_type),
                // The AST map is the authority — `hir_throw_names` cannot
                // recover the forward-referenced type it holds — and the HIR
                // covers what the map did not.
                throws: trait_throws
                    .get(&format!("{name}.{}", m.name))
                    .cloned()
                    .unwrap_or_else(|| hir_throw_names(hir, &m.throws)),
                // Runtime-level traits (`Closeable`) carry no default bodies;
                // the stdlib build owns the default-graft path
                // (`axle_stdlib::build_modules::metadata`).
                default_body: None,
                default_body_refs: None,
            })
            .collect(),
        // Sema resolves a trait's parents to traits, so a name this cannot read
        // is one whose own declaration already failed.
        extends: extends
            .iter()
            .filter_map(|id| match hir.types.get(id.0 as usize).map(|(_, d)| d) {
                Some(HirTypeDef::Trait { name, .. }) => Some(name.clone()),
                _ => None,
            })
            .collect(),
    })
}

/// The throw type names a trait method's HIR still carries.
///
/// A forward-referenced type — a stdlib exception a runtime trait names, e.g.
/// `Closeable.close() ! IOException` — is unresolved at the runtime build and
/// lowers to `HirType::Unit`, so this reads nothing for it. Only the AST still
/// has the name; see [`collect_trait_throws`].
fn hir_throw_names(hir: &HirProgram, throws: &[HirType]) -> Vec<String> {
    throws
        .iter()
        .filter_map(|t| match t {
            HirType::User(id) => match hir.types.get(id.0 as usize).map(|(_, d)| d)? {
                HirTypeDef::Class { name, .. } | HirTypeDef::Trait { name, .. } => {
                    Some(name.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn validate_axle(path: &Path) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {}", path.display(), e))?;
    let tokens = axle_lexer::tokenize(&text)
        .map_err(|errs| format!("{} lex: {:?}", path.display(), errs))?;
    let _program = axle_parser::parse(tokens)
        .map_err(|errs| format!("{} parse: {:?}", path.display(), errs))?;
    Ok(())
}

fn type_name_of(hir: &HirProgram, id: TypeId) -> Option<String> {
    hir.types.get(id.0 as usize).map(|(_, def)| match def {
        HirTypeDef::Class { name, .. }
        | HirTypeDef::Exception { name, .. }
        | HirTypeDef::Struct { name, .. }
        | HirTypeDef::Trait { name, .. }
        | HirTypeDef::Enum { name, .. }
        | HirTypeDef::Alias { name, .. } => name.clone(),
    })
}

fn hir_type_to_ref_with_hir(hir: &HirProgram, ty: &HirType) -> HirTypeRef {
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
                ArraySize::Static(n) => Some(*n),
                ArraySize::Dynamic => None,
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
        T::Ptr(inner) => R::Ptr(
            inner
                .as_ref()
                .map(|t| Box::new(hir_type_to_ref_with_hir(hir, t))),
        ),
        T::TypeParam(index) => R::TypeParam(*index),
        T::Function(sig) => R::Function {
            params: sig
                .params
                .iter()
                .map(|t| hir_type_to_ref_with_hir(hir, t))
                .collect(),
            return_type: Box::new(hir_type_to_ref_with_hir(hir, &sig.return_type)),
            is_async: sig.is_async,
            is_variadic: sig.is_variadic,
        },
        // The three the wire type has no slot for. `Void` is what the runtime
        // surface means by them: a `.axle` declaration carrying one is either
        // already rejected by sema or is a value no exported signature takes,
        // and naming each arm keeps the next `HirType` variant a build failure
        // rather than a silent `Void`.
        T::HeapWeak(_) | T::Vec { .. } | T::Error => R::Void,
    }
}
