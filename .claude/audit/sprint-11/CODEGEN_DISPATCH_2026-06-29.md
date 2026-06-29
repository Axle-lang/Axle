# Codegen — Dispatch Layer Audit

**Date:** 2026-06-29
**Scope:** `crates/axle_codegen/src/hir_codegen/expr/dispatcher.rs`, `src/hir_codegen/stmt/dispatcher.rs`, `src/hir_codegen/expr/calls.rs`, `src/hir_codegen/expr/args.rs`, `src/hir_codegen/expr/mod.rs`, `src/hir_codegen/mod.rs` (+ contexte lu : `src/hir_codegen/types.rs`, `.claude/docs/codegen/pipeline/{dispatch,overview}.md`, `CONVENTIONS.md` §CONV-001..004).

---

## Résumé

La couche de dispatch est globalement **saine et conforme** : les deux dispatchers sont exhaustifs (zéro arm `_` sur `HirExprKind` / `HirStmtKind` / `HirCallTarget`), aucun `.unwrap()` / `panic!` / `Span::dummy()` en production, les variants non lowerés sont traités en données (`internal_err` / `Unsupported`), les labels passent par `labels::*`, les messages par `error::msg::*`, et tous les fichiers sont sous le cap 450 lignes. Les faits lus par codegen (intrinsic, effect/tail, idx_signedness…) sont des champs stampés par sema, pas re-dérivés (CONV-001 respecté).

Findings : **0 × S1**, **1 × S2**, **3 × S3**, **4 × S4**.

Le seul point réellement structurant est **S2-01** : le prédicat « tableau statique → passé par pointeur » est dupliqué entre `types.rs::param_abi_type` (côté signature/callee) et `args.rs::lower_arg` (côté site d'appel/argument). C'est un canal de drift ABI : si l'un des deux change, la forme de l'argument diverge de la forme du paramètre → IR invalide / miscompile. Pas de bug actif aujourd'hui (les deux `matches!` sont identiques au caractère près), mais c'est exactement le genre de fait qui doit avoir **une seule source**.

---

## Findings

### [S2] Drift ABI — le prédicat « static array → by pointer » est dupliqué (callee vs call-site)

**Fichier:ligne** `expr/args.rs:58-64` (`lower_arg`) ET `types.rs:314-320` (`param_abi_type`).

**Problème** Les deux sites encodent indépendamment, et au caractère près, la même règle d'ABI :
```rust
matches!(ty, HirType::Array { size: ArraySize::Static(_), .. })
```
- `param_abi_type` (callee/signature) : un `T[N]` statique → `opaque_ptr_type()`.
- `lower_arg` (call-site/argument) : un `T[N]` statique → `array_arg_pointer(...)` (pointeur vers le backing storage).

La forme du **paramètre** (déclarée par la signature) et la forme de l'**argument** (produite au site d'appel) doivent rester strictement en miroir. Aujourd'hui elles le sont parce que les deux `matches!` sont une copie l'un de l'autre.

**Pourquoi c'est un risque** (dette / drift, esprit CONV-001 + CONV-007) C'est un canal de drift silencieux : le jour où la règle évolue d'un seul côté — p.ex. faire passer aussi les tableaux dynamiques par pointeur, ajuster un seuil de taille, ou aligner `lower_arg` sur la branche `is_pointer_class_param` que `param_abi_type` possède déjà (types.rs:332) mais que `lower_arg` n'a pas — l'argument et le paramètre divergent. Résultat : `call` avec un type d'argument ≠ type du paramètre → IR rejeté par `module.verify()` au mieux, miscompile/corruption de pile au pire (exactement le scénario que le commentaire de `param_abi_type` décrit lui-même lignes 322-331). Le fait « ce type voyage par pointeur à la frontière ABI » doit être **un seul prédicat**.

**Correction proposée** Extraire un prédicat unique sur `HirTypeMapper`, p.ex.
```rust
/// `true` quand `ty` est passé par pointeur opaque à la frontière ABI
/// (tableau inline statique). Seule source de la règle de décroissance
/// tableau→pointeur, partagée par la signature (param_abi_type) et le
/// site d'appel (args::lower_arg).
pub(in crate::hir_codegen) fn is_static_array_by_pointer(ty: &HirType) -> bool {
    matches!(ty, HirType::Array { size: ArraySize::Static(_), .. })
}
```
puis `param_abi_type` et `args::lower_arg` appellent ce prédicat au lieu de re-spell le `matches!`. Idéalement ce serait un fait stampé sur le param/arg par sema (CONV-001 plein), mais a minima la centralisation du prédicat ferme le canal de drift sans toucher au pipeline.

---

### [S3] Le dispatcher `expr` fait de la logique dans l'arm `RangeBinary` (devrait rester un routeur pur)

**Fichier:ligne** `expr/dispatcher.rs:115-124`.

**Problème** Le module se déclare « pure `match HirExprKind` router … The dispatcher itself emits no IR » (`//!` lignes 1-6), et toutes les autres arms sont de la délégation pure (`HirExprKind::Foo(x) => mod::foo(cg, …)`). L'arm `RangeBinary` fait exception : il extrait l'élément via `expr.ty.range_elem()`, gère le `None` avec `ok_or_else(|| internal_err(msg::RANGE_BINARY_NON_RANGE_TYPE))?`, puis seulement délègue.

**Pourquoi c'est un risque** (cohérence / dette) Une logique de décision + génération d'erreur dans le dispatcher casse l'invariant « routeur pur » que le doc et le `//!` promettent, et crée un précédent : le prochain qui ajoute un variant copiera ce style et le dispatcher se met à porter de la logique au lieu de router. C'est aussi un point de friction de lecture (l'arm fait 9 lignes là où les autres en font une).

**Correction proposée** Passer `&expr.ty` au lowerer et y déplacer l'extraction :
```rust
HirExprKind::RangeBinary(r) => range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, &expr.ty),
```
et, dans `range_value::range_binary`, faire le `range_elem().ok_or_else(...)?`. Le dispatcher redevient une ligne de routage pure, l'erreur reste typée et centralisée.

---

### [S3] Asymétrie `Local::Alloca` (renvoie l'adresse) vs `Param::Alloca` (charge un pointeur) non explicitée

**Fichier:ligne** `expr/args.rs:92-112` (`array_arg_pointer`).

**Problème** Pour un argument tableau statique :
- `LocalSlot::Alloca(p)` → `Ok(p.into())` : l'alloca **est** le storage du tableau, on renvoie son adresse (args.rs:96-97).
- `ParamSlot::Alloca(p)` → `build_load(ptr_ty, p, …)` : on **charge** un pointeur depuis l'alloca (args.rs:104-110).

L'asymétrie est correcte (un local tableau vit inline dans son alloca ; un param tableau a été passé par pointeur puis spillé, donc l'alloca contient le pointeur), mais rien dans le code ne l'explique. Le commentaire de fonction (args.rs:83-87) décrit le cas général, pas ce contraste précis.

**Pourquoi c'est un risque** (prévention miscompile) C'est un piège pour une édition future : quelqu'un voyant les deux branches « se ressembler » pourrait « harmoniser » `Param::Alloca` sur `Local::Alloca` (renvoyer `p.into()` au lieu de charger) — ce qui passerait un **pointeur-vers-pointeur** au callee → GEP/lecture sur la mauvaise adresse, corruption mémoire silencieuse. La justification doit être ancrée dans le code.

**Correction proposée** Ajouter un `// SAFETY`/intent court sur chaque branche : pour `Local::Alloca`, « l'alloca héberge le tableau inline → son adresse EST le storage » ; pour `Param::Alloca`, « le param tableau est arrivé par pointeur et a été spillé → l'alloca contient le pointeur, il faut le charger ». (Conformité CONV-029/030 — intent/why.)

---

### [S3] Label `LL_HEAP_PTR_LOAD` réutilisé pour charger un pointeur de param-tableau (nom trompeur)

**Fichier:ligne** `expr/args.rs:109`.

**Problème** Le chargement du pointeur depuis l'alloca d'un param tableau statique est étiqueté `labels::LL_HEAP_PTR_LOAD`. Le label est sémantiquement « chargement d'un pointeur de heap », alors qu'ici on charge un **pointeur de backing-storage d'argument tableau** (qui peut être stack/inline, pas heap).

**Pourquoi c'est un risque** (SSOT / lisibilité IR) Le nom du label survit dans l'IR émise (`%heap.ptr.load`) et oriente mal le lecteur du dump `--emit=llvm` / du debugger. Ce n'est pas un bug d'exécution, mais une étiquette mensongère est exactement ce que la centralisation des labels (CONV-006) doit éviter.

**Correction proposée** Ajouter un `LL_ARRAY_ARG_PTR_LOAD` (ou `LL_PARAM_PTR_LOAD`) dans `labels.rs` et l'utiliser ici, réservant `LL_HEAP_PTR_LOAD` aux vrais chargements de pointeur heap.

---

### [S4] `lower_args` et `lower_args_prepended` quasi identiques

**Fichier:ligne** `expr/args.rs:20-29` et `34-45`.

**Problème** Les deux fonctions partagent la boucle `for a in args { out.push(lower_arg(cg, a)?.into()); }` ; `lower_args_prepended` ne diffère que par le `out.push(first.into())` initial et la capacité `+1`.

**Pourquoi c'est un risque** (dette mineure) Duplication d'une boucle de lowering : un changement de la convention de lowering d'argument (p.ex. un hook supplémentaire) doit être appliqué deux fois.

**Correction proposée** Factoriser la boucle, p.ex. une fonction interne `fn extend_lowered(cg, out: &mut Vec<…>, args) -> Result<(), _>` appelée par les deux, ou réserver puis `out.extend(...)` une fois la base poussée. Garder `with_capacity` exact pour ne pas réintroduire une croissance de vec.

---

### [S4] Commentaire de `lower_block` trompeur sur la valeur du trailing-result

**Fichier:ligne** `stmt/dispatcher.rs:35-42`.

**Problème** Le commentaire dit « We evaluate it for its side effects and **leave its value on the stack for the caller to consume** ». En réalité la valeur renvoyée par `expr::lower(cg, result)?` est **ignorée** ; `lower_block` renvoie `()`. Le chemin valeur-produisante d'un bloc-expression passe par `control::block_expr` (arm `HirExprKind::Block`), pas par ici.

**Pourquoi c'est un risque** (doc / CONV-029) Le commentaire suggère un contrat (valeur threadée vers l'appelant) que le code n'honore pas, ce qui peut induire en erreur lors d'une future modif (« où récupère-t-on cette valeur ? »).

**Correction proposée** Reformuler : « En contexte statement, l'expression terminale est évaluée pour ses effets de bord uniquement ; sa valeur est volontairement abandonnée. Le bloc-**expression** value-produisant est loweré séparément par `control::block_expr`. »

---

### [S4] `id.0 as usize` brut au lieu d'un accesseur sûr (lecture de la table de fonctions)

**Fichier:ligne** `expr/calls.rs:41-48`.

**Problème** `cg.hir.functions.get(id.0 as usize).and_then(|f| f.intrinsic)` accède à la table par index brut. C'est sûr (`.get()` renvoie `Option`, pas de panic) et conforme CONV-001 (lecture du champ stampé `intrinsic`), mais le `id.0 as usize` ouvre l'API du newtype `FunctionId` en dur au site.

**Pourquoi c'est un risque** (idiome / encapsulation, mineur) Multiplie les sites qui dé-wrappent `FunctionId` manuellement ; un accesseur typé (`cg.hir.function(id) -> Option<&HirFunction>`) garderait le `.0` au dernier moment dans un seul endroit (esprit CONV-016).

**Correction proposée** Si un accesseur `HirProgram::function(FunctionId) -> Option<&HirFunction>` existe ou peut être ajouté côté `axle_hir`, l'utiliser ici. Sinon, finding cosmétique — laisser tel quel est acceptable. **(à confirmer : existence d'un tel accesseur.)**

---

### [S4] `_ =>` dans `array_arg_pointer` — légitime mais à documenter comme fallback de spill

**Fichier:ligne** `expr/args.rs:113-117`.

**Problème** Le `match &arg.kind` (whitelisté CONV-002 pour args.rs) a un arm `_ =>` qui lower puis spille vers une alloca d'entrée. Contrairement aux dispatchers (CONV-003, zéro `_`), ici le `_` est correct : c'est un *unpacker d'adressage* avec un fallback générique « toute autre forme → spill ». Aucune violation, mais le `_` mérite un mot d'intent pour qu'on ne le confonde pas avec un dispatcher non exhaustif.

**Pourquoi c'est un risque** (clarté) Un relecteur pressé pourrait le signaler comme violation CONV-003 ; un commentaire ferme le faux positif.

**Correction proposée** Court commentaire sur le `_` : « fallback d'adressage : toute forme autre que `Local`/`Param` est lowerée puis spillée dans une alloca d'entrée pour que le callee reçoive un pointeur ». (Améliore le commentaire existant lignes 84-87.)

---

## Doublons détectés

| Pattern | Occurrences (file:line) | Helper proposé | Emplacement |
|---|---|---|---|
| Prédicat « static array → opaque ptr » (`matches!(ty, Array { size: Static, .. })`) | `types.rs:314-320`, `args.rs:58-64` | `HirTypeMapper::is_static_array_by_pointer(ty) -> bool` | `types.rs` (appelé par `param_abi_type` + `args::lower_arg`) |
| Boucle de lowering d'arguments | `args.rs:24-27`, `args.rs:41-44` | `fn push_lowered_args(cg, out: &mut Vec<…>, args)` interne | `args.rs` |

---

## Fichiers trop longs / découpage proposé

Aucun. Tous les fichiers du scope sont nettement sous le cap CONV-017 (450 lignes prod) :
- `expr/dispatcher.rs` : 237 lignes dont ~84 de tests → ~153 prod.
- `stmt/dispatcher.rs` : 162 lignes.
- `expr/calls.rs` : 215 lignes dont ~56 de tests → ~159 prod.
- `expr/args.rs` : 120 lignes.
- `expr/mod.rs` : 53 lignes (wiring/re-exports, conforme CONV-019).
- `hir_codegen/mod.rs` : 202 lignes (wiring + entrées publiques + test_support, conforme CONV-019).

Pas de découpage requis.

---

## Centralisation / SSOT à appliquer

1. **Prédicat ABI tableau-statique** (S2-01) : un seul `is_static_array_by_pointer` partagé `param_abi_type` ↔ `lower_arg`. Priorité haute — c'est le seul vrai canal de drift de la couche.
2. **Label IR** (S3, args.rs:109) : ajouter `LL_ARRAY_ARG_PTR_LOAD` dans `labels.rs` plutôt que recycler `LL_HEAP_PTR_LOAD` (CONV-006).
3. **Accesseur `FunctionId`** (S4, calls.rs:41) : envisager `HirProgram::function(id)` pour éviter le `.0 as usize` brut (CONV-016) — à confirmer.

Rien à signaler sur les symboles ABI (aucun littéral inline ; tout passe par `axle_common::abi::*` via `AbiResolver`), les messages (tous via `error::msg::*` / `internal_err` / `unsupported`), ni les seuils (aucun seuil inline dans le scope).

---

## Synthèse priorisée

1. **S2-01 — Unifier le prédicat « static array → by pointer »** (`types.rs:314-320` + `args.rs:58-64`) derrière un seul `HirTypeMapper::is_static_array_by_pointer`. Ferme le canal de drift ABI callee↔call-site (le seul risque de miscompile latent de la couche).
2. **S3 — Sortir la logique de l'arm `RangeBinary`** du dispatcher (`dispatcher.rs:115-124`) vers `range_value::range_binary(cg, …, &expr.ty)` ; restaurer l'invariant « routeur pur ».
3. **S3 — Documenter l'asymétrie `Local::Alloca` (adresse) vs `Param::Alloca` (load)** dans `array_arg_pointer` (`args.rs:92-112`) pour prévenir une « harmonisation » qui passerait un pointeur-vers-pointeur (corruption mémoire).
4. **S3 — Label dédié** `LL_ARRAY_ARG_PTR_LOAD` au lieu de `LL_HEAP_PTR_LOAD` (`args.rs:109`).
5. **S4 — Factoriser** `lower_args` / `lower_args_prepended` ; corriger le commentaire trompeur de `lower_block` ; commenter le `_` de `array_arg_pointer` ; envisager un accesseur `HirProgram::function(id)`.
