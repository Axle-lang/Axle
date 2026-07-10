# Perf HIR — Inline & TRE

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/inline_trivial/`, `hir_passes/self_tail_call/`,
`hir_analyses/inline_decision.rs`

---

## La thèse de la fiche a été dissoute par le code

Deux faits, aucun connu de l'audit initial :

**« Shape 4 ».** `inline_decision::decide` stampe `InlineHint::Always` sur
**tout corps non-récursif, non-arena, `body_size ≤ 16`**
(`inline_decision.rs:83-88`, seuil `INLINE_ALWAYS_STMT_THRESHOLD`).

**L'`AlwaysInliner` LLVM tourne dès -O0** (`axle_codegen/.../config.rs:103` :
le pipeline O0 est `"always-inline,mem2reg,sroa,simplifycfg"`).

Donc le getter `return self.x;` et le petit helper sont **déjà inlinés au
binaire**, à tous les niveaux. Le coût runtime que la fiche décrivait
n'existe pas. Ce qui reste des findings P1/P3 est un bénéfice *sema-amont*
hypothétique : rendre la forme inlinée visible à `licm` / `cse` / au
`peephole_cleanup`. **À mesurer avant d'investir.**

---

## État par finding

| # | Finding | État |
|---|---|---|
| P2-a | TRE bridée aux scalaires by-value | **FAIT** (`5a847650`) |
| P3-f | Drift doc « -O0 only » | **FAIT** (`560deee1`) |
| P1 | Accesseurs non triviaux | **REQUALIFIÉ P3** — gain runtime dissous |
| P2-b | Corps en expression-finale | **OUVERT, M** — viser la TRE |
| P2-c | Gate de pureté des args | **OUVERT, M** — gain sema-amont seul |
| P3-a | 3 formes `Always`, une seule substituée | **SANS OBJET** |
| P3-b | Callee méthode jamais inliné | **OUVERT, L** — impact atténué |
| P3-c | Trivial multi-statements | **OUVERT, M** — marginal |
| P3-d | Aucun comptage de sites | **PARTIEL** — shape 4 couvre `≤ 16` |
| P3-e | Récursion mutuelle | **OUVERT, L** — roadmap |

---

## P2-a — TRE sur pointeurs non-possédants (fait), avec une correction

**La recette de la fiche ne pouvait pas marcher.** Elle proposait un gate
`matches!(ty, Borrow(_) | Ptr(_) | ArenaRef(..))`. Or un paramètre de type
classe est spelled **`HeapOwned(User(..))`** — que le callee l'emprunte ou
le possède. Aucun test sur `HirType` ne sépare un nœud d'arbre emprunté d'un
nœud possédé.

Le fait vit **uniquement** dans `HirParameter.ownership`. Le gate est donc
`p.ty.is_by_value_scalar() || !p.ownership.retains_argument()` : quand le
callee ne retient pas, il n'a jamais eu à libérer le référent, et réassigner
le shadow copie exactement le pointeur que l'appel récursif aurait passé. Un
paramètre `own` garde le refus — il est responsable du référent, et écraser
son shadow le fuirait.

Verrouillé par `compile_pass/optimize/tre_borrow_param_deep.axle` :
2 000 000 de frames tail sur un paramètre de classe emprunté, qui ne sort en
`exit 0` que si la réécriture tire.

## P2-b — corps en expression-finale : le « à confirmer » est confirmé

`split_trailing_expr` (`hir_builder/stmt/block.rs:84-95`) **lifte** un
trailing expr dans `HirBlock.result` ; il ne le normalise pas en `Return`.
Donc `fn double(x) { x * 2 }` a bien `body.result = Some(_)`, et les trois
gates (`trivial_return_expr`, `single_return_expr`, TRE `is_eligible`) le
rejettent.

Le volet **inline** est déjà couvert par shape 4. Viser le volet **TRE**
(`fn fact(n, acc) { if (n<=1) { acc } else { fact(n-1, acc*n) } }`), que
LLVM ne capte pas. Un helper partagé `single_tail_value(&HirBlock)`
acceptant soit l'unique `Return(Some)` soit `result` quand `stmts` est vide.

## P3-a — sans objet

`inline_decision` reconnaît quatre formes `Always` ; `inline_trivial` n'en
substitue qu'une. Comme l'`AlwaysInliner` tourne dès -O0, l'écart HIR n'a
**aucun impact runtime**. Ne rien faire.

---

## Le mode LSP est intact

`PipelineConfig::for_lsp()` (`pipeline.rs:150`) met toujours
`inline_trivial = false` et `self_tail_call = false`. Le retirer casserait
le hover sur les identifiants inlinés.

---

## Ordre d'attaque restant

1. **P2-b, volet TRE** (M) — le seul reste à valeur structurelle non captée
   par LLVM.
2. **P2-c** (args read-only single-use) puis **P3-c** — gain sema-amont
   seulement. **Mesurer d'abord** (`--emit=llvm` + `axle bench`).
3. **P1** rétrogradé P3 : n'agir que si une mesure sema-amont est positive.
4. **P3-b / P3-d / P3-e** — roadmap, effort L, faible fréquence.
