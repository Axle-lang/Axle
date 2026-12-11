# `check_layers` fixtures

R-01…R-09: every dependency edge descends. The gate has two passes and each
misses what the other catches — the enumerated table names pairs with their
reason, the derived pass compares declared layers so a crate nobody enumerated
is still checked.

| Fixture | Must be | Why |
|---|---|---|
| `bad_bare_key` | rejected | `axle_hir = { … }`, the plain key. |
| `bad_path_dep` | rejected | the same edge reached through `path = "…/axle_sema"`. |
| `bad_dotted_workspace_key` | rejected | `axle_sema.workspace = true` — **the form every dependency in this workspace takes**. A pattern requiring the `=` to follow the name immediately matched none of them, so the gate reported "OK … 48 crates checked" over a tree it had not read, and a planted `axle_ast -> axle_sema` passed. |
| `bad_unlisted_crate_climbs` | rejected | a crate the table does not name, climbing a layer. The table names its subjects one by one; a new crate is checked by none of them, which is how three recent additions came to have no rule at all. |
| `bad_passes_reach_lowering` | rejected | `axle_sema_passes` naming `axle_sema_lowering`: a same-layer edge, which the derived pass allows by design. Only the enumerated row holds it. |
| `bad_core_reaches_llvm` | rejected | `axle_codegen_kernel` naming `axle_codegen_llvm_kernel`: a same-layer edge between the two halves of the back end's mechanism. Only the enumerated row refuses it. |
| `bad_interval_reaches_kernel` | rejected | `axle_interval` naming `axle_sema_kernel`: a same-layer edge that would put the pass scheduler back under every stored interval. Only the enumerated row refuses it. |
| `bad_vocabulary_reaches_kernel` | rejected | `axle_hir_core` naming `axle_sema_kernel`: a descending edge, legal by layer, that would put the pass scheduler under every id and every type. Only the enumerated row refuses it. |
| `bad_model_reaches_exports` | rejected | `axle_hir` naming `axle_hir_exports`: the model of a program under the serialised exports of a library |
| `bad_vocabulary_reaches_journal` | rejected | `axle_hir_core` naming `axle_sema_decisions`: a type under the record of one compilation run |
| `bad_link_reaches_back_end` | rejected | `axle_link` naming `axle_codegen_llvm_kernel`: a descending edge, legal by layer and wrong by role. Only the enumerated row refuses it. |
| `bad_lowering_reaches_driver` | rejected | `axle_codegen_lowering` naming `axle_codegen`: a same-layer edge that would close a cycle between the lowering and what drives it. Only the enumerated row refuses it. |
| `bad_shared_vocabulary_reads_ast` | rejected | `axle_sema_core` naming `axle_ast`: a descending edge, legal by layer and wrong by role. Only the enumerated row holds it. |
| `good` | accepted | a manifest-only tree with no upward edge — and no `src/lib.rs`, so the derived pass reads no layer and must not treat that as drift. |

The `good` case carries the second half deliberately: the derived pass fails
loudly when crates *have* library sources and none declares `//! Layer: LN`,
and must stay quiet when there are no sources to read at all.
