//! The public `Compiler` builder — single entry point for running codegen.
//!
//! All paths consume HIR. Configuration is set via chainable `with_*`
//! methods; entry points take `&HirProgram` directly:
//!
//! - [`Compiler::compile_hir_to_ir_str`] — `HirProgram` → LLVM IR text
//! - [`Compiler::compile_hir_to_binary`] — `HirProgram` → native binary
//! - [`Compiler::compile_hir_to_bitcode`] — `HirProgram` → LLVM bitcode
//! - [`Compiler::link_with_stdlib`] — user HIR + stdlib bitcode → merged
//! - [`Compiler::merge_bitcodes`] — N bitcode blobs → 1
//!
//! This module owns the builder struct + configuration surface; the
//! lowering / pass machinery lives in [`pipeline`], the entry points
//! in [`emit`]. Bitcode linking + multi-bitcode merge live in
//! `super::linker`.

mod emit;
mod pipeline;

use crate::config::OptLevel;
use crate::target::TargetSpec;
use axle_hir::stdlib_metadata::StdlibMetadata;
use inkwell::targets::RelocMode;

/// Configuration for a single codegen run.
#[derive(Debug, Clone)]
pub struct Compiler {
    pub(crate) module_name: String,
    target: Option<TargetSpec>,
    /// Optional override for `StdlibMetadata`. `None` = use
    /// `StdlibMetadata::with_defaults()`. Lets forks that override
    /// `InternalRole::StringConcat` or ship custom stdlib modules
    /// feed their own metadata in without skipping `Compiler`.
    stdlib_meta: Option<StdlibMetadata>,
    opt_level: OptLevel,
    /// Off by default. Must stay off for the stdlib bitcode build —
    /// `link_in_module` renames Internal symbols and breaks the
    /// post-link user-side resolution against stdlib bodies.
    internal_linkage_default: bool,
    /// LLVM bitcode blobs to link into the user module before emit
    /// in `compile_hir_to_binary`. Used by the CLI to inject
    /// `axle_stdlib::STDLIB_BITCODE` + `axle_runtime::RUNTIME_BITCODE`
    /// so Axle-defined stdlib / runtime functions resolve at link
    /// time. Empty by default — keeps the stdlib self-compile
    /// pipeline unaffected.
    extra_bitcodes: Vec<&'static [u8]>,
    /// External libraries (and their search directories) to link
    /// beyond the runtime/system set — filled from the CLI
    /// `--link-lib` / `--lib-path` flags and the project manifest's
    /// `[link]` table. Empty by default. See [`binary::LinkConfig`].
    link_libs: Vec<String>,
    lib_paths: Vec<String>,
    /// Relocation model for every `TargetMachine` this compiler builds.
    /// `PIC` by default (position-independent — required for PIE
    /// executables and shared objects); a fully static release build
    /// sets `Static`. Read through [`Compiler::reloc_mode`] so one
    /// policy governs the pass, generic, and object-emit machines.
    reloc: RelocMode,
    /// Explicit `"target-cpu"` override from `--target-cpu`. When
    /// `Some`, it wins over the host-tuned default at every emit path
    /// (stamped as a per-fn attribute and handed to the pass machine).
    /// `None` keeps the host-tuned-or-generic default that guards
    /// cross-compile safety and bitcode reproducibility.
    target_cpu: Option<String>,
    /// Explicit `"target-features"` override from `--target-features`,
    /// paired with [`Compiler::target_cpu`].
    target_features: Option<String>,
}

impl Compiler {
    pub fn new(module_name: impl Into<String>) -> Self {
        Self {
            module_name: module_name.into(),
            target: None,
            stdlib_meta: None,
            opt_level: OptLevel::O0,
            internal_linkage_default: false,
            extra_bitcodes: Vec::new(),
            link_libs: Vec::new(),
            lib_paths: Vec::new(),
            reloc: axle_codegen_kernel::DEFAULT_RELOC,
            target_cpu: None,
            target_features: None,
        }
    }

    /// Add an external library to link (e.g. `SDL2`), decorated per
    /// platform at link time (`/DEFAULTLIB:` / `-l`).
    pub fn with_link_lib(mut self, lib: impl Into<String>) -> Self {
        self.link_libs.push(lib.into());
        self
    }

    /// Add a directory to search for external libraries (`/LIBPATH:` /
    /// `-L`).
    pub fn with_lib_path(mut self, dir: impl Into<String>) -> Self {
        self.lib_paths.push(dir.into());
        self
    }

    /// The external-library link configuration assembled from
    /// `with_link_lib` / `with_lib_path`.
    fn link_config(&self) -> crate::binary::LinkConfig {
        crate::binary::LinkConfig {
            libs: self.link_libs.clone(),
            paths: self.lib_paths.clone(),
        }
    }

    /// Add a bitcode blob to link into the user module just before
    /// `compile_hir_to_binary` emits the object file. Used by the
    /// CLI to fold in `axle_stdlib::STDLIB_BITCODE` /
    /// `axle_runtime::RUNTIME_BITCODE` so Axle-defined stdlib
    /// bodies are visible to lld. `link_with_stdlib` already covers
    /// the test-only single-blob path; this setter is the
    /// production form. Empty blobs are no-ops at link time.
    pub fn with_extra_bitcode(mut self, bc: &'static [u8]) -> Self {
        if !bc.is_empty() {
            self.extra_bitcodes.push(bc);
        }
        self
    }

    pub fn with_target(mut self, target: TargetSpec) -> Self {
        self.target = Some(target);
        self
    }

    /// Override the `StdlibMetadata` used by codegen. Falls back to
    /// `StdlibMetadata::with_defaults()` when unset.
    pub fn with_stdlib(mut self, meta: StdlibMetadata) -> Self {
        self.stdlib_meta = Some(meta);
        self
    }

    /// Set the IR optimization level. Default `O0` keeps the
    /// pre-pass-pipeline behaviour byte-for-byte.
    pub fn with_opt_level(mut self, level: OptLevel) -> Self {
        self.opt_level = level;
        self
    }

    /// Read back the configured opt level — used by the codegen
    /// pass pipeline.
    pub fn opt_level(&self) -> OptLevel {
        self.opt_level
    }

    /// Stamp `Linkage::Internal` on every emitted user fn except
    /// `main` and `is_native` declarations. Off by default — the
    /// stdlib bitcode build must leave it off so `link_in_module`'s
    /// post-link resolution still binds user calls to the stdlib
    /// bodies. The CLI flips it on for end-user compiles.
    pub fn with_internal_linkage_default(mut self, on: bool) -> Self {
        self.internal_linkage_default = on;
        self
    }

    /// Select the relocation model. Default `PIC`; pass
    /// [`RelocMode::Static`] for a fully static release build. Governs
    /// every `TargetMachine` the compiler constructs.
    pub fn with_reloc_mode(mut self, reloc: RelocMode) -> Self {
        self.reloc = reloc;
        self
    }

    /// Set the explicit `"target-cpu"` / `"target-features"` overrides —
    /// the `--target-cpu` / `--target-features` passthrough. Each axis
    /// is independent: a features-only override keeps the generic CPU
    /// with the requested feature set. When either is `Some`, the
    /// override wins over the host-tuned default on every emit path;
    /// both `None` (the default) preserves the host-tuned-or-generic
    /// behaviour that guards cross-compile safety and bitcode
    /// reproducibility.
    pub fn with_target_cpu_attrs(mut self, cpu: Option<String>, features: Option<String>) -> Self {
        self.target_cpu = cpu;
        self.target_features = features;
        self
    }

    /// Effective target — `with_target` override, host fallback.
    fn effective_target(&self) -> TargetSpec {
        self.target.clone().unwrap_or_else(TargetSpec::host)
    }

    /// Relocation model for every machine this compiler builds — the
    /// single policy point the pass / generic / object-emit machines
    /// all read.
    pub(crate) fn reloc_mode(&self) -> RelocMode {
        self.reloc
    }
}
