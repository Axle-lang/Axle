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
//! [`builder`] owns the struct and its configuration surface; the lowering and
//! pass machinery lives in [`pipeline`], the CPU and feature resolution in
//! `cpu_attrs`, the file-writing entry points in [`emit`], and the two bitcode
//! entry points in [`crate::bitcode_link`].

mod alloc_stats;
mod builder;
mod codegen_options;
mod cpu_attrs;
mod emit;
mod fold;
mod intent;
mod machine_level;
mod parallel;
mod pipeline;
mod unit_planning;
mod vector_kernels;

pub use builder::Compiler;
pub use intent::{
    AllocStats, DefaultLinkage, FinalArtifact, NativeLeaves, NativeTuning, Profiling,
};
pub(crate) use pipeline::module_link_error;
pub use pipeline::target_features;
