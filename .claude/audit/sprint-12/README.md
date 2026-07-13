# Sprint-12 — campagne d'audit (2026-07-13)

90 fiches, réparties par thématique. Prolonge sprint-11 avec des **lentilles
neuves** : chaque fiche prend un angle non couvert par son homologue
sprint-11 (à consulter avant de rouvrir un fait). Aucun code n'a été
modifié pendant l'audit — consolidation pure, citations `file:line`,
claims incertains marqués **(à confirmer)**.

## Organisation

| Dossier | Portée | Fiches |
|---|---|---|
| `contract/` | Contrats sema↔codegen (nouveaux champs stampés / lus) | 10 |
| `bugs/` | Correction front-end (sema, types, ownership, dispatch) | 10 |
| `codegen-bugs/` | Correction codegen (HIR → LLVM IR) | 15 |
| `perf/codegen/` | Perf émission IR | 6 |
| `perf/linker/` | Perf édition de liens / binaire | 5 |
| `perf/runtime/` | Perf `libaxle_runtime` | 6 |
| `perf/sema-hir/` | Perf passes HIR | 6 |
| `diagnostics/` | Qualité des messages d'erreur (E0xxx, spans, hints) | 5 |
| `concurrency/` | Threads / async (spawn, await, Task/Future) | 5 |
| `stdlib/` | Modules `.axle` + shims FFI natifs | 5 |
| `memory/` | Modèle mémoire (escape, drop, tiers, ownership) | 5 |
| `frontend/` | Lexer / parser / fmt | 5 |
| `lsp/` | Serveur de langage | 3 |
| `simd/` | Types vectoriels + auto-vectorisation | 2 |
| `coherence/` | Placement en couches + direction des dépendances | 2 |

## Sévérités

`S1` crash / UB / corruption mémoire / miscompile / faille — `S2` bug de
logique ou violation d'architecture — `S3` convention / dette — `S4`
nit / cosmétique.

## Règle anti-duplication

Chaque fiche cite explicitement la fiche sprint-11 correspondante quand
elle recoupe le même sous-système, et n'y ajoute que du neuf. Les faits
déjà établis dans `perf/sema-hir/README.md` (sprint-11) restent valides
et ne sont pas re-litigés.
