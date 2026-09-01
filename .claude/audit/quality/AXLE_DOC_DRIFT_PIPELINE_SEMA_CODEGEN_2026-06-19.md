# Dérive documentaire — pipeline `sema` / `codegen`

> **Campagne** : 19 juin 2026. **Reste ouvert vérifié contre l'arbre le 9 août 2026.**
> **Sévérité** : maintenabilité — basse (un seul site résiduel).

Le fond du rapport est traité, et par le remède systémique qu'il recommandait :
l'ordre des checks et des analyses est désormais **une donnée** (les tables de
`pipeline/checks_schedule.rs` et `hir_analyses/schedule.rs`), pas une liste recopiée
dans un markdown, et `test_blocking_checks_order_matches_expected_chain` fait rougir
un ajout de passe qui n'aurait pas mis la liste à jour. Les décomptes divergents
(« 11 » / « 12 » / « 15 adapters ») ont disparu avec le registre qui les portait ;
`sema/pipeline/overview.md` place correctement les deux frontières de phase
load-bearing (encart 2.5 `returns_owned_string` → `materialize_temps`, encart 3.5
`ffi_string_ownership` avant `lower_async`) ; la référence à un `HirStmtKind::Unset`
inexistant n'est plus dans `.claude/docs`.

---

## Reste — un commentaire qui a survécu à son mécanisme

`crates/3-codegen/axle_codegen/src/hir_codegen/stmt/dispatcher.rs:132`

```rust
// Statements whose runtime implementation is pending fail
// loudly with `CodegenError::Unsupported` — silently walking
// their bodies would produce binaries that appear to
// "compile" but don't honour the source semantics (a
// `try { … } catch { … }` that never catches, a
// `defer free(ptr)` that runs eagerly).
HirStmtKind::TryCatch(…) => exceptions::lower_try_catch(…),
```

Les constructs que le commentaire décrit comme « pending » ne le sont plus :
`TryCatch` route vers `exceptions::lower_try_catch` (`:142`), `Synchronized` vers
`synchronized::lower_synchronized` (`:147`). Trois bras rendent encore un
`internal_err`, et tous pour la raison inverse — sema les rejette en amont, donc
les atteindre signifie qu'un check a été sauté : `TryResources` (`:146`, E0703),
`Defer` (`:157`, retiré par `hir_passes::drop_insertion`), `NestedItemRef::Type`
(`:170-172`, E0705). De la défense en profondeur, pas une implémentation en attente.

Le remède que ce rapport prescrivait — dire pour chaque `internal_err` **quel**
check amont le rend inatteignable — est déjà appliqué aux trois bras
(`:143-145`, `:149-156`, `:169`). Ce qui reste est l'en-tête `:132-137` lui-même :
une justification qui a survécu au mécanisme qu'elle justifiait, désormais
contredite par les six lignes qui la suivent. Cas d'école de CONV-031.
