# ARCHITECTURE_AUDIT — Axle compiler

> **Périmètre** : architecture macro du workspace (15 crates, ~90 k LOC Rust). Couvre : layering inter-crate, single-responsibility, fichiers gros, naming, ABI/constants discipline, builders, dead code, contrat "codegen lit, sema décide".

---

## 1. Statut global

`MAINTENANCE`. Tous les chantiers structurants identifiés sont landés. Reste **un seul item de polish** (B-05 LowerCtx split — P3, non bloquant, refactor cross-cutting planifié).

L'archi macro reste saine : `tools/check_layers.sh` clean, 9 CI watchdogs (cf. `CLAUDE.md`), tous les fichiers prod ≤ 450 LOC.

---

## 2. Layering vérifié

```
L0 axle_common (no dep)
L1 axle_lexer  | axle_runtime (axle_common only)
L2 axle_parser | axle_ast (≤ L1)
L3 axle_hir    | axle_diagnostics (≤ L2)
L4 axle_sema (≤ L3)
L5 axle_codegen | axle_doc | axle_lsp | axle_stdlib (≤ L4)
L6 axle_cli (binary)
```

**Règles non-négociables** :
- `axle_codegen` ne dépend pas de `axle_sema` et vice-versa.
- `axle_runtime` ne dépend que de `axle_common` (+ libc/parking_lot).
- `axle_common` ne dépend de rien.

---

## 3. OPEN ITEMS

### 3.1 B-05 — LowerCtx god-struct (370 LOC, P3)

`crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs` agrège per-program state (~80 LOC : `program`, `errors`, `naming`, `stdlib_meta`, `simd_capabilities`, …) et per-function dispatch (~290 LOC : `fn_ctx`, type-param scope, generic instances). Seam naturel : extraire un `ProgramCtx` portant les fields per-program, laisser `LowerCtx` ne porter que les fields per-function + une `&mut ProgramCtx`. Cross-cutting (beaucoup de callers threadent `&mut LowerCtx` complet) — refactor multi-commit dédié.
