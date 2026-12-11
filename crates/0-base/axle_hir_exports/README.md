# axle_hir_exports

What a precompiled library exports to the compilations that import it.

| | |
|---|---|
| **Layer** | L1 — data, no side effects |
| **Depends on** | `axle_common`, `axle_hir_core`, `axle_hir`, `serde`, `bincode` |
| **Depended on by** | sema (the lowering imports from it), the back end, `axle_stdlib` and `axle_runtime` (their builds write one), `axle_cli`, `axle_lsp`, `axle_mcp` |

## What a blob is

A library compiled ahead of time is not re-parsed by the programs that use it.
Its build serialises what those programs need to see, and the compiler embeds
the bytes.

Two libraries ship a blob: the standard library and the runtime's preloaded
modules. `axle_cli` decodes both and merges them.

| Part | Holds |
|---|---|
| `schema/` | every serialisable shape: `StdlibMetadata` (the container), `HirModuleExport`, `HirClassExport`, `HirTraitExport`, `HirFunctionExport`, `HirConstExport`, `HirTypeRef`, the prelude, and `CURRENT_SCHEMA_VERSION` |
| `codec` | `encode`, `decode`, and `decode_checked`, which refuses a blob written for another schema |
| `lookup/` | the searches a compilation runs: by qualified name, by module path, the first declaration of a name |
| `defaults` | `StdlibMetadata::with_defaults`, the names the compiler binds when no blob says otherwise |

## Why it sits above the tree

An export carries whole `HirFunction` bodies: a generic function's body and a
trait method's default body are instantiated on the importing side. So this
crate depends on `axle_hir`, and `axle_hir` names nothing here.

`tools/watchdogs/check_layers.sh` holds that direction.

## The schema is positional

The blob is bincode, and bincode is positional: a field added, removed or
reordered in any serialised type moves every byte after it.

1. Bump `CURRENT_SCHEMA_VERSION`.
2. Add the entry to [`METADATA_VERSIONS.md`](METADATA_VERSIONS.md): what
   moved, and what a mis-decode would have cost.

A loader goes through `decode_checked`, so a stale blob is refused instead of
being read as something else.

Design: [`docs/internal/stdlib/README.md`](/docs/internal/stdlib/README.md).
