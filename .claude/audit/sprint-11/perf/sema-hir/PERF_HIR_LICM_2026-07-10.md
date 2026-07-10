# Perf HIR — LICM

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/licm/{mod.rs, invariance.rs}`

---

## Le point de soundness de la fiche : tranché

La fiche §4 se demandait si `Add`/`Sub`/`Mul` trappent sur overflow, ce qui
rendrait les hoists **existants** unsound. **Ils wrappent.** `build_int_op`
(`axle_codegen/src/hir_codegen/ops/arith.rs:105-107`) émet des `add`/`sub`/
`mul` nus, sans `nsw`/`nuw`, sans garde runtime. Les seules gardes runtime
sont celles de `Div`/`Mod`. Le code est sain, et le fait est maintenant
inscrit dans `invariance.rs:80-88`.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P1-a | Chaînes d'invariants non réglées en une passe | **FAIT** (`c878949f`) |
| P1-b | Loads invariants non hoistés | **FAIT** (`358426cb`) |
| P1-c | Hoisting de sous-expressions | **OUVERT, L** |
| P2-a | `Div`/`Mod` à diviseur littéral rejetés en bloc | **FAIT** (`c878949f`) |
| P2-b | Appels purs non-throwing | **OUVERT** — prérequis manquant |
| P3-a | `do-while` / `for` C-style | **OUVERT, S/M** |
| P3-b | Condition de boucle | **OUVERT**, dépend de P1-c |
| P3-c | `Cast` invariant | **FAIT** — embarqué dans P1-b |
| §4 | Arithmétique trappante | **NON-PROBLÈME** (wrap) |

---

## P1-a — chaînes (fait)

`pull_invariants` retire désormais le local hoisté de `deps.body_decls` au
fil du balayage. Un `let` précède toujours ses usages, donc un seul passage
top-down capte toute la chaîne — pas de point fixe. `let a = w*h;
let b = a*s;` lève entièrement.

## P2-a — diviseur littéral (fait)

`contains_trapping_div_mod` n'interdit plus que la div/mod **trappante** :
un `IntLiteral v` avec `v ∉ {0, -1}` rend l'opération totale. `total / 8`
hoiste, `total / d` reste. Corroboré par codegen, qui court-circuite déjà
ce cas en chemin sans garde (`ops/arith.rs:212-228`). Diviseurs non
littéraux et flottants gardent le refus.

## P1-b — loads invariants (fait)

`is_read_only_expr` classait déjà `Field` / `Index` / `Deref` /
`TupleAccess` / `Cast`. Ce qui manquait était la **licence** de les
déplacer.

Le point dur : `record_binding_write` (déplacé en
`axle_hir/src/query/local_collect.rs:60-84`) ignore **par conception** les
stores *à travers* un binding — `obj.f = …`, `arr[i] = …`, `*p = …`
n'entrent jamais dans `mutated_locals`. Un hoist de load ne peut donc pas
s'y appuyer.

`body_writes_memory` est la sous-approximation qui remplace l'analyse
d'alias absente : refuser tout hoist de load dès que le corps contient un
store de place, un appel (qui peut écrire à travers n'importe quel pointeur
reçu), un `&x` (dont l'adresse peut s'échapper), ou une allocation (dont le
constructeur exécute du code arbitraire). Grossier volontairement : un faux
positif coûte un hoist manqué, un faux négatif lit une valeur périmée.

Conséquence honnête : le kernel `px[i] = …` **ne bénéficie pas** du hoist.
L'accumulateur `sum = sum + s * f(i)` (qui n'écrit que des locals) oui.

---

## P1-c — sous-expressions : la recette de la fiche est fausse

La fiche proposait de réutiliser `fresh_local` / `make_decl` /
`replace_keys` de `cse.rs`. Ces helpers sont **privés à `Cse`** et
hardcodent le nom `"_cse"`. La brique partagée est **`LocalMinter`**
(`hir_passes/mod.rs`), dont le doc dit être « the single home every
temp-minting pass goes through ».

⚠️ Un minter doit se seeder par `LocalMinter::for_function(f)` et se
committer par `commit_to(f)` — jamais par `max(f.locals) + 1`, qui
aliaserait une induction de `for-of` (voir le miscompile corrigé en
`dc4969f0`).

## P2-b — appels purs : la recette de la fiche est fausse aussi

`CallEffect` (`axle_hir/src/expr/call_effect.rs:36-54`) **ne porte pas** de
memory-effect : seulement `tail_position` et `preserves_caller_locals`. La
purité est un fait **par fonction**, rangé dans
`HirProgram::purity : HashMap<FunctionId, PurityInfo>`
(`program/mod.rs:160`), délibérément absent du nœud `Call`.

La passe LICM n'a aucun accès au `HirProgram` (`run` itère
`iter_user_functions_mut`). C'est le prérequis manquant.

---

## Ordre d'attaque restant

1. **`do-while`** (S) — le corps s'exécute au moins une fois, donc le hoist
   y est *strictement plus sûr* que dans un `while`. Un bras dans `hoist`.
2. **`for` C-style** (M) — exige d'abord d'étendre `invariance::collect` aux
   slots `init` / `update`, hors de `body.stmts`.
3. **Sous-expressions invariantes** (L) — le vrai cœur LICM manquant.
   Extracteur maison piloté par `operands_all_external`, mintant via
   `LocalMinter`.
4. **Condition de boucle / `iterable`** — adossé à (3).
5. **Appels purs** (M-L) — câbler l'accès `HirProgram::purity` + `may_throw`
   dans la passe, gardé par `body_writes_memory`.
