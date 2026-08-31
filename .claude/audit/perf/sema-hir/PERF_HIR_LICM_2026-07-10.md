# Perf HIR — LICM

**Lens:** perf
**Périmètre:** `hir_passes/licm/{mod.rs, invariance.rs, load_hoist.rs}`

---

## Faits établis

**L'arithmétique signée wrappe.** `axle_codegen/src/hir_codegen/ops/arith.rs:112-128`
émet `add`/`sub`/`mul` nus, sans `nsw`/`nuw`, sans garde ; seuls `Div`/`Mod`
trappent. Les hoists LICM sont donc sains, et le fait est inscrit dans
`invariance.rs`.

**Div/Mod à diviseur littéral hors `{0,-1}`** sont totaux, donc hoistables
(`contains_trapping_div_mod`, `invariance.rs:132` ; `divisor_cannot_trap`
`:150`) ; diviseurs non littéraux et flottants gardent le refus.

**Modèle mémoire du hoist de load.** `record_binding_write`
(`axle_hir/src/query/local_collect.rs:234`) ignore par conception les stores *à
travers* un binding — le bras `HirLValue::Field | Index | Deref | Error => {}`
(`:246-250`) fait que `obj.f = …`, `arr[i] = …`, `*p = …` n'entrent jamais dans
`mutated_locals` (un `AddrOf(Local)`, lui, compte comme écriture).
`body_writes_memory` (consommé `licm/mod.rs:224,271`) est la sous-approximation
qui remplace l'analyse d'alias absente : refuser tout hoist de load dès que le
corps contient un store de place, un appel, un `&x`, ou une allocation. Grossier
volontairement
— un faux positif coûte un hoist manqué, un faux négatif lit une valeur périmée.
Conséquence : `px[i] = …` ne bénéficie pas du hoist ; l'accumulateur
`sum = sum + s * f(i)` (locals seulement) oui.

---

## État par finding

| # | Finding | État |
|---|---|---|
| P3-b | Condition de boucle / `iterable` (`ForIn`) | **OUVERT** |
| — | Invariance à travers un store de pointeur | **BLOQUÉ** — aucune analyse d'alias |

Les chaînes d'invariants se règlent en une passe top-down (`pull_invariants`
retire le local hoisté de `deps.body_decls` au fil du balayage). Le `do-while`
(`licm/mod.rs:191`) et le `for` C-style (`:169` → `pull_for_loop_invariants:254`)
hoistent, par extension de `invariance::collect` aux slots `init` / `update` ;
verrouillé par `test_invariant_let_is_hoisted_before_do_while:896`,
`test_do_while_variant_operand_blocks_hoist:912` et les tests `ForLoop`
`:940-992`.

---

## Ce que la passe couvre déjà

**Sous-expressions invariantes.** Une sous-expression pure-arith hoistable
**enfouie dans** un statement top-level encore variant est extraite dans son
propre temporaire de préheader : `invariance::extract_subexprs` (`:346`, appelé
`licm/mod.rs:234` et `:284`), piloté par `operands_all_external` (`:264`). Le
minting passe par `LocalMinter::for_function` — jamais `max(f.locals) + 1`, qui
aliaserait une induction de `for-of` liée à un phi sans `HirLocal` (cf.
l'invariant de minting dans la fiche `CSE_GVN`). Réutiliser les internals de
`cse` reste exclu : `replace_keys` (`cse/mod.rs:199`), `fresh_local` (`:222`) et
`make_decl` (`:299`) sont **privés à `Cse`** et hardcodent le nom `"_cse"`.

**Appels purs non-throwing.** Un `Call` vers une fonction top-level prouvée pure
(`memory(none)`) et non-throwing rejoint le hoist de `let` entier
(`invariance::is_hoistable_call`, `:314`, consulté `:245` et `licm/mod.rs:354`),
toujours gardé par `body_writes_memory` — un appel pur ne peut pas bouger si le
corps écrit une mémoire que l'*appelant* pourrait observer par un alias que
`record_binding_write` ne voit pas.

Le prérequis qui bloquait ce dernier point est levé, mais pas comme la fiche
l'anticipait. `CallEffect` (`axle_hir/src/expr/call_effect.rs:55`) **ne porte
toujours pas** de memory-effect — seulement `tail_position`,
`preserves_caller_locals` et `site` — et la purité reste un fait **par
fonction** dans `HirProgram::purity : HashMap<FunctionId, PurityInfo>`
(`axle_hir/src/program/mod.rs:267`). Ce qui a changé est l'accès : `run` prend
désormais `&mut HirProgram` (`licm/mod.rs:91`), fait tourner
`hir_analyses::purity::run` et `may_throw::compute` lui-même, et en prend un
**snapshot** (`:98-101`) qu'il passe en `HoistFacts { purity, may_throw }`
(`:111-112`). Le snapshot ne survit pas à la passe : `run_analyses`, qui tourne
après, recalcule les stamps officiels sur le HIR final, et c'est cette
version-là que codegen lit.

---

## Ce qui reste

**`ForIn`.** La boucle `for-in` n'est pas couverte par `invariance::collect` ;
c'est le dernier patron de boucle sans hoist.

**Invariance à travers un store de pointeur.** Toujours derrière le veto
grossier `body_writes_memory`, faute d'analyse d'alias — un `px[i] = …` dans le
corps interdit tout hoist de load, y compris ceux qu'un oracle de provenance
autoriserait. Même prérequis manquant que le F3 de la fiche `CSE_GVN`.
