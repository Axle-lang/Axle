# HIR_OPTIMIZATIONS_GAPS (v2 — code-read)

> **Scope** : passes HIR-side (`crates/axle_sema/src/hir_builder/transforms/`), avant codegen LLVM. Cible « -O0 doit déjà battre C++ -O2 ».
> **Ne couvre PAS** : passes LLVM, IR-attrs codegen, runtime helpers.
> **Baseline** : 4 passes structurelles + 7 transforms idiom-style déjà landed (`const_fold`, `peephole`, `strength_reduce`, `dce`, `inline_trivial`, `escape::promote_stack_allocations`, `slot_class`, `uninit_alloc`, `monotonic_break`, `abs_idiom`, `array_idioms`). Toutes les autres slots de `TransformsToggle` sont aujourd'hui à `false`.
>
> **Version 2** : audit v1 + 16 items supplémentaires (A.25–A.28, B.16–B.18, C.11–C.12, D.9–D.10, E.6, F.5, G.13–G.15) + pseudocode étoffé pour les items partiels + patterns AVANT/APRÈS supplémentaires (8 vs 5) + tableau de dépendances analyses détaillé.

---

## 0. Résumé exécutif

### Catégories couvertes (v2)

| Cat. | Domaine                                 | # passes v1 | + v2 | Total | Statut | Gain cumulé estimé |
|------|-----------------------------------------|----:|---:|----:|--------|--------------------|
| A    | Scalar standards (DCE, CP, CSE, GVN, …) | 24  | 4  | 28  | 5 landed | 18–30 %          |
| B    | Loop transforms (LICM, fusion, …)       | 15  | 3  | 18  | 2 landed | 25–45 %          |
| C    | Ownership-aware (refcount, lifetime, …) | 10  | 2  | 12  | 1 landed | 10–25 %          |
| D    | Runtime-check elimination               | 8   | 2  | 10  | 0 landed | 10–25 %          |
| E    | Inlining étendu                         | 5   | 1  | 6   | 1 landed | 5–10 %           |
| F    | Tail-call / return                      | 4   | 1  | 5   | 0 landed | 2–5 %            |
| G    | Axle-specific (switch lowering, …)      | 12  | 3  | 15  | 1 landed | 5–15 %           |
| **Σ**| **Total**                               | **78** | **+16** | **94** | **10 / 94** | **× 1.8 – × 2.6** vs baseline -O0 |

### Estimations de gain par benchmark cible

| Bench              | Hot pattern                            | Passes critiques | Speedup attendu |
|--------------------|----------------------------------------|------------------|-----------------|
| `matmul.axle`      | nested loops, arr[i*N+j]               | B.1 LICM, A.18 SR-non-pow2, D.2 BCE, A.21 SCEV-IV | × 2.5 – × 3.5 |
| `mandelbrot.axle`  | escape kernel + monotonic flag         | déjà couvert + D.6 polling-skip étendu | +5–10 % |
| `fib.axle`         | self-recursion                         | F.3 TRE, E.1 inline étendu | × 4 – × 10 |
| `pascal.axle`      | triangulaire arr[i][j]                 | A.21 SCEV-IV, D.2 BCE, B.1 LICM | × 1.8 – × 2.2 |
| `gol.axle`         | 2D neighbour sum                       | A.8 CSE, B.4 unswitch, B.13 par-loop | × 1.4 – × 1.7 |
| `intensive.axle`   | hash strié, accumulator clamp          | B.5 fusion, A.21 SCEV-IV, A.1 DSE | -15–25 ms / 113 ms |

### Ordre d'attaque conseillé

1. **Cheap wins (≤ 2 j)** : A.1 DSE, A.2 dead-branch, A.3 unreachable, A.5 const-prop, A.13 cmp-vs-zero, A.17 ternary-collapse, A.18 SR-non-pow2, G.3 try-sans-throw, F.1 musttail.
2. **Mid (3-8 j)** : A.8 CSE intra, A.11 reassoc, B.1 LICM, B.3 hoist-len, D.1 NCE, D.2 BCE, C.4 stack-promote array, E.1 inline étendu.
3. **Heavy (~ 1 sem)** : A.9 CSE inter-bloc, A.21 SCEV-IV, B.5 fusion, B.10 tiling, C.1 refcount-elision, F.3 TRE, G.9 devirt.
4. **Très lourd (multi-sem.)** : A.10 GVN, A.7 SCCP, B.13 auto-vectorize.
5. **Bloqué sur features lang** : E.3 polymorph monomorph, B.13 parallel-loop annot, C.6 move-vs-copy.

### Top-10 nouveaux items v2 par impact

1. **B.15** Reduction recognition — débloque vectorisation via A-29 LLVM. +3-5%.
2. **C.1** Refcount inc/dec elision — quand on a fix BUGS G-02. +2-4%.
3. **D.2** Bounds-check elim — débloque LLVM auto-vec. +2-5%.
4. **D.1** Null-check elim — sur paramètres nonnull. +1-3%.
5. **F.3** Self-tail-recursion → loop — fib +10×. Mais ciblé.
6. **A.8** CSE intra-bloc — universel. +3-6%.
7. **B.1** LICM scalaire — boucles avec invariants. +5-10%.
8. **G.9** Devirtualization — OOP. +3-8%.
9. **A.21** SCEV-IV — débloque BCE+LICM combinés. +3-6%.
10. **B.5** Loop fusion — kernels strié. -10-20% iter count.

---

## 1. Tableau de synthèse complet

> Légende statut : 🟢 landed, 🟡 landed mais incomplet, 🔴 non commencée.

### 1.1 Catégorie A — Scalar standards

| ID    | Pass                                  | Phase   | Toggle proposé           | Statut | Dépend. analyses | -O lvl | Gain     |
|-------|---------------------------------------|---------|--------------------------|--------|------------------|--------|----------|
| A.1   | Dead-store elimination                | C post  | `dse`                    | 🔴     | local r/w map    | 0+     | 1–3 %    |
| A.2   | Dead-branch elimination               | A pre   | `const_fold` extend      | 🟡     | const_fold       | 0+     | 0.5–2 %  |
| A.3   | Unreachable-code elim post return     | C post  | `dce` extend             | 🟡     | termination      | 0+     | 0.5–1 %  |
| A.4   | Pure-call DCE                         | C post  | `dce` extend             | 🟡     | purity           | 0+     | 0.5–2 %  |
| A.5   | Const-prop inter-statements           | A pre   | `const_propagate`        | 🔴     | —                | 0+     | 2–5 %    |
| A.6   | Copy propagation (non-const)          | A pre   | `copy_propagate`         | 🔴     | mutability       | 0+     | 1–3 %    |
| A.7   | SCCP (sparse cond const-prop)         | A pre   | `sccp`                   | 🔴     | mini-CFG         | 1+     | 1–3 %    |
| A.8   | CSE intra-bloc (hash-cons)            | C post  | `cse`                    | 🔴     | purity           | 0+     | 3–6 %    |
| A.9   | CSE inter-bloc / dominator-based      | C post  | `cse_global`             | 🔴     | dom-tree-lite    | 1+     | 2–5 %    |
| A.10  | GVN (sémantique : commutativité)      | C post  | `gvn`                    | 🔴     | dom-tree-lite    | 2+     | 2–5 %    |
| A.11  | Reassociation                         | A pre   | `reassoc`                | 🔴     | —                | 1+     | 1–3 %    |
| A.12  | Peephole — div/mod par ±1             | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.3 %    |
| A.13  | Peephole — cmp-against-zero norm.     | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.5–1 %  |
| A.14  | Peephole — cast chain collapse        | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.5–1 %  |
| A.15  | Peephole — De Morgan                  | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.5 %    |
| A.16  | Peephole — if-chain dedup             | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.3 %    |
| A.17  | Peephole — Ternary(c, x, x) → x       | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.2 %    |
| A.18  | Strength-reduce non-pow2 mul→shl+add  | A pre   | `strength_reduce` extend | 🟡     | —                | 0+     | 0.5–1 %  |
| A.19  | Div par const → magic multiply        | A pre   | `strength_reduce` extend | 🔴     | —                | 1+     | 1–2 %    |
| A.20  | Mod par 2^N signed correctif signe    | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.3 %    |
| A.21  | SCEV-IV (induction variables)         | B post  | `scev_iv`                | 🔴     | loop_shape       | 1+     | 3–6 %    |
| A.22  | Mod-positif-prouvé → no abs           | A pre   | `peephole` extend        | 🔴     | range            | 0+     | 0.5 %    |
| A.23  | switch lowering depuis cmp-chain      | A pre   | `peephole` extend        | 🔴     | —                | 0+     | 0.5–1 %  |
| A.24  | Algebraic identities étendues         | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.5 %    |
| A.25 🆕 | Saturation arithmetic detection     | A pre   | `peephole` extend        | 🔴     | range            | 1+     | 0.5–1 %  |
| A.26 🆕 | Bit-tricks recognition (popcount...) | A pre   | `peephole` extend       | 🔴     | —                | 1+     | 0.3–0.5% |
| A.27 🆕 | Min/max idiom recognition           | A pre   | `peephole` extend        | 🔴     | —                | 0+     | 0.3 %    |
| A.28 🆕 | Constant identities advanced        | A pre   | `peephole` extend        | 🟡     | —                | 0+     | 0.3 %    |

### 1.2 Catégorie B — Loop transforms

| ID    | Pass                                  | Phase | Toggle proposé           | Statut | Dépend. | -O lvl | Gain |
|-------|---------------------------------------|-------|--------------------------|--------|---------|--------|------|
| B.1   | LICM scalaire                         | B post | `licm`                  | 🔴     | purity, loop_shape | 1+ | 5–10 % |
| B.2   | LICM allocation hoisting              | B post | `licm` extend           | 🔴     | escape, purity     | 1+ | 2–5 %  |
| B.3   | LICM `arr.len()` hoist                | B post | `licm` extend           | 🔴     | purity             | 1+ | 1–3 %  |
| B.4   | Loop unswitching                      | B post | `loop_unswitch`         | 🔴     | loop_shape, purity | 2+ | 2–8 %  |
| B.5   | Loop fusion                           | B post | `loop_fusion`           | 🔴     | shape, deps        | 2+ | 5–15 % |
| B.6   | Loop fission (distribution)           | B post | `loop_fission`          | 🔴     | shape, deps        | 2+ | 1–5 %  |
| B.7   | Loop interchange                      | B post | `loop_interchange`      | 🔴     | shape, deps        | 3+ | 2–10 % |
| B.8   | Loop peeling                          | B post | `loop_peel`             | 🔴     | shape              | 1+ | 0.5–2 %|
| B.9   | Loop unrolling guidé HIR              | B post | `loop_unroll`           | 🔴     | shape              | 2+ | 1–3 %  |
| B.10  | Loop tiling                           | B post | `loop_tile`             | 🔴     | shape, deps        | 3+ | 5–25 % |
| B.11  | Range → C-style counter               | A pre  | `range_idiom`           | 🟡     | —                  | 0+ | 0.5 %  |
| B.12  | Strided-access → prefetch hint        | B post | `prefetch_hint`         | 🔴     | shape, stride      | 3+ | 1–3 %  |
| B.13  | Parallel-loop detection               | B post | `parallel_detect`       | 🔴     | escape, mutation   | 3+ | 5–25 % |
| B.14  | Monotonic-break étendu                | A pre  | `monotonic_break` extend| 🟡     | range              | 0+ | 0.5–1 %|
| B.15  | Reduction recognition (sum/max/min)   | B post | `reductions`            | 🔴     | shape              | 2+ | 3–8 %  |
| B.16 🆕 | Loop strip-mining                   | B post | `strip_mine`            | 🔴     | shape              | 3+ | 2–10 %  |
| B.17 🆕 | Loop coalescing (nested → flat)     | B post | `coalesce`              | 🔴     | shape, deps        | 2+ | 1–5 %   |
| B.18 🆕 | Vectorization hint stamping         | B post | `vec_hint`              | 🔴     | shape, parallel    | 3+ | 2–10 %  |

### 1.3 Catégorie C — Ownership-aware

| ID    | Pass                                  | Phase | Toggle               | Statut | Dépend. | -O lvl | Gain |
|-------|---------------------------------------|-------|----------------------|--------|---------|--------|------|
| C.1   | Refcount inc/dec elision (local)      | A pre  | `refcount_elide`    | 🔴     | escape, drop_insert | 0+ | 2–5 % |
| C.2   | Refcount sinking (dec at last-use)    | A pre  | `refcount_sink`     | 🔴     | last_use            | 1+ | 1–3 % |
| C.3   | Arena promote étendu                  | A pre  | `escape` extend     | 🟢 partiel | escape          | 0+ | 1–3 % |
| C.4   | Stack-promote `ArrayRepeat ≤ 4 KB`    | A pre  | `escape` extend     | 🔴     | escape, size        | 0+ | 1–3 % |
| C.5   | Lifetime sinking (alloc near use)     | A pre  | `lifetime_sink`     | 🔴     | last_use            | 1+ | 0.5–1 %|
| C.6   | Move-vs-copy (last-use → move)        | A pre  | `move_propagate`    | 🔴     | last_use, ownership | 1+ | 1–3 %  |
| C.7   | Drop sinking (free early)             | A pre  | `drop_sink`         | 🔴     | last_use            | 1+ | 0.5–2 %|
| C.8   | Dead-after-consume                    | A pre  | `dac`               | 🔴     | ownership           | 0+ | 0.5–1 %|
| C.9   | `noalias` propagation                 | B post | `noalias_prop`      | 🔴     | escape, mutation    | 2+ | 1–3 % |
| C.10  | NRVO (Named Return Value Opt)         | A pre  | `nrvo`              | 🔴     | escape              | 1+ | 1–2 % |
| C.11 🆕 | Lifetime widening (NRVO inverse)    | A pre | `lifetime_widen`    | 🔴     | last_use            | 1+ | 0.5–1 %|
| C.12 🆕 | Refcount nested type elision        | A pre | `refcount_nest`     | 🔴     | type_layout         | 2+ | 0.5–2 %|

### 1.4 Catégorie D — Runtime-check elimination

| ID    | Pass                                  | Phase | Toggle             | Statut | Dépend. | -O lvl | Gain |
|-------|---------------------------------------|-------|--------------------|--------|---------|--------|------|
| D.1   | Null-check elimination                | C post | `nce`             | 🔴     | nullability     | 1+ | 1–3 %  |
| D.2   | Bounds-check elimination              | C post | `bce`             | 🔴     | bounds, len     | 1+ | 2–5 %  |
| D.3   | Overflow-check elimination            | C post | `oce`             | 🔴     | range           | 1+ | 0.5–2 %|
| D.4   | Cast-check elim (downcast post `is T`)| C post | `cce`             | 🔴     | type_test_state | 1+ | 0.5–1 %|
| D.5   | Type-test elim (`is T` deux fois)     | C post | `type_test_elim`  | 🔴     | type_test_state | 1+ | 0.5–1 %|
| D.6   | Polling skip after non-throwing call  | C post | `polling_skip`    | 🟡 partiel | may_throw    | 0+ | 1–3 %  |
| D.7   | Lock elision (synch on unique lock)   | C post | `lock_elide`      | 🔴     | escape, alias   | 2+ | 1–5 %  |
| D.8   | Refcount-zero proof                   | C post | `rc_zero_proof`   | 🔴     | escape          | 2+ | 0.5–2 %|
| D.9 🆕 | Initialization redundancy elim       | C post | `init_elide`      | 🔴     | uninit          | 1+ | 0.5–1 %|
| D.10 🆕 | Sign-extend redundancy elim         | C post | `sext_elide`      | 🔴     | range           | 1+ | 0.5–1 %|

### 1.5 Catégorie E — Inlining

| ID  | Pass                                | Phase | Toggle              | Statut | Dépend. | -O lvl | Gain |
|-----|-------------------------------------|-------|---------------------|--------|---------|--------|------|
| E.1 | inline_trivial étendu (2-3 stmts)   | A pre | `inline_trivial` extend | 🟡 | size, purity    | 0+ | 1–3 % |
| E.2 | Call-site specialisation (const args)| A pre | `specialise_const` | 🔴     | —               | 1+ | 1–3 % |
| E.3 | Polymorph monomorphisé inlining     | A pre | `mono_inline`      | 🔴     | mono, devirt    | 2+ | 2–8 % |
| E.4 | Partial inlining (cold-tail extract)| A pre | `partial_inline`   | 🔴     | cold_paths      | 2+ | 0.5–2 %|
| E.5 | Outlining (cold body → helper)      | A pre | `outline`          | 🔴     | cold_paths      | 2+ | 0.3–1 %|
| E.6 🆕 | Inlining heuristic per-call-site | A pre | `inline_heuristic` | 🔴     | call_freq       | 1+ | 1–2 %  |

### 1.6 Catégorie F — Tail-call / return

| ID  | Pass                              | Phase | Toggle           | Statut | Dépend. | -O lvl | Gain |
|-----|-----------------------------------|-------|------------------|--------|---------|--------|------|
| F.1 | Tail-call `musttail` emission     | C post | `musttail`      | 🔴     | analysed | 0+    | 0.5 % |
| F.2 | sret (return-via-out-param)       | A pre  | `sret`          | 🔴     | size    | 1+    | 0.5–1 %|
| F.3 | Self-tail-recursion → loop        | A pre  | `tre`           | 🔴     | tail    | 1+    | × 4-10 fib |
| F.4 | Mutual TCE via trampoline         | A pre  | `mutual_tce`    | 🔴     | call_graph | 3+ | 0.5 %  |
| F.5 🆕 | Tail-position rewrite          | A pre  | `tail_rewrite`  | 🔴     | tail    | 1+    | 0.3–1 %|

### 1.7 Catégorie G — Axle-specific

| ID   | Pass                                | Phase | Toggle              | Statut | Dépend. | -O lvl | Gain |
|------|-------------------------------------|-------|---------------------|--------|---------|--------|------|
| G.1  | if-else-chain → switch sur enum tag | A pre | `enum_switch`      | 🔴     | type    | 0+    | 0.5–1 %|
| G.2  | Pattern-match catchall-dead detect  | A pre | `pat_dead`         | 🔴     | exh.    | 0+    | 0.3 % |
| G.3  | try-catch sans throw → drop try     | A pre | `try_drop`         | 🔴     | may_throw | 0+  | 0.5 % |
| G.4  | throw d'une const → catch compile   | A pre | `throw_const`      | 🔴     | type    | 1+    | 0.3 % |
| G.5  | Generic monomorph dedup             | A pre | `mono_dedup`       | 🔴     | mono    | 2+    | 1–2 % (bin)|
| G.6  | Builtin `print(a, b)` → 2 inline    | A pre | `print_split`      | 🔴     | —       | 0+    | 0.3 % |
| G.7  | String interning                    | A pre | `string_intern`    | 🟡     | —       | 0+    | 0.5–1 % (bin)|
| G.8  | Dead exception types                | A pre | `exc_dead`         | 🔴     | exc graph | 1+  | 0.3 % |
| G.9  | Devirtualization                    | A pre | `devirt`           | 🔴     | type, call | 2+ | 2–8 % |
| G.10 | Slot-class étendu (mut+single-write)| A pre | `slot_class` ext   | 🟡     | mutation | 0+   | 0.3 % |
| G.11 | Defer hoisting / reordering         | A pre | `defer_hoist`      | 🔴     | side_eff | 1+   | 0.3 % |
| G.12 | string_concat batching              | A pre | `concat_batch`     | 🔴     | —       | 0+    | 0.5–1 %|
| G.13 🆕 | Match exhaustiveness elim        | C post | `exh_elide`       | 🔴     | exh     | 1+    | 0.3 % |
| G.14 🆕 | RTTI dispatch table compaction   | A pre | `rtti_compact`    | 🔴     | type    | 1+    | 0.5–1 % (bin)|
| G.15 🆕 | Static dispatch sur monomorph    | A pre | `mono_dispatch`   | 🔴     | type    | 1+    | 1–3 % |

---

## 2. Catégorie A — Passes scalaires (détail)

### A.1 — Dead-store elimination (intra-bloc puis inter-bloc conservative)

**Statut** : 🔴 non commencée. `dce.rs` actuel ne supprime que les `VariableDecl` jamais lus ; il ne voit pas un `Assign(Local(x), …)` immédiatement écrasé par un autre `Assign(Local(x), …)` sans intercalage de read.

**Site** : `transforms/dse.rs` (NEW). **Toggle** : `dse: bool` (Phase C, après `strength_reduce`/`dce`).

**Algorithme** :
```
pour chaque bloc B :
  last_assign : LocalId → index dernier store sans-read
  read_since  : LocalId → bool
  pour chaque stmt i :
    reads = stmt_local_reads(s)
    pour L in reads : read_since[L] = true
    si lvs == Some(L) :
      si L in last_assign AND NOT read_since[L] :
        marquer stmts[last_assign[L]] dead
        (sauf si side-effect : Call/Index → remplacer par Expression(value))
      last_assign[L] = i ; read_since[L] = false
    si s ouvre du control-flow (If, While) :
      forget tout
  supprimer stmts marqués dead
```

**Pattern AVANT** :
```
Expression(Assign(Local h, Call(hashStep, [h, idx])))   ← écrasé sans read
Expression(Assign(Local h, Add(Local h, Mul(h, IntLit 1234567))))
```

**Pattern APRÈS** :
```
Expression(Call(hashStep, [h_prev, idx]))   ← preserve side-effect
Expression(Assign(Local h, Add(Call(hashStep, [h_prev, idx]), Mul(Call(...), IntLit 1234567))))
# double-call après-coup → CSE (A.8) refactore
```

**Risques** :
- Un Assign(Local(x), value) où value contient Call/Index doit conserver l'éval de value (side-effect).
- Cross-block en v1 NON (un store mort dans une branche peut être lu dans sœur).
- Invariant #2 (errors source-order) inchangé : silencieuse.

**Tests** :
- `assign x = f(); assign x = g();` → garde Expression(f()), garde Assign(x, g()).
- `assign x = 1; if cond { read x }; assign x = 2;` → ne supprime PAS le 1er.

**Gain** : *intensive.axle* Pass C — -3 ms / 113 ms baseline.

---

### A.2 — Dead-branch elimination

**Statut** : 🟡 partiellement subsumé par `const_fold` mais celui-ci n'élimine pas `if BoolLiteral(true) { A } else { B }` du HIR.

**Site** : étendre `const_fold.rs`. **Toggle** : `const_fold`.

**Algorithme** :
```
après fixed-point const_fold :
  pour chaque HirStmt If :
    si cond == BoolLit(true)  : remplacer par Block(then_block)
    si cond == BoolLit(false) :
      si else_block présent : remplacer par Block(else_block)
      sinon : remplacer par bloc vide
  idem Ternary, HirExprKind::If :
    Ternary(BoolLit(true), x, _) → x
    Ternary(BoolLit(false), _, y) → y
```

**Pattern AVANT** : `If(BoolLit(true), [Stmt1, Stmt2], Some([Stmt3]))`
**Pattern APRÈS** : `Block([Stmt1, Stmt2])`

**Risques** :
- `Defer` dans une branche morte est silencieusement perdu — gate sur absence de Defer.
- Span : Block synthétique hérite du span du If.

---

### A.3 — Unreachable-code elimination

**Statut** : 🟡 `dce.rs` retire les top-level statements mais pas après termination intra-block.

**Site** : étendre `dce.rs`. **Toggle** : `dce`.

**Algorithme** :
```
pour chaque HirBlock B :
  trouver premier stmt qui termine (Return, Throw, Break, Continue) à l'index k
  si k < B.stmts.len() - 1 :
    drop B.stmts[k+1..]
```

**Risque** : `B.result` (tail expression) post-Return : silencieusement dead → safe à drop.

---

### A.4 — Pure-call DCE

**Statut** : 🟡 `dce.rs` ne supprime que `VariableDecl` (init) dont le RHS est pur ; ne supprime pas un `Expression(Call(pure_fn, args))` orphan.

**Site** : étendre `dce.rs`. **Dépend** : `HirProgram.purity`.

**Algorithme** :
```
pour chaque stmt Expression(e) :
  si e est Call(target, args) AND purity[target] == Pure :
    drop stmt
```

**Risque** : si la fn devient impure plus tard (mutation flag), il faut re-run DCE.

---

### A.5 — Const propagation inter-statements

**Statut** : 🔴 non commencée. `const_fold` ne propage QUE local-to-expr, pas across `let x = 5; let y = x + 3;`.

**Site** : `transforms/const_propagate.rs` (NEW). **Toggle** : `const_propagate`. **Phase** : A pre, AVANT const_fold.

**Algorithme** :
```
walker SSA-like sur les blocks :
  constants : LocalId → IntLit | BoolLit | StringLit | UnitLit
  pour chaque stmt VariableDecl(v) :
    si v.init est Constant ou résolu via constants :
      constants[v.local.0] = const_value
  pour chaque expr Local(id) :
    si id dans constants :
      remplacer par const_value
  reset constants au fin de chaque block (no cross-block in v1)
```

**Pattern AVANT** : `let x = 5; let y = x * 3;`
**Pattern APRÈS** : `let x = 5; let y = 15;` (puis const_fold collapse, puis DCE supprime x).

---

### A.6 — Copy propagation (non-const)

**Statut** : 🔴.

**Site** : `transforms/copy_propagate.rs` (NEW). **Toggle** : `copy_propagate`. **Dépend** : `mutability` (à ajouter — un local jamais réécrit après init).

**Algorithme** :
```
walker :
  copies : LocalId → LocalId  // x ← y mapping
  pour chaque VariableDecl(v, init = Local(src)) :
    si src n'est pas réécrit après ce point dans le scope :
      copies[v.local.0] = src.0
  pour chaque expr Local(id) :
    si id dans copies :
      remplacer par Local(copies[id])
```

**Pattern AVANT** : `let y = x; use(y); use(y);`
**Pattern APRÈS** : `use(x); use(x);`

---

### A.7 — SCCP (Sparse Conditional Constant Propagation)

**Statut** : 🔴 — plus puissant que A.5 + A.2. Nécessite un mini-CFG.

**Site** : `transforms/sccp.rs` (NEW). **Dépend** : CFG-lite.

**Algorithme** : Wegman-Zadeck classique. Top-down lattice (`Top → ConstantValue → Bot`). Worklist.

**Gain** : 1-3 % sur code généré par macro/monomorph.

---

### A.8 — CSE intra-bloc (hash-cons)

**Statut** : 🔴.

**Site** : `transforms/cse.rs` (NEW). **Dépend** : `purity`.

**Algorithme** :
```
pour chaque block B :
  expr_table : HashMap<ExprKey, LocalId>
  walker sur stmts :
    pour chaque sub-expr e qui est :
      pure (purity check : pas Call non-pure, pas Assign, pas Load mutable)
      AND non-trivial (pas Local, pas Literal)
    :
      key = hash structurel de e
      si key dans expr_table :
        replace e by Local(expr_table[key])
      sinon :
        introduce let _tmp = e, store_id in expr_table
  reset au fin de block
```

**Pattern AVANT** : `arr[i*N+j]; arr[i*N+j];`
**Pattern APRÈS** : `let _t = i*N+j; arr[_t]; arr[_t];`

---

### A.9 — CSE inter-bloc (dominator-tree-lite)

**Statut** : 🔴. Extension de A.8 cross-block.

**Site** : `transforms/cse_global.rs` (NEW). **Dépend** : dom-tree-lite (à construire).

**Algorithme** : CSE classique avec dominator tree. Une expression CSE'd dans un dominateur est réutilisable dans les dominés.

---

### A.10 — GVN (Global Value Numbering)

**Statut** : 🔴 — multi-semaine.

**Site** : `transforms/gvn.rs` (NEW). **Dépend** : dom-tree, value numbering, alias.

**Algorithme** : value numbering avec congruence (commutativité, associativité, distributivité).

**Gain** : 2-5 %, mais complexité élevée.

---

### A.11 — Reassociation

**Statut** : 🔴.

**Site** : `transforms/reassoc.rs` (NEW). **Toggle** : `reassoc`.

**Algorithme** :
```
pour chaque chaîne binop associative (+, *, ^, &, |) :
  collecter les opérandes en flat list
  séparer constants vs non-constants
  fold les constants : c1 op c2 op c3 → const
  réordonner : (non-const op non-const) op const  ← const en queue, aide const_prop downstream
```

**Pattern AVANT** : `(a + 5) + b + 3`
**Pattern APRÈS** : `a + b + 8`

---

### A.12 — Peephole — div/mod par ±1 (et = 0 pour fix BUGS A-13)

**Statut** : 🟡 `peephole.rs` couvre div par 2^N. Étendre :
```
x / 1   → x
x / -1  → -x  (avec overflow guard pour i64::MIN)
x % 1   → 0
x % -1  → 0
x / 0   → compile error (cf BUGS A-13)   ← NOUVEAU
```

---

### A.13 — Peephole — cmp-against-zero normalisation

```
x == 0 → !x  (si x est bool)
x != 0 → x   (si x est bool)
x >= 0 → ... ne pas normaliser (sema-dep)
```

---

### A.14 — Peephole — cast chain collapse

```
Cast(Cast(x, T1), T2) :
  si T1 et T2 sont int et T2.width ≥ T1.width et même signedness :
    Cast(x, T2)
  si T1.width == T2.width et même signedness :
    x  (no-op cast)
```

---

### A.15 — Peephole — De Morgan / logic normalisation

```
!(a && b) → !a || !b
!(a || b) → !a && !b
!!x       → x
```

---

### A.16 — Peephole — if-chain dedup

```
if a { X } else if a { Y } else { Z }
  → if a { X } else { Z }  (Y unreachable)
```

---

### A.17 — Peephole — Ternary(c, x, x) → x

Trivial.

---

### A.18 — Strength-reduce non-pow2 : `mul → shl + add`

**Statut** : 🟡 `strength_reduce.rs` couvre pow2. Étendre :
```
x * 3   → (x << 1) + x
x * 5   → (x << 2) + x
x * 6   → (x << 1) + (x << 2)
x * 10  → (x << 3) + (x << 1)
```
Limite : si > 3 shifts/adds, garder le mul (LLVM fait mieux que le double avec son magic-multiply).

---

### A.19 — Div par const → magic multiply (Granlund)

**Statut** : 🔴.

**Algo** : Granlund-Montgomery — pour chaque divisor const c, pre-compute magic `m` et shift `s`. Remplace `x / c` par `(x * m) >> s` avec corrections de signe.

**Implem** : LUT pré-calculée pour divisors petits (1..256), runtime pour les autres.

---

### A.20 — Mod par 2^N signed avec correctif signe

**Statut** : 🟡 partiel.

```
x % 8 où x signed :
  Aujourd'hui : div + mul + sub
  Mieux : (x + (x >> 31 & 7)) & 7 — pour x négatif
```

---

### A.21 — SCEV-IV (Scalar Evolution sur induction variables)

**Statut** : 🔴 — débloque BCE + LICM.

**Site** : `transforms/scev_iv.rs` (NEW). **Dépend** : `loop_shape`.

**Algorithme** :
```
pour chaque for-loop, identifier l'induction var i :
  étendre vers les "secondaries" : j = i*N+k où k constant
  stamper sur les expressions : SCEV(i*N+k) = { base=k, step=N, parent=i }
```

**Gain** : énorme — débloque D.2 BCE (bounds-check i*N+k < arr.len()).

---

### A.22 — Mod-positif-prouvé → no abs

**Statut** : 🔴. **Dépend** : `range`.

```
abs(x % 8) où x ≥ 0 prouvé → x % 8  (déjà positif)
```

---

### A.23 — switch lowering depuis cmp-chain

```
if (x == 1) {...} else if (x == 2) {...} else if (x == 3) {...}
  → Switch(x, [1 → ..., 2 → ..., 3 → ...])
```
Permet à codegen d'émettre `switch` au lieu d'une chaîne de `icmp + br`.

---

### A.24 — Algebraic identities étendues

```
x + 0 → x        x - 0 → x        x * 1 → x
x * 0 → 0        x / x → 1 (si x != 0 prouvé)
x - x → 0        x & x → x        x | x → x
x ^ x → 0        x << 0 → x       x >> 0 → x
x & 0 → 0        x | -1 → -1
```

---

### A.25 (v2-new) — Saturation arithmetic detection

**Algo** :
```
detect pattern : if (x + y > MAX) MAX else x + y
                                              → @llvm.sadd.sat (codegen lowers to intrinsic)
                                              → 3-5x faster sur AVX
```
Pattern complexe — recogniser `min(MAX, max(MIN, x op y))`.

---

### A.26 (v2-new) — Bit-tricks recognition (popcount, ctlz, cttz)

```
detect : while (x) { count++; x &= x-1; }   → popcount(x)
detect : 31 - count_leading_zeros (...)     → ctlz
```
Permet à codegen d'émettre `@llvm.ctpop` / `@llvm.ctlz` / `@llvm.cttz`.

---

### A.27 (v2-new) — Min/max idiom recognition

```
detect : (a < b) ? a : b   → builtin::min(a, b)
detect : (a > b) ? a : b   → builtin::max(a, b)
```
Permet codegen d'émettre `@llvm.smin` / `@llvm.umax`.

---

### A.28 (v2-new) — Constant identities advanced

```
x ^ x → 0
x | ~x → -1
(x & y) | (x & z) → x & (y | z)   ← distributivité
```

---

## 3. Catégorie B — Loop transforms (détail)

### B.1 — LICM scalaire (loop-invariant code motion)

**Statut** : 🔴 — pass critique.

**Site** : `transforms/licm.rs` (NEW). **Dépend** : `purity`, `loop_shape`, mutation.

**Algorithme** :
```
pour chaque ForLoop body B :
  identifier invariants : expr e dans B telle que :
    - tous ses operands sont définis HORS B
    - e est pure (purity check)
    - pas de side-effect cross-iter
  hoist invariants vers le pré-header (juste avant ForLoop)
```

**Pattern AVANT** :
```
for i in 0..N {
    let x = a + b;       ← invariant
    arr[i] = x * i;
}
```

**Pattern APRÈS** :
```
let x = a + b;
for i in 0..N {
    arr[i] = x * i;
}
```

**Gain** : énorme sur loops avec invariants — *intensive.axle* a plusieurs cas.

---

### B.2 — LICM allocation hoisting

Extension de B.1 pour `new T()` invariants. Subtil : on doit garantir que l'alloc HeapOwned hoist est freed APRÈS le loop (pas pendant).

---

### B.3 — LICM `arr.len()` hoist

```
for i in 0..arr.len() { ... arr.len() ... arr[i] ... }
```
`arr.len()` est invariant (un array Axle a une len immutable). Hoist trivial.

---

### B.4 — Loop unswitching

```
for i in 0..N {
    if cond { A } else { B }   ← cond invariant
}
   ↓
if cond {
    for i in 0..N { A }
} else {
    for i in 0..N { B }
}
```
**Risque** : doubling du code → gate sur loop size.

---

### B.5 — Loop fusion

```
for i in 0..N { A(i) }
for i in 0..N { B(i) }   ← même range
   ↓
for i in 0..N { A(i); B(i); }
```
**Dépend** : analyse de dépendances (B(i) ne lit pas A(j) pour j > i).

---

### B.6 — Loop fission (distribution)

Inverse de fusion. Quand un loop a deux corps indépendants qu'on veut vectoriser séparément.

---

### B.7 — Loop interchange

```
for i { for j { a[i][j] } }
   ↓ (si pattern access mauvais cache)
for j { for i { a[i][j] } }
```

---

### B.8 — Loop peeling

Extraire les premières / dernières iterations spéciales.

---

### B.9 — Loop unrolling guidé HIR

Sema décide quels loops unroll, codegen pose `!llvm.loop.unroll.count`.

---

### B.10 — Loop tiling

Pour kernels matriciels — tile size matching cache.

---

### B.11 — Range → C-style counter

**Statut** : 🟡 — `range_idiom` partiellement landed.

---

### B.12 — Strided-access → prefetch hint

`for i in 0..N step S` → émettre `@llvm.prefetch`.

---

### B.13 — Parallel-loop detection

Détecter si toutes les itérations sont indépendantes → annoter `loop_shape[id].parallel = true`. Débloque LLVM `loop.parallel_accesses`.

---

### B.14 — Monotonic-break étendu

**Statut** : 🟡 — `monotonic_break` landed. Étendre aux patterns plus complexes.

---

### B.15 — Reduction recognition (sum/max/min)

```
for i in 0..N { sum += arr[i] }   → marquer `loop_shape[id].reduction = Sum(sum, arr)`
```
Débloque vectorization via LLVM A-29.

---

### B.16 (v2-new) — Loop strip-mining

```
for i in 0..N { body(i) }
   ↓
for ii in 0..N step 8 {
    for i in ii..min(ii+8, N) { body(i) }
}
```
Préparation à vectorisation manuelle ou tile.

---

### B.17 (v2-new) — Loop coalescing (nested → flat)

```
for i in 0..M { for j in 0..N { body(i,j) } }
   ↓
for k in 0..M*N { let i = k/N; let j = k%N; body(i,j) }
```
Réduit overhead loop, expose plus de parallélisme.

---

### B.18 (v2-new) — Vectorization hint stamping

Sema détecte les loops "candidate vectorize" et stampe `loop_shape[id].vectorize_hint = true`. Codegen ajoute `!llvm.loop.vectorize.enable`.

---


## 4. Catégorie C — Ownership-aware (détail)

### C.1 — Refcount inc/dec elision (local)

**Statut** : 🔴 — *gated par BUGS G-02 fix* (drop insertion sema-side doit exister).

**Site** : `transforms/refcount_elision.rs` (NEW). **Toggle** : `refcount_elide`.

**Algorithme** :
```
pour chaque binding shared<T> local L :
  scanner les uses et la déclaration :
  si L n'escape pas la fonction (cf. escape analysis) :
    AND L n'est pas pris par un alias (Borrow / &L)
    AND L n'est pas écrasé entre inc et dec :
      drop la paire (RefcountInc + RefcountDec) — pure no-op
```

**Pattern AVANT** :
```
let p: shared<C> = shared C();    // alloc + inc → count=1
use(p);                            // pure use
                                   // scope exit → dec inserted (post G-03 fix) → count=0 → free
```

**Pattern APRÈS** :
```
let p: shared<C> = shared C();    // alloc count=1 (mais elision permet de la convert to HeapOwned)
use(p);
                                   // libération via HeapOwned drop, pas via refcount
```

Plus précisément : si L est local et non-shared cross-thread, on peut promote le `shared<C>` en `HeapOwned<C>`. C'est en fait une promotion type-level, complexe à émettre. Variante simple : élider juste les inc/dec sans changer le type.

**Gain** : 2-5 % sur code shared-heavy.

---

### C.2 — Refcount sinking (dec at last-use)

**Statut** : 🔴.

**Algo** :
```
pour chaque RefcountInc(L) inséré par drop_insertion :
  identifier le last_use(L) dans le scope
  insérer le RefcountDec(L) JUSTE APRÈS last_use, pas au scope-end
```
Bénéfice : libère plus tôt → pression mémoire moindre.

---

### C.3 — Arena promote étendu

**Statut** : 🟢 partiellement landed. Étendre :
```
HeapOwned<T> qui escape SCOPE mais pas FONCTION → ArenaAlloc
  (déjà fait dans transforms/escape/arena.rs)

NEW : ArrayInit<T> de taille fixe ≤ 4 KB qui escape SCOPE → ArenaAlloc
```

---

### C.4 — Stack-promote `ArrayRepeat ≤ 4 KB` non-escape

```
let arr = [0; 256]; use(arr);    ← non-escape, taille statique petite
   ↓ stack alloca au lieu de heap
```

**Garde** : taille statique ≤ STACK_PROMOTE_THRESHOLD (4 KB).

---

### C.5 — Lifetime sinking (alloc near use)

Quand un local est alloué tôt et utilisé tard, déplacer l'alloc juste avant le premier use → réduction stack pressure + meilleur scope-coloring.

---

### C.6 — Move-vs-copy (last-use → move)

**Status** : 🔴 — gated par move semantics fines (cf §8).

```
fn foo(p: HeapOwned<T>) : void { ... }
let x = new T();
foo(x);                          ← last-use de x → move (pas copy)
```

---

### C.7 — Drop sinking (free early)

Inverse de C.5 — free dès que last_use rencontré.

---

### C.8 — Dead-after-consume

Trace consume sites + détecte les reads après consume = compile error (déjà partiel via ownership flow).

---

### C.9 — `noalias` propagation

Sema détecte les param-pointers qui ne s'aliassent jamais avec d'autres → stampe `noalias` (déjà partiel via param_abi_attrs).

---

### C.10 — NRVO (Named Return Value Optimization)

```
fn foo() : HeapOwned<T> {
    let result = new T();
    init(result);
    return result;   ← copie évitable
}
   ↓
fn foo(_sret: *mut T) : void {       ← Hidden out-param
    init(_sret);
}
```
Trade-off : casse l'ABI public. Réservé aux user fns internal-linkage.

---

### C.11 (v2-new) — Lifetime widening (NRVO inverse)

Quand un local est alloué très tôt mais retourné depuis chaque branche d'un if, étendre son scope au-dessus du if pour éviter la re-allocation.

---

### C.12 (v2-new) — Refcount nested type elision

```
class A { value: shared<B>; }
let a: shared<A> = ...;
// Quand a est drop, RefcountDec(a) → dtor de A → RefcountDec(a.value)
// Élider la deuxième dec si on prouve que la value n'est pas aliased ailleurs.
```

---

## 5. Catégorie D — Runtime-check elimination

### D.1 — Null-check elimination (NCE)

**Statut** : 🔴.

**Site** : `transforms/nce.rs` (NEW). **Dépend** : nullability analysis (HirProgram.nonnull_set: HashSet<HirNodeId>).

**Algorithme** :
```
pour chaque NullCheck(e) HIR-node :
  si e a un type non-nullable (HeapOwned, ArenaRef, etc.) :
    drop le check, remplacer par e
  si e a été null-checked en amont dans le même path :
    drop le 2e check (idempotent)
```

**Pattern AVANT** :
```
let p: HeapOwned<T> = new T();
if (p != null) { use(p); }       ← check toujours true
```

**Pattern APRÈS** :
```
let p: HeapOwned<T> = new T();
use(p);
```

**Gain** : 1-3 % sur OOP-heavy.

---

### D.2 — Bounds-check elimination (BCE)

**Statut** : 🔴 — débloque LLVM auto-vec.

**Site** : `transforms/bce.rs` (NEW). **Dépend** : `bounds` + `range` + `SCEV-IV` (A.21).

**Algorithme** :
```
pour chaque BoundsCheck(arr[i]) :
  si range(i) ⊂ [0, arr.len()) prouvé :
    drop le check
```

**Pattern AVANT** :
```
for i in 0..arr.len() {
    let x = arr[i];   ← BCE: i in [0, arr.len()) trivialement
    arr[i] = x*2;     ← idem
}
```

**Pattern APRÈS** : les checks éliminés → loop body sans branches → vectorisable.

**Gain** : 2-5 % sur array-heavy. Effet structurel énorme via vectorize.

---

### D.3 — Overflow-check elimination

Si une op `a + b` a `range(a) + range(b)` ⊂ `i32` → drop overflow check.

---

### D.4 — Cast-check elimination (downcast post `is T`)

```
if (obj is Cat) {
    let c = obj as Cat;   ← downcast — pas besoin de re-check is Cat
}
```

---

### D.5 — Type-test elimination (`is T` deux fois)

```
if (obj is Cat) {
    if (obj is Cat) { ... }   ← 2e test redondant
}
```

---

### D.6 — Polling skip after non-throwing call

**Statut** : 🟡 — partiel. Codegen émet `axle_has_exception` après chaque call sauf si `may_throw == false` côté sema. Étendre :
```
si may_throw == false (transitive) → skip polling
```
Déjà déterminé par `analysis::may_throw::compute` mais codegen peut ne pas le lire correctement.

---

### D.7 — Lock elision (synchronized sur lock unique non-shared)

```
fn foo() : void {
    let m = new Mutex();   ← lock unique à cette fn
    synchronized(m) { ... }    ← unnecessary lock
}
```
Si escape analysis prouve que `m` ne sort pas de `foo` ET n'est pas shared cross-thread → drop le synchronized.

---

### D.8 — Refcount-zero proof

Détecter qu'un binding shared n'aura jamais count > 1 → drop tous les inc/dec → équivalent C.1 mais plus large.

---

### D.9 (v2-new) — Initialization redundancy elimination

```
let x: i32 = 0;    ← zero-init explicite
x = 42;            ← écrasé immédiatement
```
DSE-like mais ciblé sur l'init pattern.

---

### D.10 (v2-new) — Sign-extend redundancy elim

```
let x: i32 = ...;
let y: i64 = x as i64;
if (y < 100) { ... }   ← cast inutile, le compare peut tenir en i32
```

---

## 6. Catégorie E — Inlining

### E.1 — inline_trivial étendu (2-3 stmts)

**Statut** : 🟡 — `inline_trivial` actuel inline les fns à 1 stmt return.

**Étension** :
```
si fn body a ≤ 3 stmts ET pas de side-effect cumulé ET pas de loops :
  inline at call site
```

**Tripwire** : doit re-visiter le body inliné pour cascading inlines (BUGS D-03).

---

### E.2 — Call-site specialisation (const args)

```
fn pow(x, n) { ... }
pow(x, 2)    ← n=2 const → spécialiser : fn pow_2(x) { return x*x; }
```

---

### E.3 — Polymorph monomorphisé inlining

```
fn foo<T>(x: T) { ... }   monomorphisé en foo<i32>, foo<f64>
   ↓ inline les monomorphs au call site quand triviaux
```
**Gated** : monomorphisation pas encore complète.

---

### E.4 — Partial inlining (cold-tail extraction)

```
fn foo() {
    hot_path();
    if rare_cond { cold_tail(); }   ← extraire cold_tail en helper
}
```

---

### E.5 — Outlining (cold body → helper)

Inverse de E.4 — extraire un block cold dans une fn séparée pour ne pas polluer le cache I.

---

### E.6 (v2-new) — Inlining heuristic per-call-site

Sema attribue un score à chaque call site (fréquence, profondeur dans loop, etc.) → décide inline ou pas.

---

## 7. Catégorie F — Tail-call / return

### F.1 — Tail-call `musttail` emission

**Statut** : 🟡 — `tail` qualifier émis ; pas distinguish `tail` vs `musttail`.

**Sema** : détecter quand un call est en position de queue de fonction (return-stmt direct sur Call).

**Codegen** : émettre `musttail` plutôt que `tail` quand sema le confirme.

---

### F.2 — sret (return-via-out-param)

Pour fns retournant un struct > 16 bytes, transformer en out-param.

---

### F.3 — Self-tail-recursion → loop

```
fn fact(n: i64, acc: i64) : i64 {
    if (n == 0) return acc;
    return fact(n-1, acc*n);   ← tail call → loop
}
   ↓
fn fact(n: i64, acc: i64) : i64 {
    loop {
        if (n == 0) return acc;
        let new_n = n - 1;
        let new_acc = acc * n;
        n = new_n; acc = new_acc;
    }
}
```

**Gain** : énorme — fib O(N) au lieu de O(N) stack frames.

---

### F.4 — Mutual TCE via trampoline

```
fn a() : T { return b(); }
fn b() : T { return a(); }
   ↓ trampoline pattern (each return wrapped en (T, NextFn))
```

**Gated** : feature langage.

---

### F.5 (v2-new) — Tail-position rewrite

Reordonner les statements pour mettre un call en position queue quand sema-équivalent :
```
fn foo() {
    let x = some_call();
    return x + 1;
}
   ↓ (si some_call ne dépend pas de la suite)
fn foo() {
    return some_call() + 1;
}
```
Subtil mais débloque F.1/F.3.

---

## 8. Catégorie G — Axle-specific

### G.1 — if-else-chain → switch sur enum tag

```
if (x is Some) { ... } else if (x is None) { ... }
   ↓ Switch(x.tag, [0 → Some-body, 1 → None-body])
```

---

### G.2 — Pattern-match catchall-dead detect

```
match x {
    A => ..., B => ..., _ => ...   ← _ unreachable si A, B exhaustifs
}
```

---

### G.3 — try-catch sans throw → drop try

**Statut** : 🔴.

**Algo** :
```
pour chaque TryCatch :
  si may_throw(try_block) == false :
    remplacer par try_block (drop catches + finally)
```

**Pattern AVANT** :
```
try {
    let x = 42;       ← ne throw pas
} catch (Exception e) { ... }
```

**Pattern APRÈS** : `let x = 42;`

---

### G.4 — throw d'une const → catch matching compile-time

```
throw new IOException("specific");
catch (Exception e) { ... }   ← matches at compile time
```
Réordonner les catches pour mettre celui qui match en premier, drop les autres.

---

### G.5 — Generic monomorph dedup

Quand 2 monomorphs sont structurellement identiques (e.g. `Vec<i32>` et `Vec<u32>` si on a un mode "treat-same-size"), partager l'implem.

---

### G.6 — Builtin `print(a, b)` → 2 inline printf

```
print(a, b)   ← 1 call avec 2 args
   ↓
print(a); print(b);   ← 2 calls inlinés
```

---

### G.7 — String interning

**Statut** : 🟡 — dedup par pointer dans codegen. Étendre à dedup par content (cf LLVM F-2).

---

### G.8 — Dead exception types

Si une classe Exception n'est jamais throw nulle part → drop sa registration dans le registry au main startup.

---

### G.9 — Devirtualization

**Statut** : 🔴 — significant.

```
let cat: Cat = ...;
cat.meow();    ← cat type connu statiquement → direct call au lieu de vtable lookup
```

**Dépend** : sema produit `HirProgram.devirtualize: HashMap<HirNodeId, FunctionId>`.

---

### G.10 — Slot-class étendu (mut + single-write)

**Statut** : 🟡 — `slot_class` distingue Direct vs Alloca. Étendre :
```
si var est Mut MAIS single-write (init only) → équivalent immutable
```

---

### G.11 — Defer hoisting / reordering

Réorganiser les defers pour minimiser le coût.

---

### G.12 — string_concat batching

```
a + b + c + d   → 3 calls binaires
   ↓
String.concat_n([a, b, c, d])   → 1 call avec pre-allocated buffer
```
(Cf CODEGEN B-4.)

---

### G.13 (v2-new) — Match exhaustiveness check elimination

Quand sema garantit l'exhaustivité statiquement (enum exhaustive match), drop le panic-fallback HIR-side qui dit "match incomplet at runtime".

---

### G.14 (v2-new) — RTTI dispatch table compaction

Quand certaines classes ont une vtable identique, partager → réduire binary size.

---

### G.15 (v2-new) — Static dispatch sur monomorph

```
fn foo<T>(x: T) { x.method(); }
foo(my_cat);   ← T = Cat → spécialiser foo_Cat avec direct call Cat::method
```
Variante de E.3 + G.9.

---

## 9. Patterns AVANT/APRÈS (8 patterns clés)

### 9.1 — Matmul kernel `for i { for j { for k { c[i][j] += a[i][k] * b[k][j] }}}`

**Avant (baseline -O0)** :
```
for i in 0..N:
  for j in 0..N:
    for k in 0..N:
      let v1 = a[i*N+k];           ← bounds check N²
      let v2 = b[k*N+j];           ← bounds check N²
      let v3 = c[i*N+j];           ← bounds check
      c[i*N+j] = v3 + v1*v2;       ← bounds check + load + store
```

**Après (P0-P4 cumulé)** :
```
let lo = 0, hi = N;
for i in lo..hi:
  let row_a = a[i*N..i*N+N];   ← LICM hoist + BCE
  let row_c = c[i*N..i*N+N];   ← LICM hoist
  for j in lo..hi:
    let bj = b[..*N+j];         ← coalesce indexing
    let acc : f64 = 0;          ← reduction recognition
    for k in lo..hi:
      acc += row_a[k] * bj[k*N];
    row_c[j] = acc;
```
**Gain** : ×2.5 – ×3.5.

---

### 9.2 — Range loop `for i of 0..arr.len { use(arr[i]) }`

**Avant** :
```
let n = arr.len();
let i = 0;
while (i < arr.len()):           ← arr.len() recomputed each iter
    if (i < arr.len()):           ← bounds check
        let x = arr[i];
        use(x);
    i = i + 1;
```

**Après (B.3 hoist len + D.2 BCE)** :
```
let n = arr.len();          ← hoisted once
let i = 0;
while (i < n):
    use(arr[i]);            ← no bounds check
    i = i + 1;
```

---

### 9.3 — try-catch sans throw → drop try

**Avant** :
```
try {
    let x = pure_compute(42);
} catch (Exception e) {
    handle(e);
}
```

**Après (G.3)** :
```
let x = pure_compute(42);
```

---

### 9.4 — Dispatch virtuel sur receiver type connu

**Avant** :
```
let cat = new Cat();
cat.meow();    ← vtable lookup + indirect call
```

**Après (G.9 devirt)** :
```
let cat = new Cat();
Cat::meow(cat);   ← direct call, inlinable
```

---

### 9.5 — Refcount local élidé

**Avant (post BUGS G-02/G-03 fix)** :
```
let p: shared<C> = shared C();  ← inc à 1
use(p);
                                ← scope end : dec to 0, free
```

**Après (C.1 elision)** :
```
let p: HeapOwned<C> = new C();  ← promoted to non-shared
use(p);
                                ← scope end : free direct
```

---

### 9.6 (v2-new) — Reduction loop with vectorize

**Avant** :
```
let sum = 0;
for i in 0..N:
    sum = sum + arr[i];
```

**Après (B.15 + B.18 + LLVM A-29)** :
```
HirForLoop {
    body: { sum += arr[i]; }
    loop_shape: {
        parallel: true (recognized as reduction)
        reduction: Some(Reduction::Sum(sum, arr))
    }
}
   ↓ codegen emits with !llvm.loop.parallel_accesses + !llvm.access.group
   ↓ LLVM vectorizes to SSE/AVX horizontal sum
```
**Gain** : 4-8x sur AVX.

---

### 9.7 (v2-new) — Self-tail recursion to loop (F.3)

**Avant** :
```
fn fact(n: i64, acc: i64) : i64 {
    if (n == 0) return acc;
    return fact(n - 1, acc * n);   ← tail call
}
```
Stack grows O(N).

**Après** :
```
fn fact(n: i64, acc: i64) : i64 {
    loop {
        if (n == 0) return acc;
        acc = acc * n;
        n = n - 1;
    }
}
```
Stack constant.

---

### 9.8 (v2-new) — Strength-reduce avec const propagation cascade

**Avant** :
```
const N : i32 = 256;
for i in 0..N:
    let idx = i * 4;   ← mul
    arr[idx] = ...;
```

**Après (A.18 + A.5 + B.1)** :
```
const N : i32 = 256;
let mut idx = 0;      ← hoisted init
for i in 0..N:
    arr[idx] = ...;
    idx = idx + 4;    ← shl/add reduced
```

---

## 10. Plan en phases

### Phase 1 — Cheap wins (≤ 2 j chacun)

| Pass | Site | Effort |
|------|------|--------|
| A.1 DSE | `transforms/dse.rs` NEW | 1 j |
| A.2 dead-branch | `const_fold.rs` extend | 0.5 j |
| A.3 unreachable | `dce.rs` extend | 0.5 j |
| A.4 pure-call DCE | `dce.rs` extend | 0.5 j |
| A.5 const-prop inter | `const_propagate.rs` NEW | 1 j |
| A.12 div/mod ±1 | `peephole.rs` extend | 0.5 j |
| A.13 cmp-zero norm | `peephole.rs` extend | 0.5 j |
| A.17 Ternary collapse | `peephole.rs` extend | 0.5 j |
| A.18 SR-non-pow2 | `strength_reduce.rs` extend | 1 j |
| G.3 try-sans-throw | `try_drop.rs` NEW | 1 j |
| F.1 musttail emit | sema + codegen | 1 j |
| **Total Phase 1** | | **~10 j** |

**Gain Phase 1** : +5-10% à -O0.

### Phase 2 — Mid (3-8 j chacun)

| Pass | Site | Effort |
|------|------|--------|
| A.8 CSE intra | `cse.rs` NEW | 4 j |
| A.11 reassoc | `reassoc.rs` NEW | 3 j |
| B.1 LICM scalaire | `licm.rs` NEW | 5 j |
| B.3 LICM len-hoist | `licm.rs` extend | 1 j |
| D.1 NCE | `nce.rs` NEW | 4 j |
| D.2 BCE | `bce.rs` NEW | 6 j |
| C.4 stack-promote-array | escape extend | 3 j |
| E.1 inline étendu | `inline_trivial.rs` extend | 4 j |
| C.1 refcount-elision | `refcount_elision.rs` NEW (gated G-02 fix) | 5 j |
| **Total Phase 2** | | **~35 j** |

**Gain Phase 2** : +10-20% à -O0/-O2.

### Phase 3 — Heavy (~ 1 sem chacun)

| Pass | Effort |
|------|--------|
| A.9 CSE inter-bloc | 1 sem |
| A.21 SCEV-IV | 1 sem |
| B.5 loop fusion | 1 sem |
| B.10 loop tiling | 1 sem |
| C.1 refcount elision étendu | 1 sem |
| F.3 TRE→loop | 1 sem |
| G.9 devirt | 1.5 sem |
| **Total Phase 3** | | **~7 sem** |

**Gain Phase 3** : +5-15% à -O2.

### Phase 4 — Très lourd (multi-semaine)

| Pass | Effort |
|------|--------|
| A.10 GVN | 3-4 sem |
| A.7 SCCP | 2-3 sem |
| B.13 auto-vec (sema-side) | 4-6 sem |

### Phase 5 — Bloqué sur features langage

| Pass | Bloqué par |
|------|------------|
| E.3 polymorph monomorph | mono complète |
| C.6 move-vs-copy | move semantics fines |
| G.5 monomorph dedup ABI | mono ABI |
| F.4 mutual TCE trampoline | trampoline feature |
| B.13 parallel-loop ann. | concurrent semantics |

---

## 11. Dépendances analyses (récap)

| Analyse / champ HIR | Statut | Débloque |
|---------------------|--------|----------|
| `purity[FunctionId]: PurityLevel` | 🟢 landed | A.4, A.8, B.1 |
| `termination[FunctionId]: TermLevel` | 🟢 landed (mais BUGS D-07) | A.3, B.1, B.4 |
| `may_throw[FunctionId]: bool` | 🟢 landed | D.6, G.3 |
| `escape[HirNodeId]: EscapeKind` | 🟢 landed | C.1, C.3, C.4, D.7 |
| `loop_shape[ForLoopId]: LoopShape` | 🟡 partiel | B.1, B.4, B.5, B.13, B.15 |
| `range[HirNodeId]: ValueRange` | 🟡 partiel | A.22, D.2, D.3, D.10 |
| `bounds[HirNodeId]: BoundsInfo` | 🟡 partiel | D.2 |
| `nullable[HirNodeId]: bool` | 🔴 absent | D.1 |
| `last_use[LocalId]: Option<HirNodeId>` | 🔴 absent | C.2, C.5, C.6, C.7 |
| `mutability[LocalId]: bool` | 🔴 absent | A.6, G.10 |
| `mono_dispatch[NodeId]: FunctionId` | 🔴 absent | E.3, G.9, G.15 |
| `aliasing: AliasingMap` | 🔴 absent | A.10, C.9, D.7 |
| `dom_tree: DomTree` | 🔴 absent | A.9, A.10 |
| `cold_paths: HashSet<NodeId>` | 🔴 absent | E.4, E.5 |
| `recursive_set: HashSet<FunctionId>` | 🔴 absent | F.3 |
| `reductions: HashMap<LoopId, Reduction>` | 🔴 absent | B.15, B.18 |

**Stratégie** : implémenter les analyses 🔴 dans un ordre stratégique :
1. `last_use` (débloque C.2/C.5/C.6/C.7 — 4 items)
2. `dom_tree` (débloque A.9/A.10 — 2 items)
3. `nullable` (débloque D.1 — 1 item facile)
4. `mutability` (débloque A.6/G.10 — 2 items)

---

## 12. Tripwires globaux

### Tripwires par catégorie

**A — Scalar** :
- DSE ne doit pas supprimer un store dont le RHS a un side-effect → toujours `Expression(value)` à la place
- Const-prop ne doit pas propager à travers control-flow (en v1)
- Peephole ne doit pas dépendre d'une analyse sema (sinon → autre phase)

**B — Loop** :
- LICM ne doit jamais hoist une expression dont une dépendance change durant la loop
- Fusion ne doit pas fusionner si deps entre arr[i] et arr[i-1]
- Unroll doit gate sur stmt count (sinon code bloat)

**C — Ownership** :
- Refcount-elision ne doit jamais drop un inc/dec sur un binding qui escape la fn
- Move propagation ne doit jamais introduire un double-move

**D — Check elim** :
- BCE doit prouver `range(i) ⊂ [0, len)` avec inclusion stricte (pas `<= len`)
- NCE doit considérer les paths exception (post-fix BUGS E-01)

**E — Inlining** :
- L'inliner doit re-visiter le body inliné pour cascading inline
- L'inliner doit préserver span/id (BUGS B-04)

**F — Tail** :
- musttail requires aucun cleanup intercalé (defers, etc.)

**G — Axle-specific** :
- Devirt doit gate sur soundness : le call-graph doit être complet (LSP, FFI, etc. peuvent rajouter des appels)

### Tripwires globaux

- **Pas de pass qui breaks invariants** (`tests/invariants.rs`).
- **Pas de pass qui change la sémantique observable** sans flag explicite.
- **Toggle off par défaut** pour chaque nouvelle pass jusqu'à validation bench.
- **Diagnostic doit rester source-order** (invariant #2).

---

## 13. Items bloqués / hors scope

### B.13 parallel-loop annotation — bloqué partiellement

Nécessite : 
- Sema détecte parallel-able (deps + memory effects)
- Codegen émet `!llvm.loop.parallel_accesses` (LLVM A-13)
- Aujourd'hui : sema-side pas démarré

### B.15 reduction recognition — bloqué partiellement

Idem.

### E.3 monomorph_inline polymorph — bloqué

Mono complète pas finie.

### C.6 move-vs-copy avec move semantics fines

Move semantics ABI à finaliser.

### F.4 mutual TCE via trampoline

Feature langage à ajouter.

### G.5 monomorph dedup ABI-level

ABI mono à standardiser.

### PGO-guided optims (E.4 partial inlining, B.4 unswitch heuristique)

PGO infrastructure absente.

---

## 14. Métriques et validation

### Métrique de progrès

Pour chaque pass landed :
1. Snapshot IR avant/après sur 10 samples
2. Bench wallclock (avant / après) sur `tests/samples/perf/*.axle`
3. Compteur tokens/lignes IR (avant / après)
4. Vérification invariants `tests/invariants.rs` (régression ≠ 0)
5. Vérification correctness `tests/samples/compile_pass/**` (régression ≠ 0)

### Convention d'architecture confirmée

- Chaque pass tourne dans le pipeline ordering défini par `transforms/pipeline.rs::TransformsToggle`
- Phase A (pre-check) : passes idempotentes-sans-side-effect-sema (peephole, const_fold, etc.)
- Phase B : passes sema-aware (escape, slot_class)
- Phase C (post-check) : passes qui nécessitent les checks pour être sound (DCE, CSE)

### Métriques empiriques à collecter

- Wallclock geomean sur `bench/perf/all.axle` (existant)
- Code size IR (lignes LLVM IR avant codegen final)
- Code size binary (`.text` section)
- Compile time wallclock
- Memory peak compile time
- Diagnostic count (régression sur error code coverage)

---

## 15. Annexe — Nouveaux items v2 (récap)

```
A.25 Saturation arithmetic detection
A.26 Bit-tricks recognition (popcount, ctlz, cttz)
A.27 Min/max idiom recognition
A.28 Constant identities advanced

B.16 Loop strip-mining
B.17 Loop coalescing (nested → flat)
B.18 Vectorization hint stamping

C.11 Lifetime widening (NRVO inverse)
C.12 Refcount nested type elision

D.9  Initialization redundancy elim
D.10 Sign-extend redundancy elim

E.6  Inlining heuristic per-call-site

F.5  Tail-position rewrite

G.13 Match exhaustiveness check elim
G.14 RTTI dispatch table compaction
G.15 Static dispatch sur monomorph
```

**Total v2** : 16 nouveaux items → 94 items totaux.

**Compteur global** : 94 items, 10 landed (10.6%), 84 à faire. Gain perf cumulé estimé **×1.8 – ×2.6 vs baseline -O0**.

---

## 16. Annexe — Catalogue exhaustif des patterns peephole HIR

> Importé depuis `AXLE_AUDIT_OPTIMISATION_COMPLET.md` §10.2. Référence pour `transforms::peephole/patterns/{arith, cmp, logic, bit}.rs`. ~40 patterns au total.

### Arithmetic patterns

```
  x + 0          → x
  0 + x          → x
  x - 0          → x
  x - x          → 0
  x * 0          → 0
  0 * x          → 0
  x * 1          → x
  1 * x          → x
  x * -1         → -x
  -x + x         → 0
  -(-x)          → x
  -(a - b)       → b - a
  x / 1          → x
  x / -1         → -x
  x / x          → 1     (CAREFUL: only if x != 0 provable)
  x % 1          → 0
  x % x          → 0     (CAREFUL: only if x != 0 provable)
  (a + b) - a    → b
  (a + b) - b    → a
  a - (a - b)    → b
```

Constant folding déjà fait par const_fold — skip dans peephole.

### Comparison patterns

```
  x == x                     → true
  x != x                     → false
  x < x                      → false
  x <= x                     → true
  x > x                      → false
  x >= x                     → true
  x == y && x != y           → false
  (x < y) || (x == y)        → x <= y
  (x < y) || (x > y)         → x != y
  !(x == y)                  → x != y
  !(x != y)                  → x == y
  !(x < y)                   → x >= y
  !(x <= y)                  → x > y
  !(x > y)                   → x <= y
  !(x >= y)                  → x < y
```

### Logic patterns (Bool only)

```
  !!b                     → b
  b && true               → b
  b && false              → false
  b || true               → true
  b || false              → b
  b && b                  → b
  b || b                  → b
  b && !b                 → false
  b || !b                 → true
  !(a && b)               → !a || !b      (DeMorgan)
  !(a || b)               → !a && !b      (DeMorgan)
  (a && b) || (a && c)    → a && (b || c)
  (a || b) && (a || c)    → a || (b && c)
```

### Bit patterns

```
  x & 0                   → 0
  x & all_ones            → x
  x & x                   → x
  x | 0                   → x
  x | all_ones            → all_ones
  x | x                   → x
  x ^ 0                   → x
  x ^ x                   → 0
  x ^ all_ones            → ~x
  ~~x                     → x
  (x << n) >> n           → x & ((1 << (W-n)) - 1)   // when ushr
  (x >> n) << n           → x & ~((1 << n) - 1)
  (x & m1) & m2           → x & (m1 & m2)
  (x | m1) | m2           → x | (m1 | m2)
  (x ^ m1) ^ m2           → x ^ (m1 ^ m2)
  (x << a) << b           → x << (a + b)        (modulo width)

  -- Strength reduction in bit terms --
  x * 2^n                 → x << n
  x / 2^n  (unsigned)     → x >> n               // logical shift
  x % 2^n  (unsigned)     → x & (2^n - 1)
```
