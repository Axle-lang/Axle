//! LLVM IR code generation for Axle language.
//!
//! Converts HIR (produced by `axle_sema::analyze`) into LLVM IR, then to
//! native machine code. The public entry point is the [`Compiler`] builder.
//!
//! ## Output flavours
//!
//! The crate exposes three kinds of `Compiler::compile_hir_to_*`
//! entry points, all driven by the same builder:
//!
//! - **Binary** (`compile_hir_to_binary`) — full pipeline, links a
//!   native executable via `axle_codegen::binary`. Default.
//! - **IR text** (`compile_hir_to_ir_str`) — stops after LLVM IR
//!   text emission. Used by `--emit=llvm` and tests that snapshot
//!   the IR shape.
//! - **Bitcode** (`compile_hir_to_bitcode`) — same as IR text but
//!   in the binary `.bc` format. Used by `--emit=bitcode`.
//!
//! The builder's `with_opt_level` / `with_target` settings apply to
//! every flavour; the IR / bitcode paths skip the final
//! `binary::module_to_binary` step.

// Module-level docstrings in this crate use a hanging-indent style
// for list items where continuation lines align with the
// description column past the bullet — visually clearer for
// table-style modules listings (e.g. `functions/mod.rs`,
// `concurrency/mod.rs`). clippy's `doc_overindented_list_items`
// lint flags the alignment as excessive; suppress at crate level
// rather than reflowing the docs.
#![allow(clippy::doc_overindented_list_items)]

pub mod abi_resolver;
pub mod binary;
mod bitcode_link;
mod compiler;
pub mod config;
pub mod error;
pub mod hir_codegen;
pub mod labels;
mod post_link;
pub mod target;

pub use binary::{ir_to_binary, module_to_binary};
pub use compiler::Compiler;
pub use config::OptLevel;
pub use error::CodegenError;
pub use target::{Arch, Platform, TargetSpec};

/// Snapshot the host CPU's SIMD capability flags so `axle_sema`
/// can validate `@vectorize(width: N)` against the actual target.
/// Pure pass-through to `inkwell::TargetMachine::get_host_cpu_features()`
/// then `axle_common::SimdCapabilities::from_feature_string`. The
/// helper lives in this crate (not in `axle_common`) so the inkwell
/// dependency stays pinned to L3.
///
/// `axle_cli::pipeline` calls this once per analysis and pipes the
/// result into `AnalyzeOptions::simd_capabilities`. LSP /
/// non-codegen consumers can default to
/// `SimdCapabilities::baseline()` instead of pulling in an LLVM
/// initialisation just to populate the option.
pub fn host_simd_capabilities() -> axle_common::SimdCapabilities {
    // Cache: the host CPU's feature set is fixed for the lifetime of
    // the process, so the LLVM CPU-feature scrape runs once instead of
    // per call (repeated test/CLI invocations run many programs
    // back-to-back).
    static CACHE: std::sync::OnceLock<axle_common::SimdCapabilities> = std::sync::OnceLock::new();
    *CACHE.get_or_init(|| {
        let raw = inkwell::targets::TargetMachine::get_host_cpu_features();
        axle_common::SimdCapabilities::from_feature_string(&raw.to_string())
    })
}

/// Initialise the host LLVM backend (idempotent). `initialize_native`
/// instead of `initialize_all` so the common host-only build pays for
/// one backend setup, not ~15 — measurable per-process startup time
/// for short-lived `axle build` invocations.
pub fn ensure_llvm_targets_initialized() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        // The `Result` is deliberately dropped: this is a `pub fn -> ()`
        // the CLI calls without error handling. A host-init failure is
        // not silently lost — the very next step that resolves a triple
        // (`Target::from_triple` in `pipeline::pass_target_machine` /
        // `strip_dead_globals`, or `create_target_machine` there) returns
        // a typed `pass_manager_target_resolution_failed` /
        // `pass_manager_target_machine_failed`. So the diagnostic surfaces
        // at the first real use, with a precise message, instead of here.
        let _ = inkwell::targets::Target::initialize_native(
            &inkwell::targets::InitializationConfig::default(),
        );
    });
}

/// Initialise whichever set of LLVM backends `triple` needs:
/// `initialize_native` when it matches the host (cheap), otherwise
/// `initialize_all` (heavier but paid once per process). Every codegen
/// entry that resolves a triple at runtime routes through this so a
/// `with_target(cross)` call doesn't need to remember to pre-init.
pub fn ensure_targets_for_triple(triple: &str) {
    if triple == host_triple_str() {
        ensure_llvm_targets_initialized();
    } else {
        ensure_all_targets_initialized();
    }
}

fn ensure_all_targets_initialized() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        inkwell::targets::Target::initialize_all(
            &inkwell::targets::InitializationConfig::default(),
        );
    });
}

/// Host triple as a `&'static str`, cached once per process — used to
/// branch host vs cross-compile init paths without re-allocating.
fn host_triple_str() -> &'static str {
    static HOST: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        inkwell::targets::TargetMachine::get_default_triple()
            .as_str()
            .to_string_lossy()
            .into_owned()
    })
}

/// Pin a module's target triple AND data layout in one shot.
///
/// Without a data layout LLVM falls back to a 32-bit-default where
/// `i64` has ABI alignment 4 — every emitted `load i64` / `store i64`
/// comes out `align 4` and pessimises the SLP vectoriser,
/// load-combine, and the bitcode writer. The layout for a triple is
/// canonical (CPU/features/opt-level don't influence it) and cached
/// per triple — repeated pins (the same compile pipeline hits this
/// 2-3× across `ProgramCodegen::new`, `Compiler`, and object emit)
/// are HashMap-cheap after the first call.
pub fn pin_module_layout(module: &inkwell::module::Module, triple: &str) {
    use inkwell::targets::{TargetData, TargetTriple};
    module.set_triple(&TargetTriple::create(triple));
    // Skip the layout cache lookup when the module already carries
    // one — repeated pins on the same module per compile are a no-op.
    if !module.get_data_layout().as_str().to_bytes().is_empty() {
        return;
    }
    // A `None` layout is not surfaced here: every triple that reaches
    // this point was validated by `TargetSpec` before codegen ran, so
    // a miss means the linked LLVM build lacks that target — the
    // module keeps LLVM's default layout and `module.verify()` /
    // the backend still gate the output.
    if let Some(layout) = cached_layout_string(triple) {
        let td = TargetData::create(&layout);
        module.set_data_layout(&td.get_data_layout());
    }
}

/// Layout string for `triple`, cached process-wide. First miss spins
/// up a generic target machine (~ms); subsequent calls are HashMap
/// lookup + clone. `None` when LLVM can't resolve the triple.
fn cached_layout_string(triple: &str) -> Option<String> {
    use inkwell::targets::{CodeModel, RelocMode, Target, TargetTriple};
    use inkwell::OptimizationLevel;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    // Tolerate a poisoned lock: the cached `HashMap` carries no
    // cross-key invariant, so a panic in another thread leaves it
    // coherent. Recovering the inner guard keeps the cache live rather
    // than degrading it to a permanent no-op (every `pin_module_layout`
    // rebuilding a generic `TargetMachine`) for the process lifetime.
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.get(triple) {
            return cached.clone();
        }
    }
    ensure_targets_for_triple(triple);
    let t = TargetTriple::create(triple);
    let layout = Target::from_triple(&t)
        .ok()
        .and_then(|tg| {
            tg.create_target_machine(
                &t,
                "generic",
                "",
                OptimizationLevel::None,
                RelocMode::PIC,
                CodeModel::Small,
            )
        })
        .map(|tm| {
            tm.get_target_data()
                .get_data_layout()
                .as_str()
                .to_string_lossy()
                .into_owned()
        });
    {
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(triple.to_string(), layout.clone());
    }
    layout
}

#[cfg(test)]
mod tests;
