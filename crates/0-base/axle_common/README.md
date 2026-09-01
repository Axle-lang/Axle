# axle_common

**Layer L1** — Shared domain constants and small value types, with zero
infrastructure coupling.

Pure data + lookup tables. The position machinery (`Span`, `SourceId`,
`SourceMap`, `Diagnostic`) lives in its sibling `axle_diagnostics`, **not** here —
`axle_common` does not re-export it. What stays here is everything a phase needs
that is *not* a diagnostic: ABI symbol names, ownership keywords, numeric limits,
node identity, SIMD capabilities.

## Public surface

```rust
pub mod abi;             // runtime / stdlib FFI symbol names + resolve_symbol
pub mod lang;            // Mutability, OwnershipKind, exception_name::*
pub mod limits;          // shared numeric thresholds (*_THRESHOLD / *_MAX_BYTES …)
pub mod node_id;         // NodeId — opaque AST node identity (newtype)
pub mod target_features; // SimdCapabilities (host CPU feature detection)
pub mod vectorize;       // VectorizeHint (source-level @vectorize annotation)

pub use abi::resolve_symbol;
pub use lang::{Mutability, OwnershipKind};
pub use node_id::NodeId;
pub use target_features::SimdCapabilities;
pub use vectorize::VectorizeHint;
```

## Module map

| Dir / file           | Role                                                                                                                                                                                                                  |
|----------------------|-----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------|
| `abi/`               | The single source of truth for every `__axle_*` FFI symbol (`symbol`, `runtime_symbol`, `stdlib_symbol`, `fn_name`, mangling helpers). Codegen imports these constants — never hand-typed string literals (CONV-005). `rtti` holds the other half of the ABI: the RTTI tag a class's qualified name derives to, which must agree across separately compiled units. |
| `lang.rs`            | `Mutability`, `OwnershipKind` (with `retains_argument()`), `exception_name::*` constants so Rust and HIR never drift on class names.                                                                                  |
| `limits.rs`          | Routing thresholds sema and codegen must share (`STACK_ALLOC_*`, `MAX_INHERITANCE_DEPTH`, array-header offsets …). One home, no local copies (CONV-007).                                                              |
| `node_id.rs`         | `NodeId` newtype — opaque AST node identity.                                                                                                                                                                          |
| `target_features.rs` | `SimdCapabilities` — host SIMD feature set for auto-vectorize / `target-features`.                                                                                                                                    |
| `vectorize.rs`       | `VectorizeHint` — the `@vectorize` source annotation carried through to codegen loop metadata.                                                                                                                        |

## Invariants

- **The SSOT for ABI symbols, labels-adjacent constants, and thresholds.** A
  literal duplicating one of these anywhere else is a drift channel
  (enforced by `tools/watchdogs/check_no_inline_abi_symbol.sh` /
  `check_no_inline_threshold.sh`).
- IDs are newtypes, never bare `u32` / `String` (CONV-016).
- Pure: no I/O, no `inkwell`, no `serde`-driven side effects.

## Dependencies

L1 only (`axle_diagnostics` for the few types that need a `Span`). No `inkwell`,
no I/O.

## Consumers

Every crate — it is the bottom of the layer graph. `axle_codegen` depends on
`axle_common` + `axle_hir` *only* (R-06), and resolves all runtime symbols
through `axle_common::abi`.

## See also

- `.claude/docs/overview/crate-layout.md` — the L1–L4 layering + R-01…R-08
- `.claude/rules/CONVENTIONS.md` §2 — the single-source-of-truth rules
- `crates/0-base/axle_diagnostics/` — the position + diagnostic sibling
