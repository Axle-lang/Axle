# Évaluation chiffrée — `axle_sema`, `axle_hir`, `axle_codegen`

**Périmètre** : crates `axle_sema`, `axle_hir`, `axle_codegen`.
**Note globale** : **80–84 / 100**.

Échelle : 90–100 irréprochable, 80–89 stable fondation,
70–79 fonctionnel avec dette localisée, 60–69 prudence,
50–59 zone à surveiller, 40–49 fragile, < 40 refacto prioritaire.

Chaque note intègre la sévérité des bugs latents, la couverture
de tests (unitaires + intégration + invariants), la qualité
documentaire, l'exposition utilisateur et le risque de
régression.

---

## Notes par crate

| Crate | Note | Verdict |
|---|---|---|
| `axle_hir` | 88 | Doc-comments enrichis, `HirSuperCall` self-validating, `visit_expr_post` hook. |
| `axle_sema` | 82 | 9 invariants tests + `expr/` grouping. `LowerCtx` et flow ownership plafonnent. |
| `axle_codegen` | 80 | `program_codegen` + `exceptions/` éclatés, cleanup orchestration centralisé. Reste `EmitState`. |

---

## Notes par thématique transverse

| Thématique | Note | Pour passer à 85+ |
|---|---|---|
| Architecture du pipeline | 85 | Plus d'invariants tests. `LowerCtx` / `EmitState` splits. |
| Type system & assignability | 82 | Stable. |
| Ownership analysis | 65 | Convertir flow en default ; loop-rebind tracking. |
| Exception handling | 82 | Stable. |
| Allocation strategies | 82 | Runtime malloc count check (design). |
| **Concurrency** | **65** | spawn-borrow capture + double-await sema features. |
| Cleanup orchestration | 82 | Stable. |
| Casts numériques | 75 | Saturating intrinsics opt-in. |
| **Numerical safety** | **75** | Runtime checks non-littéraux. |
| Thread safety | 60 | Idem concurrency. |
| LLVM caches | 72 | Tests fixtures invariance des caches. |
| Builtins | 88 | Stable. |
| Error system | 82 | Éclater E0001 fourre-tout en sous-codes. |
| **Documentation interne** | **88** | Stable. |
| **Visibilité** | **70** | EmitState / ProgramCodegen::state method-API. |
| Conventions Rust | 78 | Stable. |
| Performance latente | 82 | Variadic string_concat ; HashMap → Vec pour locals. |
| Portabilité | 70 | 32-bit support. |
| Tests unitaires | 60 | Réorganisation positive vs négative. |
| **Tests d'intégration end-to-end** | **45** | `tests/binary_emit/` end-to-end ; race fixtures. |
| **Tests d'invariants cross-pass** | **68** | Plus d'invariants (ownership → flow). |
| Stdlib metadata integration | 82 | Stable. |
| Linker / binary emission | 78 | Subprocess timeout. |
| Infrastructure LLVM | 70 | `BasicTypeEnum::ScalableVectorType` feature-gate. |

---

## Notes par sous-système

| Sous-système | Note |
|---|---|
| `synchronized_stmt` lowering | 88 |
| `spawn` lowering | 72 |
| `srem_abs_peephole` | 88 |
| `casts.rs` | 78 |
| `allocation.rs` | 82 |
| `struct_init` | 85 |
| `flow::reachable_return` | 85 |
| `super_call` | 85 |
| `escape::collector` | 78 |
| Linker | 78 |
| `program_codegen.rs` | 80 |
| `exceptions/` | 85 |
| `expr/` | 82 |

---

## Zones de faible confiance résiduelles

### Concurrency — 65
spawn-borrow capture detection et double-await linear analysis
restent multi-jour. Le runtime fence + native-fn rejection +
size-threading sont en place.

### Tests d'intégration end-to-end — 45
Compile-pass / compile-fail samples couvrent les cas usuels.
Manquent : `tests/binary_emit/` (compile + run + exit code
dédié) et `tests/concurrency/race/` (memory-barrier
observability).

### Numerical safety — 75
Littéraux INT_MIN/-1, shift overflow, fdiv 0.0/IEEE 754,
overflow wrap : tous adressés (sema rejects ou spec docs).
Reste : runtime checks non-littéraux (design decision).

---

## Plan d'action restant

### Priorité 1 — multi-jour sema
- ownership flow refinements (loop-rebind tracking) ✅ rebind-restore
  via `apply_lvalue_write` covered by
  `loop_rebind_does_not_flag_use_after_free` regression test in
  `crates/axle_sema/src/hir_builder/checks/ownership/flow/mod.rs`.
- spawn-borrow capture detection ✅ E0509 in
  `expr::dispatch::concurrency::check_spawn_borrow_capture`.
- double-await linear analysis ✅ E0510 in
  `checks::double_await`.

### Priorité 2 — invasive
- LowerCtx split (`ProgramCtx` + `FunctionCtx<'p>` +
  `ExprCtx<'f>`)
- EmitState split (long vs scoped + snapshot/restore)
- EmitState / ProgramCodegen::state method-API refactor
- Variadic string_concat (runtime + codegen)
- HashMap → Vec<Option> pour `state.locals/params`

### Priorité 3 — design / blocked
- Runtime malloc count check (panic-on-every trade-off)
- Linker subprocess timeout (needs `wait-timeout` dep)
- Runtime UB protection pour cas non-littéraux
- IdTable freeze Result conversion (intentionally rejected)
