//! `axle_stdlib` build script. Runs the stdlib build pipeline
//! whenever cargo builds this crate.
//!
//! Rules:
//!
//! - Every `axle/*.axle` file must lex + parse cleanly, pass sema,
//!   and emit valid bitcode.
//! - Every `native/*.rs` file must parse as Rust (`syn`), and the
//!   set of `#[axle_native]` functions it exports must match the
//!   `extern "C" fn` declarations in its matching `.axle` sibling.
//!
//! Contract: if `cargo build -p axle_stdlib` succeeds, the stdlib
//! is functional by construction. Any divergence (Axle parse error,
//! Rust parse error, `.axle`/native/* coherence mismatch) causes
//! `cargo build` to exit non-zero with an actionable message.
//!
//! Split into per-concern submodules under [`build_modules`]:
//!
//! * [`build_modules::metadata`]    — HIR → `StdlibMetadata`
//!   serialization, prelude TOML parsing, internal-role mapping.
//! * [`build_modules::native_scan`] — Rust-side `#[axle_native]`
//!   extraction + cross-checking against `.axle` declarations.
//! * [`build_modules::native_raise`] — the fallibility crossing: a shim
//!   that can raise must carry the error placeholder and declare every class
//!   it can arm.

/// The reactor's archive, linked and never named as a Rust item.
///
/// This script links `axle_runtime`'s rlib, whose object carries
/// `axle_reactor_*` as undefined symbols — the event queue is reached across
/// the C boundary. A Rust executable has no compiler to put
/// `libaxle_reactor.a` on its link line, so it names the crate here: as `_`,
/// because nothing is imported from it, and without this line rustc drops an
/// rlib no Rust item references.
extern crate axle_reactor as _;

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use axle_ast::declaration::{ExternLink, Mutability, OwnershipKind};
use axle_ast::declaration::{HasGenericParams, StructDecl, VariableDecl};
use axle_ast::expression::Expression;
use axle_ast::types::AxleType;
use axle_common::abi::stdlib_symbol;
use axle_common::lang::next_enum_discriminant;
use axle_common::target::{Target, TargetFacts};
use axle_hir_core::naming;
use axle_hir_exports::{
    ConstDefault, HirConstExport, HirFunctionExport, HirTraitExport, HirTypeExport, HirTypeRef,
    StdlibMetadata,
};

use axle_codegen::OptLevel;
use axle_sema::{declared_bindings, AnalyzeOptions, DeclaredBinding, DeclaredBindings};

/// Per-module map: HIR-visible function name → declared `throws`
/// class names. Built from the **AST** (where `throws` entries are
/// plain identifiers) rather than the sema'd HIR, because each
/// stdlib module is compiled in isolation — a cross-module
/// exception class like `NoSuchElementException` (in `std/lang`)
/// can't be resolved while compiling `collections.axle`, so the HIR
/// `throws` list degrades to `HirType::Error`. The names survive in
/// the AST and are re-resolved on the user-compilation side.
type ModuleThrows = HashMap<String, Vec<String>>;
/// Per-module map of `"Class.method"` → the rung its source declared.
///
/// Sourced from the AST for the same reason [`ModuleThrows`] is: the lowered
/// `HirFunction::visibility` answers a *different* question — whether the
/// declaring class is the complete set of a member's call sites, which is what
/// the relational discharges read — and `pub(file)` answers "no" to that while
/// still refusing a user crate. One field cannot carry both answers, so the
/// blob takes its own from the source.
type ModuleRungs = HashMap<String, axle_ast::declaration::Visibility>;

/// Per-module declared-symbol filter — captured lexically from the
/// source AST so [`build_stdlib_metadata`] can drop everything that
/// sema synthesised into a consuming module's HIR (e.g.
/// `IllegalArgumentException` synthesised into `std/core/checks`
/// because that module throws it). Without the filter, the final
/// `stdlib_meta.bin` ends up listing every cross-module class /
/// function under every consumer too, and `find_class_any_module`
/// returns the synthesised stub rather than the real declaration.
#[derive(Debug, Default, Clone)]
pub(crate) struct ModuleOwnNames {
    pub(crate) classes: HashSet<String>,
    /// Mangled HIR-visible function names: bare `name` for free fns,
    /// `Class.method` for class methods. Matches the shape
    /// `HirProgram.functions.name` carries before [`rewrite_stdlib_names`]
    /// post-processes them into their FFI form.
    pub(crate) functions: HashSet<String>,
    pub(crate) traits: HashSet<String>,
    /// Enums declared in this module. A cross-module reference
    /// synthesises a copy into the consuming module's HIR, so the
    /// metadata builder must filter the `Enum` export by this set —
    /// otherwise a sibling re-exports an enum it does not own.
    pub(crate) enums: HashSet<String>,
    /// The `struct` declarations this module owns — the exports themselves,
    /// not just their names.
    ///
    /// Unlike every other entry here, this one carries the record rather than
    /// a name filter, because a struct's field defaults are **source**
    /// expressions and the lowered `HirTypeDef::Struct` does not keep them.
    /// The AST pass that reads the declaration is therefore the only place
    /// able to build the export at all, and `build_modules::metadata`
    /// re-emits what it built instead of deriving a second copy that would be
    /// silently defaultless.
    pub(crate) structs: Vec<HirTypeExport>,
    /// The module-level `pub const` declarations this module owns, exported
    /// whole — carried for the reason [`Self::structs`] is: the value is
    /// source, and the lowered `HirGlobal` has already folded it into a
    /// `HirConstValue` whose string payload is a `StringId` into *this*
    /// build's table, which means nothing on the other side.
    pub(crate) consts: Vec<HirConstExport>,
    /// The `@wait` / `@link` each function this module declares states, read
    /// by sema off the AST alone (`axle_sema::declared_bindings`) and keyed by
    /// the HIR-visible name [`Self::functions`] uses — what [`function_export`]
    /// exports for each declaration, and what `build_modules::wait_export`'s
    /// agreement lock holds the lowered `HirFunction::wait` to.
    pub(crate) bindings: DeclaredBindings,
}

#[path = "build_modules/abstract_instances.rs"]
mod abstract_instances;
#[path = "build_modules/constructor_retention.rs"]
mod constructor_retention;
#[path = "build_modules/doc_index.rs"]
mod doc_index;
// Also compiled into the crate proper (`src/lib.rs`), where the run-time
// half of the guard lives; the build script only needs the producer side.
#[allow(dead_code)]
#[path = "build_modules/fingerprint.rs"]
mod fingerprint;
#[path = "build_modules/generic_body_refs.rs"]
mod generic_body_refs;
#[path = "build_modules/metadata.rs"]
mod metadata;
#[path = "build_modules/method_links.rs"]
mod method_links;
#[path = "build_modules/native_raise/mod.rs"]
mod native_raise;
#[path = "build_modules/native_scan.rs"]
mod native_scan;
#[path = "build_modules/wait_export.rs"]
mod wait_export;

fn main() {
    // One list drives both cargo's rebuild trigger and the staleness
    // guard's watch set, so an input can never be watched by one and
    // missed by the other (`fingerprint::SOURCE_ROOTS`).
    for root in fingerprint::SOURCE_ROOTS {
        println!("cargo:rerun-if-changed={}", root);
    }

    if let Err(e) = stamp_source_fingerprint() {
        panic!("axle_stdlib build pipeline failed:\n{}", e);
    }

    if let Err(e) = run_pipeline() {
        // A build script's `panic!` is the idiomatic way to surface a
        // fatal message with cargo's `error:` prefix.
        panic!("axle_stdlib build pipeline failed:\n{}", e);
    }
}

/// Stamp the digest of the sources being compiled, plus the tree they were
/// read from, into the crate as `env!`-visible constants.
///
/// `src/lib.rs` reads both back to decide whether the artefacts it embeds
/// still describe the stdlib on disk. Both values are produced here, in the
/// same build-script run that produces `stdlib.bc` / `stdlib_meta.bin`, so
/// the digest always describes exactly the blobs shipped beside it.
fn stamp_source_fingerprint() -> Result<(), BuildError> {
    let manifest_dir = env_path("CARGO_MANIFEST_DIR")?;
    let fingerprint = fingerprint::fingerprint_tree(&manifest_dir).ok_or_else(|| {
        BuildError(format!(
            "cannot read the stdlib source roots {:?} under {}",
            fingerprint::SOURCE_ROOTS,
            manifest_dir.display(),
        ))
    })?;
    println!(
        "cargo:rustc-env=AXLE_STDLIB_SOURCE_FINGERPRINT={}",
        fingerprint
    );
    println!(
        "cargo:rustc-env=AXLE_STDLIB_SOURCE_DIR={}",
        manifest_dir.display(),
    );
    Ok(())
}

#[derive(Debug)]
pub(crate) struct BuildError(pub(crate) String);

impl Display for BuildError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<io::Error> for BuildError {
    fn from(e: io::Error) -> Self {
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

/// One `(axle/time/time.axle, native/time/time.rs)` pairing discovered by the
/// enumerator.
#[derive(Debug)]
struct ModuleSource {
    module_path: String,
    axle_file: PathBuf,
    native_file: Option<PathBuf>,
}

fn run_pipeline() -> Result<(), BuildError> {
    let modules = enumerate_stdlib_modules()?;
    let target = TargetFacts::from(Target::of_cargo_build_env().map_err(|e| e.to_string())?);
    let mut issues: Vec<String> = Vec::new();

    // The fallibility analysis is crate-wide: a shim that raises through a
    // helper in a sibling module is fallible too, and the per-file scan the
    // coherence check runs cannot see that edge. Parse the whole tree once.
    let native_dir = env_path("CARGO_MANIFEST_DIR")?.join("native");
    let (fallibility, fallibility_issues) = native_raise::load_fallibility(&native_dir);
    issues.extend(fallibility_issues);

    let mut compiled: Vec<(
        String,
        axle_hir::program::HirProgram,
        ModuleThrows,
        ModuleRungs,
    )> = Vec::new();

    // Each module is sema'd in isolation, so a sibling's classes must be
    // discoverable first — otherwise a pure Axle body that throws a class
    // another module declares cannot resolve it.
    let (discovered_meta, own_by_module) =
        prediscover_stdlib_classes(&modules, runtime_metadata(), &target);

    for m in &modules {
        match parse_axle_file(&m.axle_file, &m.module_path, &discovered_meta, &target) {
            Err(e) => {
                issues.push(format!("parsing {}: {}", m.axle_file.display(), e));
                // Keep scanning other modules; skip the coherence
                // check for this one because we don't have a usable
                // `.axle` to compare against.
                continue;
            }
            Ok((hir, throws, rungs)) => compiled.push((m.module_path.clone(), hir, throws, rungs)),
        }
        // A module's `extern "C" fn`s may be satisfied by its direct `.rs`
        // pair or any sibling `.rs` in the group dir; the FFI namespace
        // (`__axle_stdlib_{stem}_…`) keeps the wider scan collision-free.
        let mut rust_symbols = HashMap::new();
        if let Some(native) = &m.native_file {
            // A symbol exported by two sibling files passes the coherence check
            // on whichever copy wins and fails only at the user's link line,
            // so the second export is refused here with both paths.
            let mut origins: HashMap<String, PathBuf> = HashMap::new();
            for path in &native_files_for(native, &mut issues) {
                match native_scan::extract_axle_native_symbols(path, &fallibility) {
                    Ok(syms) => {
                        for (name, sig) in syms {
                            match origins.get(&name) {
                                Some(first) => issues.push(format!(
                                    "native symbol `{}` is exported by both {} and {}",
                                    name,
                                    first.display(),
                                    path.display()
                                )),
                                None => {
                                    origins.insert(name.clone(), path.clone());
                                    rust_symbols.insert(name, sig);
                                }
                            }
                        }
                    }
                    Err(e) => issues.push(format!("scanning {}: {}", path.display(), e)),
                }
            }
        }
        if let Err(e) = native_scan::validate_coherence(&m.module_path, &m.axle_file, &rust_symbols)
        {
            issues.push(e.0);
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

    // Recover each module's `/** … */` doc blocks from source — the
    // lexer drops them, so they'd be absent from the shipped metadata
    // (and thus from LSP hover / completion) otherwise.
    let docs_by_module: HashMap<String, doc_index::ModuleDocs> = modules
        .iter()
        .filter_map(|m| {
            let src = fs::read_to_string(&m.axle_file).ok()?;
            Some((m.module_path.clone(), doc_index::scan_module_docs(&src)))
        })
        .collect();

    // Emit `stdlib.bc` and `stdlib_meta.bin` next to the staticlib
    // so downstream consumers (`axle_cli::pipeline`, soak tests)
    // can `include_bytes!` them.
    if issues.is_empty() {
        emit_stdlib_artifacts(&compiled, &own_by_module, &docs_by_module, &target)?;
        Ok(())
    } else {
        Err(BuildError(format!(
            "{} stdlib divergence(s):\n  - {}",
            issues.len(),
            issues.join("\n  - "),
        )))
    }
}

/// Compile each sema-clean module to LLVM bitcode, merge the N blobs into a
/// single `stdlib.bc`, and serialize [`StdlibMetadata`] to `stdlib_meta.bin`.
/// Both land in `$OUT_DIR` and are surfaced via `cargo:rustc-env` so consumers
/// know where to `include_bytes!` them from.
fn emit_stdlib_artifacts(
    compiled: &[(
        String,
        axle_hir::program::HirProgram,
        ModuleThrows,
        ModuleRungs,
    )],
    own_by_module: &HashMap<String, ModuleOwnNames>,
    docs_by_module: &HashMap<String, doc_index::ModuleDocs>,
    target: &TargetFacts,
) -> Result<(), BuildError> {
    use axle_codegen::Compiler;

    let out_dir = env_path("OUT_DIR")?;

    // A constructor a user compilation receives bodiless is read there as
    // keeping no copy of the object it builds; only this build sees its body.
    // A check that reached no constructor would hold nothing, so it must reach
    // one.
    let mut constructors_checked = 0;
    for (module_path, hir, _throws, _rungs) in compiled {
        let own = own_by_module.get(module_path);
        constructors_checked +=
            constructor_retention::refuse_parking_own_constructors(hir, |class| {
                own.is_some_and(|own| own.classes.contains(class))
            })
            .map_err(|e| BuildError(e.to_string()))?;
    }
    if constructors_checked == 0 {
        return Err(BuildError(
            "axle_stdlib build: the bodiless-constructor retention check reached no \
             constructor, so it holds nothing"
                .to_string(),
        ));
    }

    // Names are mangled to their FFI symbols before merging, so two modules
    // can reuse a short name (`fileNew`, `socketNew`) without colliding.
    //
    // Each compile targets the portable baseline CPU (`x86-64` / `generic`),
    // never the build machine's, so the shipped `stdlib.bc` cannot emit an
    // instruction a CPU that never saw the build lacks (`SIGILL`). The merge
    // below stamps no per-fn attribute.
    let mut per_module: Vec<(String, Vec<u8>)> = Vec::with_capacity(compiled.len());
    for (module_path, hir, _throws, _rungs) in compiled {
        let mut mangled = hir.clone();
        rewrite_stdlib_names(&mut mangled, module_path);
        let bytes = Compiler::new(module_path)
            .with_target(target.target)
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
        .with_target(target.target)
        .with_opt_level(OptLevel::O3)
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

    let metadata = metadata::build_stdlib_metadata(compiled, own_by_module, docs_by_module)
        .map_err(|e| BuildError(e.to_string()))?;
    let meta_bytes = metadata
        .encode()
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
fn rewrite_stdlib_names(hir: &mut axle_hir::program::HirProgram, module_path: &str) {
    // An abstract instance (`Optional<T0>` named inside `OptionalCell<T>`) is never
    // emitted or linked, and its argument is a type parameter, not an FFI
    // dimension: its functions keep their names.
    let abstract_classes: HashSet<axle_hir_core::ids::TypeId> = hir
        .types
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| hir.class_is_abstract_instance(*id))
        .collect();
    for f in hir.functions.iter_mut() {
        if f.kind
            .class()
            .is_some_and(|c| abstract_classes.contains(&c))
        {
            continue;
        }
        // `@link(symbol = "...")` overrides the standard mangling — the
        // symbol is whatever the user wrote. Used by stdlib FFI modules
        // (`std/ffi/libc/*`) to declare direct libc / libm bindings
        // without a Rust wrapper.
        if let Some(sym) = &f.link_symbol {
            f.name = sym.clone();
            continue;
        }
        // A cross-module method synthesised into this module already carries
        // its OWNING module's FFI symbol. Re-mangling it with this module's
        // stem would double-mangle it into an unresolvable symbol.
        if f.name.starts_with(stdlib_symbol::PREFIX) {
            continue;
        }
        // A generic instantiation (`Class<i32, i64>.method`) must mangle to
        // the canonical `__axle_stdlib_<stem>_<Class>_<dim>_…` form the user
        // side declares as extern; the plain path would keep the angle
        // brackets lld refuses to resolve.
        if let Some((class, dims, method)) = parse_generic_instance_name(&f.name) {
            // Keep `__ctor` as the method suffix so the cloned
            // in-place ctor lands at a symbol distinct from the
            // `_new` factory shim (which carries an explicit
            // `@link(symbol = …)` in the .axle source).
            let dim_refs: Vec<&str> = dims.iter().map(|s| s.as_str()).collect();
            match stdlib_symbol::mangle_generic_method(module_path, class, &dim_refs, method) {
                Ok(sym) => {
                    f.name = sym;
                    continue;
                }
                Err(e) => panic!(
                    "rewrite_stdlib_names: cannot mangle generic instance `{}`: {}",
                    f.name, e,
                ),
            }
        }
        // A ctor / dtor is named with `::` (`StringBuilder::__ctor`), an
        // instance method with `.`; both must mangle through `mangle_method`
        // so the user side's synthesised extern resolves, rather than the
        // separator surviving into the symbol and failing to link.
        if let Some((class, method)) = f.name.split_once("::") {
            f.name = stdlib_symbol::mangle_method(module_path, class, method);
        } else if let Some((class, method)) = f.name.split_once('.') {
            f.name = stdlib_symbol::mangle_method(module_path, class, method);
        } else {
            f.name = stdlib_symbol::mangle(module_path, &f.name);
        }
    }
}

/// Parse a generic-instance HIR function name produced by sema's
/// `try_instantiate` + `rebrand_user_class_symbol`. Two shapes:
///
///   `Class<dim, dim>.method`      → method ("." separator)
///   `Class<dim, dim>::__ctor`     → ctor / dtor ("::" separator)
///
/// Returns `(base_class, mono_dims, short_method)`. `None` on a
/// name that doesn't look like a generic instantiation — caller
/// falls back to the standard non-generic mangling.
///
/// Depth-aware bracket matching so nested generics
/// (`Container<ArrayList<i32>>`) don't split on the inner `>`.
/// Mismatched brackets return `None`.
fn parse_generic_instance_name(name: &str) -> Option<(&str, Vec<String>, &str)> {
    let bytes = name.as_bytes();
    let lt = bytes.iter().position(|&b| b == b'<')?;
    let mut depth: u32 = 0;
    let mut gt: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate().skip(lt) {
        match b {
            b'<' => depth += 1,
            b'>' => {
                depth -= 1;
                if depth == 0 {
                    gt = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let gt = gt?;
    let class = &name[..lt];
    // Top-level comma split — same depth tracking so
    // `Pair<i32, i64>, string` splits into two entries, not three.
    let inside = &name[lt + 1..gt];
    let mut dims: Vec<String> = Vec::new();
    let mut start = 0;
    let mut sub_depth: u32 = 0;
    for (i, &b) in inside.as_bytes().iter().enumerate() {
        match b {
            b'<' => sub_depth += 1,
            b'>' => sub_depth = sub_depth.saturating_sub(1),
            b',' if sub_depth == 0 => {
                dims.push(inside[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    dims.push(inside[start..].trim().to_string());
    let rest = &name[gt + 1..];
    let method = rest.strip_prefix("::").or_else(|| rest.strip_prefix('.'))?;
    Some((class, dims, method))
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
    walk_axle_dir(&axle_dir, &axle_dir, &native_dir, &mut modules)?;
    modules.sort_by(|a, b| a.module_path.cmp(&b.module_path));
    Ok(modules)
}

fn walk_axle_dir(
    root: &Path,
    dir: &Path,
    native_dir: &Path,
    out: &mut Vec<ModuleSource>,
) -> Result<(), BuildError> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        if ft.is_dir() {
            walk_axle_dir(root, &path, native_dir, out)?;
            continue;
        }
        if path.extension().and_then(|s| s.to_str()) != Some("axle") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        // The directory components between `axle/` and the file are the
        // user-facing module path: `axle/ffi/libm.axle` → `std/ffi/libm`.
        // Keying on the immediate parent alone would drop `ffi` and leave
        // the module unreachable by its written path.
        let rel = path.strip_prefix(root).unwrap_or(path.as_path());
        let dirs: Vec<String> = rel
            .parent()
            .into_iter()
            .flat_map(|p| p.components())
            .filter_map(|c| c.as_os_str().to_str().map(str::to_string))
            .collect();
        let stem_pair = match dirs.last() {
            Some(group) => native_dir.join(group).join(format!("{}.rs", stem)),
            None => native_dir.join(format!("{}.rs", stem)),
        };
        // An umbrella module (`axle/net/net.axle`) often has no stem-named
        // pair — its shims live in dir-siblings. Anchoring the scan at the
        // group's `mod.rs` makes `native_files_for` sweep the whole group dir,
        // so the umbrella's `extern "C" fn`s stay coherence-checked.
        let native_file = if stem_pair.exists() {
            stem_pair
        } else {
            match dirs.last() {
                Some(group) => native_dir.join(group).join("mod.rs"),
                None => stem_pair,
            }
        };
        // When the stem repeats its immediate dir, collapse it:
        // `axle/concurrent/concurrent.axle` is the umbrella module for
        // the `concurrent` group, reachable as `std/concurrent`.
        let mut segments = dirs;
        if segments.last().map(String::as_str) != Some(stem) {
            segments.push(stem.to_string());
        }
        let module_path = format!("std/{}", segments.join("/"));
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
fn parse_axle_file(
    path: &Path,
    module_path: &str,
    discovered_meta: &StdlibMetadata,
    target: &TargetFacts,
) -> Result<(axle_hir::program::HirProgram, ModuleThrows, ModuleRungs), String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let tokens = axle_lexer::tokenize(&text).map_err(|errs| format!("lex errors: {:?}", errs))?;
    let program = axle_parser::parse(tokens).map_err(|errs| format!("parse errors: {:?}", errs))?;
    let throws = collect_throws_names(&program);
    let rungs = collect_member_rungs(&program);
    // Name the module so every type declared here carries its declaration
    // site. Each `.axle` compiles to its own bitcode blob and the blobs are
    // merged; a bare class name would let LLVM equate two unrelated layouts.
    let mut opts = AnalyzeOptions::for_stdlib_with(discovered_meta).in_module(module_path);
    opts.target = Some(target.clone());
    let hir = axle_sema::analyze_with_opts(&program, opts).map_err(|errs| {
        let preview: Vec<String> = errs.iter().take(5).map(|e| format!("{}", e)).collect();
        format!(
            "sema errors ({} total, first {}):\n    {}",
            errs.len(),
            preview.len(),
            preview.join("\n    "),
        )
    })?;
    Ok((hir, throws, rungs))
}

/// Walk a parsed `.axle` AST and collect each declared `throws` class name,
/// keyed by the HIR-visible name: free functions under their bare name,
/// class methods under `"Class.method"` (matching `HirFunctionExport.name`),
/// trait contract methods under `"Trait.method"`.
///
/// Traits are collected here rather than read back off the HIR for the same
/// reason class methods are: a module is compiled in isolation, so a
/// cross-module exception class does not survive as a `HirType::User` and the
/// name is the only form that crosses the blob. A trait whose contract loses
/// its `throws` is worse than a function that does — every implementer is then
/// checked against a contract that appears to permit nothing.
fn collect_throws_names(program: &axle_ast::program::Program) -> ModuleThrows {
    use axle_ast::declaration::{ClassMember, DeclarationKind};
    use axle_ast::types::AxleType;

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
            DeclarationKind::Function(f) if !f.throws.is_empty() => {
                map.insert(f.name.clone(), throw_names(&f.throws));
            }
            // Both kinds that carry a class body: an exception's own members
            // declare error sets like any other, and a contract this table
            // misses is one the user compilation never learns about.
            DeclarationKind::Class(_) | DeclarationKind::Exception(_) => {
                let Some(body) = decl.class_body() else {
                    continue;
                };
                for member in body.members {
                    match member {
                        ClassMember::Method(m) if !m.throws.is_empty() => {
                            map.insert(format!("{}.{}", body.name, m.name), throw_names(&m.throws));
                        }
                        // Keyed by the ctor's HIR name (not the
                        // `Class.member` shape methods use), because that is
                        // the name the export reads it back under: a
                        // `new X(...)` propagates its `throws` only once the
                        // name it travels under is one the other side looks up.
                        ClassMember::Constructor(ctor) if !ctor.throws.is_empty() => {
                            map.insert(naming::ctor_of(body.name), throw_names(&ctor.throws));
                        }
                        _ => {}
                    }
                }
            }
            DeclarationKind::Trait(t) => {
                for m in &t.methods {
                    if !m.throws.is_empty() {
                        map.insert(format!("{}.{}", t.name, m.name), throw_names(&m.throws));
                    }
                }
            }
            _ => {}
        }
    }
    map
}

/// Every `"Class.method"` in this module, with the rung its declaration
/// carries. Only the members of a class body: a free function's reach is
/// decided by the module's import surface, not by the member ladder.
fn collect_member_rungs(program: &axle_ast::program::Program) -> ModuleRungs {
    use axle_ast::declaration::ClassMember;

    let mut map = ModuleRungs::new();
    for decl in &program.declarations {
        let Some(body) = decl.class_body() else {
            continue;
        };
        for member in body.members {
            if let ClassMember::Method(m) = member {
                map.insert(format!("{}.{}", body.name, m.name), m.visibility);
            }
        }
    }
    map
}

/// Lexical class-discovery — walks every stdlib `.axle` AST and
/// extends a base [`StdlibMetadata`] with every declared class.
/// Sema for each module then sees stdlib classes from sibling
/// modules without needing a built-and-compiled metadata blob, so
/// `class IllegalArgumentException` declared in `lang.axle` is
/// visible to `checks.axle`'s `throw IllegalArgumentException(...)`
/// at the same build pass.
///
/// Field / parameter types are resolved with a deliberately shallow
/// AST → `HirTypeRef` lowering: primitives map directly, every
/// other `Named { name, .. }` collapses to `HirTypeRef::User(name)`.
/// That's enough for sema's `find_class_any_module` lookup +
/// `synthesize` to register the class; full type fidelity comes
/// later, when [`build_stdlib_metadata`] re-derives the metadata
/// from the sema'd HIR (the authoritative blob shipped in
/// `stdlib_meta.bin`).
fn prediscover_stdlib_classes(
    modules: &[ModuleSource],
    base: Option<&StdlibMetadata>,
    target: &TargetFacts,
) -> (StdlibMetadata, HashMap<String, ModuleOwnNames>) {
    use axle_ast::declaration::{ClassMember, DeclarationKind};
    use axle_hir_core::naming::Visibility;
    use axle_hir_exports::{
        HirClassExport, HirFieldExport, HirFunctionExport, HirModuleExport, HirTraitExport,
        HirTypeExport, HirTypeExportKind, HirTypeRef, StdlibMetadata, StdlibModule,
    };

    let mut meta = match base {
        Some(m) => m.clone(),
        None => StdlibMetadata::empty(),
    };
    let mut own_by_module: HashMap<String, ModuleOwnNames> = HashMap::new();

    for m in modules {
        // A read/lex/parse failure drops the module from class discovery; the
        // `cargo:warning=` names it now so a sibling's "undefined type" is not
        // the first symptom seen.
        let text = match fs::read_to_string(&m.axle_file) {
            Ok(t) => t,
            Err(e) => {
                println!(
                    "cargo:warning=stdlib prediscovery: skipping {} (read failed: {e})",
                    m.module_path
                );
                continue;
            }
        };
        let Ok(tokens) = axle_lexer::tokenize(&text) else {
            println!(
                "cargo:warning=stdlib prediscovery: skipping {} (lex failed)",
                m.module_path
            );
            continue;
        };
        let Ok(program) = axle_parser::parse(tokens) else {
            println!(
                "cargo:warning=stdlib prediscovery: skipping {} (parse failed)",
                m.module_path
            );
            continue;
        };

        let mut classes: Vec<HirClassExport> = Vec::new();
        let mut functions: Vec<HirFunctionExport> = Vec::new();
        let mut enums: Vec<HirTypeExport> = Vec::new();
        let mut structs: Vec<HirTypeExport> = Vec::new();
        let mut consts: Vec<HirConstExport> = Vec::new();
        let mut traits: Vec<HirTraitExport> = Vec::new();
        let own = own_by_module.entry(m.module_path.clone()).or_default();
        // Read with the module's own vocabulary and `@target` selection, so a
        // sibling is told what the lowering stamps (`build_modules::wait_export`).
        let mut opts = AnalyzeOptions::for_stdlib();
        opts.target = Some(target.clone());
        own.bindings = declared_bindings(&program, &opts);

        for decl in &program.declarations {
            // `own` is what tells this module's declarations apart from the
            // stubs sema synthesises into its HIR for a sibling's
            // (`ModuleOwnNames`).
            match &decl.kind {
                DeclarationKind::Function(f) => {
                    own.functions.insert(f.name.clone());
                    // Exported in this pass so a sibling's `use std::this::fn`
                    // resolves to a real call rather than an unresolved import,
                    // which is what lets `ffi/libc/*` bindings be shared.
                    functions.push(function_export(
                        f,
                        f.name.clone(),
                        own.bindings.of(&f.name),
                        None,
                    ));
                }
                // A `trait` is exported through both the trait list and the
                // signature list: a sibling cannot `use std::io::InputStream`
                // unless the import check finds the name here. The full export
                // is rebuilt later; a sibling needs only the contract's shape.
                DeclarationKind::Trait(t) => {
                    own.traits.insert(t.name.clone());
                    traits.push(trait_export(t));
                }
                DeclarationKind::Enum(e) => {
                    // Exported so a sibling can name the enum's type and
                    // variants; discriminants use the same fold and successor
                    // rule as sema's lowering, so a synthesised copy carries
                    // the owning module's tags (`enum_tags_lockstep.rs`).
                    own.enums.insert(e.name.clone());
                    let backing = e
                        .backing
                        .as_ref()
                        .map(ast_type_to_shallow_ref)
                        .unwrap_or(HirTypeRef::I32);
                    let mut variants: Vec<(String, i64)> = Vec::with_capacity(e.variants.len());
                    let mut next: i128 = 0;
                    for v in &e.variants {
                        let disc = match &v.discriminant {
                            Some(expr) => eval_enum_discriminant(expr).unwrap_or(next),
                            None => next,
                        };
                        next = next_enum_discriminant(disc);
                        // Folded at the literal's width to match sema; a
                        // discriminant no `i64` can name fits no backing type
                        // either — sema reports it, and `0` keeps the table's
                        // shape rather than dropping a variant.
                        variants.push((v.name.clone(), i64::try_from(disc).unwrap_or(0)));
                    }
                    enums.push(HirTypeExport {
                        name: e.name.clone(),
                        kind: HirTypeExportKind::Enum { backing, variants },
                        doc: None,
                    });
                }
                // A `struct` is exported (field types, rungs, and omitted-field
                // defaults) so a sibling naming it in a signature can construct
                // it; sema's `synthesize_struct` reads this record.
                //
                // A `pub const` is the fourth thing a `use` leaf can name;
                // without the export a sibling needing the value copied it —
                // the drift a constant exists to prevent.
                DeclarationKind::Variable(v)
                    if v.mutability == Mutability::Immutable
                        && matches!(decl.visibility, axle_ast::declaration::Visibility::Public) =>
                {
                    if let Some(export) = const_export(&m.module_path, v) {
                        own.consts.push(export.clone());
                        consts.push(export);
                    }
                }
                DeclarationKind::Struct(s) => {
                    let export = struct_export(&m.module_path, s);
                    own.structs.push(export.clone());
                    structs.push(export);
                }
                _ => {}
            }
            // Both kinds that carry a class body are exported: a sibling
            // module sema'd during this same build must see an exception as an
            // exception, and the two facts only the keyword gives — the
            // generic clause and the circuit — are read here beside the body.
            let (generic_param_names, is_exception) = match &decl.kind {
                DeclarationKind::Class(k) => (k.generic_param_names(), false),
                DeclarationKind::Exception(k) => (k.generic_param_names(), true),
                _ => continue,
            };
            let Some(c) = decl.class_body() else {
                continue;
            };
            own.classes.insert(c.name.to_string());
            for memb in c.members {
                if let ClassMember::Method(f) = memb {
                    let qualified = naming::llvm_name(c.name, &f.name);
                    own.functions.insert(qualified.clone());
                    // Exported (with the synthetic `self` at index 0) so a
                    // sibling's `register_methods` resolves it in this pass.
                    let binding = own.bindings.of(&qualified);
                    functions.push(function_export(f, qualified, binding, Some(c.name)));
                }
            }
            // The explicit constructor, found once. Everything the export says
            // about it is read off this — its signature, the names of its
            // slots, and the error set a `new C(...)` propagates — so the four
            // answers cannot disagree about which declaration they describe.
            let ctor = c.members.iter().find_map(|memb| match memb {
                ClassMember::Constructor(ctor) => Some(ctor),
                _ => None,
            });
            // A generic class's ctor body travels in the metadata so user
            // compilation monomorphises it locally; registering its canonical
            // `Class::__ctor` name keeps the lowered ctor in the export.
            if !generic_param_names.is_empty() && ctor.is_some() {
                own.functions.insert(naming::ctor_of(c.name));
            }
            let fields: Vec<HirFieldExport> = c
                .members
                .iter()
                .filter_map(|memb| match memb {
                    ClassMember::Field(f) => Some(HirFieldExport {
                        name: f.name.clone(),
                        ty: ast_type_to_shallow_ref(&f.field_type),
                        visibility: Visibility::Public,
                    }),
                    _ => None,
                })
                .collect();
            let methods: Vec<String> = c
                .members
                .iter()
                .filter_map(|memb| match memb {
                    ClassMember::Method(f) => Some(f.name.clone()),
                    _ => None,
                })
                .collect();
            let ctor_params: Vec<HirTypeRef> = ctor
                .map(|k| {
                    k.params
                        .iter()
                        .map(|p| ast_type_to_shallow_ref(&p.param_type))
                        .collect()
                })
                .unwrap_or_default();
            let ctor_param_names: Vec<String> = ctor
                .map(|k| k.params.iter().map(|p| p.name.clone()).collect())
                .unwrap_or_default();
            // Read off the AST like the types beside it: a sibling module's
            // call is held to these by the call-site grant rule, and an empty
            // list would read every parameter as one that only reads.
            let ctor_param_ownership: Vec<OwnershipKind> = ctor
                .map(|k| k.params.iter().map(|p| p.ownership).collect())
                .unwrap_or_default();
            // Filled here as well as in `build_modules::metadata`: an empty
            // error set is a *claim* that the ctor declares none, and "not
            // carried" must not read as "declares nothing".
            let ctor_throws: Vec<String> = ctor
                .map(|k| {
                    k.throws
                        .iter()
                        .filter_map(|t| match t {
                            AxleType::Named { name, .. } => Some(name.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            // A handle class's ctor is the Rust `_new` shim, whose call edge
            // the compiler trusts to raise nothing — so a fallible ctor on one
            // is refused here, where the model is wrong.
            let has_fields = c
                .members
                .iter()
                .any(|memb| matches!(memb, ClassMember::Field(_)));
            let declares_native_instance_method = c.members.iter().any(|memb| match memb {
                ClassMember::Method(f) => f.is_native_instance_method(),
                _ => false,
            });
            if !is_exception
                && has_fields
                && declares_native_instance_method
                && !ctor_throws.is_empty()
            {
                panic!(
                    "axle_stdlib build: handle class `{}` in `{}` declares `constructor(...) ! {}`; \
                     a handle class's constructor is its native `_new` shim, whose call edge \
                     `may_throw` trusts to raise nothing, so the exception would cross every \
                     `new {}(...)` without a poll. Model the fallible step as a method with a \
                     `throws` clause, or make the class a regular heap class.",
                    c.name,
                    m.module_path,
                    ctor_throws.join(", "),
                    c.name,
                );
            }
            let extends: Vec<String> = match c.base {
                Some(AxleType::Named { name, .. }) => vec![name.clone()],
                _ => Vec::new(),
            };
            let implements: Vec<String> = c
                .traits
                .iter()
                .filter_map(|iface| match iface {
                    AxleType::Named { name, .. } => Some(name.clone()),
                    _ => None,
                })
                .collect();
            classes.push(HirClassExport {
                name: c.name.to_string(),
                fields,
                methods,
                extends,
                implements,
                ctor_params,
                ctor_param_names,
                ctor_throws,
                ctor_kept_params: Vec::new(),
                ctor_param_ownership,
                ctor_doc: None,
                generic_params: generic_param_names,
                method_docs: Vec::new(),
                // Prediscovery is AST-shallow; the lowered slot table is
                // attached in `build_modules::metadata`.
                method_slots: Vec::new(),
                abstract_instances: Vec::new(),
                doc: None,
                // The keyword is known at parse time, so a sibling module
                // sema'd during the stdlib's own build sees an exception as
                // an exception rather than as a plain class.
                is_exception,
                // Settled from the lowered methods in `build_modules::metadata`,
                // which sees the `drop()` the shallow pass does not.
                has_destructor: false,
            });
        }

        if classes.is_empty()
            && functions.is_empty()
            && enums.is_empty()
            && structs.is_empty()
            && consts.is_empty()
        {
            continue;
        }

        // One `types` list holds both value-type flavours, which is the shape
        // the export schema has: a consumer asks whether a module declares a
        // type of this name, and the `kind` says which synthesiser answers.
        let mut types = enums;
        types.append(&mut structs);

        match meta.modules.iter_mut().find(|sm| sm.path == m.module_path) {
            Some(sm) => {
                sm.hir.classes.extend(classes);
                sm.hir.functions.extend(functions);
                sm.hir.types.extend(types);
                sm.hir.consts.extend(consts);
            }
            None => meta.modules.push(StdlibModule {
                path: m.module_path.clone(),
                hir: HirModuleExport {
                    classes,
                    functions,
                    types,
                    traits,
                    consts,
                },
            }),
        }
    }

    (meta, own_by_module)
}

/// The rung a declaration is exported at — the blob's single answer to
/// "can a *user* crate reach this?".
///
/// A **class member** (`Some(rung)`) carries the source ladder, projected onto
/// the three rungs that can still differ once a user crate reads the blob:
/// `pub(file)` and `pub(crate)` name scopes inside the stdlib, and a user
/// crate is neither, so they say exactly what the unmarked rung says.
/// **`None`** is a free function, whose reach is decided by the module's
/// import surface rather than by the member ladder — exported at the top rung
/// so the blob records nothing it would then have to keep true.
///
/// One projection, two producers: the prediscovery pass builds an export from
/// the AST and `metadata` builds one from the lowered HIR, and a blob whose
/// two halves disagreed about a rung would refuse a call in one build and
/// admit it in the next.
pub(crate) fn exported_rung(
    declared: Option<axle_ast::declaration::Visibility>,
) -> axle_hir_core::naming::Visibility {
    use axle_hir_core::naming::Visibility;
    match declared {
        None | Some(axle_ast::declaration::Visibility::Public) => Visibility::Public,
        Some(axle_ast::declaration::Visibility::Derived) => Visibility::Derived,
        Some(
            axle_ast::declaration::Visibility::Private
            | axle_ast::declaration::Visibility::File
            | axle_ast::declaration::Visibility::Crate,
        ) => Visibility::Private,
    }
}

/// Build the exported signature for a free function or a class method.
///
/// For an instance method (`receiver = Some(class)`, not `is_static`) a
/// synthetic `self` ref is prepended at index 0 — the consuming
/// `make_native_params` indexes param 0 as the receiver, matching the
/// shipped metadata's method shape (where the HIR method already carries
/// `self`). A free function or a `static fn` carries only its declared
/// params. The FFI symbol is recomputed downstream from `link_symbol` or the
/// module mangling, so `ffi_symbol` stays `None`. `binding` is the
/// declaration's own `@link` and `@wait` (`axle_sema::declared_bindings`); the
/// lowered export in `build_modules::metadata` adds what a body reaches.
fn function_export(
    f: &axle_ast::declaration::FunctionDecl,
    name: String,
    binding: &DeclaredBinding,
    receiver: Option<&str>,
) -> HirFunctionExport {
    use axle_hir_exports::{HirFunctionExport, HirTypeRef};
    let mut params: Vec<HirTypeRef> = Vec::new();
    let mut param_names: Vec<String> = Vec::new();
    // A leading `self` / `mut self` receiver (the parser's `self`-named,
    // `Inferred`-typed sentinel) is NOT a user param — the synthetic receiver
    // is prepended below. Skipping it avoids both a double `self` and an
    // `Inferred` type falling through to the `<unmodeled>` sentinel.
    let has_self = f.params.first().is_some_and(|p| {
        p.name == naming::SELF_PARAM_NAME && matches!(p.param_type, AxleType::Inferred)
    });
    let user_params = if has_self {
        &f.params[1..]
    } else {
        &f.params[..]
    };
    // Prepend the synthetic receiver only for a genuine instance method — one
    // that declares `self` and is not `static` (matching `convert_method`).
    if let Some(class) = receiver {
        if has_self && !f.is_static {
            params.push(HirTypeRef::User(class.to_string()));
            param_names.push(naming::SELF_PARAM_NAME.to_string());
        }
    }
    params.extend(
        user_params
            .iter()
            .map(|p| ast_type_to_shallow_ref(&p.param_type)),
    );
    param_names.extend(user_params.iter().map(|p| p.name.clone()));
    // One row per entry of `params`, the receiver included, as the lowered
    // export writes it: a sibling module's call is held to these by the
    // call-site grant rule before the lowered export supersedes this one.
    let param_ownership: Vec<OwnershipKind> = match params.len() > user_params.len() {
        true => f.params[..1]
            .iter()
            .chain(user_params)
            .map(|p| p.ownership)
            .collect(),
        false => user_params.iter().map(|p| p.ownership).collect(),
    };
    HirFunctionExport {
        name,
        params,
        param_names,
        return_type: ast_type_to_shallow_ref(&f.return_type),
        throws: f
            .throws
            .iter()
            .filter_map(|t| match t {
                AxleType::Named { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect(),
        // `is_native` is the flag the compiler's handle verdict reads together
        // with `is_static`; the build's own refusal of a fallible handle
        // constructor keys on the same predicate, so the two cannot drift.
        is_native: matches!(f.extern_link, Some(ExternLink::Import(_))),
        is_static: f.is_static,
        ffi_symbol: None,
        link_symbol: binding.link_symbol.clone(),
        visibility: exported_rung(receiver.is_some().then_some(f.visibility)),
        doc: None,
        // Prediscovery exports are AST-shallow (no lowered HIR body here);
        // the generic-method bodies + their ref tables are attached from
        // the lowered HIR in `build_modules::metadata`.
        generic_body: None,
        generic_body_refs: None,
        // `false` here is the pre-existing signature inference, so a shallow
        // entry that never reaches a consumer changes nothing.
        returns_borrowed_field: false,
        // Same supersession: the freshness verdict needs the lowered body.
        returns_fresh_alloc: false,
        kept_params: Vec::new(),
        param_ownership,
        wait: binding.wait,
        // A body's `return self` is solved on the lowered HIR in
        // `build_modules::metadata`, which supersedes this; the AST alone
        // proves nothing, and `None` is the fresh reading.
        returned_argument: None,
    }
}

/// AST-shallow export of a `trait` declaration, for the prediscovery pass.
///
/// It answers one question a sibling module asks: does the written module
/// declare this contract, and what shape does it have. Default bodies are
/// deliberately absent — they are lowered HIR with build-relative ids, and
/// `build_modules::metadata` attaches them from the real HIR afterwards.
/// Supertraits are listed as written; the transitive flattening the final
/// export carries is likewise that later pass's job.
fn trait_export(t: &axle_ast::declaration::TraitDecl) -> HirTraitExport {
    use axle_hir_exports::{HirTraitExport, HirTraitMethodExport};
    let named = |ty: &axle_ast::types::AxleType| match ty {
        AxleType::Named { name, .. } => Some(name.clone()),
        _ => None,
    };
    HirTraitExport {
        name: t.name.clone(),
        generic_params: t.generic_param_names(),
        methods: t
            .methods
            .iter()
            .map(|m| HirTraitMethodExport {
                name: m.name.clone(),
                // Read off the leading `self` the way `params` drops it: a
                // module built later reads this sketch before the lowered-HIR
                // export replaces it, and holds a redeclaration to it.
                receiver: m
                    .params
                    .first()
                    .filter(|p| {
                        p.name == naming::SELF_PARAM_NAME
                            && matches!(p.param_type, AxleType::Inferred)
                    })
                    .map(|p| p.ownership),
                param_ownership: m
                    .params
                    .iter()
                    .filter(|p| {
                        p.name != naming::SELF_PARAM_NAME
                            || !matches!(p.param_type, AxleType::Inferred)
                    })
                    .map(|p| p.ownership)
                    .collect(),
                // The parser's `self` receiver is `Inferred`-typed and is
                // not a declared parameter; `function_export` drops it the
                // same way for a class method.
                params: m
                    .params
                    .iter()
                    .filter(|p| {
                        p.name != naming::SELF_PARAM_NAME
                            || !matches!(p.param_type, AxleType::Inferred)
                    })
                    .map(|p| ast_type_to_shallow_ref(&p.param_type))
                    .collect(),
                return_type: ast_type_to_shallow_ref(&m.return_type),
                throws: m.throws.iter().filter_map(named).collect(),
                default_body: None,
                default_body_refs: None,
            })
            .collect(),
        extends: t.supertraits.iter().filter_map(named).collect(),
    }
}

/// Build the export for a `struct` declaration, read from the AST.
///
/// The AST is the only side that can build it: a field's `= <literal>` is
/// source, and the lowered `HirTypeDef::Struct` keeps the field's name, type
/// and rung but not the default. So this is the single producer, and the
/// metadata pass re-emits what it returns.
///
/// A **generic** struct is refused rather than exported: the record carries
/// concrete field types, so a `Pair<A, B>` would cross as a struct whose
/// fields name a type parameter no consumer can resolve, and the consumer
/// would synthesise a layout of `Error`-typed slots without saying so.
fn struct_export(module_path: &str, s: &StructDecl) -> HirTypeExport {
    use axle_hir_exports::{HirStructFieldExport, HirTypeExport, HirTypeExportKind};
    assert!(
        s.generic_params.is_empty(),
        "axle_stdlib build: struct `{}` in `{}` is generic; a stdlib struct \
         crossing the metadata boundary must be concrete (the export carries \
         field types, not a substitution).",
        s.name,
        module_path,
    );
    let fields = s
        .fields
        .iter()
        .map(|f| HirStructFieldExport {
            name: f.name.clone(),
            ty: ast_type_to_shallow_ref(&f.field_type),
            visibility: exported_rung(Some(f.visibility)),
            default: f.default.as_deref().map(|expr| {
                const_default(expr).unwrap_or_else(|| {
                    panic!(
                        "axle_stdlib build: struct `{}` field `{}` in `{}` has a \
                         non-literal default; a default crossing the metadata \
                         boundary is re-materialised as a literal at each \
                         construction site, so it must be one.",
                        s.name, f.name, module_path,
                    )
                })
            }),
        })
        .collect();
    HirTypeExport {
        name: s.name.clone(),
        kind: HirTypeExportKind::Struct { fields },
        doc: None,
    }
}

/// Build the export for a module-level `pub const`, read from the AST.
///
/// `None` — the declaration is skipped, not refused — when it has no type
/// annotation or its value is not a literal. A constant is refused rather than
/// exported half-way only where the author asked for the export by writing
/// `pub`; a module-private `const` computed from another is ordinary and none
/// of the boundary's business, and this is reached for `pub` ones alone.
fn const_export(module_path: &str, v: &VariableDecl) -> Option<HirConstExport> {
    use axle_hir_exports::HirConstExport;
    let ty = v.var_type.as_ref()?;
    let init = v.initializer.as_ref()?;
    let value = const_default(init).unwrap_or_else(|| {
        panic!(
            "axle_stdlib build: `pub const {}` in `{}` has a non-literal value; \
             a constant crossing the metadata boundary is re-materialised as a \
             literal on the other side, so it must be one.",
            v.name, module_path,
        )
    });
    Some(HirConstExport {
        name: v.name.clone(),
        ty: ast_type_to_shallow_ref(ty),
        value,
        doc: None,
    })
}

/// The four literal shapes a field default may cross the boundary as.
///
/// `None` for anything else — a call, a name, an arithmetic expression —
/// which the caller turns into a build-time refusal naming the field. The
/// negative sign is folded here so `= -1` reads as the literal it plainly is
/// rather than as the unary expression it parses to.
fn const_default(expr: &Expression) -> Option<ConstDefault> {
    use axle_ast::expression::{ExpressionKind, UnaryOp};
    use axle_hir_exports::ConstDefault;

    match &expr.kind {
        ExpressionKind::IntLiteral(v) => Some(ConstDefault::Int(*v)),
        ExpressionKind::FloatLiteral(v) => Some(ConstDefault::Float(*v)),
        ExpressionKind::BoolLiteral(v) => Some(ConstDefault::Bool(*v)),
        ExpressionKind::StringLiteral(v) => Some(ConstDefault::Text(v.clone())),
        ExpressionKind::Unary {
            op: UnaryOp::Negate,
            operand,
        } => match const_default(operand)? {
            ConstDefault::Int(v) => Some(ConstDefault::Int(-v)),
            ConstDefault::Float(v) => Some(ConstDefault::Float(-v)),
            ConstDefault::Bool(_) | ConstDefault::Text(_) => None,
        },
        _ => None,
    }
}

/// Const-fold an enum discriminant initializer at prediscovery
/// time. Mirrors `axle_sema`'s enum-lowering `eval_const_int` (AST-level,
/// no context) so a cross-module enum synthesised from this metadata
/// carries the same tags as the owning module's sema lowering. Returns
/// `None` for a non-constant initializer (the caller auto-increments).
fn eval_enum_discriminant(expr: &Expression) -> Option<i128> {
    use axle_ast::expression::{BinaryOp, ExpressionKind, UnaryOp};
    match &expr.kind {
        ExpressionKind::IntLiteral(v) => Some(*v),
        ExpressionKind::Unary { op, operand } => {
            let v = eval_enum_discriminant(operand)?;
            match op {
                UnaryOp::Negate => v.checked_neg(),
                UnaryOp::BitNot => Some(!v),
                UnaryOp::LogicalNot => None,
            }
        }
        ExpressionKind::Binary { left, op, right } => {
            let l = eval_enum_discriminant(left)?;
            let r = eval_enum_discriminant(right)?;
            match op {
                BinaryOp::Add => l.checked_add(r),
                BinaryOp::Sub => l.checked_sub(r),
                BinaryOp::Mul => l.checked_mul(r),
                BinaryOp::Div if r != 0 => l.checked_div(r),
                BinaryOp::Mod if r != 0 => l.checked_rem(r),
                BinaryOp::BitAnd => Some(l & r),
                BinaryOp::BitOr => Some(l | r),
                BinaryOp::BitXor => Some(l ^ r),
                BinaryOp::ShiftLeft => u32::try_from(r).ok().and_then(|s| l.checked_shl(s)),
                BinaryOp::ShiftRight => u32::try_from(r).ok().and_then(|s| l.checked_shr(s)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Shallow AST type → `HirTypeRef`. Handles the primitives directly;
/// every other shape collapses to `User(name)` (or a best-effort
/// recursive wrapper for `Nullable` / `Array`). Used by the lexical
/// class discovery pass — full type resolution happens later via sema.
fn ast_type_to_shallow_ref(t: &axle_ast::types::AxleType) -> HirTypeRef {
    use axle_ast::types::AxleType;
    use axle_hir_exports::HirTypeRef;

    match t {
        AxleType::Void => HirTypeRef::Void,
        AxleType::Boolean => HirTypeRef::Bool,
        AxleType::I8 => HirTypeRef::I8,
        AxleType::I16 => HirTypeRef::I16,
        AxleType::I32 => HirTypeRef::I32,
        AxleType::I64 => HirTypeRef::I64,
        AxleType::F32 => HirTypeRef::F32,
        AxleType::F64 => HirTypeRef::F64,
        AxleType::Char => HirTypeRef::Char,
        AxleType::String => HirTypeRef::String,
        // `Future<T>` is a builtin generic with a ref of its own; collapsing
        // it to `User("Future")` makes a sibling naming a class that carries
        // one fail to resolve it, blaming a stale
        // `stdlib_meta.bin` for something the blob never held.
        AxleType::Named {
            name, generic_args, ..
        } if name == naming::FUTURE_TYPE_NAME => {
            let inner = generic_args
                .first()
                .map(ast_type_to_shallow_ref)
                .unwrap_or(HirTypeRef::Void);
            HirTypeRef::Future(Box::new(inner))
        }
        AxleType::Named { name, .. } => HirTypeRef::User(name.clone()),
        AxleType::Nullable(inner) => HirTypeRef::Nullable(Box::new(ast_type_to_shallow_ref(inner))),
        AxleType::Array { element_type, size } => HirTypeRef::Array {
            elem: Box::new(ast_type_to_shallow_ref(element_type)),
            size: *size,
        },
        // `ptr` / `ptr<T>` — pervasive in the libc/FFI free-fn
        // signatures the cross-module pre-discovery now exports.
        AxleType::Pointer(inner) => {
            HirTypeRef::Ptr(inner.as_ref().map(|t| Box::new(ast_type_to_shallow_ref(t))))
        }
        // The class skeleton only needs enough fidelity for
        // `find_class_any_module` to resolve names; precise types come from
        // sema. The reserved `<unmodeled>` sentinel is not a real identifier,
        // so it degrades to an unresolved lookup rather than aliasing an
        // empty-keyed entry.
        _ => HirTypeRef::User("<unmodeled>".to_string()),
    }
}

/// One-shot loader for `axle_runtime::RUNTIME_METADATA`. Returns `None` when
/// the runtime ships no classes (empty blob). Cached so repeated
/// [`parse_axle_file`] calls don't redeserialise the same bytes.
fn runtime_metadata() -> Option<&'static StdlibMetadata> {
    use std::sync::OnceLock;
    static CELL: OnceLock<Option<StdlibMetadata>> = OnceLock::new();
    CELL.get_or_init(|| {
        if axle_runtime::RUNTIME_METADATA.is_empty() {
            return None;
        }
        match StdlibMetadata::decode_checked(axle_runtime::RUNTIME_METADATA) {
            Ok(meta) => Some(meta),
            // A non-empty runtime blob that fails decode_checked is a stale or
            // corrupt embed — an inconsistent build, not a runtime condition.
            // A build script's job is to fail loudly on it.
            Err(e) => panic!("runtime metadata blob failed to decode: {e}"),
        }
    })
    .as_ref()
}

/// All `.rs` files whose `#[axle_native]` symbols may satisfy
/// `extern "C" fn`s in the same module group. Always includes `path`
/// itself; for files inside a group dir (`native/<group>/foo.rs`),
/// also returns every other `.rs` in that dir. A directory or entry that
/// cannot be read is reported through `issues`: dropping it would make the
/// coherence check blame a missing export for a shim that exists.
fn native_files_for(path: &Path, issues: &mut Vec<String>) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    if let Some(dir) = path.parent() {
        match fs::read_dir(dir) {
            Err(e) => issues.push(format!("reading {}: {}", dir.display(), e)),
            Ok(entries) => {
                for entry in entries {
                    let e = match entry {
                        Ok(e) => e,
                        Err(err) => {
                            issues.push(format!("reading an entry of {}: {}", dir.display(), err));
                            continue;
                        }
                    };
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
    }
    out
}

fn env_path(key: &str) -> Result<PathBuf, BuildError> {
    env::var_os(key)
        .map(PathBuf::from)
        .ok_or_else(|| BuildError(format!("missing env var {}", key)))
}
