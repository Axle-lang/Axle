# Contrat sema↔codegen — Pureté / `CallEffect`

**Date:** 2026-07-13
**Lens:** CONTRACT de la pureté. La pureté par-fonction vit dans
`HirProgram::purity` (une table annexe `HashMap<FunctionId, PurityInfo>`),
**pas** sur le nœud `Call` (`CallEffect` ne porte que des faits par-site).
On audite : où la pureté est calculée, **qui la lit réellement** (la lens
présume CSE/LICM/codegen), la sûreté du défaut (une entrée manquante ne doit
jamais marquer une fn impure `memory(none)`), et l'interaction avec `may_throw`
/ `nounwind`. CONSOLIDATION — aucune édition.

---

## Résumé

Le contrat CONV-001 tient pour le champ `memory_effect` : codegen lit
`PurityInfo` off la table et le packe verbatim en attribut LLVM 18 `memory(...)`,
sans re-marcher la forme HIR. Mais la lens contient une **prémisse fausse à
corriger** et deux asymétries à documenter :

1. **La table `HirProgram::purity` a un unique lecteur : codegen** (F1). Ni CSE
   (`hir_passes/cse.rs`) ni LICM (`hir_passes/licm/`) ne lisent `program.purity`.
   Les deux optimisations intra-fonction gatent sur le prédicat de forme
   `HirExpr::is_pure_arith_leaf` et traitent **tout** `Call` comme une écriture
   mémoire (LICM : `MemoryWriteFinder`, `invariance.rs:187`). La notion de
   pureté est donc dédoublée : une table par-fonction (codegen-only) et un
   prédicat par-expression (optimisations sema). Pas un bug — mais l'hypothèse
   « CSE/LICM lisent la table » est infirmée.
2. **Un second producteur de pureté parallèle : le catalogue natif** (F2, S3).
   `runtime_attrs::apply_if_readonly_query` (`optimization/attrs/runtime_attrs.rs`)
   stampe `memory(read)`/`nofree`/`willreturn` sur les `native fn` à partir d'un
   `CATALOG` codé en dur, keyé par nom de symbole — indépendant de la table
   `purity` (qui est muette sur les corps FFI). C'est un canal de drift : si un
   symbole runtime devient impur mais reste `readonly` dans le catalogue, LLVM
   CSE/hisse un appel réellement impur → miscompile.
3. **Le défaut `nounwind` est optimiste, à contre-sens du défaut `purity`, et sa
   doc le décrit à l'envers** (F3, S3). `apply_nounwind_if_pure` (`declare.rs:273`)
   stampe `nounwind` dès que `!callee_may_throw(f.id)` ; comme `may_throw_for`
   est `set.contains(id)`, un set vide (passe non exécutée) rend **toute** fn
   `nounwind`. Sain uniquement sous l'invariant du modèle de polling
   d'exceptions (Axle ne déroule jamais via LLVM), mais la doc `declare.rs:270-272`
   prétend le contraire (« laisse l'attribut off, conservativement »).

Le champ `memory_effect` lui-même est **doublement sûr** : le walker classe
toute fn contenant un appel/branchement en `Unknown`, et `run` n'insère
l'entrée que si `info != PurityInfo::default()` (`purity.rs:54`) — une fn
pleinement impure classe exactement au défaut et n'est **jamais insérée** →
clé absente → aucun attribut → r/w complet. Aucun S1/S2.

---

## Matrice de couverture

| Fait | Producteur (sema) | Consommateur | Défaut sûr ? |
|---|---|---|---|
| `PurityInfo{memory_effect,no_free,no_sync}` (`analysis.rs:43-47`) | `hir_analyses::purity::run` (`purity.rs:48-59`) — insert gaté `!= default` (`:54`) | **codegen seul** : `declare.rs:174` `cg.hir.purity.get(&f.id)` → `apply_purity_attrs` | ✅ absent ⇒ `memory(...)` complet ; `Unknown` no-op (`api.rs`) |
| `memory_effect` → `memory(none/read/argmem…)` | classif. intra-fn (`classify_function` `purity.rs:61`) | `add_fn_memory_effect` (`declare.rs:192`) | ✅ `InaccessibleMem`/`Unknown` ⇒ aucun attribut |
| `no_free` / `no_sync` | walker `has_free`/`has_sync` (`purity.rs:83-84`) | `FN_NOFREE`/`FN_NOSYNC` (`declare.rs:177-182`) | ✅ défaut `false` = pas d'attribut |
| pureté intra-fn (CSE/LICM) | **prédicat** `is_pure_arith_leaf` (PAS la table) | `cse.rs`, `licm/invariance.rs:91,187` | ✅ tout `Call` = impur (over-approx) |
| pureté des `native fn` | `CATALOG` keyé par symbole (`runtime_attrs.rs`) | `apply_if_readonly_query` (`declare.rs:205`+) | ⚠️ manuel (voir F2) |
| `willreturn`/`mustprogress` | table `termination` (annexe séparée) | `declare.rs:195-201` | ✅ absent = pas d'attribut |
| `nounwind` | `!may_throw_for(id)` (set `may_throw`) | `apply_nounwind_if_pure` (`declare.rs:273`) | ⚠️ optimiste (voir F3) |

`CallEffect` (`expr/call_effect.rs`) porte `tail_position` + `preserves_caller_locals`
— faits **par-site** (dépendent des arguments de *cet* appel), lus off le nœud.
La pureté par-fonction est délibérément **absente** de `CallEffect` (doc
`call_effect.rs:10-16` : « putting them here would create a field with no reader
and a future drift channel »). Bon placement.

---

## Findings

### F1 — La table `purity` n'a qu'un lecteur : codegen (S4, clarification)
`HirProgram::purity` (`program/mod.rs:173`) est lue **uniquement** par
`apply_purity_attrs` (`declare.rs:174`). Grep sur `hir_passes/` : aucun accès
`.purity` dans `cse.rs` ni `licm/`. CSE (`cse.rs`) et LICM (`licm/invariance.rs`)
décident la pureté par le **prédicat de forme** `HirExpr::is_pure_arith_leaf`,
et LICM traite tout `HirExprKind::Call(_)` comme une écriture mémoire
(`invariance.rs:187`), donc ne hisse jamais un appel — quelle que soit sa
pureté réelle. Conséquence pour l'auditeur : la pureté est représentée **deux
fois** (table par-fn pour les attributs LLVM ; prédicat par-expr pour le code
motion), et les deux n'interagissent pas. Ce n'est pas une divergence
dangereuse (les deux sur-approximent vers l'impur), mais toute doc affirmant que
« CSE/LICM lisent `purity` » est fausse.

### F2 — Catalogue natif : second producteur de pureté, canal de drift (S3)
Les `native fn` (`@link_name`) n'ont pas de corps analysé, donc `purity` est
muette et `apply_purity_attrs` retourne tôt (`declare.rs:171`). Leur pureté vient
d'un `CATALOG` codé en dur (`optimization/attrs/runtime_attrs.rs`) consulté par
`apply_if_readonly_query` (`runtime_attrs.rs:450`+), gaté sur `set.readonly`, qui
stampe `nounwind`/`nofree`/`willreturn`/`memory(read)`. C'est la SSOT partagée
avec `declare_runtime_fn` (CONV-005/007 OK sur le nommage), mais c'est une
**assertion manuelle** : le catalogue promet que `axle_string_byte_len` &c. sont
purs. Si l'implémentation runtime d'un symbole catalogué gagnait un effet de
bord (mutation d'un état global, allocation) sans être retiré du catalogue, LLVM
CSE-rait / hisserait un appel réellement impur → **miscompile silencieuse**. Le
risque est proportionnel à la discipline de maintenance du couple
`.rs runtime ↔ CATALOG`. Aucun watchdog ne lie les deux.
**Reco :** documenter chaque row du catalogue par l'invariant runtime qu'elle
suppose ; envisager un test qui vérifie que les symboles `readonly` du catalogue
correspondent à des fns runtime sans `static mut` / `alloc` (heuristique).

### F3 — `nounwind` optimiste, défaut à contre-sens, doc fausse (S3)
`apply_nounwind_if_pure` (`declare.rs:273-286`) stampe `FN_NOUNWIND` sur toute
fn Axle où `!cg.callee_may_throw(f.id)`. `may_throw_for(id) = set.contains(id)`,
donc un set `may_throw` **vide** (passe non exécutée) rend `!may_throw` vrai
pour toutes ⇒ `nounwind` posé largement. La doc `declare.rs:270-272` affirme
qu'une analyse manquante « laisse l'attribut off, conservativement » — le code
fait **l'inverse**. C'est sémantiquement sain **uniquement** parce qu'Axle
n'utilise jamais l'unwind LLVM (les throws sont thread-local + retour normal,
modèle de polling, `exceptions/post_call_check.rs`), donc `nounwind` est
toujours valide. Mais le défaut est à contre-sens du défaut conservateur de la
table `purity`, et la doc induit en erreur. À corriger : la sûreté de `nounwind`
repose sur l'invariant de polling, pas sur `may_throw` peuplé.

### F4 — Walker `purity` : wildcard conservateur, over-approx sûre (S4)
`PurityWalker::visit_stmt` (`purity.rs:117-144`) a un bras `_ => observed_side_effect = true`
et `visit_expr` (`:147-167`) retombe sur `observed_side_effect = true` pour tout
ce que `is_pure_arith_leaf`/`is_read_only_expr` ne reconnaissent pas. Un nouveau
`HirStmtKind`/`HirExprKind` est donc classé **impur** par défaut (sûr : jamais un
faux `memory(none)`). C'est une walk HIR à la main avec wildcard, mais
conservatrice par construction — l'over-approximation ferme le risque de
miscompile qu'un skip silencieux ouvrirait ailleurs (CONV-003/028 en esprit).

### F5 — CONV-016 respecté ; pas de panic (info)
Table keyée `HashMap<FunctionId, PurityInfo>`, lue via `.get(&f.id)` avec
`f.id: FunctionId` — pas de cross-keying `HirNodeId`/`TypeId`. Aucun
`unwrap`/`panic!`/`unreachable!`/`TypeId::new(0)` en prod dans `purity.rs`,
`analysis.rs`, `declare.rs` (le seul `.unwrap_or(&f.name)` `declare.rs:58` est
un `Option::unwrap_or` infaillible). `pack_memory_effect` est total.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D1 | table `purity` ↔ prédicat `is_pure_arith_leaf` | deux notions de pureté, non couplées | S4 | les deux sur-approximent vers l'impur ; pas de miscompile |
| D2 | `CATALOG` natif ↔ implémentation runtime | assertion manuelle de pureté FFI keyée par symbole | S3 | SSOT partagée, aucun watchdog de cohérence runtime↔catalogue |
| D3 | défaut `nounwind` (optimiste) ↔ défaut `purity` (conservateur) | directions opposées ; doc `declare.rs:270` fausse | S3 | sain sous l'invariant de polling (jamais d'unwind LLVM) |
| D4 | table `purity` insert-gaté `!= default` (`purity.rs:54`) | une fn impure classe au défaut → jamais insérée → clé absente | (sûr) | double garde (`:54` + `.get() else return` `declare.rs:174`) |

---

## Synthèse

- **S1/S2 :** aucun. `memory_effect` est doublement conservateur (classif. vers
  `Unknown` + insert gaté), keyé `FunctionId`, packé verbatim. Pas de
  re-dérivation codegen.
- **S3 :** **F2** catalogue natif = second producteur de pureté non-couplé au
  runtime (drift → miscompile si un symbole devient impur) ; **F3** `nounwind`
  optimiste avec doc à l'envers (sain seulement via le modèle de polling).
- **S4 :** **F1** table à lecteur unique (codegen) — la prémisse « CSE/LICM la
  lisent » est fausse ; **F4** walker wildcard conservateur.

**Verdict :** contrat **respecté** pour le champ `memory_effect` (sema décide,
codegen packe, défaut sûr). Deux points de dette réels : le catalogue natif
parallèle (D2, à surveiller comme canal de miscompile) et l'asymétrie
`nounwind` optimiste + doc fausse (D3). Priorité : corriger la doc de
`apply_nounwind_if_pure` pour ancrer la sûreté sur l'invariant de polling, puis
documenter/tester la cohérence catalogue↔runtime.

**Confiance :** haute — table, passe `purity`, non-lecture par CSE/LICM,
lecteurs codegen et catalogue natif tous tracés sur le code.
