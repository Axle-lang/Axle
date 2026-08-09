# Perf HIR — LICM

**Lens:** perf
**Périmètre:** `hir_passes/licm/{mod.rs, invariance.rs}`

---

## Faits établis

**L'arithmétique signée wrappe.** `build_int_op` émet `add`/`sub`/`mul` nus,
sans `nsw`/`nuw`, sans garde ; seuls `Div`/`Mod` trappent. Les hoists LICM sont
donc sains, et le fait est inscrit dans `invariance.rs`.

**Div/Mod à diviseur littéral hors `{0,-1}`** sont totaux, donc hoistables
(`contains_trapping_div_mod`) ; diviseurs non littéraux et flottants gardent le
refus.

**Modèle mémoire du hoist de load.** `record_binding_write`
(`axle_hir/src/query/local_collect.rs`) ignore par conception les stores *à
travers* un binding (`obj.f = …`, `arr[i] = …`, `*p = …` n'entrent jamais dans
`mutated_locals`). `body_writes_memory` est la sous-approximation qui remplace
l'analyse d'alias absente : refuser tout hoist de load dès que le corps contient
un store de place, un appel, un `&x`, ou une allocation. Grossier volontairement
— un faux positif coûte un hoist manqué, un faux négatif lit une valeur périmée.
Conséquence : `px[i] = …` ne bénéficie pas du hoist ; l'accumulateur
`sum = sum + s * f(i)` (locals seulement) oui.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P1-c | Hoisting de sous-expressions invariantes | **OUVERT, L** — le vrai cœur LICM |
| P2-b | Appels purs non-throwing | **BLOQUÉ** — prérequis manquant |
| P3-b | Condition de boucle / `iterable` | **OUVERT**, dépend de P1-c |

Les chaînes d'invariants se règlent en une passe top-down (`pull_invariants`
retire le local hoisté de `deps.body_decls` au fil du balayage). Le `do-while` et
le `for` C-style hoistent (extension de `invariance::collect` aux slots
`init` / `update`).

---

## P1-c — sous-expressions : la brique de minting

Réutiliser les internals de `cse.rs` est exclu : `fresh_local` / `make_decl` /
`replace_keys` sont **privés à `Cse`** et hardcodent le nom `"_cse"`. La brique
partagée est **`LocalMinter`** (`hir_passes/mod.rs`), seedé par
`LocalMinter::for_function(f)` et committé par `commit_to(f)` — jamais par
`max(f.locals) + 1`, qui aliaserait une induction de `for-of` (cf. l'invariant
de minting dans la fiche `CSE_GVN`). L'extracteur maison est piloté par
`operands_all_external`.

## P2-b — appels purs : le prérequis absent

`CallEffect` **ne porte pas** de memory-effect : seulement `tail_position` et
`preserves_caller_locals`. La purité est un fait **par fonction**, rangé dans
`HirProgram::purity : HashMap<FunctionId, PurityInfo>`, délibérément absent du
nœud `Call`. La passe LICM n'a aucun accès au `HirProgram` (`run` itère
`iter_user_functions_mut`) : c'est le prérequis manquant (câbler l'accès
`HirProgram::purity` + `may_throw`, gardé par `body_writes_memory`).

---

## Ordre d'attaque restant

1. **Sous-expressions invariantes** (L) — le vrai cœur LICM manquant, extracteur
   maison mintant via `LocalMinter`.
2. **Condition de boucle / `iterable`** — adossé à (1).
3. **Appels purs** (M-L) — câbler l'accès `HirProgram::purity`.
