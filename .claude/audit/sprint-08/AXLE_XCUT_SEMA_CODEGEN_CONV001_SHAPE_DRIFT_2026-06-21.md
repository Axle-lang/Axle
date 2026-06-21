# Audit transversal — Contrat fondateur "sema décide, codegen transcrit"
## Chasse au shape-drift (CONV-001 / CONV-002 / CONV-004) entre `axle_sema` et `axle_codegen`

**Thématique** : vérifier que `axle_codegen` ne dérive aucun fait du *shape* HIR
(prédicats `fn(&HirExpr)->bool/Option/u64…`, `match &x.kind` hors dispatcher,
mirroirs d'état dupliquant un champ stampé), et que chaque décision de forme
est lue depuis un champ posé par une passe `axle_sema::hir_analyses::*` /
`transforms::*`.

**Sévérité dominante** : S3 (dette / placement de responsabilité). Aucun S1, aucun S2.

**Risque de régression des corrections proposées** : très faible. Toutes les
corrections sont iso-sémantiques (un commentaire obsolète, un helper de
centralisation, deux indexations gardées, un champ stampé optionnel). Aucune ne
change l'IR émise.

---

## Verdict global d'abord (calibrage anti-correction destructrice)

Le contrat fondateur est **tenu de façon exemplaire** sur ce périmètre. Les
quatre watchdogs passent au vert sur HEAD :

```
check_no_hir_walker_in_codegen      → (vide)
check_no_hir_visit_in_codegen       → OK
check_no_kind_match_outside_dispatcher → (vide)
check_no_state_mirror_in_emit_state → (vide)
```

Les hotspots classiques sont traités **du bon côté** :

- **Reconnaissance d'idiomes tableau** (`loops/idiom.rs`) : `extract_fill_byte`
  vit dans `axle_hir` (L1), est appelé par la passe sema
  `transforms::array_idioms`, qui stampe `HirArrayFillStmt.fill_byte` /
  `HirArrayCopyStmt.lower_mode`. Codegen lit le champ et n'inspecte jamais un
  corps de boucle (`idiom.rs:27-37`). C'est le modèle exact que le contrat veut.
- **Classification de cast** (`expr/casts.rs`) : `match kind` sur `CastKind`
  (champ stampé), jamais `match &expr.kind`. Le `//!` du module le dit
  explicitement (`casts.rs:3-5`).
- **Signedness d'index** (`mem/index/gep.rs:74`) : lit
  `idx_signedness: IndexSignedness` posé par `hir_analyses::index_signedness`.
- **Comptage statique de buffer** (`mem/index/gep.rs:120-123`) : le `match
  &receiver.kind` n'extrait qu'un `LocalId` pour lire ensuite
  `HirLocal::static_buf_count` (champ stampé) via `cg.current_local(id)`.
- **Index `LocalId → HirLocal`** (`ctx/local_index.rs`) : stocke des *offsets*
  dans `hir.functions[..].locals`, jamais une copie d'un champ stampé — la
  CONV-004 est respectée dans la lettre et l'esprit (doc lignes 11-14).
- Tous les `match &x.kind` présents en codegen sont dans des fichiers
  **whitelistés** (`expr/dispatcher.rs`, `stmt/dispatcher.rs`,
  `assignment/mod.rs`, `concurrency/spawn.rs`, `mem/index/{gep,receiver}.rs`,
  `loops/range.rs`, `expr/args.rs`) et servent au routage ou à l'adressage,
  pas à choisir une forme d'émission.

Les findings ci-dessous sont donc du **durcissement**, pas des fuites de
sémantique. À ne pas sur-corriger.

---

## Finding 1 — Commentaire obsolète référençant un champ-miroir supprimé (`nonneg_locals`)

**Sévérité : S3** (dette / CONV-031 marqueur d'histoire + CONV-004 fantôme)

### Le fait

`crates/axle_codegen/src/hir_codegen/mem/index/gep.rs:60-66` :

```rust
// Pick `zext` when the index is provably non-negative
// (typically a for-of induction tracked in
// `BindingState::nonneg_locals`, or a literal `>= 0`),
// `sext` otherwise. Both produce the same 64-bit value
```

Le champ `BindingState::nonneg_locals` **n'existe plus**. C'est précisément
l'un des quatre miroirs bannis par `check_no_state_mirror_in_emit_state.sh`
(`nonneg_locals → HirIndexExpr.idx_signedness`). Le code voisin lit désormais
correctement `idx_signedness` (ligne 74), mais le commentaire prétend toujours
qu'il existe un cache `nonneg_locals` dans `BindingState`.

Vérification :
```
grep -rn "nonneg_locals" crates/axle_codegen/src
 → uniquement deux commentaires (gep.rs:62 + local_index.rs:28), aucun champ
```

### Pourquoi c'est un risque

Un lecteur (humain ou agent) qui croit le commentaire ira chercher
`BindingState::nonneg_locals`, ne le trouvera pas, et pourra conclure à tort
qu'il « manque » et le recréer — ré-ouvrant exactement le canal de drift que
la CONV-004 ferme. C'est un commentaire qui ment sur l'état courant
(viole CONV-029/031) et qui pointe vers un anti-pattern interdit.

### Correction proposée (iso-sémantique)

Réécrire le commentaire au présent intemporel, en décrivant la source réelle
du fait (le champ stampé), sans nommer de structure disparue :

```rust
// Pick `zext` when the index is provably non-negative
// (`idx_signedness == KnownNonNeg`, stamped by
// `hir_analyses::index_signedness`), `sext` otherwise. Both
// produce the same 64-bit value for a non-negative i32, but
// `zext` carries the non-negativity onward so SCEV / IndVarSimplify
// see the canonical unsigned shape.
```

(`local_index.rs:28` cite `local_slot_classes`/`owned_ffi_string_locals`/
`heap_buf_sizes` mais explicitement comme « les HashMaps que ceci *remplace* » —
ce commentaire-là est correct et intemporel, ne pas y toucher.)

---

## Finding 2 — Décision « normaliser un enum au passage d'une frontière » dispersée sur 4 sites

**Sévérité : S3** (placement de responsabilité / duplication — CONV-018, esprit CONV-001)

### Le fait

La même décision — « cette valeur d'enum traverse une frontière ABI, il faut
réconcilier sa forme bare-tag ⟷ struct-wrapper » — est re-décidée
indépendamment à quatre endroits, chacun re-faisant le lookup
`HirTypeDef::Enum` :

- `expr/args.rs:74-77` (argument d'appel) :
  ```rust
  if let HirType::User(id) = &arg.ty {
      if matches!(cg.hir.type_def(*id), HirTypeDef::Enum { .. }) {
          return crate::hir_codegen::aggregates::wrap_enum_tag(cg, *id, v);
      }
  }
  ```
- `exit.rs:202-210` (`wrap_enum_return`) : même `HirType::User(id)` +
  `matches!(…, HirTypeDef::Enum { .. })` → `wrap_enum_tag`.
- `ops/cmp.rs:54-61` + `is_user_enum` (`cmp.rs:111-116`) : symétrique, côté
  `unwrap_enum_tag`.
- `expr/casts.rs:32-36` (`EnumToInt`) : `unwrap_enum_tag` (déjà routé par
  `CastKind`, donc le mieux placé des quatre).

Les helpers `wrap_enum_tag` / `unwrap_enum_tag` (`aggregates/mod.rs:42-87`) sont
bien centralisés et opèrent sur la **forme LLVM** (`StructValue` vs scalaire) —
ça, c'est du ressort légitime de codegen. C'est la **garde** `HirType::User →
HirTypeDef::Enum` qui est dupliquée.

### Pourquoi c'est un risque

Ce n'est **pas** une violation CONV-001 stricte : la garde lit un fait stampé
(le type + sa définition), pas un *shape* d'expression HIR ; aucun watchdog ne
la flague et c'est correct. Mais c'est une responsabilité éparpillée : si la
politique de wrapping change (p.ex. un futur enum à payload qui ne se réduit
plus à un tag i32), il faut chasser les quatre sites, et un site oublié produit
un argument/retour dont le type LLVM diverge de la signature — exactement le
bug que `wrap_enum_tag` documente (rejet au re-parse du merge bitcode,
`aggregates/mod.rs:64-68`). Quatre copies = quatre chances de divergence.

### Correction proposée (iso-sémantique)

Introduire **un** helper de frontière dans `aggregates/mod.rs` qui porte la
garde une seule fois, et que les trois sites « wrap » appellent :

```rust
/// Lift `v` into the `%T.<Enum>` wrapper struct *iff* `ty` is a user
/// enum, so a value crossing an ABI boundary (call arg, return slot)
/// matches the parameter / return LLVM type. No-op for any other type
/// or for an already-wrapped struct value. Single home for the
/// "needs enum-boundary normalisation?" decision.
pub(in crate::hir_codegen) fn coerce_enum_boundary<'ctx>(
    cg: &ProgramCodegen<'ctx, '_>,
    ty: &HirType,
    v: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if let HirType::User(id) = ty {
        if matches!(cg.hir.type_def(*id), HirTypeDef::Enum { .. }) {
            return wrap_enum_tag(cg, *id, v);
        }
    }
    Ok(v)
}
```

`args.rs:74-77` → `return coerce_enum_boundary(cg, &arg.ty, v);`,
`exit.rs::wrap_enum_return` → délègue à `coerce_enum_boundary(self, &f.return_type, v)`,
et `is_user_enum` (cmp) devient l'unique prédicat partagé pour le côté unwrap.
Iso-sémantique : exactement les mêmes appels `wrap_enum_tag` / `unwrap_enum_tag`,
factorisés.

**Note d'esprit-CONV-001 (S4, pas une action obligatoire)** : à plus long terme,
la vraie place de cette décision est un nœud de coercion stampé par sema
(comme `wrap_implicit_widening` le fait déjà pour les entiers, cf.
`casts.rs:60-67`). Le path d'argument régulier passe déjà par sema ; les
frontières « return / spawn-args / compare » sont les trous que codegen rebouche
à la main. Le mentionner pour le ledger, pas l'imposer ici.

---

## Finding 3 — Indexation non gardée des tables HIR / LLVM (style incohérent avec le reste du fichier)

**Sévérité : S3** (robustesse / esprit CONV-021-023 — un index hors borne panique sans diagnostic)

### Le fait

Deux sites indexent une table par `[id.0 as usize]` au lieu du `.get(…)
.ok_or_else(internal_err(…))` utilisé partout ailleurs :

- `concurrency/spawn.rs:131` :
  ```rust
  if cg.hir.functions[fid.0 as usize].is_native {
  ```
  …alors que la branche suivante (`resolve_function`/`resolve_method`) et tout
  `ctx/resolve.rs` passent par des lookups gardés.
- `functions/emit_body.rs:27` :
  ```rust
  let llvm_fn = cg.mcg.functions[index];
  ```

### Pourquoi c'est un risque

`fid` provient bien d'un HIR validé par sema et la table est gelée (`freeze`),
donc en pratique l'index est valide — c'est pourquoi ce n'est **pas** un S1.
Mais une indexation directe panique (unwind nu pouvant traverser la frontière
FFI, cf. CONV-023) si une invariant amont casse, sans le diagnostic
`internal_err(msg::…)` que le reste de la base produit. C'est une incohérence
de discipline défensive : dans `spawn.rs`, le `[..]` panique-able cohabite à
deux lignes d'un `internal_err` propre (`SPAWN_NATIVE_FN_LEAKED_PAST_SEMA`).

### Correction proposée (iso-sémantique en chemin nominal)

`spawn.rs:131` :
```rust
let is_native = cg.hir.functions
    .get(fid.0 as usize)
    .map(|f| f.is_native)
    .ok_or_else(|| internal_err(msg::SPAWN_FN_ID_OUT_OF_RANGE))?;
if is_native { return Err(internal_err(msg::SPAWN_NATIVE_FN_LEAKED_PAST_SEMA)); }
```

`emit_body.rs:27` : passer par le lookup gardé déjà existant
(`cg.mcg.functions.get(index).ok_or_else(internal_err(…))?`). Sur le chemin
nominal le comportement est identique ; seul le cas « invariant cassé » bascule
de *panic silencieux* à *erreur typée propagée*.

---

## Finding 4 — Élision du garde de division dérivée des constantes LLVM en codegen (candidat à un stamp sema)

**Sévérité : S4** (informationnel — gris assumé, pas une violation)

### Le fait

`ops/arith.rs:201` et `:314` décident d'émettre ou non le garde UB de division
en consultant des prédicats de constantes :

```rust
fn is_const_signed_div_safe<'ctx>(l: IntValue<'ctx>, r: IntValue<'ctx>) -> bool { … }  // arith.rs:221
fn is_const_nonzero_float(r: FloatValue<'_>) -> bool { … }                              // arith.rs:333
```

Ce sont des prédicats `-> bool` qui **dérivent un fait** (« ce diviseur rend le
garde mort ») à partir de la valeur. C'est l'odeur que le contrat traque.

### Pourquoi ce n'est (volontairement) pas flaggé S1/S2

- Les prédicats opèrent sur des **`IntValue`/`FloatValue` LLVM post-lowering**
  (`get_sign_extended_constant`, `get_constant`), **pas** sur `&HirExpr` — le
  watchdog `check_no_hir_walker_in_codegen.sh` cible la famille `&Hir*`, donc
  ces signatures sont hors champ par construction, à raison : sema ne dispose
  pas des valeurs LLVM constantes.
- C'est un peephole iso-comportemental : LLVM replierait le garde mort de toute
  façon ; l'émettre puis le faire éliminer donnerait la même IR finale.
- Sema fait déjà sa part en amont (`binary::arith::is_literal_zero` → E0019,
  cité `arith.rs:306-307`) ; l'élision codegen ne couvre que le diviseur
  *non-littéral constant-folded*.

Aucun champ `div_guard_needed` n'existe côté sema/HIR (vérifié : `grep
div_guard|div_safe|needs_guard` → vide).

### Piste (non obligatoire) pour le ledger

Si un jour le constant-folding de valeurs remonte côté sema (une passe
`hir_analyses::const_fold`), la décision « ce `BinaryArith` Div/Mod a besoin du
garde runtime » deviendrait un `bool` stampé sur le nœud, et codegen le lirait —
alignement parfait avec le contrat. En l'état, garder le peephole en codegen est
le bon compromis. À noter dans `remaining.md`, rien à corriger maintenant.

---

## Finding 5 — Prédicats `fn(&HirType)->bool` d'adressage : sains, mais à surveiller (calibrage)

**Sévérité : S4** (informationnel — confirmation de bonne santé)

### Le fait

`mem/index/receiver.rs:197` `fn is_static_array(ty: &HirType) -> bool` et le
`matches!` `is_dynamic_array` (`receiver.rs:181`) décident de charger ou non le
pointeur de heap avant le GEP, en inspectant la **structure du type**
(`ArraySize::Static` vs `Dynamic`).

### Pourquoi c'est sain (et pourquoi on le documente quand même)

Le `HirType` **est** le fait stampé par sema ; lire sa charge utile
(`ArraySize`) n'est pas re-dériver un fait du *shape d'expression*, c'est lire
une décision sema. Les peelers canoniques (`peel_array`, `peel_indexable`,
`is_pointer_like`, `is_dynamic_array`) vivent dans `axle_hir` (L1) et sont
partagés mot pour mot par sema et codegen — placement SSOT correct. Le watchdog
ne cible volontairement pas `&HirType` pour cette raison.

On le liste pour calibrer : **ne pas** « corriger » ces prédicats en croyant à
une violation CONV-001. La ligne rouge est `&HirExpr/&HirStmt/&HirBlock ->
fait`, pas `&HirType -> fait`. Tout est conforme ici.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | Commentaire obsolète nommant le miroir supprimé `BindingState::nonneg_locals` | `mem/index/gep.rs:60-66` | **S3** | Réécrire au présent, citer `idx_signedness` / `hir_analyses::index_signedness` |
| 2 | Garde « normaliser enum à la frontière » dupliquée sur 4 sites | `args.rs:74`, `exit.rs:202`, `cmp.rs:54/111`, `casts.rs:32` | **S3** | Helper unique `coerce_enum_boundary` dans `aggregates/mod.rs` |
| 3 | Indexation HIR/LLVM non gardée (`[id.0]` panique-able) | `spawn.rs:131`, `emit_body.rs:27` | **S3** | `.get(…).ok_or_else(internal_err)?` comme partout ailleurs |
| 4 | Élision de garde de division dérivée des constantes LLVM | `arith.rs:201/221/314/333` | **S4** | Gris assumé ; candidat stamp `div_guard_needed` → ledger |
| 5 | Prédicats `fn(&HirType)->bool` d'adressage | `receiver.rs:181/197` | **S4** | SAIN — ne pas toucher (calibrage) |

**Conclusion** : sur le contrat fondateur, le périmètre sema↔codegen est
propre. Zéro fuite de sémantique (S1/S2 = néant), zéro `match &kind` hors
whitelist, zéro miroir d'état. Les cinq points sont du polissage : un
commentaire menteur (1), une factorisation de garde (2), deux indexations à
durcir (3), et deux confirmations de bonne santé à ne pas sur-corriger (4, 5).
