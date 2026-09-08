//! Layer: L3 — Infrastructure — concrete implementations and driver-shared tools.
//! Depends on: axle_codegen_kernel (L0), axle_common (L1), axle_diagnostics (L1), axle_hir (L1).
//!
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
pub mod attribution;
pub mod binary;
mod bitcode_link;
mod compiler;
pub mod config;
pub mod error;
pub mod hir_codegen;
pub mod labels;
mod post_link;
pub mod target;
mod timings;
pub mod units;

pub use binary::{ir_to_binary, module_to_binary, runtime_lib_paths, ENV_AXLE_DEBUG_INFO};
pub use bitcode_link::bitcode_bytes_for_file;
pub use compiler::Compiler;
pub use config::OptLevel;
pub use error::CodegenError;
/// Re-exported so drivers can name the relocation model for
/// [`Compiler::with_reloc_mode`] without a direct `inkwell` dependency
/// (e.g. the CLI's `--pie` escape hatch forcing `RelocMode::PIC`).
pub use inkwell::targets::RelocMode;
pub use target::{Arch, Platform, TargetSpec};
pub use units::{BodyRole, BodySelection, UnitPlan};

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
/// rather than `initialize_all`: a host-only build pays for one backend
/// setup instead of every target LLVM was configured with, which is startup
/// time a short-lived `axle build` cannot amortise.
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
/// `initialize_native` when it matches the host (cheap), otherwise the
/// two backends Axle can emit for a cross triple. Every codegen entry
/// that resolves a triple at runtime routes through this so a
/// `with_target(cross)` call doesn't need to remember to pre-init.
pub fn ensure_targets_for_triple(triple: &str) {
    if triple == host_triple_str() {
        ensure_llvm_targets_initialized();
    } else {
        ensure_cross_targets_initialized();
    }
}

/// Axle's `target::Arch` is exactly `{ X86_64, Aarch64 }`, so a cross
/// triple only ever needs one of those two backends. We initialise both
/// (paid once per process) rather than `initialize_all`: the linked
/// inkwell carries only the `target-x86` / `target-aarch64` backends, so
/// the wider all-targets init isn't available and isn't needed.
fn ensure_cross_targets_initialized() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let config = inkwell::targets::InitializationConfig::default();
        inkwell::targets::Target::initialize_x86(&config);
        inkwell::targets::Target::initialize_aarch64(&config);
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
    // Reloc-policy module flags are NOT stamped here: this runs first from
    // `ProgramCodegen::new` (during IR emission), which has no relocation
    // context, and the flag is write-once. The emission driver stamps them
    // via `pin_reloc_flags` once it knows its `RelocMode` (see that fn).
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

/// PIC / PIE level LLVM records for a position-independent build (`2` —
/// the level clang emits under `-fPIC -fPIE`). Paired with the module
/// flags so the backend's relocation handling matches the PIC
/// `TargetMachine` the emit sites build by default.
const PIC_PIE_LEVEL: u64 = 2;

/// Stamp the `PIC Level` / `PIE Level` module flags so a module's
/// recorded relocation policy is coherent with the `TargetMachine` the
/// emit site builds. Stamped **only for `RelocMode::PIC`** (the default):
/// a static build (`RelocMode::Static`) is position-*dependent*, so the
/// PIC/PIE-level flags must be absent — stamping them would contradict
/// the absolute relocations codegen emits and can mislead the linker into
/// a PIE-vs-static mismatch.
///
/// Called by the emission driver (`prepare_user_module`), which is the
/// single point that both finalises the module and knows the compiler's
/// `RelocMode`; the earlier `pin_module_layout` pins only the (reloc-
/// independent) data layout. Idempotent: re-stamping a module that
/// already carries the flag is a no-op, so the verifier's "module flags
/// must be unique" rule is never tripped.
pub(crate) fn pin_reloc_flags(
    module: &inkwell::module::Module,
    reloc: inkwell::targets::RelocMode,
) {
    use inkwell::module::FlagBehavior;
    // A static (position-dependent) build carries no PIC/PIE level.
    if !matches!(reloc, inkwell::targets::RelocMode::PIC) {
        return;
    }
    if module.get_flag(labels::LL_MODULE_FLAG_PIC_LEVEL).is_some() {
        return;
    }
    let level = module
        .get_context()
        .i32_type()
        .const_int(PIC_PIE_LEVEL, false);
    module.add_basic_value_flag(
        labels::LL_MODULE_FLAG_PIC_LEVEL,
        FlagBehavior::Warning,
        level,
    );
    module.add_basic_value_flag(
        labels::LL_MODULE_FLAG_PIE_LEVEL,
        FlagBehavior::Warning,
        level,
    );
}

/// Layout string for `triple`, cached process-wide. First miss spins
/// up a generic target machine (~ms); subsequent calls are HashMap
/// lookup + clone. `None` when LLVM can't resolve the triple.
fn cached_layout_string(triple: &str) -> Option<String> {
    use inkwell::targets::TargetTriple;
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
    // The data layout is canonical per triple — CPU / features / opt
    // level / relocation model do not influence it — so this scrape
    // uses the generic CPU and the kernel's default relocation model.
    let layout = axle_codegen_kernel::build_machine(
        &t,
        "generic",
        "",
        OptimizationLevel::None,
        axle_codegen_kernel::DEFAULT_RELOC,
        axle_codegen_kernel::DEFAULT_CODE_MODEL,
    )
    .ok()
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
