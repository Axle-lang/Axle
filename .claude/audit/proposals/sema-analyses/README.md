# `sema-analyses/` — the deciders of the sema analyses

> Last review: 2026-11-29

| Plan | What it decides | Status |
|---|---|---|
| [`2026-11-18-callee-writes-and-schema-bundle.md`](2026-11-18-callee-writes-and-schema-bundle.md) | a graded answer to « does this call write the caller's memory », and the bundle that changes the serialised HIR format (`may_throw` carried once, provenance of bounds verdicts, facts recomputed after rewrites) | **landed** (summary, readers, schema bump to 85; `CURRENT_SCHEMA_VERSION` is 89 today); the open part is the scalar-argument rule, ledger `§1011` |

Read first: the status line of the plan, then the ledger entry `§1011` for what remains. The inventories that motivated it are in [`../../decisions/2026-11-18-deciders-hir-analyses.md`](../../decisions/2026-11-18-deciders-hir-analyses.md).
