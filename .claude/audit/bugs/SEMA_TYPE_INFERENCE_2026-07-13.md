# Bugs — Inférence & résolution de type (sema)

**Date:** 2026-07-13
**Lens:** Sweep sur `AxleType → HirType` (`hir_builder/types/mod.rs`,
modifié récemment). Focale : sentinelles fuitées, arguments génériques
silencieusement perdus, désync de listes parallèles, spans faux. Une
résolution qui rend un `HirType` faux (mauvais wrap ownership, args
génériques droppés) → mauvaise layout GEP/vtable ou coercion fantôme en aval.

Périmètre lu : `hir_builder/types/mod.rs` (entier), `hir_builder/bounds/mod.rs`,
`axle_hir/src/ty/peel.rs`. Aucune modification de code. Citations
`fichier:ligne` sur `sortSimd`. Points non tranchables sans exécuter :
**(à confirmer)**.

---

## Résumé

Le résolveur est propre : aucune sentinelle `TypeId::new(0)`, aucun
`.unwrap()`/`panic!`, spans réels (`self.span` propagé partout), un desync
de wrapper builtin **diagnostiqué** (`builtin_generic_wrapper_desync`,
l.408-414) au lieu d'aborter, et un lane SIMD non-numérique renvoyant
`HirType::Error` avec message typé (l.297-301). Les trouvailles portent sur
des **arguments génériques droppés sans diagnostic** (asymétrie avec le
rejet turbofish côté appel de fonction) et une **borderline CONV-017**.

---

## Findings

### F1 — [S3] `Foo<Args>` sur un type user non-générique : args génériques droppés silencieusement

`crates/axle_sema/src/hir_builder/types/mod.rs:140-149,364-384`

**Problème** : `resolve_type` tente `try_instantiate` seulement si
`!generic_args.is_empty()` (l.144). Si `Foo` n'est pas une classe
générique, `try_instantiate` rend `None` et on retombe dans
`resolve_type_in` → `resolve_named`, qui n'inspecte `generic_args` que pour
`builtin_generic_wrapper` (Task/Future/Shared/Weak). Pour tout autre nom, la
branche finale `tables::resolve_user_type_in(self.ids, self.sigs, name)`
(l.380) **ignore complètement `generic_args`**. Une annotation
`let x : Point<i32> = …` où `Point` est une classe non-générique résout à
`HeapOwned(User(point))`, les args étant jetés sans diagnostic.

**Pourquoi c'est une incohérence** : le chemin d'appel de fonction rejette
explicitement le turbofish sur callee non-générique
(`SemanticError::type_args_on_non_generic`, free_function.rs:64-74). Le
chemin d'annotation de type ne fait pas le miroir — un utilisateur écrivant
`Point<i32>` par erreur reçoit silencieusement `Point`. Pas un crash, mais
une divergence de sévérité entre deux sites qui devraient partager la règle.

**Correction** : dans `resolve_named`, quand `!generic_args.is_empty()` et
que le nom résout à un type user non-générique (aucun `type_params`),
pousser un diagnostic `type_args_on_non_generic` (déjà défini) au lieu de
jeter les args.

**Réf** : parité avec free_function.rs:64-74 ; CONV-008 (message centralisé
déjà existant).

### F2 — [S3] `try_instantiate` → `None` après diagnostic : double résolution possible

`crates/axle_sema/src/hir_builder/types/mod.rs:144-158`

**Problème** : si `Foo` **est** une classe générique mais que
`try_instantiate` échoue (args non résolubles) et rend `None` **après avoir
déjà poussé un diagnostic**, l'exécution retombe sur `resolve_type_in`, qui
re-résout `Foo<…>` comme un `Named` ordinaire — potentiellement un second
diagnostic (E0014 / undefined) ou un `HeapOwned(User(template_id))` pointant
sur le **template abstrait** (mauvaise layout, `TypeParam` non substitué).
Le fallthrough n'est pas neutre : il ré-entre dans la résolution avec le
même `AxleType`. **(à confirmer** que `try_instantiate` ne pousse pas de
diagnostic avant de rendre `None`, auquel cas le doublon existe.**)**

**Correction** : faire renvoyer à `try_instantiate` un `Result`/`Option`
distinguant « pas une classe générique » (fallthrough légitime) de
« classe générique, instanciation échouée » (retourner `HirType::Error`
directement, sans re-résoudre).

**Réf** : miroir de la double-diagnostic E0014 déjà évitée par le split
`resolve_type` / `resolve_type_silent` (l.161-186).

### F3 — [S4] `types/mod.rs` frôle le plafond CONV-017 (≈454 lignes production)

`crates/axle_sema/src/hir_builder/types/mod.rs:1-456`

**Problème** : le fichier fait 456 lignes ; le module de tests est
`#[cfg(test)] mod tests;` (l.455-456, corps en `tests.rs` séparé), donc le
code production court jusqu'à ~l.453, au-dessus du plafond 450 de CONV-017.
`check_file_lengths.sh` passe sur HEAD — soit le fichier est sur l'allowlist
organique, soit la frontière de test le ramène sous le seuil **(à
confirmer)**. À surveiller : la moindre extension du résolveur (F1/F2)
franchit le cap.

**Correction** : extraire `ResolveCtx` + `peel_class_owner` dans un
sous-module `resolve.rs` (le `mod.rs` gardant l'orchestration lazy-synthesis),
suivant CONV-018/019.

**Réf** : CONV-017/018 ; `tools/check_file_lengths.sh`.

---

## Synthèse

| # | Sév. | Fichier:ligne | Nature |
|---|---|---|---|
| F1 | S3 | types/mod.rs:364-384 | args génériques droppés sur type non-générique (asymétrie diag) |
| F2 | S3 | types/mod.rs:144-158 | fallthrough post-`None` de `try_instantiate` → double diag / template abstrait |
| F3 | S4 | types/mod.rs:1-456 | borderline plafond CONV-017 |

**Verdict : APPROVED (avec réserves).** Aucun panic survivant, aucune
sentinelle `TypeId(0)`, spans réels, desyncs de listes déjà diagnostiqués.
Les deux findings S3 sont des **lacunes de diagnostic** (args génériques
silencieusement perdus), pas des miscompiles — mais F2 mérite une vérif
manuelle du comportement de `try_instantiate` sur échec **(à confirmer)**.
