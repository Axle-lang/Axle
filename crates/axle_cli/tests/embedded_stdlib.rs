//! Audit `AXLE_STDLIB_REFONTE.md` §6.4 — `axle.exe` embeds
//! `stdlib.bc` and `stdlib_meta.bin` through `include_bytes!` so
//! no `.axle` file is re-parsed on every user compilation. These
//! tests exercise both halves of that contract:
//!
//! 1. The embedded bitcode is valid LLVM and every function it
//!    declares uses the mangled `__axle_stdlib_*` FFI symbol.
//! 2. The embedded metadata bincode-roundtrips into a real
//!    `StdlibMetadata` whose `schema_version` matches the one the
//!    compiler was built against.

use axle_hir::stdlib_metadata::{StdlibMetadata, CURRENT_SCHEMA_VERSION};
use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::Module;

#[test]
fn embedded_bitcode_is_llvm_and_every_symbol_is_mangled() {
    let bytes = axle_stdlib::STDLIB_BITCODE;
    assert_eq!(
        &bytes[..4],
        &[0x42, 0x43, 0xC0, 0xDE],
        "embedded bitcode must start with LLVM magic",
    );
    let ctx = Context::create();
    let mem = MemoryBuffer::create_from_memory_range(bytes, "stdlib.bc");
    let module = Module::parse_bitcode_from_buffer(&mem, &ctx)
        .expect("STDLIB_BITCODE must parse as valid LLVM bitcode");

    let mut fn_count = 0usize;
    let mut current = module.get_first_function();
    while let Some(f) = current {
        fn_count += 1;
        let name = f.get_name().to_string_lossy().into_owned();
        assert!(
            name.starts_with("__axle_stdlib_"),
            "function `{}` in STDLIB_BITCODE must use the mangled FFI name",
            name,
        );
        current = f.get_next_function();
    }
    assert!(fn_count > 0, "STDLIB_BITCODE must declare at least one function");
}

#[test]
fn embedded_metadata_deserializes_with_current_schema() {
    let meta: StdlibMetadata = bincode::deserialize(axle_stdlib::STDLIB_METADATA)
        .expect("STDLIB_METADATA must deserialize as StdlibMetadata");
    assert_eq!(meta.schema_version, CURRENT_SCHEMA_VERSION);
    assert!(
        !meta.modules.is_empty(),
        "embedded metadata must list at least one module",
    );
    let paths: Vec<&str> = meta.modules.iter().map(|m| m.path.as_str()).collect();
    for required in ["std/system", "std/io", "std/net", "std/concurrent"] {
        assert!(
            paths.iter().any(|p| *p == required),
            "embedded metadata missing expected module `{}` — found {:?}",
            required,
            paths,
        );
    }
}
