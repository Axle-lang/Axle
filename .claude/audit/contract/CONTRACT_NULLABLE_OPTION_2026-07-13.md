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

1. **La représentation** est une fonction du type **et** du programme :
   `axle_hir::nullable::is_tagged(inner, tagged_user_ids)`
   (`ty/nullable.rs:34-39`), car un `User(id)` struct/enum est tagué lui aussi
   et le seul `HirType` ne le distingue pas d'une classe. L'ensemble réponse
   vient de `HirProgram::tagged_nullable_user_ids` (`program/value_type.rs:49`) ;
   la moitié purement typologique reste `HirType::is_tagged_nullable_inner`
   (`ty/classify.rs:568`). Un même prédicat sert sema
   (`hir_analyses/param_abi_attrs.rs:235`) ET codegen (`types.rs:121-122`,
   semé `ctx/program_codegen.rs:220`), donc aucune divergence possible. Il
   n'existe **aucun type `Option` distinct** — `HirType::Nullable(Box<HirType>)`
   (`ty/mod.rs:194`) est l'unique porteur (SSOT de la forme).
2. **Le narrowing de flux** (`if (x != null) { … }`) est calculé et matérialisé
   en sema : `NullScope` (`hir_builder/null_scope.rs`) suit les liaisons
   prouvées non-null, `apply_null_cmp` (`hir_builder/null_propagate.rs:73-79`)
   dérive le fait sur `!= null`, et `nullable_smart_cast`
   (`hir_builder/expr/leaves/identifier.rs:103-139`) **matérialise le pelage en
   un nœud `Cast { kind: CastKind::NullableUnwrap }`** dont le `.ty` est le `T`
   pelé. Codegen extrait à travers ce cast (`expr/casts.rs:70`) — il ne
   re-dérive jamais la non-nullité depuis le flux.
3. **Le pelage du `??`** : `check_null_coalesce` (`hir_builder/expr/mod.rs:333-349`)
   pose `result_ty = inner T` — un lhs `is_pointer_like()` non-`Nullable`
   gardant son propre `lhs.ty` (`:339`) — et le passe en paramètre au lowerer ;
   la forme `branchless` (rhs pur, non-piégeant) est stampée par
   `hir_passes::peephole` (`peephole.rs:120-130`) sur
   `HirNullCoalesce.branchless` (`expr/payloads.rs:373-384`) et lue telle quelle
   par codegen (`expr/control.rs:22-33`).

Codegen lit exactement deux choses : `is_tagged_nullable` (`nullable.rs:42-47`)
et `nc.branchless`. Grep confirmé : **aucun `fn(&HirExpr) -> bool` codegen ne
re-dérive la nullité** (CONV-001 respecté). Nullable-compare passe par le seul
dispatcher `cmp` (`ops/cmp.rs:65` → `ops/cmp/nullable.rs`), pas de `match &kind`
hors dispatcher (CONV-002 OK).

Aucun S1/S2 sur le stamp lui-même ; les défauts d'analyse (`branchless` défaut
`false`) sont conservateurs.

---

## Matrice de couverture

| Décision de forme | Producteur (sema) | Consommateur codegen (lecture) | Défaut sûr ? |
|---|---|---|---|
| Représentation `{i1,T}` vs ptr | `axle_hir::nullable::is_tagged` (`ty/nullable.rs:34-39`) — type + `tagged_nullable_user_ids` (`program/value_type.rs:49`) | `types.rs:216` (map struct) et `nullable.rs:42-47`, **un seul appel** via `HirTypeMapper::nullable_is_tagged` (`types.rs:121-122`) | ✅ un unique prédicat des deux côtés |
| Type `Nullable` porteur | builder AST→HIR (`ty/mod.rs:194`) | `expr.ty` partout | ✅ pas d'Option concurrent |
| Non-null prouvé (narrowing) | `NullScope` + `nullable_smart_cast` émet un `Cast(NullableUnwrap)` typé au `T` pelé (`identifier.rs:103-139`) | `expr/casts.rs:70` extrait à travers le cast | ✅ défaut = type `Nullable` non pelé (pas de UB, juste pas d'opt) |
| `result_ty` du `??` = `inner T` | `check_null_coalesce` (`expr/mod.rs:333-349`) | param `result_ty` de `null_coalesce` (`control.rs:22-26`) | ✅ pelage en sema |
| Forme `branchless` du `??` | `peephole` (`peephole.rs:120-130`) → `HirNullCoalesce.branchless` | `control.rs:22-33` dispatch sur `nc.branchless` | ✅ défaut `false` = voie branchée (correcte) |
| Wrap au boundary (`{true,v}`/`{false,undef}`) | sites de flux autorisés par sema (var-init, return, arg, bras) | `coerce_nullable_boundary` (`nullable.rs:67-113`) | ✅ no-op si cible non-nullable (`:72-74`) |

---

## Findings

### F2 — `extract_value` / `present_flag` : impossibles gérés en `internal_err` (info, pas un finding)
`extract_value` (`nullable.rs:134-144`) remonte
`internal_err(msg::NULLABLE_TAGGED_NOT_STRUCT)` sur non-struct (CONV-023 OK,
pas d'`unwrap`), et `present_flag` (`nullable.rs:117-132`) rend `None` que le
`??` convertit en erreur typée. La voie compare (`ops/cmp/nullable.rs:79-81`)
suit le même patron, tout comme le wrap au boundary, qui passe par
`expect_struct_type` / `expect_aggregate_struct` (`nullable.rs:75-78,80,97,105`).

### F3 — Défaut `branchless = false` conservateur (S4)
`HirNullCoalesce.branchless` défaut `false` ⇒ si `peephole` ne tourne pas
(chemin `for_lsp` / `errors`), codegen prend la voie branchée
(`null_coalesce_branch`), toujours correcte (juste un `select` de moins). Le
défaut sûr est structurel : codegen ne tourne pas sur un HIR pré-analyse
(gate `errors.is_empty()`), et même s'il le faisait, la voie branchée est
sémantiquement complète. Pas un bug.

### F4 — `safe_field` inspecte la forme `Nullable` en codegen (info)
`mem/field.rs:135-145` pèle `Nullable(inner)` pour choisir le type LLVM du
champ et remonte un `unsupported`/`internal_err` sur mismatch. C'est codegen
qui lit la **forme du type stampé** (pas le flux), donc conforme CONV-001 : le
type est la décision de sema, `safe_field` la transcrit. À ne pas confondre
avec une re-dérivation de nullité.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D2 | narrowing : type pelé porté par le `Cast(NullableUnwrap)` ↔ type `Nullable` déclaré | un lowerer qui lirait le type de déclaration au lieu du nœud verrait `Nullable` | S4 | codegen lit toujours le nœud (`expr/casts.rs:70`) ; la voie lvalue garde délibérément le `T \| null` déclaré (`identifier.rs:100-102`) et une réaffectation efface la preuve (`assignment/narrowing.rs:84`) |
| D3 | `result_ty` du `??` (sema) ↔ largeur des bras ternaire/match | hors-lens — traité par `CODEGEN_NULLABLE_DIAMOND` (sprint-11) | (renvoi) | voir la fiche sprint-11 ; le stamp nullable lui-même est sain |

---

## Synthèse

- **S1 (miscompile/mémoire) :** aucun sur le contrat nullable. La représentation
  et le narrowing sont entièrement décidés en sema ; codegen lit le type pelé et
  le flag `branchless`.
- **S2 :** aucun. (Le S1/S2 de largeur de branche de sprint-11 relève d'une
  autre lens — réconciliation de largeur ternaire/match — pas du stamp de
  nullabilité.)
- **S3 :** aucun.
- **S4 :** **F3** défaut `branchless` sûr (structurel) ; **D2** narrowing lu au
  bon endroit.

**Verdict :** contrat **respecté**. Sema possède toutes les décisions de
nullabilité (forme du type, narrowing de flux via pelage du nœud, `result_ty`
du `??`, forme `branchless`) ; codegen est un pur transcripteur qui lit
`is_tagged_nullable` et `nc.branchless`. Aucun `Option` concurrent, aucun
`fn(&HirExpr)->bool` codegen re-dérivant la nullité, aucun `TypeId::new(0)` ni
`Span::dummy()` en prod dans le périmètre.

Le `Nullable` imbriqué (`T|null|null`) est structurellement impossible : le
parser n'applique le suffixe `| null` qu'une fois (`axle_parser/src/types.rs:76-80`),
le résolveur de sema est une image structurelle (`types/resolve_ctx.rs:64`), et
le seul site qui pourrait en synthétiser un l'aplatit (`calls/safe_nav.rs:90-93`).
L'invariant est celui dont `ty/peel.rs:53-56` dépend.

**Confiance :** chaînes tracées sur le code (prédicat de représentation, sites
de narrowing sema, pelage `??`, lecteurs codegen).
