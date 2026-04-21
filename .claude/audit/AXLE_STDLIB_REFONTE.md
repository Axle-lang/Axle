# AXLE_STDLIB_REFONTE — Historical

> **Status** : ✅ DONE (closed avril 2026). Preserved as a stub so
> references to `AXLE_STDLIB_REFONTE.md` elsewhere don't break.
> The full 3005-line design doc was retired after every phase
> landed; recover from git history (`git log --all --oneline --
> .claude/audit/AXLE_STDLIB_REFONTE.md`) if an archaeology-grade
> reconstruction is needed.

## Delivered

All phases S.1–S.14 and S.RE.1–S.RE.11 plus R-07:

- **Layout** — `crates/axle_stdlib/` hosts both `axle/*.axle` (user-
  facing source) and `native/*.rs` (Rust FFI impls).
- **Build pipeline** — `crates/axle_stdlib/build.rs` enumerates
  every module, parses each `.axle` with `axle_parser` (R-07 —
  see commit `32d1bd6`), runs sema via
  `axle_sema::analyze_stdlib_module`, validates that every
  `native fn` in `.axle` has a matching `#[axle_native]` Rust
  symbol, codegens each module to bitcode, merges into
  `stdlib.bc`, and serialises `StdlibMetadata` to
  `stdlib_meta.bin`. A single build failure kills `cargo build
  -p axle_stdlib` with an actionable message.
- **Metadata is load-bearing** — `axle_cli::pipeline::
  stdlib_metadata()` deserialises `stdlib_meta.bin` with
  panic-on-error (no fallback). `axle_sema::analyze_with_stdlib`
  consumes the real blob. Prelude free-functions (`println`,
  `exit`, etc.) come from `axle/prelude.toml` — no hardcoded
  list survives anywhere in sema or codegen.
- **FFI mangling** — every `__axle_stdlib_{module}_{symbol}` is
  produced by `axle_common::abi::stdlib_symbol::{mangle,
  mangle_method}`. 79 exported symbols currently.
- **Builtin prelude unified (D-03)** — `axle_hir::builtins::
  BUILTIN_NAMES` is the single source of truth; sema assigns
  `BuiltinId`s from it, codegen dispatches by name.

## Not delivered (follow-ups, tracked elsewhere)

- **Visibility enforcement** — `Visibility::Private` parses but
  private-field writes aren't rejected by sema. Tracked as a
  small TODO in [`../roadmap/remaining.md`](../roadmap/remaining.md).
- **Proper link step** — the `.bc` blob is embedded via
  `include_bytes!` but not linked into the final exe. MVP today;
  a dedicated link-time plumbing phase is listed in
  [`../roadmap/remaining.md`](../roadmap/remaining.md) when it
  matters.

## Where to look

- Source : `crates/axle_stdlib/{axle,native,build.rs,Cargo.toml}`
- Metadata consumer : `crates/axle_cli/src/pipeline.rs` —
  `stdlib_metadata()` loads `stdlib_meta.bin`, `pipeline::*`
  calls `analyze_with_stdlib`.
- Validation test : `crates/axle_stdlib/tests/ffi_symbols.rs` —
  asserts ≥ 50 `#[axle_native]` exports; guards against
  regression in the FFI surface.
