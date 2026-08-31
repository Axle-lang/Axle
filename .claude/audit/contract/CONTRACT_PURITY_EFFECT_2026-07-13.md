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
sans re-marcher la forme HIR. Trois asymétries à documenter :

1. **La table `HirProgram::purity` a trois lecteurs et deux écrivains** (F1).
   Codegen la lit par la surface `read::function` (`read/function.rs:86-91`,
   consommée `declare.rs:178`) ; **LICM la lit aussi** — `licm/mod.rs:99-101`
   fait tourner `hir_analyses::purity` puis snapshote `program.purity` dans
   `HoistFacts` (`licm/invariance.rs:296-300`), et `is_hoistable_call`
   (`:314-326`) hisse un `Call` dont l'entrée dit
   `memory_effect == MemoryEffect::None` et qui n'est pas dans `may_throw` ;
   `hir_analyses::field_inline::scan` lit `no_free` (`scan.rs:130-136`).
   **CSE**, lui, reste aveugle à la table et compte tout appel comme une
   écriture (`cse/writes.rs:120-127`). Côté écriture, `nofree.rs:141-143` lève
   `no_free` depuis le graphe d'appel, en plus de `purity::run`.
2. **Deux catalogues de pureté native, partitionnés par symbole** (F2, S3).
   `runtime_attrs::apply_if_readonly_query` (`runtime_attrs.rs:994-999`, `CATALOG`
   `:157`) stampe `memory(read)`/`nofree`/`willreturn` sur les lecteurs runtime
   à partir d'une table codée en dur, keyée par nom de symbole ; sema en a
   désormais une seconde, `native_purity` (`purity.rs:115-135`), keyée sur
   `link_name` pour les opérations libm. Les deux sont **délibérément
   disjointes**, avec le motif du non-recouvrement écrit des deux côtés
   (`purity.rs:110-114,126-133`). Le canal de drift demeure : si un symbole
   runtime devient impur mais reste `readonly` dans le catalogue, LLVM
   CSE/hisse un appel réellement impur → miscompile.
3. **Le défaut `nounwind` est optimiste, à contre-sens du défaut `purity`, et sa
   doc le décrit à l'envers** (F3, S3). `apply_nounwind_if_pure` (`declare.rs:284`)
   stampe `nounwind` dès que `!callee_may_throw(f.id)` ; comme `may_throw_for`
   est `set.contains(id)` (`program/queries.rs:42-44`), un set vide (passe non
   exécutée) rend **toute** fn `nounwind`. Sain uniquement sous l'invariant du
   modèle de polling d'exceptions (Axle ne déroule jamais via LLVM) — que le
   bloc de doc réécrit ancre désormais pour la branche native (`declare.rs:274-283`) —
   mais la puce fn-Axle `declare.rs:281-283` prétend toujours le contraire
   (« laisse l'attribut off, conservativement »).

Le champ `memory_effect` lui-même est **doublement sûr** : le walker classe
toute fn contenant un appel/branchement en `Unknown`, et `run` n'insère
l'entrée que si `info != PurityInfo::default()` (`purity.rs:81`) — une fn
pleinement impure classe exactement au défaut et n'est **jamais insérée** →
clé absente → aucun attribut → r/w complet. Aucun S1/S2.

---

## Matrice de couverture

| Fait | Producteur (sema) | Consommateur | Défaut sûr ? |
|---|---|---|---|
| `PurityInfo{memory_effect,no_free,no_sync}` (`analysis.rs:64-68`, table `program/mod.rs:267`) | `hir_analyses::purity::run` (`purity.rs:69-91`) — insert gaté `!= default` (`:81`) ; **second écrivain** `nofree.rs:142` (`.entry().or_default()`) | codegen `declare.rs:178` via `read/function.rs:86-91` ; **aussi** `licm/invariance.rs:320-326` et `field_inline/scan.rs:130-136` | ✅ absent ⇒ `memory(...)` complet ; `Unknown` no-op |
| `memory_effect` → `memory(none/read/argmem…)` | classif. intra-fn 4-voies (`classify_function` `purity.rs:136-172`) | `apply_fn_memory_effect` (`declare.rs:197`) | ✅ `InaccessibleMem`/`Unknown` ⇒ aucun attribut |
| `no_free` / `no_sync` | walker gaté sur `!observed_side_effect` (`purity.rs:169-170,188-189`) ; `no_free` aussi par `nofree.rs:141-143` | `AttrKind::Nofree`/`Nosync` (`declare.rs:181-186`) | ✅ défaut `false` = pas d'attribut |
| pureté intra-fn — CSE | **prédicat** `is_pure_arith_leaf` (PAS la table) | `cse/writes.rs:120-127` | ✅ tout `Call` = impur (over-approx) |
| pureté intra-fn — LICM | **la table** pour un `Call`, le prédicat sinon | `licm/invariance.rs:245` → `is_hoistable_call` `:314-326` | ✅ entrée absente ⇒ non hissable (`:305-313`) |
| pureté des `native fn` | `CATALOG` keyé par symbole (`runtime_attrs.rs:157`) **et** `native_purity` keyé sur `link_name` (`purity.rs:115-135`), disjoints | `apply_if_readonly_query` (`declare.rs:237`) | ⚠️ manuel (voir F2) |
| `willreturn`/`mustprogress` | table `termination` (annexe séparée) | `declare.rs:195-201` | ✅ absent = pas d'attribut |
| `nounwind` | `!may_throw_for(id)` (set `may_throw`) | `apply_nounwind_if_pure` (`declare.rs:273`) | ⚠️ optimiste (voir F3) |

`CallEffect` (`expr/call_effect.rs`) porte `tail_position` + `preserves_caller_locals`
— faits **par-site** (dépendent des arguments de *cet* appel), lus off le nœud.
La pureté par-fonction est délibérément **absente** de `CallEffect` (doc
`call_effect.rs:10-16` : « putting them here would create a field with no reader
and a future drift channel »). Bon placement.

---

## Findings

### F1 — La pureté est représentée deux fois, et les deux se rejoignent dans LICM (S4, clarification)
`HirProgram::purity` (`program/mod.rs:267`) a trois lecteurs : codegen
(`declare.rs:178`, par `read/function.rs:86-91`), LICM
(`licm/invariance.rs:320-326`) et `field_inline/scan.rs:130-136`. CSE reste sur
le seul **prédicat de forme** `HirExpr::is_pure_arith_leaf`
(`expr/predicates.rs:99-103`) et compte tout appel comme une écriture
(`cse/writes.rs:120-127`). LICM utilise les deux : le prédicat pour les
expressions ordinaires, la table pour un `Call` (`invariance.rs:245`), qu'il
hisse quand l'entrée dit `MemoryEffect::None` et que la fn n'est pas dans
`may_throw`. Conséquence pour l'auditeur : la pureté reste représentée **deux
fois** (table par-fn ; prédicat par-expr), mais elles ne sont plus étanches —
une entrée `purity` erronée déplace désormais du code en sema, pas seulement un
attribut LLVM. Les deux sur-approximent toujours vers l'impur (entrée absente ⇒
non hissable, `invariance.rs:305-313`).

### F2 — Catalogue natif : second producteur de pureté, canal de drift (S3)
Les `native fn` (`@link_name`) n'ont pas de corps analysé, donc `purity` est
muette pour l'essentiel — sauf les opérations libm, que `native_purity`
(`purity.rs:115-135`) stampe désormais côté sema — et `apply_purity_attrs`
retombe sur son `let Some(info) else return` (`declare.rs:178-180`). La pureté
des lecteurs runtime vient d'un `CATALOG` codé en dur (`runtime_attrs.rs:157`)
consulté par `apply_if_readonly_query` (`runtime_attrs.rs:994-999`), gaté sur `set.readonly`, qui
stampe `nounwind`/`nofree`/`willreturn`/`memory(read)`. C'est la SSOT partagée
avec `declare_runtime_fn` (CONV-005/007 OK sur le nommage), mais c'est une
**assertion manuelle** : le catalogue promet que `axle_string_byte_len` &c. sont
purs. Si l'implémentation runtime d'un symbole catalogué gagnait un effet de
bord (mutation d'un état global, allocation) sans être retiré du catalogue, LLVM
CSE-rait / hisserait un appel réellement impur → **miscompile silencieuse**. Le
risque est proportionnel à la discipline de maintenance du couple
`.rs runtime ↔ CATALOG`. Aucun watchdog ne lie les deux — les seuls tests sur
`CATALOG` vérifient sa cohérence interne.
Chaque row porte désormais l'invariant runtime qu'elle suppose
(`runtime_attrs.rs:157`+). **Reste :** un test qui vérifie que les symboles
`readonly` du catalogue correspondent à des fns runtime sans `static mut` /
`alloc` (heuristique).

### F3 — `nounwind` optimiste, défaut à contre-sens, doc fausse (S3)
`apply_nounwind_if_pure` (`declare.rs:284-297`) stampe `nounwind` sur toute
fn Axle où `!cg.callee_may_throw(f.id)`. `may_throw_for(id) = set.contains(id)`
(`program/queries.rs:42-44`), donc un set `may_throw` **vide** (passe non
exécutée) rend `!may_throw` vrai pour toutes ⇒ `nounwind` posé largement. Le
bloc de doc ancre bien la branche native sur le modèle de polling
(`declare.rs:274-283`), mais la puce fn-Axle `declare.rs:281-283` affirme
toujours qu'une analyse manquante « laisse l'attribut off, conservativement » —
le code fait **l'inverse**. C'est sémantiquement sain **uniquement** parce qu'Axle
n'utilise jamais l'unwind LLVM (les throws sont thread-local + retour normal,
modèle de polling, `exceptions/post_call_check.rs`), donc `nounwind` est
toujours valide. Mais le défaut est à contre-sens du défaut conservateur de la
table `purity`, et la doc induit en erreur. À corriger : la sûreté de `nounwind`
repose sur l'invariant de polling, pas sur `may_throw` peuplé.

### F4 — Walker `purity` : exhaustif côté statement, over-approx sûre côté expression (S4)
`PurityWalker::visit_stmt` (`purity.rs:202-266`) est un **match exhaustif** dont
le bras fourre-tout est une liste `|` explicite se terminant par
`HirStmtKind::Error` (`:255-264`) : un nouveau `HirStmtKind` casse donc la
compilation au lieu d'être classé en silence (CONV-003/028). `visit_expr`
(`:268-288`) garde le repli `observed_side_effect = true` (`:286`) pour tout ce
que `is_pure_arith_leaf`/`is_read_only_expr` ne reconnaissent pas : un nouvel
`HirExprKind` est donc classé **impur** par défaut (sûr : jamais un faux
`memory(none)`).

### F5 — CONV-016 respecté ; pas de panic (info)
Table keyée `HashMap<FunctionId, PurityInfo>`, lue via `.get(&f.id)` avec
`f.id: FunctionId` — pas de cross-keying `HirNodeId`/`TypeId`. Aucun
`unwrap`/`panic!`/`unreachable!`/`TypeId::new(0)` en prod dans `purity.rs`,
`analysis.rs`, `declare.rs` (le seul `.unwrap_or(&f.name)` `declare.rs:58` est
un `Option::unwrap_or` infaillible, `declare.rs:70`). `pack_memory_effect` est total.

---

## Canaux de drift

| # | Canal | Mécanisme | Gravité | Atténuation |
|---|---|---|---|---|
| D1 | table `purity` ↔ prédicat `is_pure_arith_leaf` | deux notions de pureté ; couplées dans LICM (`invariance.rs:245`), disjointes dans CSE (`cse/writes.rs:124`) et DCE | S4 | les deux sur-approximent vers l'impur (`invariance.rs:305-313`) ; pas de miscompile |
| D2 | `CATALOG` natif ↔ implémentation runtime | assertion manuelle de pureté FFI keyée par symbole | S3 | SSOT partagée, aucun watchdog de cohérence runtime↔catalogue |
| D3 | défaut `nounwind` (optimiste) ↔ défaut `purity` (conservateur) | directions opposées ; puce de doc `declare.rs:281-283` fausse | S3 | sain sous l'invariant de polling (jamais d'unwind LLVM) |
| D4 | table `purity` insert-gaté `!= default` (`purity.rs:81`) | une fn impure classe au défaut → jamais insérée → clé absente | (sûr) | garde `:81` + `.get() else return` (`declare.rs:178-180`) ; `nofree.rs:142` insère par `.entry().or_default()` **sans** passer la garde — inoffensif (`memory_effect` reste `Unknown`), mais l'invariant « une fn impure n'est jamais insérée » ne tient plus |

---

## Synthèse

- **S1/S2 :** aucun. `memory_effect` est doublement conservateur (classif. vers
  `Unknown` + insert gaté), keyé `FunctionId`, packé verbatim. Pas de
  re-dérivation codegen.
- **S3 :** **F2** catalogue natif = second producteur de pureté non-couplé au
  runtime (drift → miscompile si un symbole devient impur) ; **F3** `nounwind`
  optimiste avec doc à l'envers (sain seulement via le modèle de polling).
- **S4 :** **F1** table à trois lecteurs (codegen, LICM, `field_inline`) et deux
  écrivains ; **F4** walker exhaustif côté statement, conservateur côté
  expression.

**Verdict :** contrat **respecté** pour le champ `memory_effect` (sema décide,
codegen packe, défaut sûr). Deux points de dette réels : le catalogue natif
parallèle (D2, à surveiller comme canal de miscompile) et l'asymétrie
`nounwind` optimiste + doc fausse (D3). Priorité : corriger la doc de
`apply_nounwind_if_pure` pour ancrer la sûreté sur l'invariant de polling, puis
documenter/tester la cohérence catalogue↔runtime.

**Confiance :** haute — table, passe `purity`, lecture par LICM, non-lecture par
CSE, lecteurs codegen et les deux catalogues natifs tous tracés sur le code.
