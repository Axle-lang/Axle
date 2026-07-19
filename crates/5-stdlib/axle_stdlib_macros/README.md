# axle_stdlib_macros

Proc-macro crate backing the FFI layer of `axle_stdlib` and `axle_runtime`.

## Surface

One attribute macro: `#[axle_native]`.

```rust
use axle_stdlib_macros::axle_native;

#[axle_native]
fn __axle_stdlib_numeric_random_Random_nextI32(handle: i64) -> i32 {
    // …
}
```

expands to:

```rust
#[no_mangle]
pub extern "C" fn __axle_stdlib_numeric_random_Random_nextI32(handle: i64) -> i32 {
    // …
}
```

The macro:

- Re-parses the annotated item as `syn::ItemFn` — anything else (impl method, const, struct) is rejected with a `syn`
  error pointing at the original span.
- Forces the visibility to `pub` so the symbol is reachable from the static archive.
- Inserts `#[no_mangle]` and `extern "C"` while preserving every other attribute on the function.
- Does **not** mangle the symbol — the caller is responsible for following the
  `__axle_stdlib_{module}_{ClassName}_{method}` (or `__axle_runtime_{module}_…`) convention.

## What it deliberately doesn't do

- **No type checking against `.axle` signatures.** The coherence between a Rust native and its matching `native fn`
  declaration in the `.axle` source is validated by `crates/5-stdlib/axle_stdlib/build.rs` at `cargo build -p axle_stdlib` time.
  Duplicating that validation in the proc-macro would couple the macro to the parser surface for no real gain.
- **No symbol-name mangling.** Centralising the mangling in the macro would hide the canonical name from `grep` and from
  the `axle_common::abi::*` constants — the convention is to type the name explicitly in both places, then let the build
  script reject mismatches.

The macro therefore stays small (~25 LOC of expansion) and fails loud at cargo-check time when misused.

## Layer

L3. Pure proc-macro crate (`proc-macro = true`); produces token-stream transforms only, no runtime code.

## Dependencies

`syn`, `quote`. Nothing else from the compiler workspace.

## Where the symbols ship

The generated `pub extern "C"` symbols are linked into the user binary as part of `libaxle_stdlib.a` (built from
`axle_stdlib`'s `native/` modules) or `libaxle_runtime.a` (built from `axle_runtime`'s `native/` modules). Codegen calls
them through the names registered in `axle_common::abi::*` and `axle_hir::stdlib_metadata`.
