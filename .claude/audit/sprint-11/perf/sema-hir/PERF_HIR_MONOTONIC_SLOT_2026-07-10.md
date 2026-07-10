# Perf HIR — Monotonic / slot / uninit

**Date:** 2026-07-10 (réécrit ; l'audit du 2026-06-29 est périmé)
**Lens:** perf
**Périmètre:** `hir_passes/{monotonic_break, slot_class, uninit_alloc}/`,
`hir_analyses/loop_unroll/`

---

## État par finding

| # | Finding | État |
|---|---|---|
| L1 | `written_locals` mort dans `loop_unroll` | **DÉJÀ CORRIGÉ** avant le sprint |
| U1 | Buffers à taille dynamique gardent leur zero-fill | **FINDING FANTÔME** |
| U2 | decl et `for` doivent être adjacents | **FAIT** (`1609e0bf`) |
| U3 | Ranges inclusives refusées | **FAIT** (`1609e0bf`) |
| M1 | `ForLoop` C-style ignoré | **FAIT** (`5a58c317`) |
| M2 | Un lambda tue tous les flags | **OUVERT, M** — précision, faible fréquence |
| S1 | Pas de coalescing d'allocas | **OUVERT, L** |
| S2 | Scalaires mutés forcés `Alloca` | **NON RECOMMANDÉ** |
| S3 | Locals de lambda jamais `Direct` | **BLOQUÉ** — prérequis structurel |

---

## U1 — un finding fantôme

La fiche promettait le plus gros gain hot-path : supprimer le `memset` d'un
buffer à compte dynamique (`let buf = i32[n]`). **Ce cas n'existe pas.**

1. Sema **rejette** `T[n]` à compte non-littéral :
   `array_repeat_non_const` (E0001), `hir_builder/expr/mem/collections.rs:266-272`.
   Un `ArrayRepeat` symbolique n'apparaît jamais dans un programme valide.
2. Le tableau dynamique s'écrit `malloc<T>(n)` → `MallocArray`, que
   `decide_malloc_array` route vers `LibcMalloc` ou `HugeAlloc`
   (`alloc_routing/strategy.rs:293-294`) — **jamais `calloc`**.

Il n'y a donc aucun zero-fill à supprimer. Le « memset de 40 Mo » cité par
la fiche n'existe pas pour un compte dynamique. Une implémentation aurait
été du code mort.

*(Le vrai double-write, lui, existait pour les comptes littéraux : voir la
fiche `ARRAY_IDIOMS`, finding P3-d, corrigé en `abe82add`.)*

## L1 — déjà corrigé

Le `written_locals` mort a été supprimé de `loop_unroll/random_access.rs`
avant ce sprint. Le seul finding « gratuit » de la fiche n'existait plus.

Le raisonnement qui le motivait était en outre faux : la fiche disait
« LICM hoisterait l'index invariant ». La LICM d'Axle exige
`is_pure_arith_leaf` (ou, depuis `358426cb`, un corps qui n'écrit aucune
mémoire) — elle **ne hoiste pas** une charge `arr[v]` d'un corps qui écrit.

## M1 — `ForLoop` (fait), avec la garde qui manquait

La fiche proposait un bras nu `ForLoop(fl) => &mut fl.body`. **Pas sûr.**
Contrairement à un `for-of`, un header C-style peut réutiliser une induction
englobante (`for (i = 0; …)`), dont la valeur *après* la boucle changerait
avec le `break` anticipé.

`header_owns_its_induction` ajoute la garde : `init` doit **déclarer**
l'induction, et `update` doit écrire ce local et rien d'autre, avec un
membre droit read-only. Un header sans `init`, ou dont l'update assigne un
local étranger ou appelle une fonction, garde le refus.

Verrouillé par `compile_pass/optimize/monotonic_break_c_style_for.axle`.

## U2 / U3 — portée élargie (fait)

Le scan avant est gardé : il s'arrête sur tout statement qui référence le
buffer ou peut `return` / `throw` avant le fill. La range inclusive
`0..=N-1` couvre les mêmes N éléments que `0..N`.

Le cover multi-store reste refusé : la preuve de couverture d'index ne vaut
pas son coût.

---

## Prérequis manquants

**S1 (coalescing d'allocas).** `HirLocal` (`program/binding.rs:182-219`) ne
porte **aucun** champ de groupe. Le fix exige un `slot_group: SlotGroupId`
stampé, une analyse de liveness, et une lecture côté codegen
(`stmt/var_decl.rs`). Vrai gain « -O0 edge » (LLVM ne fait pas de
stack-coloring avant -O1), mais effort L.

**S3 (locals de lambda).** `HirLambda` (`program/function.rs:527-534`)
n'a **structurellement aucun** `locals: Vec<HirLocal>`, contrairement à
`HirFunction`. Les locals d'un corps de lambda n'ont donc **aucune entrée
`HirLocal` à annoter**, et codegen n'a aucun `slot_class` à lire pour eux.
Ce n'est pas « étendre `annotate_lambda` » : il faut d'abord doter
`HirLambda` d'une table de locals et la peupler au lowering. Gain faible ;
laisser en l'état.

**S2 (SSA en sema).** mem2reg-en-sema : dominance + insertion de phis.
Disproportionné pour des kernels dominés par le trafic tableau. Noté pour
complétude, non recommandé.

---

## Ordre d'attaque restant

1. **M2** (M) — remplacer le bit global `has_lambda` par un test « ce flag
   apparaît-il libre dans un corps de lambda ». Hint-only, sans risque.
2. **S1** (L) — le seul vrai gain restant ; à planifier avec son analyse de
   liveness.
3. ~~U1~~, ~~L1~~ — retirés.
