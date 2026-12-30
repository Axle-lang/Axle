# axle_sema_ownership

The exactly-once release engine of sema: which names reach one storage, that
one storage carries at most one release, and who owes it.

| | |
|---|---|
| **Layer** | L2 — analysis |
| **Depends on** | `axle_hir_core` (the verdicts the engine answers with) |
| **Depended on by** | `axle_sema_facts`, `axle_sema_core`, `axle_sema_passes` |

## What it owns

| Module | Owns |
|---|---|
| `provenance` | **whose** — `StorageProvenance`, who owns the storage a value delivers |
| `backing` | **identity** — `Backings`, a union–find over the names reaching one storage |
| `ledger` | **arity** — `ReleaseLedger`, at most one release per backing, with its `Origin` and `Claim` answers |
| `sharing` | **multiplicity** — `SharingLedger`, which families of objects must be counted |
| `reach` | **pointing into** — `Reach`, the names a projection may reach |
| `exits` | **where** — `ExitFrames`, the entries each way out of a frame runs |
| `handover` | **from whom** — `CallerHandovers`, solved over the call graph |
| `final_release` | **the last reading** — `FinalReleases`, what each storage has become in the finished body |
| `close` | the walk's closing answer, `Closed` |
| `decide` | **who owes** — the rule table, `RetentionTable` and `ResultAliasTable` |

The name, the release plan and the withholding reason are caller generics: the
engine names no HIR node. `Retention`, `KeptAt`, `ResultAlias`, `UnwindOwner`,
`LeakReason` and `DepartureKind` are not defined here — they ride on
`HirFunction` and on the handover payloads, so they live in `axle_hir_core`.

Design: [`ownership-engine.md`](/docs/internal/sema/ownership-engine.md).
