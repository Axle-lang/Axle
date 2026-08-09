# Contrat sema↔codegen — Nullable / Option

**Date:** 2026-07-13
**Lens:** CONTRACT de la nullabilité (`T | null`). Où sema décide-t-il la
représentation (`{ i1, T }` tagguée vs pointeur opaque), stampe-t-il le fait
« ce nœud est prouvé non-null » (narrowing de flux), et pèle-t-il le `Nullable`
au type résultat du `??` ? Où codegen se contente-t-il de **lire** ce type et le
flag `branchless` ? Angle contrat, distinct de la chasse aux bugs de largeur de
branche de sprint-11 (`codegen-bugs/CODEGEN_NULLABLE_DIAMOND`, qui traite du
merge ternaire/match). CONSOLIDATION — aucune édition, aucune feature.

---

## Résumé

Le contrat « sema decides, codegen reads » tient **solidement** pour la
nullabilité. Trois décisions de forme, toutes prises en sema :

1. **La représentation** est une fonction pure du type
   (`HirType::is_tagged_nullable_inner`, `ty/classify.rs:440` :
   `is_numeric() || Bool | Char`). Un même prédicat sert sema ET codegen, donc
   aucune divergence possible. Il n'existe **aucun type `Option` distinct** —
   `HirType::Nullable(Box<HirType>)` (`ty/mod.rs:128`) est l'unique porteur
   (SSOT de la forme).
2. **Le narrowing de flux** (`if (x != null) { … }`) est calculé et matérialisé
   en sema : `NullScope` (`hir_builder/null_scope.rs`) suit les liaisons
   prouvées non-null, `apply_null_cmp` (`hir_builder/null_propagate.rs:59-81`)
   dérive le fait sur `!= null`, et `nullable_smart_cast`
   (`hir_builder/expr/leaves/identifier.rs:103-128`) **réécrit le type du nœud
   HIR au `T` pelé**. Codegen ne lit que `expr.ty` — il ne re-dérive jamais la
   non-nullité depuis le flux.
3. **Le pelage du `??`** : `check_null_coalesce` (`hir_builder/expr/mod.rs:263-273`)
   pose `result_ty = inner T` et le passe en paramètre au lowerer ; la forme
   `branchless` (rhs pur, non-piégeant) est stampée par `hir_passes::peephole`
   (`peephole.rs:100-104`) sur `HirNullCoalesce.branchless`
   (`expr/payloads.rs:193-205`) et lue telle quelle par codegen
   (`expr/control.rs:20-30`).

Codegen lit exactement deux choses : `is_tagged_nullable(ty: &HirType)`
(`nullable.rs:31-32`) et `nc.branchless`. Grep confirmé : **aucun
`fn(&HirExpr) -> bool` codegen ne re-dérive la nullité** (CONV-001 respecté).
Nullable-compare passe par le seul dispatcher `cmp` (`ops/cmp.rs:41` →
`ops/cmp/nullable.rs`), pas de `match &kind` hors dispatcher (CONV-002 OK).

Un seul point de fragilité : le **couplage lockstep** entre le mappeur de type
et le prédicat de représentation (F1, S3). Aucun S1/S2 sur le stamp lui-même ;
les défauts d'analyse (`branchless` défaut `false`) sont conservateurs.

---

## Matrice de couverture

| Décision de forme | Producteur (sema) | Consommateur codegen (lecture) | Défaut sûr ? |
|---|---|---|---|
| Représentation `{i1,T}` vs ptr | `is_tagged_nullable_inner` (`classify.rs:440`) — fonction pure du type | `types.rs:221` (map struct), `nullable.rs:31-32` | ✅ déterministe des deux côtés |
| Type `Nullable` porteur | builder AST→HIR (`ty/mod.rs:128`) | `expr.ty` partout | ✅ pas d'Option concurrent |
| Non-null prouvé (narrowing) | `NullScope` + `nullable_smart_cast` pèle le type du nœud (`identifier.rs:103-128`) | `expr.ty` (type pelé) lu par les lowerers | ✅ défaut = type `Nullable` non pelé (pas de UB, juste pas d'opt) |
| `result_ty` du `??` = `inner T` | `check_null_coalesce` (`expr/mod.rs:263-273`) | param `result_ty` de `null_coalesce` (`control.rs`) | ✅ pelage en sema |
| Forme `branchless` du `??` | `peephole` (`peephole.rs:100-104`) → `HirNullCoalesce.branchless` | `control.rs:20-30` dispatch sur `nc.branchless` | ✅ défaut `false` = voie branchée (correcte) |
| Wrap au boundary (`{true,v}`/`{false,undef}`) | sites de flux autorisés par sema (var-init, return, arg, bras) | `coerce_nullable_boundary` (`nullable.rs:47`) | ✅ no-op si cible non-nullable |

---

## Findings

### F1 — Sûreté-panic de `into_struct_type()` couplée à deux sites keyés séparément (S3)
`coerce_nullable_boundary` (`nullable.rs:59`) fait
`cg.mcg.type_mapper.map(target_ty)?.into_struct_type()`. `into_struct_type()`
(inkwell) **panique** sur un non-struct. La garde est l'early-return
`if !is_tagged_nullable(target_ty) { return Ok(v) }` (`nullable.rs:52`) : on
n'atteint le `into_struct_type` que pour un type que le mappeur
(`types.rs:221`) est censé rendre en struct `{i1,T}`. La correction repose donc
sur **deux sites keyés indépendamment sur `is_tagged_nullable_inner`** : le
prédicat de wrap (`nullable.rs:32`) et le mappeur de type (`types.rs:221`). Tant
qu'ils restent en lockstep, aucune panique. Une divergence future (un type
ajouté au prédicat mais pas au mappeur, ou l'inverse) transforme ce site en
panique du compilateur (CONV-023).
**Reco (hors-scope édition) :** router le wrap par le même helper que le
mappeur, ou remplacer `into_struct_type()` par un `expect_aggregate_struct`
fallible (déjà importé `nullable.rs:25`) rendant un `internal_err`.

### F2 — `extract_value` / `present_flag` : impossibles gérés en `internal_err` (info, pas un finding)
`extract_value` (`nullable.rs:114-125`) remonte
`internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT)` sur non-struct (CONV-023 OK,
pas d'`unwrap`), et `present_flag` (`nullable.rs:94`) rend `None` que le `??`
convertit en erreur typée. La voie compare (`ops/cmp/nullable.rs:80`) suit le
même patron. C'est le bon modèle de référence — F1 devrait s'y aligner.

### F3 — Défaut `branchless = false` conservateur (S4)
`HirNullCoalesce.branchless` défaut `false` ⇒ si `peephole` ne tourne pas
(chemin `for_lsp` / `errors`), codegen prend la voie branchée
(`null_coalesce_branch`), toujours correcte (juste un `select` de moins). Le
défaut sûr est structurel : codegen ne tourne pas sur un HIR pré-analyse
(gate `errors.is_empty()`), et même s'il le faisait, la voie branchée est
sémantiquement complète. Pas un bug.

### F4 — `safe_field` inspecte la forme `Nullable` en codegen (info)
`mem/field.rs:122-131` pèle `Nullable(inner)` pour choisir le type LLVM du
champ et remonte un `unsupported`/`internal_err` sur mismatch. C'est codegen
qui lit la **forme du type stampé** (pas le flux), donc conforme CONV-001 : le
type est la décision de sema, `safe_field` la transcrit. À ne pas confondre
avec une re-dérivation de nullité.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D1 | `is_tagged_nullable_inner` : prédicat wrap (`nullable.rs:32`) ↔ mappeur (`types.rs:221`) | deux lecteurs du même prédicat, pas de garde de cohérence commune | S3 | même fn source `classify.rs:440` ; divergence ⇒ panique `into_struct_type`, pas miscompile |
| D2 | narrowing : type pelé sur le nœud ↔ type `Nullable` déclaré | sema réécrit `expr.ty` ; un lowerer qui lirait le type déclaré au lieu du nœud verrait `Nullable` | S4 | codegen lit toujours `expr.ty` (le nœud), jamais le type de déclaration |
| D3 | `result_ty` du `??` (sema) ↔ largeur des bras ternaire/match | hors-lens — traité par `CODEGEN_NULLABLE_DIAMOND` (sprint-11) | (renvoi) | voir la fiche sprint-11 ; le stamp nullable lui-même est sain |

---

## Synthèse

- **S1 (miscompile/mémoire) :** aucun sur le contrat nullable. La représentation
  et le narrowing sont entièrement décidés en sema ; codegen lit le type pelé et
  le flag `branchless`.
- **S2 :** aucun. (Le S1/S2 de largeur de branche de sprint-11 relève d'une
  autre lens — réconciliation de largeur ternaire/match — pas du stamp de
  nullabilité.)
- **S3 :** **F1** — `into_struct_type()` panique-able, gardé par un couplage
  lockstep entre `nullable.rs:32` et `types.rs:221` ; à aligner sur le patron
  `internal_err` déjà utilisé par `extract_value`.
- **S4 :** **F3** défaut `branchless` sûr (structurel) ; **D2** narrowing lu au
  bon endroit.

**Verdict :** contrat **respecté**. Sema possède toutes les décisions de
nullabilité (forme du type, narrowing de flux via pelage du nœud, `result_ty`
du `??`, forme `branchless`) ; codegen est un pur transcripteur qui lit
`is_tagged_nullable(&HirType)` et `nc.branchless`. Unique dette : le couplage
lockstep F1 (panique latente gardée). Aucun `Option` concurrent, aucun
`fn(&HirExpr)->bool` codegen re-dérivant la nullité, aucun `TypeId::new(0)` ni
`Span::dummy()` en prod dans le périmètre.

**Confiance :** chaînes tracées sur le code (prédicat de représentation, sites
de narrowing sema, pelage `??`, lecteurs codegen). Le seul « à confirmer » porte
sur la politique de double-`Nullable` (`T|null|null`), déjà notée non-reproduite
dans la fiche sprint-11.
