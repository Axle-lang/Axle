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

Les trois constructs que le commentaire décrit comme « pending » sont implémentés
juste en dessous : `TryCatch` route vers `exceptions::lower_try_catch`, `Synchronized`
vers `synchronized::lower_synchronized`, `Defer` pousse sur la `defer_stack`. Seul
`TryResources` retourne encore un `internal_err`, et pour une raison différente : sema
le rejette en amont (E0703), donc l'atteindre signifie que le check a été sauté — de la
défense en profondeur, pas une implémentation en attente.

C'est le cas d'école de CONV-031 : une justification qui a survécu au mécanisme
qu'elle justifiait. Le remède est de distinguer les deux familles — implémenté d'un
côté, gaté par sema de l'autre — et de dire pour chaque `internal_err` **quel** check
amont le rend inatteignable.
