# Perf HIR — Monotonic / slot / uninit

**Lens:** perf
**Périmètre:** `hir_passes/{monotonic_break, slot_class, uninit_alloc}/`,
`hir_analyses/loop_unroll/`

---

## État par finding

| # | Finding | État |
|---|---|---|
| M2 | Un lambda tue tous les flags | **OUVERT, M** — précision, faible fréquence |
| S1 | Pas de coalescing d'allocas | **OUVERT, L** — prérequis structurel |
| S2 | Scalaires mutés forcés `Alloca` | **NON RECOMMANDÉ** |
| S3 | Locals de lambda jamais `Direct` | **BLOQUÉ** — prérequis structurel |
| U1 | Buffers à taille dynamique gardent leur zero-fill | **FINDING FANTÔME** |

Le `ForLoop` C-style est reconnu par `monotonic_break`, gardé par
`header_owns_its_induction` : `init` doit **déclarer** l'induction et `update`
écrire ce seul local avec un membre droit read-only (un header réutilisant une
induction englobante changerait sa valeur post-boucle sur un `break` anticipé).
`uninit_alloc` couvre les decl/`for` non adjacents et les ranges inclusives
`0..=N-1` ; le cover multi-store reste refusé (la preuve de couverture d'index
ne vaut pas son coût).

---

## M2 — précision de `monotonic_break`

Un flag capturé libre dans un corps de lambda invalide sa preuve de monotonie.
La table `lambda_captured: HashSet` + un fallback opaque remplacent le bit global
`has_lambda` : seuls les flags réellement capturés par une lambda perdent le
stamp. Reste ouvert : ne tuer que le flag apparaissant *libre* dans le corps de
lambda concerné (hint-only, sans risque, faible fréquence).

## U1 — un finding fantôme

Supprimer le `memset` d'un buffer à compte dynamique (`let buf = i32[n]`) n'a
pas de cible : ce cas n'existe pas. Sema **rejette** `T[n]` à compte
non-littéral (`array_repeat_non_const`, E0001) ; le tableau dynamique s'écrit
`malloc<T>(n)` → `MallocArray`, routé `LibcMalloc` / `HugeAlloc` — **jamais
`calloc`**. Aucun zero-fill à supprimer. (Le vrai double-write existait pour les
comptes littéraux — voir `ARRAY_IDIOMS`.)

---

## Prérequis manquants

**S1 (coalescing d'allocas).** `HirLocal` ne porte **aucun** champ de groupe. Le
fix exige un `slot_group: SlotGroupId` stampé, une analyse de liveness, et une
lecture côté codegen (`stmt/var_decl.rs`). Vrai gain « -O0 edge » (LLVM ne fait
pas de stack-coloring avant -O1), effort L.

**S3 (locals de lambda).** `HirLambda` n'a **structurellement aucun**
`locals: Vec<HirLocal>`, contrairement à `HirFunction`. Les locals d'un corps de
lambda n'ont donc aucune entrée `HirLocal` à annoter, et codegen aucun
`slot_class` à lire. Il faut d'abord doter `HirLambda` d'une table de locals et
la peupler au lowering. Gain faible.

**S2 (SSA en sema).** mem2reg-en-sema : dominance + insertion de phis.
Disproportionné pour des kernels dominés par le trafic tableau. Non recommandé.

---

## Ordre d'attaque restant

1. **M2** (M) — hint-only, sans risque.
2. **S1** (L) — le seul vrai gain restant ; à planifier avec son analyse de
   liveness.
