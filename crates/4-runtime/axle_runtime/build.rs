//! `axle_runtime` build script.
//!
//! Runs the Axle front end over `axle/*.axle` into the `runtime.bc` and
//! `runtime_meta.bin` blobs, compiles each native-IR leaf to standalone LLVM IR
//! and generates the registry `src/embedded.rs` `include!`s. The steps live in
//! `build/`: [`pipeline`], [`metadata`], [`native_ir`] and [`registry`].

#[path = "build/metadata.rs"]
mod metadata;
#[path = "build/native_ir.rs"]
mod native_ir;
#[path = "build/pipeline.rs"]
mod pipeline;
#[path = "build/registry.rs"]
mod registry;

fn main() {
    println!("cargo:rerun-if-changed=axle/");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build/");
    for leaf in native_ir::NATIVE_IR_LEAVES {
        println!("cargo:rerun-if-changed={}", leaf.source);
    }

    if let Err(e) = pipeline::run_pipeline() {
        panic!("axle_runtime build pipeline failed:\n{}", e);
    }

    native_ir::emit_native_ir_leaves();
    if let Err(e) = registry::generate_native_ir_registry() {
        panic!("axle_runtime native-IR registry generation failed:\n{}", e);
    }
}
