# Axle — Rapport de Maintenance Sema/Codegen

> **Périmètre.** Audit ligne-à-ligne de `axle_sema/`, `axle_codegen/`, `axle_hir/` avec dépendance lecture de `.claude/docs` + `.claude/audit`.
>
> **Objectif.** Identifier l'intégralité des non-optimisations, des problèmes d'architecture/responsabilité, des bugs, des redondances, et fournir : (a) un rapport exhaustif, (b) une architecture cible viable, (c) un plan algorithmique avec arbre d'appel complet, sans laisser place à l'imprévu.
>
> **Contrat préservé.** Tous les invariants documentés sont maintenus :
> - **R-01…R-08** layering (zéro cycle ; `axle_codegen` ne dépend pas de `axle_sema` ni de `axle_ast`).
> - **Sema décide, codegen transcrit** : aucune analyse HIR ne migre vers `axle_codegen`.
> - **Exhaustivité** des dispatchers HIR (pas de `_ =>`).
> - **Tests unitaires existants conservés** (les `result.is_failed()` négatifs restent valides).
> - **Samples Axle** existants (`tests/samples/`) doivent compiler et tourner identiquement (ou plus vite).

---

## 0. Sommaire

| § | Sujet | Pages |
|---|---|---|
| 1 | Synthèse exécutive — verdict global + top-15 | court |
| 2 | Catalogue des **non-optimisations** (par catégorie, ID stable, sévérité) | long |
| 3 | Catalogue des **bugs / redondances / responsabilités mal placées** | long |
| 4 | **Architecture corrigée** — schémas ASCII, légendes, layering | long |
| 5 | **Plan algorithmique** — arbre d'appel sema + codegen exhaustif | long |
| 6 | Constantes centralisées (errors.rs, limits.rs, labels.rs) | court |
| 7 | Helpers/classes à introduire — récap consolidé | court |
| 8 | Ordre d'exécution recommandé — phases nommées | court |
| 9 | Tripwires & invariants (tests à préserver, scripts CI à ajouter) | court |
| 10 | Annexe — mapping "avant → après" + budget estimé | court |

---

## 1. Synthèse exécutive

### 1.1 Verdict global

L'architecture **macro** est **saine** : zéro violation de layering, ABI centralisée dans `axle_common::abi`, labels LLVM centralisés dans `axle_codegen::labels`, exhaustivité du dispatcher HIR garantie par compile-error. Les analyses sema (`may_throw`, `tail_call`, `purity`, `termination`, `arena_usage`, `ctor_init`, `loop_shape`, `main_signature`, `param_abi_attrs`, `inline_decision`) sont en place et alimentent correctement `HirProgram`.

Le **passage à l'échelle** est **bloqué** sur :

1. **Le pipeline de transforms HIR est sous-armé** — `TransformsToggle` expose 17 flags, dont **10 ne pointent vers aucune pass implémentée** (`const_propagate`, `cse`, `licm`, `reassoc`, `bounds_check_elim`, `null_check_elim`, `refcount_elision`, `tail_call_elim`, `inline_size_based`, sécurité `dse`).  De plus, `for_opt_level(0)` et `for_opt_level(3)` sont **strictement identiques** : aucune progression niveau ↗ pour le moment. **Conséquence directe** : -O0 n'a pas la marge d'optimisation que la roadmap revendique, et -O1/-O2/-O3 ne diffèrent que par le bouton "lance LLVM" (qui lui-même est timide — cf. point 2).

2. **L'émission LLVM est timide** — `runtime_attrs::CATALOG` ne couvre que 10 symboles (sur ~25), aucun ne porte `allocsize` / `allockind` / `alloc_family` (LLVM ne peut donc PAS traiter `axle_arena_alloc_slow` / `axle_shared_alloc` / `axle_runtime_huge_alloc` comme des allocateurs malloc-like). Le TBAA est plat (pas de hiérarchie struct → pas de désambiguation cross-field). Pas de `!align`, pas de `!dereferenceable`, pas de `!alias.scope`, pas de `!callees`, pas de `target-features`, pas de `mustprogress` câblé end-to-end, pas de `cold` sur les paths d'unwind/throw, pas de `noalias_param`/`nocapture`/`readonly`/`writeonly` par paramètre. La table `MetadataFlags` est `all_off()` pour tout opt level. **Conséquence directe** : -O1/-O2/-O3 perdent 8 à 20 % de runtime accessible sans rien re-architecturer.

3. **Le HIR est dur à optimiser** — `HirProgram` n'expose pas d'API d'itération par phase d'optimisation, le pipeline est hardcodé dans `hir_builder::build_with_ctx`, et les nouvelles passes (CSE / LICM / BCE / NCE / RC-elide) auront besoin de :
   - un `DominatorTree` calculé une fois et partagé ;
   - une `AliasingMap` calculée une fois et partagée ;
   - un `IntRangeMap` (déjà produit par `bounds::infer`, déjà propagé par `bounds::propagate`, mais aujourd'hui **non lu par d'autres passes**).
   La structure actuelle ne facilite pas le partage de ces résultats — il faut centraliser.

4. **Plusieurs bugs systémiques sur la mémoire et l'ownership** (cf. audit `MEMORY` + `BUGS`) sont **traçables comme priorité bloquante** : `refcount_dec` ignore son `i32` de retour → `axle_shared_free` jamais appelé → tous les `shared<T>` fuient. `AxleString::from_rust` malloc + zero Drop → leak garanti à chaque native fn retournant `String`. Ordering divergent clean vs unwind exit. Ces trois items violent le contrat "on ne veut aucune merde à propos de la mémoire, des pointeurs" donné en consigne.

5. **Fichiers trop longs / responsabilités mal placées** : 11 fichiers > 400 LOC à splitter en priorité (`axle_hir/src/program.rs` 939 LOC, `axle_hir/src/visitor.rs` 926 LOC, `transforms/uninit_alloc.rs` 515 LOC, etc.). `LowerCtx` et `EmitState` sont des god-structs.

### 1.2 Top-15 actions prioritaires (consolidées)

Légende effort : **S** ≤ 1 jour, **M** 1-5 jours, **L** 1-2 sem, **XL** > 2 sem.

| # | Action | Catégorie | Effort | Gain attendu |
|---|---|---|---|---|
| **1** | Câbler `refcount_dec` → `axle_shared_free` (codegen lit `i32` return et émet le free conditionnel) | bug S1 | S | leak garanti évité |
| **2** | Insertion drop sema-side : émettre `RefcountDec` au scope-exit de chaque binding `shared<T>` (transforms/drop_insert) | bug S1 | M | leak shared évité |
| **3** | `AxleString` : poser `Drop` + `axle_string_free` ABI + appel auto post-marshal | bug S1 | S | leak String évité |
| **4** | Unifier ordering clean/unwind exit : `cleanups → defers → arena_reset` dans les deux cas | bug S1 | S | sémantique cohérente |
| **5** | `TransformsToggle::for_opt_level` : différencier -O0 / -O1 / -O2 / -O3 ; chaque flag actuellement à `true` à -O0 reste, mais -O1+ ajoute `cse` / `licm` / `tail_call_elim` etc. **après implémentation des passes** | archi | S | scaffold |
| **6** | Implémenter `dce` étendu (dead-store + dead-branch post-fold + pure-call DCE) — la pass actuelle ne couvre que `let x = pure;` non lu | opti -O0 | M | +1-3 % runtime |
| **7** | Implémenter `cse` intra-bloc (hash-cons des sous-expressions pures) — actif -O0 | opti -O0 | M | +3-6 % runtime |
| **8** | Implémenter `bounds_check_elim` (lecture `bounds::infer` + `bounds::propagate`, élision si idx ∈ [0, len)) — actif -O0 sur cas prouvés | opti -O0 | M | +2-5 % runtime |
| **9** | Implémenter `tail_call_elim` (rewrite self-recursive vers `loop { … continue }`) — gain × 4-10 sur fib-shape | opti -O1+ | M | × N sur recursif |
| **10** | Centraliser le catalogue `runtime_attrs::CATALOG` : ajouter `allocsize` / `allockind` / `alloc_family` pour les 6 allocateurs (`arena_alloc_slow`, `arena_allocate`, `shared_alloc`, `huge_alloc`, `huge_calloc`, libc `malloc`/`calloc`) | opti LLVM | S | +1-3 % -O2 |
| **11** | TBAA hiérarchique struct (offsets champs) au lieu du flat per-primitive | opti LLVM | M | +4-8 % vectorize |
| **12** | `!align` + `!dereferenceable` + `!nonnull` systématiques sur les loads ptr — via helper `typed_load(cg, ty, ptr, info)` | opti LLVM | M | +1-2 % -O2 |
| **13** | Split `axle_hir/src/program.rs` (939) + `visitor.rs` (926) en sous-modules thématiques ; idem `transforms/uninit_alloc.rs` (515), `transforms/monotonic_break.rs` (496), `stdlib_class/mod.rs` (490) | archi | M | maintenabilité |
| **14** | God-struct refactor : `LowerCtx` → `LowerCtx` (per-program) + `FunctionCtx` (per-fn, déjà existant), `EmitState` → `BindingState` + `ScopeStacks` + `BlockCaches` | archi | L | borrow-checker friendly |
| **15** | Introduire `OptimizationDriver<'cg, 'ctx>` côté codegen : centralise `finish_load` / `finish_store` / `finish_call` / `finish_fp` / `finish_branch` (TBAA + nonnull + range + align + dereferenceable + branch_weights) | archi/opti | L | +5-8 % cumulé |

### 1.3 Bonnes nouvelles vérifiées en lecture

- `tools/check_layers.sh` fonctionne : zéro `use axle_codegen::` dans sema, zéro `use axle_sema::` dans codegen.
- `axle_codegen::labels::*` est rigoureusement utilisé (zéro hardcoded `"entry"` / `"then"` / `"else"`).
- `axle_common::abi::*` est la source unique de vérité pour les symboles runtime.
- Le dispatcher HIR (expr + stmt) est exhaustif (vérifié — pas de `_ =>` dans `expr/dispatcher.rs` / `stmt/dispatcher.rs`).
- Les guards runtime portent déjà `!prof !{!"branch_weights", cold, hot}` (landed `f044c456`).
- `Linkage::Internal` par défaut sur user fns + `private unnamed_addr` sur strings : landed (`12d2dfe7`).
- Refcount overflow saturate-or-abort + Acquire fence sur last drop : landed (`75ccdee9`).
- `huge_calloc` malloc fallback honore le flag `zeroed` : landed (`a5a6d8aa`).
- Plus de `Span::dummy()` en prod : vérifié par tooling.

---

## 2. Catalogue des non-optimisations

### 2.1 Convention de marquage

- **🟥 non implémenté** — la pass / le bit n'est nulle part dans la codebase.
- **🟧 partiel** — la pass existe mais sa couverture est incomplète (patterns manquants).
- **🟨 mal câblé** — la pass / le bit existe mais n'atteint pas le site d'émission, ou n'est consommé par personne.
- **🟩 ok** — vérifié landed et fonctionnel.

Sévérité gain :
- **🔴 critique** > 5 % wallclock.
- **🟠 important** 1-5 %.
- **🟡 modéré** < 1 %.
- **⚪ structurel** débloque d'autres passes.

### 2.2 -O0 : optimisations sema/HIR à faire (passes structurelles)

> **Cible roadmap** : -O0 d'Axle doit déjà battre C++ -O0 de **+80 %** sur les benches `mandelbrot` / `fib` / `gol`.
> **Lecture du code actuel** : pipeline `for_opt_level(0)` enclenche 8 passes ; 6 d'entre elles sont incomplètes ou n'ont pas leur dépendance d'analyse en place.

#### A — Scalar simplifications

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| A1 | `const_fold` | 🟧 | 🟡 | Couvre `2+3 → 5` sur literals. Manque : `i64(a) as i32` quand `a` ∈ [-2³¹, 2³¹-1] (range-prouvée), `!!true → true` à travers `Cast(Bool, As, …)` | Étendre `const_fold::fold_program` : ajouter `fold_cast_if_in_range` qui consulte `bounds::infer` ; ajouter `fold_bool_double_neg`. |
| A2 | `const_propagate` | 🟥 | 🟠 | Toggle existe (`pipeline.rs:19`) mais aucune pass implémentée. Aujourd'hui `let c = 42; let r = c + 1;` ne devient pas `let r = 43;` à l'HIR | Créer `transforms/const_propagate.rs` : walk forward, table `LocalId → Option<HirExprKind::IntLiteral|FloatLiteral|BoolLiteral>` mise à jour à chaque `VariableDecl::init`, invalidée à chaque `Assign(Local(id), _)` ; substitution au site d'usage si la table tient une valeur. |
| A3 | `copy_propagate` | 🟥 | 🟠 | Non implémenté. Pattern `let y = x; use(y);` → `use(x);` non éliminé | Créer `transforms/copy_propagate.rs` similar à `const_propagate` mais pour Local-Local. Condition : `x` non-`mut` ET non-réassigné entre `let y = x` et le dernier `y`. Lit le résultat de `slot_class` pour exclure les `Direct`. |
| A4 | `peephole` | 🟧 | 🟡 | 14 patterns couverts (`x+0`, `x*1`, etc.). Manque : `x / 1 → x`, `x % 1 → 0`, `x & -1 → x`, `(x >> k) << k` cas largeur connue, `(x + a) - a → x` pour `a` const, cast-chain `i8 → i32 → i8 → x` réduction, De Morgan `!(a && b) → !a \|\| !b` quand utile, `(c) ? x : x → x`, `(c) ? true : false → c`, `(c) ? false : true → !c`, `x.is(T) && x is T` redundant cast test elim | Étendre `peephole::try_rewrite_in_place` avec 10 patterns supplémentaires (un seul fichier, +10 branches). Tests unitaires pattern-par-pattern. |
| A5 | `strength_reduce` | 🟧 | 🟡 | Couvre `Mul(x, 2ⁿ) → Shl(x, n)`. Manque : `Div(x, const non-pow2)` via *magic-multiply* (Hacker's Delight §10), `Mod(x, 2ⁿ)` corrigé signe via `(x & (2ⁿ - 1)) - ((x >> sign_bit) & 2ⁿ)`, `x * 3 → x + (x << 1)`, `x * 5 → x + (x << 2)` (auto si `mul_by_const_small`) | Étendre `strength_reduce::try_rewrite_in_place` ; gate les variantes signed-aware sur `axle_common::flags::SIGNED_DIV_MAGIC_MUL = true`. |
| A6 | `sccp` | 🟥 | 🟠 | Non implémenté (-O1+ cible) | P3.x — Sparse Conditional Constant Propagation sur mini-CFG dérivé du HIR. Hors -O0 mais permet à -O1+ de plier les `if (const_branch)` cross-bloc. |
| A7 | `cse` intra-bloc | 🟥 | 🔴 | Non implémenté. Pattern `a[i] + a[i]` ré-évalue `a[i]` deux fois. Universel | Créer `transforms/cse/intra_block.rs` : hash-cons des sous-arbres pures dans un bloc, substitution en place. Lit `purity` pour décider qu'un `Call` est CSE-able. |
| A8 | `cse` inter-bloc | 🟥 | 🟠 | Non implémenté. Requiert DominatorTree | P3.x — `transforms/cse/dom_based.rs` ; partage le DominatorTree avec LICM (cf. B1). |
| A9 | `reassoc` | 🟥 | 🟠 | Non implémenté | `transforms/reassoc.rs` : normalise les chaînes commutatives `((a+b)+c)+d → a+b+c+d`, tri canonique par node_id, expose CSE plus loin. |

#### B — Loop transforms

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| B1 | `licm` (loop-invariant code motion) | 🟥 | 🔴 | Non implémenté. `for(i){ a[N] = i }` réévalue `a[N] gep` à chaque iter | `transforms/licm.rs` : pour chaque boucle, calcule `invariants_set` (les sous-expressions dont aucun opérande n'est `LoopMutated`), insère un `pre_header` Block parent, hoist les invariants. Lit `purity` + `bounds::propagate` (pour prouver que les hoisted reads n'observent pas leur own writes). |
| B2 | `loop_unroll` (HIR-side, petites bornes) | 🟥 | 🟠 | Non implémenté. `for(i in 0..4){ … }` ne se déroule pas même quand le body est de 1 stmt et `4 const` | `transforms/loop_unroll.rs` : déroule quand `range.0` et `range.1` const ET `(hi - lo) ≤ UNROLL_THRESHOLD` (def. 8). |
| B3 | `loop_fusion` | 🟥 | 🟠 | Non implémenté. Le `for(i){ a[i] = … } ; for(i){ … a[i] … }` parcourt deux fois | `transforms/loop_fusion.rs` : matche deux loops consécutives même bornes même iter-var, vérifie absence de dépendance globale, fuse en un seul body. |
| B4 | `loop_unswitch` | 🟥 | 🟡 | Non implémenté | P3.x. |
| B5 | `monotonic_break` étendu | 🟧 | 🟡 | Implémenté (Mandelbrot) mais ne capture que `if !flag { … flag = true on cond; … }`. Manque la variante `flag = computed_bool` (où le RHS dépend de l'iter) | Étendre `monotonic_break::run` : accepter `flag = <bool_expr>` quand `bool_expr` est pure leaf. |
| B6 | `scev_iv` (induction variables) | 🟥 | 🔴 | Non implémenté. `for(i){ use(i*N); }` n'est pas réécrit en `let j = 0; for(i){ use(j); j += N; }` (strength reduction sur induction) — pré-requis B1 LICM + B7 fusion-friendly | `analysis/scev.rs` + `transforms/scev_iv.rs`. Détecte les expressions linéaires en l'induction var ; rewrite. |
| B7 | `range_idiom` | 🟧 | 🟡 | `for-of (0..N)` détecté → C-style counter. Manque `for-of (a..=b)` (inclusif) | `transforms/range_idiom` étendu (rien à créer — boucle déjà détectée, juste un cas qui fall-throughs). |

#### C — Ownership-aware

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| C1 | `refcount_elision` | 🟥 | 🟠 | Toggle (`pipeline.rs:37`) mais pass absente. Aujourd'hui `let s = shared_alloc(...); use(s); /* s drops */` émet inc=1 + dec=1 jusqu'à 4 sites. | `transforms/refcount_elide.rs` : par function body, regroupe par AliasGroup (Locals pointant vers la même alloc), élide les pairs (Inc, Dec) intra-group quand `no_capture` et `balanced`. **Pré-requis** : ETAPE 2 du top-15 (drop insertion sema-side). |
| C2 | `refcount_sink` | 🟥 | 🟠 | Non impl. | P3.x. |
| C3 | `escape_promote` arena | 🟩 | — | Déjà landed (`escape::promote_arena_allocations`). | rien. |
| C4 | `stack_promote` `ArrayRepeat ≤ 4 KB` | 🟥 | 🟠 | `let arr = i32[1024];` non escape → toujours malloc. Devrait être alloca quand `size ≤ STACK_PROMOTE_MAX_BYTES`. | Étendre `escape::promoter` : si `ArrayRepeat.size * sizeof(elem) ≤ 4096` ET non-escape → `StackAlloc`. |
| C5 | `move_propagate` (last-use → move) | 🟥 | 🟠 | Non impl. — dépend last_use analysis. | `analysis/last_use.rs` + `transforms/move_propagate.rs`. |
| C6 | `drop_sink` | 🟥 | 🟡 | Non impl. | P3.x. |
| C7 | `nrvo` (named return value optimisation) | 🟥 | 🟠 | `fn foo() { let mut x = HeapAlloc(...); … ; return x; }` alloue puis copy/move. NRVO l'alloue directement dans le slot de sortie. | `transforms/nrvo.rs` après slot_class. |

#### D — Runtime-check elimination

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| D1 | `null_check_elim` | 🟥 | 🟠 | Toggle (`pipeline.rs:36`) mais pass absente. `bounds::infer` + `null_propagate` produisent déjà la facts table. **Personne ne la lit.** | `transforms/null_check_elim.rs` : pour chaque NullCheck (point d'accès `.field` / `.method`), consulte `null_propagate::is_known_nonnull`, et si `true` : marque `program.elided_null_checks.insert(node_id)`. Codegen consulte le HashSet. |
| D2 | `bounds_check_elim` | 🟥 | 🔴 | Toggle (`pipeline.rs:35`) mais pass absente. **`bounds::infer` produit `IntRangeMap` aujourd'hui — non lu par personne**. C'est le gros gain manquant. | `transforms/bounds_check_elim.rs` : pour chaque `Index` (lecture array), lit `bounds::infer::infer_range(idx, scope)`, compare avec `propagate.lookup_array_len(receiver)`. Si `idx_range.lo ≥ 0 && idx_range.hi < arr_len_range.lo` : `program.elided_bounds_checks.insert(node_id)`. Codegen skip le check. |
| D3 | `overflow_check_elim` | 🟥 | 🟠 | Non impl. Pour les ops int où le range prouve qu'il n'y a pas d'overflow. | P3.x. |
| D4 | `polling_skip` | 🟧 | 🟠 | Partiel. `exceptions::post_call_check::emit` skip déjà si `!callee_may_throw`. Manque skip si le call est suivi immédiatement d'un autre call non-throwing (lifetime extension du proof). | Étendre `emit_post_call_unwind_check` avec un look-ahead 1-stmt. |
| D5 | `type_test_elim` | 🟥 | 🟡 | `x is Foo && x is Foo` non détecté ; `if (x is Foo) { /* tag1 */ } else if (x is Foo) { /* tag2 dead */ }` non plié. | `transforms/type_test_elim.rs` avec un mini-NarrowingMap. |
| D6 | `lock_elision` | 🟥 | 🟡 | Non impl. | P3.x. |

#### E — Inlining

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| E1 | `inline_trivial` | 🟧 | 🟠 | Couvre body = `return <pure_leaf>` un seul stmt. Manque body = 2-3 stmts (init local + return), body = `return <method_call(this, args)>` (forwarders). | Étendre `inline_trivial::trivial_return_expr` : accepter `Vec<Stmt>` de longueur 1-3 où les stmts intermédiaires sont `let local : T = pure_leaf;`. Inliner doit alors aussi cloner les locals (allouer fresh `LocalId` via `program.next_node_id`). |
| E2 | `inline_size_based` | 🟥 | 🟠 | Toggle (`pipeline.rs:25`) mais pass absente. -O1+ cible. | P3.x. |
| E3 | `specialise_const` | 🟥 | 🟡 | Non impl. `foo(42)` n'est pas spécialisé. | P3.x. |

#### F — Tail-call / return

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| F1 | `tail_call` (set `tail_call=true`) | 🟩 | — | Landed (`expr/calls.rs:152-153` lit `cg.hir.tail_call_sites`). | rien. |
| F2 | `musttail` (strict) | 🟥 | 🟡 | Non impl. Requiert vérification ABI matching. | P3.x. |
| F3 | `tail_call_elim` (rewrite vers loop) | 🟥 | 🔴 | Toggle (`pipeline.rs:40`) mais pass absente. Gain **× 4-10 sur fib-shape** (récursion auto). | `transforms/tail_call_elim.rs` : pour chaque fn auto-récursive avec call en position tail : wrap le body dans `loop { … continue avec params réassignés … }`. Tests : `fib`, `fact`, `gcd`. |
| F4 | `sret` (return via out-param) | 🟥 | 🟡 | Non impl. -O1+. | P3.x. |

#### G — Axle-specific

| ID | Pass | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| G1 | `enum_switch` (if-chain → switch sur tag) | 🟥 | 🟡 | Non impl. `if (x.tag == 0) … else if (x.tag == 1) …` non plié. | `transforms/enum_switch.rs`. |
| G2 | `try_drop` (try sans throw → drop try) | 🟥 | 🟡 | Toggle dans roadmap. Non impl. **Pré-requis `may_throw` est calculé** — facile. | `transforms/try_drop.rs` : pour chaque TryCatch, scan body via `may_throw`. Si aucun stmt throwing : remplace par le try_block direct. |
| G3 | `string_intern` | 🟧 | 🟡 | LLVM global string interning via `private unnamed_addr` (landed). Manque : interning HIR-side avec déduplication `StringId` quand 2 literals identiques. | `transforms/string_intern.rs` post-AST. |
| G4 | `devirtualize` | 🟥 | 🟠 | Non impl. `analysis/devirtualize.rs` nommé mais absent du tree. **Pré-requis** : class hierarchy walk. | P3.x. |
| G5 | `slot_class` étendu | 🟧 | 🟡 | Couvre locals + params. Manque : `mut local` mais avec un seul `Assign` (downgradable Direct si l'assign est dominant). | Étendre `slot_class::analysis`. |
| G6 | `concat_batch` (string concat n-aire) | 🟥 | 🟠 | Non impl. `"a" + b + "c" + d` est O(N²) à l'exécution. | `transforms/concat_batch.rs` : matche les chaînes `Concat(Concat(Concat(...))) ` et rewrite en `MultiConcat([a, b, c, d])` qui lower à un seul `axle_string_concat_n(...)`. |

#### H — Analyses informationnelles à étendre

| ID | Analyse | Statut | Sévérité | Diagnostic | Plan |
|----|------|--------|----------|------------|------|
| H1 | `termination` (will_return) | 🟧 | 🟠 | Conservative : `has_loop → false`. Une boucle `for (i in 0..const)` avec body non-recursif TERMINE garantie. | Étendre `termination::classify` : si la seule boucle est `ForOf(Range(const, const))` avec body non-recursif → `will_return = true`. Plus tard, accepter `for (i in 0..param)` où `param` est `i32`/`i64` (toujours fini). |
| H2 | `purity` (memory effect) | 🟧 | 🟠 | Couvre `MemoryEffect::None` (arith pure). Manque `ReadOnly` (lit champs / globals const mais ne mute pas), `ArgMemRead` (lit via params). | Étendre `purity::classify_function` : si body a `Field/Index` reads MAIS pas de `Assign(Field/Index, _)` ni allocation ni throw → `ReadOnly` ; si l'ensemble des reads se fait via `Param(i).field` → `ArgMemRead`. |
| H3 | `aliasing` (param-level) | 🟥 | 🟠 | Pas calculé. Pré-requis A-2 LLVM `alias.scope`. | `analysis/aliasing.rs` : pour chaque fn, calcule `AliasingMap : ParamId → AliasGroup`. Sortie utilisée par codegen pour `!alias.scope` + `!noalias` distincts. |
| H4 | `escape_param` (`nocapture`) | 🟥 | 🟠 | Pas calculé. Aujourd'hui codegen ne stamp pas `nocapture` sur les params. | `analysis/escape_param.rs` : étend `escape::collector` pour produire un bitmask par param. Codegen lit le bitmask. |
| H5 | `param_mutation` (`readonly`/`writeonly`) | 🟥 | 🟠 | Pas calculé. | `analysis/param_mutation.rs` similaire. |
| H6 | `loop_shape` (const_count + parallel) | 🟧 | 🟠 | Calculé `has_outer_continue` uniquement. Manque `const_count`, `parallel`. | Étendre `loop_shape::run`. |

### 2.3 -O1+ : émission LLVM timide

> **Lecture du code actuel** : `MetadataFlags` est `all_off()` pour tout opt level. `runtime_attrs::CATALOG` couvre 10 symboles sur ~25. Pas de TBAA hiérarchique. Pas de `target-features`. Plusieurs metadata classes vivent mais ne sont pas appelées depuis les helpers d'émission.

#### I — Metadata loads/stores (par instruction)

| ID | Bit | Statut | Sévérité | Diagnostic / Plan |
|----|------|--------|----------|------------|
| I1 | TBAA hiérarchique struct | 🟧 | 🔴 | Aujourd'hui flat-per-primitive (`tbaa.rs:11-29`). Les loads `s.field_a` et `s.field_b` portent le même tag → LLVM doit assumer aliasing → vectorize bloquée. **Plan** : `optimization/metadata/tbaa.rs` étendu — `StructTbaa { parent: Tag, offsets: HashMap<u32, Tag> }`. Construit Pass 1.5 (après decl_types, avant emit_bodies). Consommé par `mem::field::lower_field_load` / `lower_field_store`. |
| I2 | `!align N` sur loads/stores | 🟥 | 🟠 | Aucun load/store ne porte `!align` aujourd'hui. **Plan** : helper `align_md::attach(inst, align)` (le fichier existe — pas appelé). `typed_load` (cf §7) calcule `align = type_align(hir_ty)` via data layout. |
| I3 | `!dereferenceable N` sur loads ptr | 🟥 | 🟠 | Aucun load ptr ne porte `!dereferenceable`. **Plan** : sur les loads `HeapOwned<T>` / `Borrow<T>` / `ArenaRef<T>` ptr, attacher `!dereferenceable sizeof(T)`. Bloqué : `sizeof(T)` requiert `DataLayout`, déjà disponible via `TargetMachine`. |
| I4 | `!nonnull` sur loads ptr | 🟧 | 🟠 | Émis sur heap-ptr locals (`1f9e2949`). Manque sur Field/Index loads d'un struct.field qui est `own<T>`/`shared<T>`. **Plan** : étendre `nonnull_md::pointer_is_nonnull` pour reconnaître l'ownership porté par le champ (lit `type_layout.fields[i].ownership`). |
| I5 | `!range` sur loads Bool / RTTI tag | 🟧 | 🟡 | Bool + RTTI couverts. Manque Range-prouvé via `bounds::infer` (loads d'un Local dont `range = [a, b]` connu). **Plan** : `range_md::attach_int_range_from_bounds(scope, expr, inst)` — consulte la map. |
| I6 | `!invariant.load` sur vtable / RTTI table / string literal payloads | 🟧 | 🟡 | RTTI tag ok. Manque : `string_literal` loads (le `i8` data est constant), vtable lookups (gated dispatch virtuel, non impl). **Plan** : étendre `invariant_md::attach` aux call sites `expr/leaves/string_literal.rs`. |
| I7 | `!alias.scope` + `!noalias` (scoped) | 🟥 | 🟠 | Non émis. **Pré-requis** H3 `aliasing` analyse. **Plan** : créer `optimization/metadata/alias_scope.rs` ; consommé par `OptimizationDriver::finish_load`. |
| I8 | `!nontemporal` sur grands writes streaming | 🟥 | 🟡 | Non émis. **Plan** : sur `ArrayFill` / `ArrayCopy` de taille > 64 KB → tag. |
| I9 | `!annotation` (debug-info) | 🟥 | ⚪ | Reserved P3+. |

#### J — Function-level attributes

| ID | Attr | Statut | Sévérité | Diagnostic / Plan |
|----|------|--------|----------|------------|
| J1 | `nounwind` | 🟧 | 🟠 | Émis pour `is_native` ET `!may_throw`. Conservativement OK. **Manque** : `nounwind` sur les call-sites individuels (`set_attribute_at_call_site(call, "nounwind")`) quand le call cible est `may_throw=false` même si la fn courante est `may_throw=true`. **Plan** : à `lower_llvm_call`, après le `build_call`, lit `cg.hir.may_throw.contains(target_id)` et attache `nounwind` sur la call instruction. |
| J2 | `mustprogress` | 🟧 | 🟡 | Lu depuis `termination` (cf. declare.rs:91). Mais `termination` ne flippe `must_progress=true` qu'avec `will_return=true`, et ce dernier est conservatif (cf. H1). **Plan** : H1 d'abord. |
| J3 | `willreturn` | 🟧 | 🟡 | idem J2. |
| J4 | `memory(none/read/write)` | 🟧 | 🟠 | Stamped via `readnone` (legacy) car inkwell 0.5 n'a pas le builder typé. **Plan** : envelopper un `MemoryEffects` shim dans `optimization/attrs/memory.rs` qui appelle directement `llvm-sys::core::LLVMCreateEnumAttribute` quand disponible. |
| J5 | `cold` / `hot` | 🟥 | 🟡 | Pas émis. **Plan** : `cold` sur fns dont 100 % des call-sites sont dans des paths `throw` / `panic` / `unwind` ; `hot` sur fns dont call-frequency observée > seuil (heuristique-only sans profil — défaut off). |
| J6 | `inlinehint` | 🟩 | — | `alwaysinline` émis via `inline_decision`. `inlinehint` (soft) non — peu de valeur ajoutée. |
| J7 | `norecurse` | 🟥 | 🟡 | Pas émis. **Plan** : `analysis/call_graph.rs` calcule les fns hors-cycle, codegen stamp `norecurse`. |
| J8 | `target-features` (cpu features) | 🟥 | 🟠 | Pas émis. LLVM ne sait donc pas que `main` peut utiliser AVX2. **Plan** : sur `is_main` ou `simd_capabilities` non vide, attacher `target-features = "+avx2,..."`. |
| J9 | `frame-pointer = "none"` à -O3 | 🟥 | 🟡 | Pas émis. **Plan** : à -O3 sur fns non-throwing → `frame-pointer = "none"`. |

#### K — Parameter / return attributes

| ID | Attr | Statut | Sévérité | Diagnostic / Plan |
|----|------|--------|----------|------------|
| K1 | `nonnull` param | 🟩 | — | Stamped via `nullness::apply`. |
| K2 | `noundef` param | 🟩 | — | Stamped via `nullness::apply`. |
| K3 | `noalias` param | 🟩 | — | Stamped via `aliasing::apply` sur `own<T>`. |
| K4 | `nocapture` param | 🟥 | 🟠 | Pas émis. **Pré-requis** H4. |
| K5 | `readonly` / `writeonly` param | 🟥 | 🟠 | Pas émis. **Pré-requis** H5. |
| K6 | `dereferenceable(N)` param | 🟥 | 🟠 | Pas émis sur params ptr. **Plan** : sur `HeapOwned<T>` / `Borrow<T>` param → `dereferenceable(sizeof(T))`. |
| K7 | `align N` param | 🟥 | 🟡 | Pas émis sur params ptr. |
| K8 | `noalias` return (allocators) | 🟧 | 🟠 | Stamped via `runtime_attrs` sur malloc/calloc/huge_alloc/huge_calloc. **Manque** : `axle_arena_alloc_slow`, `axle_shared_alloc`, `axle_arena_allocate`. |

#### L — Intrinsics LLVM

| ID | Intrinsic | Statut | Sévérité | Diagnostic / Plan |
|----|------|--------|----------|------------|
| L1 | `@llvm.lifetime.start/end` | 🟧 | 🟠 | Émis function-scope (un start au début, un end à chaque exit). **Plan** : scope-précis — émettre `lifetime.start` à `let`, `lifetime.end` à fin de scope du binding. Réduit la pression sur le register allocator. |
| L2 | `@llvm.assume(cond)` | 🟥 | 🟠 | Pas émis. **Plan** : après `bounds_check_elim` réussit, émettre `assume(idx >= 0 && idx < len)` pour informer LLVM des passes suivantes. Idem après `null_check_elim` : `assume(ptr != null)`. |
| L3 | `@llvm.prefetch` | 🟥 | 🟡 | Pas émis. **Plan** : sur strided-access détecté (`loop_shape::strided`), insère `prefetch(arr + (i + STRIDE * AHEAD) * sizeof(elem))`. |
| L4 | `@llvm.fma.f64` (fused multiply-add) | 🟧 | 🟡 | LLVM le forme à -O1+ via `contract` fast-math flag (déjà émis). **Plan** : rien (laisse LLVM le faire). |
| L5 | `@llvm.ctlz.iN` / `@llvm.cttz.iN` / `@llvm.popcount.iN` | 🟥 | 🟡 | Pas émis depuis idiom recognition. **Plan** : `transforms/bit_intrinsic.rs` — détecte les boucles bit-count classiques et lower vers intrinsic. |
| L6 | `@llvm.umin.iN` / `umax.iN` / `smin.iN` / `smax.iN` | 🟥 | 🟡 | Pas émis. **Plan** : déjà `peephole` détecte `Ternary(a > b, a, b)` → `Builtin(Max)`. Étendre. |
| L7 | `@llvm.bswap.iN` | 🟥 | 🟡 | Pas émis. |
| L8 | `@llvm.global_ctors` / `global_dtors` | 🟥 | 🟠 | Pas émis. **Plan** : sur `axle_runtime_init` / `axle_runtime_shutdown` (cf MEMORY G-04). |

#### M — Allocator family (LLVM heap-aware passes)

> **C'est le levier le plus rentable sur -O2** : sans `allocsize` + `allockind` + `alloc_family`, LLVM ne traite pas `axle_arena_alloc_slow` / `axle_shared_alloc` / `axle_runtime_huge_alloc` comme des allocateurs. Conséquence : pas de DCE de l'alloc si le résultat n'est pas utilisé, pas de CSE de deux allocs identiques côte à côte, pas de hoist hors loop.

| Symbole | `allocsize(N)` | `allockind` | `alloc_family` | Aujourd'hui | Plan |
|---|---|---|---|---|---|
| `axle_arena_alloc_slow` | `(0)` | `"alloc,uninitialized"` | `"axle_arena"` | 🟥 | Ajouter row au CATALOG ; ajouter trois nouvelles colonnes à `RuntimeAttrSet`. |
| `axle_arena_allocate` (legacy) | `(0)` | `"alloc,uninitialized"` | `"axle_arena"` | 🟥 | idem. |
| `axle_shared_alloc` | `(0)` | `"alloc,zeroed"` | `"axle_shared"` | 🟥 | idem + `returns_noalias=true` (manque aussi). |
| `axle_runtime_huge_alloc` | `(0)` | `"alloc,uninitialized"` | `"axle_huge"` | 🟥 | idem. |
| `axle_runtime_huge_calloc` | `(0,1)` | `"alloc,zeroed"` | `"axle_huge"` | 🟥 | idem. |
| `axle_shared_free` | — | `"free"` | `"axle_shared"` | 🟥 | idem. |
| `malloc` | `(0)` | `"alloc,uninitialized"` | `"malloc"` | 🟧 (nounwind+returns_noalias+nofree) | Ajouter les 3 manquants. |
| `calloc` | `(0,1)` | `"alloc,zeroed"` | `"malloc"` | 🟧 | idem. |
| `free` | — | `"free"` | `"malloc"` | 🟧 | idem. |

**Note**: `nofree` reste à `false` sur `axle_refcount_decrement` (peut déclencher dtor + free).

#### N — Module-level / IR shape

| ID | Bit | Statut | Sévérité | Diagnostic / Plan |
|----|------|--------|----------|------------|
| N1 | `Linkage::Internal` default | 🟩 | — | Landed `12d2dfe7`. |
| N2 | `private unnamed_addr constant` strings | 🟩 | — | Landed `12d2dfe7`. |
| N3 | `!prof !{"branch_weights", cold, hot}` sur guards | 🟩 | — | Landed `f044c456`. |
| N4 | `!prof` sur catch dispatch / loop back-edge | 🟥 | 🟡 | Pas émis. **Plan** : back-edge tag avec `(cold=1, hot=99)` (boucle prise ~99 % du temps). |
| N5 | Pas de TLS pour `axle_arena_*` globals | 🟧 | 🟡 | Le code (`arena_globals`) crée les globals en non-TLS. Plan : ajouter `set_thread_local(true)` aux 3 globals. |

### 2.4 Récapitulatif gain attendu

| Phase | Périmètre | Gain estimé |
|---|---|---|
| Phase 3a (Bug fixes) | refcount free + drop insertion + String drop + ordering | leak évité (P0) |
| Phase 3b (HIR -O0) | dce étendu + cse + bce + nce + tail_call_elim + inline_trivial étendu + concat_batch | +6-15 % runtime |
| Phase 3c (HIR -O1+) | licm + scev_iv + loop_fusion + nrvo + move_propagate + reassoc | +8-25 % runtime |
| Phase 3d (LLVM annot) | TBAA hier. + align + dereferenceable + nonnull étendu + alias_scope + allocator family + cold/mustprogress câblé + target-features | +8-20 % à -O2 |
| Phase 3e (Loop hints) | unroll_count auto-hint + prefetch + parallel_accesses + vectorize.width | +5-15 % vectorize |
| **Total cumulé** | | **+30 à +75 % wallclock** |

---

## 3. Catalogue des bugs, redondances et responsabilités mal placées

### 3.1 Bugs critiques (S1 — leak / UB / wrong-data garantis)

| ID | Site | Bug | Repro | Fix |
|----|------|-----|-------|-----|
| **BUG-01** | `axle_codegen::alloc::refcount` | `refcount_dec` émet un appel `axle_refcount_decrement(ptr)` qui **retourne `i32` indiquant "le compteur a atteint 0 → caller doit free"**, mais le `i32` est **ignoré**. `axle_shared_free` jamais émis ⇒ **tout `shared<T>` fuit**. | `let s = shared T(...); /* s drop */` → memory profiler montre leak | Au site d'émission de `RefcountDec`, lit la valeur de retour et émet un `if (ret == 0) call axle_shared_free(ptr)`. Wrapper helper `emit_refcount_dec_and_maybe_free(cg, ptr)` dans `alloc/refcount.rs`. |
| **BUG-02** | `axle_sema::hir_builder::transforms` | **Aucune pass n'émet `RefcountDec`** au scope-exit des bindings `shared<T>`. Le HIR sort de sema sans drop instructions. | idem | Créer `transforms/drop_insert.rs` : pour chaque scope qui contient un binding `shared<T>`, insère `HirStmtKind::RefcountDec(Local(id))` à la fin du scope (avant `}`). Idem pour `HeapOwned<T>` non-escaping → insère `HirStmtKind::Free(Local(id))`. |
| **BUG-03** | `axle_runtime::marshal::AxleString` | `AxleString::from_rust` fait `libc::malloc` + copy. **Aucun `impl Drop`. Aucun symbole `axle_string_free` n'existe.** Toute native fn retournant String fuit. | `cwd()`, `args()`, `getenv()`, JSON serializers → leak garanti | (1) Ajouter `extern "C" fn axle_string_free(s: AxleString)` dans `axle_runtime/marshal.rs`. (2) `impl Drop for AxleString` qui le call. (3) Codegen : après chaque return-of-native-fn typé `String`, émettre `defer axle_string_free(result)`. |
| **BUG-04** | `axle_codegen::ctx::cleanup::mod` | Ordering divergent : clean exit fait `defers → cleanups → arena_reset` ; unwind exit fait `cleanups → defers → arena_reset`. Différence de sémantique observable entre `return` et `throw` (les defers et cleanups voient des états cohérents/incohérents selon le path). | `synchronized(mtx) { defer print("dropping"); throw new Error(); }` produit un ordre différent qu'un `return` | Unifier : **tous les paths** font `cleanups → defers → arena_reset`. Plan : refactor `ctx/cleanup/dispatch.rs::emit_exit` pour qu'il prenne une `ExitPath::{Clean, Unwind, Break, Continue}` et drive la sortie identique. |
| **BUG-05** | `axle_runtime::exception::placeholder` | Placeholder thread-local 24 bytes partagé pour TOUS les `axle_native_throw` → `e.message` et `e.code` lus comme `0`/`null` côté user qui `catch`. Silent wrong-data. | `try { native_fn_throwing() } catch (e) { print(e.message); }` → "" au lieu du vrai message | Allocate per-throw : `axle_native_throw(class_id, message, code)` alloue un Header refcount + Body via `axle_shared_alloc` ; le retour est l'AxleException ptr stocké dans la TLS `current_exception`. |
| **BUG-06** | `axle_runtime::memory::shared_alloc` | OOM dans `axle_shared_alloc` panic Rust au lieu d'invoquer `__axle_raise(OutOfMemoryError)`. | Build avec mem limit ulimit, alloc → process abort au lieu d'exception | Routes via `__axle_raise` à la place du panic. |
| **BUG-07** | `axle_sema::hir_builder::type_def` | Champs des classes parentes **non hérités** au moment du lowering : `class Child extends Parent { … }` perd les fields de `Parent`. | `class A { x: i32 } class B extends A { y: i32 } let b = new B(...); b.x` → E0014 | `type_def/class.rs` — après construction de `Class::fields`, ajoute en tête les fields de `super.fields` récursivement (à concat, pas à wrap dans un nested struct). |
| **BUG-08** | `axle_stdlib::ThreadPoolExecutor` | "Runnable not in metadata" — Interface `Runnable` absente du blob `stdlib_meta.bin`. | `new ThreadPoolExecutor()` → E0014 sur `Runnable` | `axle_stdlib/build.rs` ajoute Interfaces au blob bincode. |

### 3.2 Bugs structurels (S2 — comportement incorrect ciblé)

| ID | Site | Bug | Fix |
|----|------|-----|-----|
| **BUG-09** | `axle_sema/assignability::numeric_assignable` | i64 → i32 lossy accepté silencieusement en Return / CallArg / Ternary | Étendre `AssignableContext` avec `Return`, `CallArgument`, `Ternary` ; matcher lossy-strict. |
| **BUG-10** | `axle_sema::checks::ownership::flow::walk` | Tracker ne descend pas dans `Throw` body, `TryCatch` catches, `Synchronized` body, `SuperCall` args (audit MEMORY E-01..E-05 — partiellement landed ; vérifier le merge des fix). | Diff actuel : déjà landed pour Defer (`9871081c`), reste à valider pour les 4 autres. |
| **BUG-11** | `axle_sema::checks::flow::reachable_return` | Match exhaustif ignoré (audit C2). | `reachable_return::check_stmt` : si tous les arms terminent → terminate. |
| **BUG-12** | `axle_sema/bounds/infer` | Ne supporte que Add/Sub/Mul. Manque Div / Mod / Shift / cmp narrowing | Étendre `infer_range`. Débloque D1 NCE + D2 BCE. |
| **BUG-13** | `axle_sema::checks::exception_check` | `is_checked` est name-allowlist au lieu de walk hierarchie | Walk `class.parent` recursively jusqu'à trouver `Throwable` / `RuntimeException`. (Note : un audit antérieur dit que c'est déjà landed via `is_exception_class()` walk — à vérifier.) |
| **BUG-14** | `axle_codegen::loops::range` | `body_contains_outer_continue` ré-walk le HIR alors que `loop_shape.has_outer_continue` existe. Doublon. | Supprimer la fn locale, lire `cg.hir.loop_shapes.get(&stmt.id).map(\|s\| s.has_outer_continue)`. |
| **BUG-15** | `axle_codegen::alloc::heap::ctor_initializes_all_fields` | Ré-walk alors que `f.ctor_inits_all` existe. | Supprimer la fn, lire `f.ctor_inits_all`. |
| **BUG-16** | `axle_codegen::functions::arena_reset::function_body_uses_arena` | Ré-walk alors que `f.uses_arena` existe. | Supprimer la fn, lire `f.uses_arena`. |

### 3.3 Redondances (DRY)

| ID | Pattern | Sites | Helper proposé |
|----|---|---|---|
| **DRY-01** | `build_load(ty, ptr, name) + tbaa::attach_load(ctx, &loaded, ty)` | 7 sites (`mem/field`, `mem/index` ×2, `mem/struct_init`, `expr/leaves/locals` ×2, `expr/rtti`) | `typed_load(cg, hir_ty, ptr, info) -> Result<BasicValueEnum>` dans `mem/load_store.rs` ; attache TBAA + range + nonnull + dereferenceable + align en un seul appel |
| **DRY-02** | `build_store(ptr, value) + tbaa::attach_store` | 3 sites | `typed_store(cg, ptr, value, info) -> Result<()>` |
| **DRY-03** | `let ty = cg.types.get(ty_id)?; let layout = cg.layouts.get(ty_id)?; let inits_all = cg.fn_def.ctor_inits_all;` | 3 sites (`mem/struct_init`, `alloc/heap`, `expr/rtti`) | `ClassLowerCtx::resolve(cg, ty_id) -> Result<Self>` dans `ctx/class_lower.rs` |
| **DRY-04** | `let merge = builder.build_alloca(...); build_store(then); build_store(else); build_load(...);` | 7+ sites | `MergeAlloca<'ctx>` builder OU adopter `phi` LLVM (decision needed — phi est plus idiomatique LLVM mais cassé certaines situations cleanup-aware) |
| **DRY-05** | Diamond if-else avec 2 blocs (entry+then+else+merge) | 12+ sites | `Diamond<'ctx>` builder dans `ctx/llvm_helpers.rs::diamond` |
| **DRY-06** | `for f in &program.functions { if f.is_native { continue; } … }` | 8+ analyses + transforms | `HirProgram::iter_user_functions()` ; déjà landé (cf `program.rs`) — vérifier que toutes les analyses migrent vers ça |
| **DRY-07** | `walk_args_for_errors + make_error_placeholder` | 4 sites dans `expr/calls.rs` | `try_resolve_args_or_placeholder(cg, args)` |
| **DRY-08** | Append BB + position + return : `let bb = context.append_basic_block(fn, label); builder.position_at_end(bb); bb` | 30+ sites | `cg.append_bb(label) -> BasicBlock<'ctx>` dans `ctx/llvm_helpers.rs` |
| **DRY-09** | `if !is_terminated() { build_unconditional_branch(target)?; }` | 25+ sites | `cg.branch_if_live(target) -> Result<bool>` |
| **DRY-10** | `f.params.first().map(\|p\| p.id).unwrap_or_else(...)` → `current_this` | 4 sites | `f.kind.self_param() -> Option<ParamId>` |

### 3.4 Responsabilités mal placées

| ID | Site actuel | Problème | Responsabilité correcte |
|----|----|----|----|
| **RESP-01** | `axle_codegen/.../loops/range::body_contains_outer_continue` | Walk HIR depuis codegen | sema (`analysis::loop_shape.has_outer_continue`) — déjà calculé, codegen doit juste **lire** |
| **RESP-02** | `axle_codegen/.../alloc/heap::ctor_initializes_all_fields` | Walk HIR depuis codegen | sema (`analysis::ctor_init.ctor_inits_all`) — déjà calculé |
| **RESP-03** | `axle_codegen/.../functions/arena_reset::function_body_uses_arena` | Walk HIR depuis codegen | sema (`analysis::arena_usage.uses_arena`) — déjà calculé |
| **RESP-04** | `axle_codegen/.../nonnull_md::pointer_is_nonnull` | Re-match `HirType::HeapOwned\|HeapShared` etc. | sema doit stamper `is_nonnull: bool` sur les loads → codegen lit |
| **RESP-05** | `axle_codegen/.../range_md::attach_int_range` | Bornes hardcoded `[0, 0x110000)` pour Char | sema doit produire `range_per_node: HashMap<HirNodeId, IntRange>` |
| **RESP-06** | `axle_codegen/.../ops/srem_abs_peephole` (402 LOC) | Pattern HIR-side mais ici | Migrer vers `axle_sema/transforms/peephole.rs` (rewrite vers `Builtin::Abs`) — déjà fait pour abs (`abs_idiom.rs` landed). Vérifier qu'il n'y a plus de peephole résiduel côté codegen. |
| **RESP-07** | `axle_codegen/.../loops/idiom` (497 LOC) | Détecte memset/memcpy patterns côté codegen | Migrer côté sema (`transforms::array_idioms` — déjà landed). Vérifier que `loops/idiom` est supprimé. |
| **RESP-08** | `axle_sema/.../hir_builder/mod.rs` (365 LOC) | Pipeline hardcodé non configurable | Extraire `phases.rs` qui prend `PipelineConfig` ; `mod.rs` ≤ 100 LOC |
| **RESP-09** | `axle_codegen/.../ctx/emit_state.rs` (405 LOC) | God-struct | Splitter en `BindingState` / `ScopeStacks` / `BlockCaches` (3 fichiers) |
| **RESP-10** | `axle_codegen/.../ctx/lower_ctx.rs` (393 LOC) | God-struct côté sema | déjà partiellement splitté (`FunctionCtx` extrait), à finaliser |

### 3.5 Fichiers à splitter (> 400 LOC)

> Critère : fichier prod > 400 LOC OU prod < 400 mais ≥ 30 % de tests inline → split inline tests *only si* responsabilité multi-sujet.

| Fichier | LOC | Plan |
|---|---:|---|
| `axle_hir/src/program.rs` | 939 | → `program/{mod, function, parameter, analysis_fields, tests}.rs` |
| `axle_hir/src/visitor.rs` | 926 | → `visitor/{mod, walk, walk_mut, tests}.rs` |
| `axle_hir/src/expr.rs` | 690 | → `expr/{mod, lit, binop, control, leaves}.rs` |
| `axle_hir/src/stdlib_metadata.rs` | 621 | → `stdlib_metadata/{mod, prelude, classes, internal_roles}.rs` |
| `axle_hir/src/ty.rs` | 611 | → `ty/{mod, primitive, container, ownership}.rs` |
| `axle_sema/.../type_def.rs` | 537 | → `type_def/{mod, struct, class, interface, enum, alias}.rs` |
| `axle_sema/.../transforms/uninit_alloc.rs` | 515 | → `transforms/uninit_alloc/{mod, detect, rewrite, tests}.rs` |
| `axle_sema/.../transforms/inline_trivial.rs` | 513 | → `transforms/inline_trivial/{mod, decide, substitute, tests}.rs` |
| `axle_sema/.../transforms/monotonic_break.rs` | 496 | → `transforms/monotonic_break/{mod, pattern, rewrite, tests}.rs` |
| `axle_sema/.../stdlib_class/mod.rs` | 490 | → `stdlib_class/{mod, string, number, exception, handle, free_function, native_fn, type_ref}.rs` (les 4 derniers existent déjà — à rapatrier) |
| `axle_codegen/.../assignment/tests.rs` | 521 | → `tests/integration_assignment.rs` (externalisation) |
| `axle_codegen/src/lib.rs` | 474 (tests inline) | tests externalisés en `tests/integration.rs` |
| `axle_codegen/.../labels.rs` | 436 | → `labels/{mod, alloc, loops, exceptions, runtime}.rs` |
| `axle_codegen/.../ops/mod.rs` | 430 | → `ops/{mod, arith, cmp, bit, unary, float, cache}.rs` |
| `axle_sema/.../transforms/slot_class.rs` | 416 | → `transforms/slot_class/{mod, locals, params, escape_taint}.rs` |
| `axle_sema/.../hir_builder/types/mod.rs` | 424 | → `types/{mod, primitive, resolve, container}.rs` |
| `axle_sema/.../hir_builder/tables.rs` | 415 | → `tables/{mod, ids, signatures, methods}.rs` |
| `axle_codegen/.../ctx/emit_state.rs` | 405 | → `ctx/emit_state/{mod, bindings, scope_stacks, block_caches, try_scope}.rs` |
| `axle_codegen/.../loops/range.rs` | 398 | → `loops/range/{mod, pattern, compare, induction, idiom_hook}.rs` |
| `axle_sema/.../hir_builder/ctx/lower_ctx.rs` | 393 | → finaliser le split `lower_ctx` + `function_ctx` (déjà partiellement fait) |
| `axle_sema/.../analysis/may_throw.rs` | 391 | → `analysis/may_throw/{mod, seed, fixpoint, call_graph}.rs` |
| `axle_sema/.../stmt/loops.rs` | 387 | → `stmt/loops/{mod, for_loop, for_of, while_stmt, do_while}.rs` |
| `axle_codegen/.../expr/control.rs` | 383 | → `expr/control/{mod, ternary, if_expr, block_expr, null_coalesce}.rs` |
| `axle_codegen/.../ctx/program_codegen.rs` | 382 | → `ctx/{program_cg, module_cg}.rs` |
| `axle_codegen/.../loops/auto_hint/strided.rs` | 373 | → `loops/auto_hint/strided/{mod, detect, hint}.rs` |
| `axle_sema/.../transforms/strength_reduce.rs` | 368 | → `transforms/strength_reduce/{mod, mul_to_shl, self_linear, tests}.rs` |
| `axle_sema/.../transforms/peephole.rs` | 364 | → `transforms/peephole/{mod, arith, bit, cmp, bool, tests}.rs` |
| `axle_sema/.../checks/exception_check.rs` | 354 | → `checks/exception_check/{mod, infer, propagate, validate, tests}.rs` |
| `axle_codegen/.../mem/index.rs` | 367 | → `mem/index/{mod, gep, bounds_check, load, store}.rs` |
| `axle_codegen/.../expr/match_expr.rs` | 361 | → `expr/match_expr/{mod, scrutinee, arms, dispatch}.rs` |
| `axle_codegen/.../aggregates/mod.rs` | 362 | → `aggregates/{mod, init_const_struct}.rs` |
| `axle_codegen/.../alloc/heap.rs` | 346 | → `alloc/heap/{mod, build, ctor, dispatch}.rs` |

**Total estimé** : ~25 splits prioritaires (P0-P2) sur ~5 sem de travail mécanique.

### 3.6 Dossiers à reclasser

| Dossier actuel | Problème | Cible |
|---|---|---|
| `hir_codegen/optimization/` (13 fichiers plats) | Mélange metadata + attrs + intrinsics | `optimization/{metadata, attrs, intrinsics}/` |
| `hir_codegen/expr/` (14 fichiers plats) | Tout sortie ensemble | `expr/{arith, ctrl, leaves, calls}/` |
| `hir_codegen/ctx/` (10+ fichiers/dossiers) | Trop dispersé | `ctx/{state, lower, cleanup, stacks, helpers}/` |
| `hir_builder/transforms/` (12 fichiers) | Manque sous-groupement par phase | `transforms/{phase_a_scalar, phase_b_alloc, phase_c_elim, phase_d_check_elim, phase_e_ctrl_flow, phase_f_annot}/` |
| `hir_builder/util/` | Dépotoir non thématique | Flatten ou split par thème |


---

## 4. Architecture corrigée

### 4.1 Vue d'ensemble — préservée, raffinée

```
┌──────────────────────────────────────────────────────────────────┐
│                       axle_cli (L7 — binary)                      │
│   commands/{build, run, check, doc, fmt, repl}.rs                 │
└─────────┬──────────────────────────────────────────┬─────────────┘
          │                                          │
          ▼                                          ▼
┌──────────────────────┐                ┌──────────────────────────┐
│   axle_doc (L5)      │                │      axle_lsp (L5)        │
│  extract/{parse_doc, │                │  (incremental sema reuse) │
│  render_doc}.rs      │                │                          │
└──────────────────────┘                └──────────────────────────┘
          │                                          │
          └────────────────┬─────────────────────────┘
                           │
                           ▼
┌──────────────────────────────────────────────────────────────────┐
│                  axle_codegen (L5 — HIR → LLVM)                  │
│                                                                  │
│   pipeline/{decl_types, declare_fns, emit_bodies}.rs             │
│   optimization/                                                  │
│     ├─ metadata/  {tbaa, range_md, nonnull_md, invariant_md,     │
│     │              align_md, dereferenceable_md, alias_scope_md, │
│     │              branch_weights, nontemporal}                  │
│     ├─ attrs/     {fn_attrs, runtime_attrs, inline_hint,         │
│     │              memory_effects, param_attrs/}                 │
│     ├─ intrinsics/{lifetime, fast_math, prefetch, assume,        │
│     │              tail_call, global_ctors}                      │
│     └─ driver.rs  (OptimizationDriver : façade)                  │
│   ctx/                                                           │
│     ├─ state/     {emit_state, bindings, scope_stacks,           │
│     │              block_caches}                                 │
│     ├─ lower/     {program_cg, module_cg}                        │
│     ├─ cleanup/   (existing — préservé)                          │
│     ├─ stacks/    (loop, defer, try_catch, cleanup, …)           │
│     └─ helpers/   {llvm_helpers, class_lower, load_store,        │
│                    diamond, merge_alloca}                        │
│   expr/                                                          │
│     ├─ arith/     {int, float, string}                           │
│     ├─ ctrl/      {match_expr, if_expr, ternary,                 │
│     │              block_expr, null_coalesce}                    │
│     ├─ leaves/    (existing — préservé)                          │
│     ├─ calls/     {dispatch, purity, post_call}                  │
│     ├─ casts.rs                                                  │
│     ├─ rtti.rs                                                   │
│     └─ dispatcher.rs (façade, exhaustif)                         │
│   stmt/  alloc/  aggregates/  mem/  exceptions/                  │
│   loops/ concurrency/ runtime/ builtins/                         │
│   functions/{declare, emit_body, bind_params, return_policy,     │
│              main_prologue}.rs                                   │
│   binary/{linker, object, lib_lookup}.rs                         │
│   compiler.rs config.rs labels/* errors/*                        │
└─────────────────────────┬────────────────────────────────────────┘
                          │  (NO axle_sema dep, NO axle_ast dep)
┌─────────────────────────▼────────────────────────────────────────┐
│                  axle_sema (L4 — AST → HIR)                      │
│                                                                  │
│   pipeline/{orchestration, options, sort_errors}.rs              │
│   hir_builder/                                                   │
│     ├─ ctx/       {lower_ctx, function_ctx, snapshot, callable}  │
│     ├─ passes/    {preregister_ids, preregister_signatures,      │
│     │              lower_decls}                                  │
│     ├─ stmt/      …                                              │
│     ├─ expr/      …                                              │
│     ├─ type_def/  {mod, struct, class, interface, enum, alias}   │
│     ├─ stdlib_class/                                             │
│     ├─ checks/                                                   │
│     │    ├─ ownership/{mutate, flow/}                            │
│     │    ├─ flow/    {bare_return, bool_condition,               │
│     │    │           break_continue, reachable_return}           │
│     │    ├─ exception_check/                                     │
│     │    ├─ return_type, range_check, double_await               │
│     │    └─ unsupported_features                                 │
│     ├─ transforms/                                               │
│     │    ├─ phase_a_scalar/    {const_fold, const_propagate,     │
│     │    │                      copy_propagate, peephole,        │
│     │    │                      reassoc, strength_reduce,        │
│     │    │                      abs_idiom}                       │
│     │    ├─ phase_b_alloc/     {escape/, inline_trivial,         │
│     │    │                      inline_size_based, drop_insert}  │
│     │    ├─ phase_c_elim/      {dce, dse, cse, licm, gvn,        │
│     │    │                      uninit_alloc, monotonic_break,   │
│     │    │                      tail_call_elim}                  │
│     │    ├─ phase_d_check_elim/{bounds_check_elim,               │
│     │    │                      null_check_elim,                 │
│     │    │                      overflow_check_elim,             │
│     │    │                      refcount_elision}                │
│     │    ├─ phase_e_ctrl_flow/ {array_idioms, loop_unroll,       │
│     │    │                      loop_fusion, scev_iv,            │
│     │    │                      enum_switch, try_drop}           │
│     │    ├─ phase_f_annot/     {slot_class, nrvo}                │
│     │    └─ pipeline.rs        (TransformsToggle, run_*)         │
│     └─ analysis/  {may_throw, tail_call, purity, termination,    │
│                    arena_usage, ctor_init, loop_shape,           │
│                    main_signature, param_abi_attrs,              │
│                    inline_decision, aliasing, escape_param,      │
│                    param_mutation, last_use, call_graph,         │
│                    dominator}                                    │
│   bounds/         {infer, propagate, range_map}                  │
│   null_propagate.rs   null_scope.rs                              │
│   assignability/  {mod, rules}                                   │
│   pretty/         {hir_dump}                                     │
│   error/          {msg/, diag, code}                             │
└─────────────────────────┬────────────────────────────────────────┘
                          │
┌─────────────────────────▼────────────────────────────────────────┐
│                       axle_hir (L3 — domain)                     │
│                                                                  │
│   program/{mod, function, parameter, analysis_fields}            │
│   visitor/{mod, walk, walk_mut}                                  │
│   expr/{mod, lit, binop, control, leaves}                        │
│   stmt.rs  ty/{primitive, container, ownership}                  │
│   ids.rs  ops.rs  pattern.rs  builtins.rs                        │
│   naming/{mod, exception_class, builtin_class, ctor}             │
│   analysis.rs (PurityInfo, TerminationInfo, AliasingMap, …)      │
│   indices.rs  stdlib_metadata/                                   │
└──────────────────────────────────────────────────────────────────┘
                          │
   ┌──────────────────────┼────────────────────────────────────┐
   │                      │                                    │
   ▼                      ▼                                    ▼
┌─────────────┐   ┌───────────────┐                  ┌─────────────────┐
│ axle_ast    │   │ axle_diagnost.│                  │ axle_common      │
│ (L2)        │   │ (L3)          │                  │ (L0 — leaf)      │
└─────────────┘   └───────────────┘                  │   abi/symbol     │
   │                      │                          │   limits         │
   ▼                      │                          │   ids            │
┌─────────────┐           │                          │   SimdCaps       │
│ axle_parser │           │                          │   OwnershipKind  │
│ (L2)        │           │                          └─────────────────┘
└─────────────┘           │                                    ▲
   │                      │                                    │
   ▼                      │                                    │
┌─────────────┐           ▼                          ┌─────────────────┐
│ axle_lexer  │      (terminal)                      │ axle_runtime     │
│ (L2)        │                                      │ (L1 — staticlib) │
└─────────────┘                                      │  arena.rs        │
                                                     │  refcount.rs     │
                                                     │  exception.rs    │
                                                     │  memory.rs       │
                                                     │  marshal.rs      │
                                                     │  mutex.rs        │
                                                     │  thread.rs       │
                                                     │  ffi.rs          │
                                                     └─────────────────┘
                                                              ▲
                                                              │
                                                     ┌─────────────────┐
                                                     │ axle_stdlib     │
                                                     │ (L5)            │
                                                     │  axle/*.axle    │
                                                     │  native/*.rs    │
                                                     └─────────────────┘
```

**Légende** :
- `→` import / dépend de
- `═` re-export
- `▲▼` direction de dépendance (lecture du bas vers le haut)
- `pipeline/` : la phase orchestrale est nommée et a son propre dossier (avant : éparpillé sur `mod.rs` 365 LOC)
- `transforms/phase_*/` : les passes sont rangées par phase canonique du pipeline (avant : 12 fichiers plats)
- `optimization/{metadata, attrs, intrinsics}/` : classification stricte (avant : 13 fichiers plats au même niveau)

### 4.2 Schéma du flux sema corrigé

```
                          ┌────────────────────┐
                          │   AST (frozen)     │
                          └─────────┬──────────┘
                                    │
                                    ▼
   ┌────────────────────────────────────────────────────────────┐
   │   pipeline::orchestration::build_with_ctx(ast, opts)       │
   └────────────────────────────┬───────────────────────────────┘
                                │
            ┌───────────────────┼───────────────────────────────┐
            │                   │                               │
            ▼                   ▼                               │
   ┌────────────────┐  ┌──────────────────┐                    │
   │ Phase 0        │  │ Phase 1          │                    │
   │ synthesis      │  │ preregister      │                    │
   │ ──────────────│  │ ──────────────  │                    │
   │ prelude        │  │ ids              │                    │
   │ imports        │  │ signatures       │                    │
   └────────┬───────┘  │ lower_decls      │                    │
            │          └────────┬─────────┘                    │
            │                   │                              │
            └─────► [ ctx.naming.ids.freeze() ]                │
            └─────► [ program.next_node_id sync ]              │
                                │                              │
                                ▼                              │
   ┌────────────────────────────────────────────────┐         │
   │ Phase 2 — checks structurels                   │         │
   │   • unsupported_features (E0700-E0706)         │         │
   └────────────────────┬───────────────────────────┘         │
                        │                                      │
                        ▼                                      │
   ┌────────────────────────────────────────────────┐         │
   │ Phase 3a — transforms pre-check                │         │
   │   TransformsToggle::for_opt_level(N)           │         │
   │   ─────────────────────────────────────────   │         │
   │   Phase A — Scalar simplifs                    │         │
   │     const_fold → const_propagate → peephole    │         │
   │     → strength_reduce → reassoc                │         │
   │   Phase B (alloc-half) — escape_promote        │         │
   └────────────────────┬───────────────────────────┘         │
                        │                                      │
                        ▼                                      │
   ┌────────────────────────────────────────────────┐         │
   │ Phase 4 — checks bloquants (rule-based)        │         │
   │   ownership (mutate + flow)                    │         │
   │   exception_check                              │         │
   │   flow (break_continue, bool_cond, reachable)  │         │
   │   return_type   range_check   double_await     │         │
   └────────────────────┬───────────────────────────┘         │
                        │                                      │
                        ▼                                      │
   ┌────────────────────────────────────────────────┐         │
   │ Phase 5 — analyses (pre-elim, post-check)      │         │
   │   bounds::infer → bounds::propagate            │         │
   │   null_propagate                               │         │
   │   may_throw → tail_call                        │         │
   │   purity → termination → arena_usage           │         │
   │   ctor_init → loop_shape → main_signature      │         │
   │   param_abi_attrs → inline_decision            │         │
   │   aliasing → escape_param → param_mutation     │         │
   │   last_use → call_graph → dominator (lazy)     │         │
   └────────────────────┬───────────────────────────┘         │
                        │                                      │
                        ▼                                      │
   ┌────────────────────────────────────────────────┐         │
   │ Phase 3b — transforms post-check               │         │
   │   ─────────────────────────────────────────   │         │
   │   Phase B (inline-half) — inline_trivial,      │         │
   │     inline_size_based, drop_insert             │         │
   │   Phase C — elim & restructuring               │         │
   │     dce → dse → cse → licm → gvn               │         │
   │     uninit_alloc → monotonic_break             │         │
   │     tail_call_elim                             │         │
   │   Phase D — check elim                         │         │
   │     bounds_check_elim → null_check_elim        │         │
   │     overflow_check_elim → refcount_elision     │         │
   │   Phase E — control-flow / idiom               │         │
   │     array_idioms → loop_unroll → loop_fusion   │         │
   │     scev_iv → enum_switch → try_drop           │         │
   │   Phase F — final annotation                   │         │
   │     slot_class → nrvo                          │         │
   └────────────────────┬───────────────────────────┘         │
                        │                                      │
                        ▼                                      │
   ┌────────────────────────────────────────────────┐         │
   │ Phase 6 — sortie                               │         │
   │   #[cfg(debug)] assert_well_formed             │         │
   │   #[cfg(debug)] validate_references            │         │
   │   sort_errors                                  │         │
   └────────────────────┬───────────────────────────┘         │
                        │                                      │
   ┌────────────────────▼───────────────────┐                 │
   │                                        │                 │
   ▼                                        ▼                 │
 Ok(HirProgram)                     Err(Vec<SemanticError>)   │
                                                              │
                                                              │
   Note : entre Phase 5 et Phase 3b, plusieurs résultats      │
   d'analyse sont consommés par les transforms.               │
   bounds::infer alimente bounds_check_elim ;                 │
   null_propagate alimente null_check_elim ;                  │
   may_throw alimente try_drop ;                              │
   dominator alimente cse + licm ;                            │
   tail_call alimente tail_call_elim.                         │
```

### 4.3 Schéma du flux codegen corrigé

```
                          ┌────────────────────┐
                          │   HirProgram       │
                          │   (immutable)      │
                          └─────────┬──────────┘
                                    │
                                    ▼
   ┌────────────────────────────────────────────────────────────┐
   │   ProgramCodegen::new(ctx, name, meta, hir)               │
   │       ↓                                                    │
   │   pipeline::compile(cg, hir)                              │
   └────────────────────────────┬───────────────────────────────┘
                                │
   ┌────────────────────────────┼───────────────────────────────┐
   │                            │                               │
   │  Pass 0 — pipeline::decl_types::run(cg, hir)                │
   │  ─────────────────────────────────────────                  │
   │  topo sort on type-dep graph                                │
   │  for each (TypeId, def):                                    │
   │    Struct  → opaque_struct_type + set_body(fields)          │
   │    Class   → idem + RTTI tag i32 slot                       │
   │    Enum    → discriminant struct                            │
   │    Alias   → no LLVM decl                                   │
   │    Interface → no LLVM decl (vtable later)                  │
   │                                                              │
   │  Pass 0.5 — optimization::tbaa::build_tree(cg, hir)         │
   │  ────────────────────────────────────────────────           │
   │  builds TbaaTree hierarchical from type defs                 │
   │  caches per-(StructId, field_idx) → TbaaTag                  │
   │  consumed by mem/field load+store                            │
   │                                                              │
   │  Pass 1 — pipeline::declare_fns::run(cg, hir)               │
   │  ──────────────────────────────────────────                  │
   │  for each f in hir.functions:                                │
   │    functions::declare(cg, f)                                 │
   │      ↓                                                       │
   │      ├─ effective_return = f.effective_return_type           │
   │      ├─ fn_ty = type_mapper.function_type(...)               │
   │      ├─ llvm_fn = module.add_function(name, fn_ty,           │
   │      │                                Linkage::Internal)    │
   │      ├─ inline_hint::apply_if_trivial   (lit f.inline_hint) │
   │      ├─ fn_attrs::apply                                      │
   │      ├─ param_attrs::apply_all          (legacy + nullness  │
   │      │                                   + aliasing +       │
   │      │                                   nocapture +        │
   │      │                                   readonly/writeonly│
   │      │                                   + dereferenceable +│
   │      │                                   align)              │
   │      ├─ apply_nounwind_if_pure          (lit may_throw)     │
   │      ├─ apply_purity_attrs              (lit purity)        │
   │      ├─ apply_termination_attrs         (lit termination)   │
   │      ├─ apply_target_features           (lit simd_caps)     │
   │      ├─ apply_norecurse_if_acyclic      (lit call_graph)    │
   │      └─ apply_cold_if_throw_only        (lit call_graph)    │
   │    if is_runtime_extern:                                     │
   │      runtime_attrs::apply(symbol, llvm_fn)                   │
   │        → emit allocsize/allockind/alloc_family               │
   │                                                              │
   │  [ BARRIÈRE : mcg.freeze_functions() ]                       │
   │  [ BARRIÈRE : indices = TypeIndices::compute(hir) ]          │
   │                                                              │
   │  Pass 2 — pipeline::emit_bodies::run(cg, hir)               │
   │  ──────────────────────────────────────────                  │
   │  for each (i, f) in hir.functions:                           │
   │    if f.is_native: continue                                  │
   │    functions::emit_body(cg, i, f)                            │
   │      ↓                                                       │
   │      ├─ entry_bb = ctx.append_basic_block(llvm_fn, "entry")  │
   │      ├─ builder.position_at_end(entry_bb)                    │
   │      ├─ EmitFnCtx::new(cg)  ← RAII reset                     │
   │      │     cg.opt_driver = OptimizationDriver::new(cg, f)   │
   │      ├─ bind_params(cg, llvm_fn, f)                          │
   │      │   for each param: if SlotClass::Alloca → alloca+store │
   │      │                   if SlotClass::Direct → direct SSA   │
   │      │   emit lifetime.start scope-precis per alloca         │
   │      ├─ stmt::dispatcher::lower_block_or_tail(cg, f)        │
   │      │     ↓ ↓ ↓ recursive dispatch on HirStmtKind variants │
   │      ├─ if !cg.current_block_is_terminated():                │
   │      │     return_policy::emit_default_return(cg, f)        │
   │      ├─ opt_driver::finish_function(cg)                      │
   │      │     emit lifetime.end for all stack slots             │
   │      └─ EmitFnCtx::drop  ← reset bindings + caches + scopes  │
   │                                                              │
   │  Pass 3 — module.run_passes(opt_level)  (LLVM IR passes)    │
   │  ────────────────────────────────────────────────────       │
   │  if opt_level >= O1:                                         │
   │    cf compiler::run_ir_passes(module)                        │
   │    via PassBuilderOptions, target machine + features         │
   │                                                              │
   │  Pass 4 — TargetMachine::write_to_file(...)                  │
   │  ─────────────────────────────────────────                   │
   │  Object emission                                             │
   │                                                              │
   │  Pass 5 — binary/linker (lld subprocess)                     │
   │  ──────────────────────────────────                          │
   │  link with libaxle_runtime.a + libaxle_stdlib.a              │
   └──────────────────────────────────────────────────────────────┘
```

### 4.4 Schéma des responsabilités (sema décide, codegen lit)

```
┌──────────────────────────────────────────────────────────────────┐
│                                                                  │
│   SEMA — DÉCIDE                       CODEGEN — LIT              │
│   ───────────────                     ────────────────           │
│                                                                  │
│   transforms/escape/                                              │
│     → HirExprKind::ArenaAlloc  ────►  alloc/arena_inline          │
│     → HirExprKind::StackAlloc  ────►  alloc/stack                 │
│                                                                  │
│   analysis/may_throw                                              │
│     → HirProgram.may_throw    ────►  functions/declare            │
│       (FunctionId set)                  apply_nounwind_if_pure    │
│                                ────►  exceptions/post_call_check  │
│                                          skip_poll                │
│                                                                  │
│   analysis/purity                                                 │
│     → HirProgram.purity       ────►  functions/declare            │
│       (PurityInfo)                      apply_purity_attrs        │
│                                                                  │
│   analysis/termination                                            │
│     → HirProgram.termination  ────►  functions/declare            │
│       (TerminationInfo)                 apply_will_return         │
│                                         apply_mustprogress        │
│                                                                  │
│   analysis/tail_call                                              │
│     → HirProgram.tail_call_sites ──►  expr/calls                  │
│       (HirNodeId set)                   set_tail_call(true)       │
│                                                                  │
│   analysis/arena_usage                                            │
│     → HirFunction.uses_arena  ────►  functions/return_policy      │
│                                         emit_arena_reset_if_used  │
│                                                                  │
│   analysis/ctor_init                                              │
│     → HirFunction.ctor_inits_all ──►  alloc/heap                  │
│                                         skip_memset_zero_if_all   │
│                                                                  │
│   analysis/loop_shape                                             │
│     → HirForOfStmt.has_outer_continue ──►  loops/range            │
│                                                                  │
│   analysis/main_signature                                         │
│     → HirFunction.effective_return_type ──►  functions/declare    │
│                                                                  │
│   analysis/param_abi_attrs                                        │
│     → HirParameter.abi_attrs (nonnull, noundef) ──►              │
│         optimization/param_attrs/nullness                         │
│                                                                  │
│   analysis/inline_decision                                        │
│     → HirFunction.inline_hint ────►  optimization/inline_hint     │
│                                                                  │
│   analysis/aliasing  (NEW)                                        │
│     → HirProgram.aliasing     ────►  optimization/alias_scope_md  │
│                                                                  │
│   analysis/escape_param  (NEW)                                    │
│     → HirProgram.escape_params ───►  optimization/param_attrs/    │
│                                         nocapture                 │
│                                                                  │
│   analysis/param_mutation  (NEW)                                  │
│     → HirProgram.param_mutation ──►  optimization/param_attrs/    │
│                                         readonly/writeonly        │
│                                                                  │
│   bounds/infer + bounds/propagate                                 │
│     → HirProgram.elided_bounds_checks (NEW HashSet<HirNodeId>) ─►│
│         mem/index  skip_bounds_check                              │
│     → also feeds:                                                 │
│         optimization/range_md   (typed!)                          │
│         optimization/assume     (post-elim)                       │
│                                                                  │
│   null_propagate                                                  │
│     → HirProgram.elided_null_checks (NEW HashSet<HirNodeId>) ───►│
│         mem/field  skip_null_check                                │
│         optimization/assume                                       │
│                                                                  │
│   analysis/call_graph  (NEW)                                      │
│     → HirProgram.acyclic_fns ────►  functions/declare             │
│                                         apply_norecurse           │
│                                                                  │
│   analysis/last_use  (NEW)                                        │
│     → HirProgram.last_use_sites ───►  transforms/move_propagate  │
│         (sema-internal, codegen ne lit pas directement)           │
│                                                                  │
│   analysis/dominator  (NEW)                                       │
│     → DominatorTree per fn ────────►  transforms/cse, licm       │
│         (sema-internal, partagé entre passes)                     │
│                                                                  │
└──────────────────────────────────────────────────────────────────┘
```

**Règle invariante** : aucune flèche de droite-vers-gauche. Codegen ne pousse jamais d'information vers sema.

### 4.5 Schéma de l'OptimizationDriver

```
                  ┌──────────────────────────────────┐
                  │   EmitFnCtx::new(cg)             │
                  │   ──────────────────────         │
                  │   driver = OptimizationDriver:: │
                  │     new(cg, f)                  │
                  └──────────────┬───────────────────┘
                                 │
                ┌────────────────┼──────────────────┬─────────────┐
                │                │                  │             │
                ▼                ▼                  ▼             ▼
       ┌────────────────┐ ┌────────────┐  ┌────────────────┐ ┌───────────┐
       │ tbaa: &TbaaTree│ │ fp_mode    │  │ lifetime       │ │ scope-md  │
       │ (Pass 0.5)     │ │ (HirFn)    │  │ tracker        │ │ caches    │
       └────────────────┘ └────────────┘  └────────────────┘ └───────────┘
                                 │
                                 ▼
              ┌──────────────────────────────────────────┐
              │ Public API consumed by emit helpers      │
              │                                          │
              │  finish_load(inst, LoadInfo)             │
              │    └─ TBAA + range + nonnull +           │
              │       dereferenceable + align +          │
              │       invariant.load + alias.scope       │
              │                                          │
              │  finish_store(inst, StoreInfo)           │
              │    └─ TBAA + align + nontemporal +       │
              │       alias.scope                        │
              │                                          │
              │  finish_call(call_site, CallInfo)        │
              │    └─ tail_call + cold + nounwind        │
              │       (per-site override)                │
              │                                          │
              │  finish_fp(inst)                         │
              │    └─ fast-math flags from fp_mode       │
              │                                          │
              │  finish_branch(br_inst, BranchProfile)   │
              │    └─ branch_weights !prof               │
              │                                          │
              │  finish_alloca(slot, hir_local)          │
              │    └─ lifetime.start + register slot     │
              │                                          │
              │  finish_function() → Result<()>          │
              │    └─ emit all lifetime.end's            │
              │                                          │
              └──────────────────────────────────────────┘

```

### 4.6 Pipeline transforms HIR — opt level differentiation

```
                         TransformsToggle::for_opt_level
                         ───────────────────────────────

   level=0 (CLI default)    level=1                level=2 / 3
   ──────────────────────   ───────────────────    ──────────────────────
   const_fold       ✓       + cse                  + licm
   const_propagate  ✓       + tail_call_elim       + scev_iv
   copy_propagate   ✓       + nrvo                 + loop_fusion
   peephole         ✓       + reassoc              + loop_unroll
   strength_reduce  ✓       + inline_size_based    + gvn
   escape_promote   ✓                              + devirt
   inline_trivial   ✓                              + lock_elide
   slot_class       ✓                              + outline_cold
   dce              ✓
   dse              ✓
   uninit_alloc     ✓
   monotonic_break  ✓
   bounds_check_elim✓
   null_check_elim  ✓
   refcount_elision ✓
   drop_insert      ✓   (always — required for correctness)
   array_idioms     ✓
   abs_idiom        ✓
   try_drop         ✓
   enum_switch      ✓

   Lsp preset                    Stdlib preset
   ──────────                    ─────────────
   inline_trivial: false         is_stdlib_module: true
   dce:            false         (suppress E0014 for implicit
   peephole:       false          exception types)
   strength_reduce:false
   const_propagate:false
```

**Logique du level differentiation** :
- **-O0** : doit déjà rivaliser avec C++ -O0. Toutes les passes qui ne nécessitent pas d'analyse coûteuse (cse intra-block, bce, nce, dce, propagation) sont **on**. Le coût compile-time est borné.
- **-O1** : ajoute les passes qui nécessitent un DominatorTree (cse cross-block, licm) et la passe tail_call_elim qui change le shape du HIR.
- **-O2/-O3** : ajoute les passes coûteuses (gvn, scev_iv) + déclenche les passes loop (unroll, fusion). À -O3 l'inliner est plus agressif.


---

## 5. Plan algorithmique — arbre d'appel exhaustif

> **Formalisme.** Indentation = profondeur d'appel. `→` = appel direct. `?` = conditionnel. `*` = boucle. `‖` = parallèle/disjoint. `[I]` = invariant à respecter. `[F]` = condition d'échec.

### 5.1 Sema — `analyze_with_opts(ast, opts)`

```
analyze_with_opts(ast: &Program, opts: AnalyzeOptions) -> Result<HirProgram, Vec<SemanticError>>
└─ pipeline::orchestration::build(ast, opts)
   │
   ├─ ctx = LowerCtx::from_opts(opts)
   │  (per-program state initialisée — naming.ids vide, errors=[], program=HirProgram::new())
   │
   ├─ Phase 0 — synthesis::run(ctx, ast)
   │  ├─ synthesis::prelude::synthesize(ctx)
   │  │  ├─ * for free_fn in stdlib_meta.prelude.free_functions
   │  │  │  └─ stdlib_class::synthesize_named(ctx, name, span)
   │  │  │     ├─ ? if class-shaped → register_synthetic_class(ctx, name, fields, methods)
   │  │  │     ├─ ? if free-fn-shaped → register_synthetic_free_function(ctx, name, sig)
   │  │  │     └─ ? if native-fn → register_native_fn(ctx, name, sig, throws)
   │  │  └─ build prelude visibility (each prelude id visible by short name)
   │  └─ synthesis::imports::synthesize(ctx, ast)
   │     └─ * for use_decl in ast.declarations.iter().filter(UseDecl)
   │        ├─ util::use_tree::collect_bindings(tree) → Vec<(alias, original)>
   │        └─ * for (alias, original) in bindings
   │           └─ stdlib_class::synthesize_named(ctx, original, span)
   │
   ├─ Phase 1 — passes::run(ctx, ast)
   │  ├─ passes::preregister_ids(ctx, ast)            [I1]
   │  │  ├─ * for decl in ast.declarations
   │  │  │  ├─ ? StructDecl   → naming.ids.types_by_name.insert(name, fresh_type_id())
   │  │  │  ├─ ? ClassDecl    → idem + ctor_of(name) → fresh_function_id()
   │  │  │  ├─ ? InterfaceDecl → idem
   │  │  │  ├─ ? EnumDecl     → idem
   │  │  │  ├─ ? TypeAliasDecl → idem
   │  │  │  └─ ? FunctionDecl → naming.ids.functions_by_name.insert(name, fresh)
   │  │  └─ stubs pushed into program.functions / program.types at the same indices
   │  ├─ passes::preregister_signatures(ctx, ast)     [I2]
   │  │  └─ * for fn_decl in ast (incl. class methods + ctor + dtor)
   │  │     ├─ params = lower_param_types(fn_decl.params, ctx)
   │  │     ├─ ret_ty = resolve_type(fn_decl.return_type, ctx)
   │  │     └─ naming.sigs.fn_return_types.insert(fn_id, ret_ty)
   │  └─ passes::lower_declarations(ctx, ast)          [I3]
   │     └─ * for decl in ast.declarations
   │        ├─ ? TypeDecl  → type_def::lower_type(ctx, decl)
   │        │              → fills program.types[type_id]
   │        └─ ? FunctionDecl → function::lower_function(ctx, decl)
   │                          → fills program.functions[fn_id]
   │                          └─ scope::with_function_scope(ctx, fn_id, |ctx| {
   │                                bind params, current_locals, lower body
   │                             })
   │
   ├─ ── BARRIÈRE : ctx.naming.ids.freeze() ──     [I4]
   ├─ ── BARRIÈRE : ctx.program.next_node_id ──    [I5]
   │
   ├─ errors = ctx.take_errors()
   ├─ ? if !errors.is_empty() → goto early_exit
   │
   ├─ Phase 2 — checks::unsupported_features::check(program, errors)
   │  └─ HirVisit walks program
   │     ├─ ? HirExprKind::Lambda          → E0700 + span
   │     ├─ ? HirExprKind::AsyncBlock      → E0701 + span
   │     ├─ ? HirCallTarget::Import        → E0702 + span
   │     ├─ ? HirStmtKind::TryResources    → E0703 + span
   │     ├─ ? HirStmtKind::Unset           → E0704 + span
   │     ├─ ? HirStmtKind::NestedItem(Type)→ E0705 + span
   │     └─ ? HirExprKind::Global          → E0706 + span (NEW)
   │
   ├─ Phase 3a — transforms::pipeline::run_pre_check(program, cfg)
   │  ├─ Phase A — scalar simplifs
   │  │  ├─ ? cfg.const_fold       → transforms::const_fold::fold_program(program)
   │  │  ├─ ? cfg.const_propagate  → transforms::const_propagate::run(program)  (NEW)
   │  │  ├─ ? cfg.copy_propagate   → transforms::copy_propagate::run(program)   (NEW)
   │  │  ├─ ? cfg.peephole         → transforms::peephole::run(program)
   │  │  │                          → transforms::abs_idiom::run(program)
   │  │  │                          → transforms::array_idioms::run(program)
   │  │  ├─ ? cfg.strength_reduce  → transforms::strength_reduce::run(program)
   │  │  └─ ? cfg.reassoc          → transforms::reassoc::run(program)          (NEW)
   │  └─ Phase B (alloc-half)
   │     └─ ? cfg.escape_promote   → transforms::escape::promote_stack_allocations(program)
   │
   ├─ Phase 4 — checks bloquants
   │  ├─ checks::ownership::check(program, errors)
   │  │  ├─ checks::ownership::mutate::check(program, errors)            → E0281
   │  │  └─ checks::ownership::flow::check(program, errors)
   │  │     └─ * for fn in program.iter_user_functions()
   │  │        └─ flow::check_function(fn, errors)
   │  │           └─ fixpoint(max OWNERSHIP_FIXPOINT_ITERS=8) over BindingKey states
   │  │              ├─ visit_stmt :
   │  │              │  ├─ * Throw          → consume(operand)
   │  │              │  ├─ * TryCatch       → fork+merge state per branch
   │  │              │  ├─ * Synchronized   → recurse body
   │  │              │  ├─ * Defer          → register deferred consume
   │  │              │  ├─ * SuperCall      → consume(this)
   │  │              │  └─ * Common         → as before
   │  │              └─ visit_expr :
   │  │                 ├─ * Call(method)   → apply_call_consume(receiver + args)
   │  │                 ├─ * Call(ctor)     → apply_call_consume(args)
   │  │                 ├─ * Index, Field   → derive sub-binding state
   │  │                 └─ * Assign(lv, e)  → consume(e) + assign(lv)
   │  │              → E0501 / E0504 / E0505 / E0506 / E0508 / E0509
   │  ├─ checks::exception_check::check(program, errors)                  → E0005
   │  │  └─ uses is_exception_class() (structural walk parent chain)
   │  ├─ checks::flow::check(program, errors)
   │  │  ├─ checks::flow::break_continue::check                           → E0008
   │  │  ├─ checks::flow::bool_condition::check                           → E0001
   │  │  ├─ checks::flow::bare_return::check                              → E0013
   │  │  └─ checks::flow::reachable_return::check                         → E0001
   │  │     └─ now handles Switch + Match + TryCatch all-arms terminate
   │  ├─ checks::return_type::check(program, errors)                       → E0001
   │  │  └─ uses assignability::numeric_assignable with proper AssignableContext per site (FIX BUG-09)
   │  ├─ checks::range_check::check(program, errors)                       → E0517
   │  └─ checks::double_await::check(program, errors)                      → E0510
   │
   ├─ Phase 5 — analyses (read-only)
   │  ├─ bounds::infer::infer_program(program)
   │  │  └─ * for fn in user
   │  │     └─ build IntRangeMap : HirNodeId → IntRange
   │  │     └─ supports Add/Sub/Mul/Div/Mod/Shift/Cast (extended) (FIX BUG-12)
   │  ├─ bounds::propagate::propagate_program(program)
   │  │  └─ propagates ranges through if/loop merges, narrows on cmp
   │  ├─ null_propagate::propagate_program(program)
   │  ├─ analysis::may_throw::compute(program)
   │  │  ├─ build seed_set (fns with throws clause OR direct Throw stmt)
   │  │  ├─ build call_graph + inverse_call_graph
   │  │  └─ fixpoint worklist on inverse_call_graph → HirProgram.may_throw
   │  ├─ analysis::tail_call::compute(program)
   │  │  └─ scan_block for Return(Some(Call(_))) → HirProgram.tail_call_sites
   │  ├─ analysis::purity::run(program)
   │  │  ├─ * for fn in user
   │  │  │  └─ classify_function(fn) — extended (FIX H2):
   │  │  │     ├─ if body has only arith/bit/cmp → MemoryEffect::None
   │  │  │     ├─ if has Field/Index reads only → MemoryEffect::ReadOnly
   │  │  │     ├─ if reads via Param.field only → MemoryEffect::ArgMemRead
   │  │  │     ├─ if writes via Param.field only → MemoryEffect::ArgMemWrite
   │  │  │     └─ else → MemoryEffect::Unknown
   │  ├─ analysis::termination::compute(program)
   │  │  └─ classify_function(fn) — extended (FIX H1):
   │  │     ├─ if body has only `for i in 0..const` loops → will_return=true
   │  │     ├─ else if has self_call → will_return=false
   │  │     └─ else → will_return=true
   │  ├─ analysis::arena_usage::compute(program)
   │  │  └─ * for fn → fn.uses_arena = scan(body, ArenaAlloc)
   │  ├─ analysis::ctor_init::run(program)
   │  ├─ analysis::loop_shape::run(program)
   │  │  └─ also fills const_count, parallel (NEW)
   │  ├─ analysis::main_signature::run(program)
   │  ├─ analysis::param_abi_attrs::run(program)
   │  ├─ analysis::inline_decision::run(program)
   │  ├─ analysis::aliasing::compute(program)            (NEW)
   │  │  └─ HirProgram.aliasing : per-fn AliasingMap
   │  ├─ analysis::escape_param::compute(program)        (NEW)
   │  │  └─ HirProgram.escape_params : per-fn ParamEscapeMask
   │  ├─ analysis::param_mutation::compute(program)      (NEW)
   │  │  └─ HirProgram.param_mutation : per-fn ParamMutationMask
   │  ├─ analysis::last_use::compute(program)            (NEW, lazy — only if level >= 1)
   │  ├─ analysis::call_graph::compute(program)          (NEW)
   │  │  └─ also populates acyclic_fns + scc
   │  └─ ? if level >= 1:
   │     └─ analysis::dominator::compute(program)        (NEW, shared resource for cse + licm)
   │
   ├─ Phase 3b — transforms::pipeline::run_post_check(program, cfg)
   │  ├─ Phase B (inline-half)
   │  │  ├─ ? cfg.inline_trivial    → transforms::inline_trivial::run(program)
   │  │  │                            (extended: 1-3 stmt bodies)
   │  │  ├─ ? cfg.inline_size_based → transforms::inline_size_based::run(program)  (NEW)
   │  │  └─                          transforms::drop_insert::run(program)          (NEW, FIX BUG-02)
   │  │                              [insertion of RefcountDec + Free at scope exit]
   │  ├─ Phase C — elim & restructuring
   │  │  ├─ ? cfg.dce               → transforms::dce::run(program)         (extended: dead-store + dead-branch)
   │  │  ├─ ? cfg.dse               → transforms::dse::run(program)         (NEW)
   │  │  ├─ ? cfg.cse               → transforms::cse::intra_block::run(program)    (NEW)
   │  │  │   ? cfg.cse + dom        → transforms::cse::dom_based::run(program)      (NEW, -O1+)
   │  │  ├─ ? cfg.licm              → transforms::licm::run(program)         (NEW, -O1+, lit dominator)
   │  │  ├─ ? cfg.gvn               → transforms::gvn::run(program)          (NEW, -O2+)
   │  │  ├─ ? cfg.uninit_alloc      → transforms::uninit_alloc::run(program)
   │  │  ├─ ? cfg.monotonic_break   → transforms::monotonic_break::run(program)
   │  │  └─ ? cfg.tail_call_elim    → transforms::tail_call_elim::run(program)      (NEW)
   │  ├─ Phase D — check elim
   │  │  ├─ ? cfg.bounds_check_elim → transforms::bounds_check_elim::run(program)   (NEW)
   │  │  │   └─ * for each Index expr :
   │  │  │      ├─ idx_range = bounds::infer::lookup(expr.idx)
   │  │  │      ├─ arr_len_range = bounds::propagate::lookup_array_len(expr.receiver)
   │  │  │      └─ if idx_range.lo >= 0 && idx_range.hi < arr_len_range.lo :
   │  │  │         program.elided_bounds_checks.insert(expr.id)
   │  │  ├─ ? cfg.null_check_elim   → transforms::null_check_elim::run(program)     (NEW)
   │  │  │   └─ * for each ptr deref:
   │  │  │      ├─ if null_propagate.is_known_nonnull(node) :
   │  │  │      └─ program.elided_null_checks.insert(node_id)
   │  │  ├─ ? cfg.overflow_check_elim → transforms::overflow_check_elim::run(program) (NEW)
   │  │  └─ ? cfg.refcount_elision  → transforms::refcount_elision::run(program)    (NEW)
   │  ├─ Phase E — control-flow / idiom
   │  │  ├─ ? cfg.scev_iv           → transforms::scev_iv::run(program)             (NEW, -O1+)
   │  │  ├─ ? cfg.loop_unroll       → transforms::loop_unroll::run(program)         (NEW, -O2+)
   │  │  ├─ ? cfg.loop_fusion       → transforms::loop_fusion::run(program)         (NEW, -O2+)
   │  │  ├─ ? cfg.enum_switch       → transforms::enum_switch::run(program)         (NEW)
   │  │  └─ ? cfg.try_drop          → transforms::try_drop::run(program)            (NEW)
   │  └─ Phase F — final annot
   │     ├─ ? cfg.slot_class        → transforms::slot_class::run(program)
   │     └─ ? cfg.nrvo              → transforms::nrvo::run(program)                (NEW, -O1+)
   │
   ├─ Phase 6 — sortie
   │  ├─ #[cfg(debug_assertions)] program.assert_well_formed()
   │  ├─ #[cfg(debug_assertions)] program.validate_references()
   │  ├─ ? errors.is_empty() → Ok(program)
   │  └─ ? else              → sort_errors(&mut errors) → Err(errors)
   │
   └─ early_exit: sort_errors(&mut errors) → Err(errors)
```

**Invariants** :
- **[I1]** Après preregister_ids : pour toute déclaration top-level, son `name → id` est dans `naming.ids` ; `program.functions` / `program.types` ont des stubs aux indices correspondants.
- **[I2]** Après preregister_signatures : tout `FunctionId` enregistré a une entrée dans `naming.sigs.fn_return_types`.
- **[I3]** Après lower_declarations : tout stub a été remplacé par un `HirFunction` ou `HirTypeDef` complet ; `current_locals` drainé ; `program.next_node_id` reflète tous les ids alloués.
- **[I4]** Après freeze : aucun `IdTable::insert_*` ne peut plus réussir. Les passes 2-6 ne touchent plus aux noms.
- **[I5]** `program.next_node_id` ≥ tous les `HirNodeId.0` existants ; chaque inliner doit le faire avancer.
- **[I-analyses-pure]** Les analyses Phase 5 sont read-only sur `program.functions[*].body` et write-only sur `program.<analysis_field>`.
- **[I-transforms-ordered]** Les transforms Phase 3b suivent l'ordre canonique A→B→C→D→E→F ; chaque pass peut être désactivée mais l'ordre ne change pas.
- **[I-drop-insert-always]** `drop_insert` est **toujours** exécuté (même à -O0) car requis pour la correction.

**Conditions d'échec** :
- **[F1]** Une variante de `HirExprKind` / `HirStmtKind` ajoutée sans MAJ du dispatcher exhaustif : compile error.
- **[F2]** Une `IdTable` mutée après freeze : panic (assert).
- **[F3]** `assert_well_formed` ou `validate_references` échoue : panic en debug.
- **[F4]** Un check sema émet une erreur : push dans `errors`, jamais d'abort. Phase 3b ne s'exécute alors pas.
- **[F5]** Une analyse Phase 5 trouve un fact contradictoire (e.g. `idx_range.lo > arr_len_range.hi`) : ne signale pas — c'est la responsabilité du check sema (bounds_check) en Phase 4.

### 5.2 Codegen — `compile_hir_to_module_with_meta(hir, ctx, name, meta)`

```
compile_hir_to_module_with_meta(hir, ctx, name, meta) -> Result<Module>
└─ ProgramCodegen::new(ctx, name, meta, hir)
   ├─ Target::initialize_native(InitializationConfig::default())  [F1]
   ├─ ctx.create_module(name)
   ├─ module.set_triple(default_triple)
   ├─ ctx.create_builder()
   ├─ HirTypeMapper::new(ctx).set_stdlib_handle_classes(...)
   └─ → ProgramCodegen { mcg, hir, indices: lazy, state: empty, opt_driver: None }
│
▼
pipeline::compile(cg, hir) -> Result<(), Vec<CodegenError>>
│
├─ Pass 0 — pipeline::decl_types::run(cg, hir)
│  └─ topo_sort_types(hir.types) → ordered_types
│  └─ * for (type_id, def) in ordered_types
│     ├─ ? Struct → ctx.opaque_struct_type(name).set_body(field_types, packed=false)
│     ├─ ? Class  → idem + add_trailing_rtti_tag_slot(i32)
│     ├─ ? Enum   → discriminant_struct({i32, [u8; N]})
│     ├─ ? TypeAlias → no LLVM decl
│     └─ ? Interface → no LLVM decl (vtable later)
│
├─ Pass 0.5 — optimization::tbaa::build_hierarchical_tree(cg, hir)  (NEW)
│  ├─ tbaa.root = ctx.metadata_node([!"axle_root"])
│  ├─ * for primitive in I8|I16|I32|I64|F32|F64|Bool|Char|Ptr
│  │  └─ tbaa.leaves[prim] = ctx.metadata_node([prim_label, root, 0])
│  └─ * for struct in hir.types
│     └─ struct_node = ctx.metadata_node([!"struct.<name>", root])
│        * for (idx, field) in struct.fields.iter().enumerate()
│           ├─ field_tbaa = leaves[field_kind(field.ty)]
│           └─ tbaa.struct_offsets[(struct_id, idx)] = field_tbaa
│
├─ Pass 1 — pipeline::declare_fns::run(cg, hir)
│  └─ * for f in hir.functions
│     └─ functions::declare(cg, f)                                  [F2]
│        ├─ effective_ret = f.effective_return_type                 (read)
│        ├─ fn_ty = type_mapper.function_type(effective_ret, params)
│        ├─ llvm_fn = module.add_function(name, fn_ty,
│        │     ? if f.is_main || f.is_ffi_export → External
│        │     : Internal)
│        ├─ inline_hint::apply_if_trivial(cg, llvm_fn, f)           (read inline_hint)
│        ├─ fn_attrs::apply(cg, llvm_fn, f)
│        ├─ param_attrs::apply_all(cg, llvm_fn, f.params)
│        │    ├─ legacy::apply         (read @noalias annot)
│        │    ├─ nullness::apply       (read abi_attrs: nonnull, noundef)
│        │    ├─ aliasing::apply       (read OwnershipKind::Owned → noalias)
│        │    ├─ nocapture::apply      (read escape_params bitmask)  (NEW)
│        │    ├─ readonly_writeonly::apply (read param_mutation)     (NEW)
│        │    ├─ dereferenceable::apply (read ty layout)             (NEW)
│        │    └─ align::apply          (read ty alignment)            (NEW)
│        ├─ apply_nounwind_if_pure(cg, llvm_fn, f)                  (read may_throw)
│        ├─ apply_purity_attrs(cg, llvm_fn, f)                      (read purity)
│        │    ├─ MemoryEffect::None → memory(none) → "readnone"
│        │    ├─ MemoryEffect::ReadOnly → memory(read) → "readonly"  (NEW)
│        │    ├─ MemoryEffect::ArgMemRead → memory(argmem: read)     (NEW)
│        │    ├─ no_free → "nofree"
│        │    └─ no_sync → "nosync"
│        ├─ apply_termination_attrs(cg, llvm_fn, f)                 (read termination)
│        │    ├─ will_return → "willreturn"
│        │    └─ must_progress → "mustprogress"
│        ├─ apply_target_features(cg, llvm_fn, f)                   (read simd_caps)  (NEW)
│        ├─ apply_norecurse_if_acyclic(cg, llvm_fn, f)              (read call_graph) (NEW)
│        ├─ apply_cold_if_throw_path(cg, llvm_fn, f)                (read call_graph) (NEW)
│        ├─ ? if is_runtime_extern :
│        │    runtime_attrs::apply(cg, symbol, llvm_fn)
│        │      ├─ basic attrs (nounwind, noreturn, …)
│        │      ├─ allocsize(N)          (NEW)
│        │      ├─ allockind("…")        (NEW)
│        │      ├─ alloc_family("…")     (NEW)
│        │      └─ returns_noalias       (NEW for arena_alloc_slow, shared_alloc)
│        └─ mcg.declare_function(llvm_fn)        (assert !frozen)
│
├─ ── BARRIÈRE : indices = TypeIndices::compute(hir) ──
├─ ── BARRIÈRE : mcg.freeze_functions() ──               [I-frozen]
│
└─ Pass 2 — pipeline::emit_bodies::run(cg, hir)
   └─ * for (i, f) in hir.functions.iter().enumerate()
      ├─ ? f.is_native → continue
      └─ functions::emit_body(cg, i, f)                              [F3]
         ├─ entry_bb = ctx.append_basic_block(llvm_fn, LL_ENTRY_BB)
         ├─ builder.position_at_end(entry_bb)
         ├─ EmitFnCtx::new(cg, f)                            // RAII reset
         │     ├─ cg.state.bindings.entry_block = Some(entry_bb)
         │     ├─ cg.state.bindings.current_this  = f.kind.self_param().map(|p| p.0)
         │     ├─ cg.state.bindings.current_class = f.kind.class().map(|t| t.0)
         │     └─ cg.opt_driver = Some(OptimizationDriver::new(cg, f))   (NEW)
         ├─ functions::bind_params(cg, llvm_fn, f)
         │     * for param in f.params
         │        ├─ ? param.slot_class == SlotClass::Direct → store SSA in state.bindings
         │        └─ ? else → alloca + store + opt_driver.finish_alloca(slot, param)
         ├─ cg.state.scopes.defer_stack.push(Vec::new())
         ├─ stmt::dispatcher::lower_block_or_tail(cg, f)
         │     │   (exhaustif sur HirStmtKind)
         │     ├─ * Return(opt_e)        → stmt::return_stmt::lower
         │     ├─ * Expression(e)        → expr::dispatcher::lower_expr_value
         │     ├─ * VariableDecl(d)      → stmt::var_decl::lower
         │     ├─ * If(s)                → stmt::if_stmt::lower
         │     ├─ * While(s) / DoWhile / ForLoop → stmt::loops::*
         │     ├─ * ForOf‖ForIn          → loops::lower_for_iter
         │     │                              (factored : 1 lower fn for both)
         │     ├─ * Switch(s)            → stmt::switch_stmt::lower
         │     ├─ * Break / Continue     → stmt::break_continue::lower
         │     ├─ * Block(b)             → stmt::block::lower
         │     ├─ * Throw(e)             → exceptions::throw::lower
         │     ├─ * Free(e)              → alloc::free::lower
         │     ├─ * RefcountDec(e)       → alloc::refcount::lower_dec   (NEW)
         │     │                              + check return + maybe call axle_shared_free (FIX BUG-01)
         │     ├─ * TryCatch(s)          → exceptions::try_catch::lower
         │     ├─ * Synchronized(s)      → runtime::synchronized::lower
         │     ├─ * Defer(inner)         → register in defer_stack
         │     ├─ * SuperCall(args)      → expr::super_call::lower
         │     ├─ * NestedItem(Function) → functions::nested::lower
         │     ├─ * TryResources         → internal_err(LEAKED_PAST_SEMA)  [F4]
         │     ├─ * Unset                → internal_err(LEAKED_PAST_SEMA)  [F4]
         │     ├─ * NestedItem(Type)     → internal_err(LEAKED_PAST_SEMA)  [F4]
         │     └─ * Error                → internal_err(HIR_STMT_ERROR_REACHED_CODEGEN)  [F4]
         │
         │       (expression dispatch — exhaustif sur HirExprKind)
         │       ├─ * Literals (IntLiteral, FloatLiteral, BoolLiteral, CharLiteral, StringLiteral, NullLiteral) → expr::leaves::*
         │       ├─ * Bindings (Local, Param, ThisExpr) → expr::leaves::*
         │       ├─ * ArithBinary / BitBinary / CmpBinary / LogicBinary → ops::*
         │       │   then opt_driver.finish_fp(inst) if fp
         │       ├─ * Unary → ops::unary
         │       ├─ * Call(target, args) → expr::calls::lower_llvm_call
         │       │   ├─ args = lower_args(cg, args)
         │       │   ├─ if hir.tail_call_sites.contains(expr.id):
         │       │   │   set_tail_call(true)
         │       │   ├─ call_site = build_call(...)
         │       │   ├─ ? if callee_may_throw: exceptions::post_call_check::emit
         │       │   └─ opt_driver.finish_call(call_site, info)
         │       ├─ * Assignment → assignment::*
         │       ├─ * If / Match / Ternary / Block / NullCoalesce → expr::control::*
         │       ├─ * Cast → expr::casts
         │       ├─ * Aggregates (StructInit, TupleInit, ArrayInit, ArrayRepeat) → aggregates::*
         │       │   then opt_driver.finish_store for each field
         │       ├─ * Memory (Field, Index, Deref, Ref, &local) → mem::*
         │       │   uses typed_load helper (DRY-01)
         │       │   then opt_driver.finish_load
         │       ├─ * HeapAlloc / StackAlloc / ArenaAlloc / SharedAlloc → alloc::*
         │       ├─ * RefcountInc → alloc::refcount::lower_inc
         │       ├─ * Range / RangeValue → expr::range_value
         │       ├─ * Async (AsyncBlock) → internal_err(LEAKED_PAST_SEMA)  [F4]
         │       ├─ * Lambda → internal_err(LEAKED_PAST_SEMA)  [F4]
         │       ├─ * Global → internal_err(LEAKED_PAST_SEMA)  [F4]
         │       ├─ * RTTI (IsType, AsType, ClassOf) → expr::rtti
         │       └─ * Error → internal_err(HIR_EXPR_ERROR_REACHED_CODEGEN)  [F4]
         │
         ├─ ? if !cg.current_block_is_terminated():
         │     functions::return_policy::emit_default_return(cg, f, &eff_ret)
         │       ├─ emit exit chain (NEW unified ordering, FIX BUG-04):
         │       │    cleanups → defers → arena_reset
         │       ├─ ? if f.uses_arena → emit axle_arena_reset
         │       └─ build_return(default_value_for(eff_ret))
         ├─ cg.state.scopes.defer_stack.pop()
         ├─ cg.opt_driver.finish_function()     // emits lifetime.end
         └─ EmitFnCtx::drop  → bindings.reset + caches.reset + scopes.reset
```

**Invariants codegen** :
- **[I-frozen]** À l'entrée de Pass 2, `mcg.functions` est figé (assert).
- **[I-exhaustive]** `dispatch_expr` et `dispatch_stmt` sont exhaustifs sans `_ =>` ; vérifié au compile-time.
- **[I-labels]** Tous les noms BB / valeurs LLVM viennent de `labels::*`.
- **[I-abi]** Tous les symboles runtime FFI viennent de `axle_common::abi::symbol::*`.
- **[I-emit-state-clean]** À fin `EmitFnCtx::drop`, `state` est égal à `EmitState::default()`. Assert en debug.
- **[I-opt-driver-coverage]** Toute load / store / call / branch / fp op passe par `opt_driver.finish_*`. Vérifié par grep CI (`tools/check_emit_via_driver.sh`).

**Conditions d'échec** :
- **[F1]** `Target::initialize_native` échoue → `internal_err(LLVM_NATIVE_TARGET_INIT)`.
- **[F2]** `decl_types` ou `declare_fns` échoue → erreur accumulée, Pass 2 skipped.
- **[F3]** `emit_body` échoue → erreur accumulée, on continue avec les fns suivantes.
- **[F4]** Variante HIR `Lambda` / `AsyncBlock` / `Import` / `Global` / `TryResources` / `Unset` / `NestedItem(Type)` / `Error` rencontrée : `internal_err(LEAKED_PAST_SEMA)` (sema *aurait dû* filtrer).
- **[F5]** Tout `assert_per_function_state_clean` détecte un leak → debug_assert.

### 5.3 Plan algorithmique — passes critiques nouvelles

#### 5.3.1 `drop_insert` (correction, toujours actif)

```
Pour chaque fonction non-native :
  Pour chaque scope (de la plus interne vers la plus externe) :
    bindings_in_scope = scope.locals.filter(ty in {HeapOwned, HeapShared})
    Pour chaque path-de-sortie du scope (fall-through, break, continue, return, throw) :
      exit_stmts = []
      Pour binding in bindings_in_scope (LIFO order, allocation reverse) :
        match binding.ty :
          HeapOwned   → exit_stmts.push(Free(Local(binding.id)))
          HeapShared  → exit_stmts.push(RefcountDec(Local(binding.id)))
      insert exit_stmts before the terminator

Invariants :
  - shared<T> drop n'a lieu qu'aux scope-exits naturels.
  - les paths d'exception (Throw) routent vers les mêmes exit_stmts via cleanup_stack.
  - aucune double-drop : binding marqué consumed n'est pas droppé.
```

#### 5.3.2 `bounds_check_elim` (D2)

```
Pré-requis : bounds::infer + bounds::propagate already ran.

Pour chaque expression Index dans le HIR (walk en visit-only) :
  let receiver = &expr.receiver
  let idx      = &expr.idx
  let arr_len_range = match receiver.ty :
    Array { size: Static(n) }      → IntRange::exact(n)
    Array { size: Dynamic }        → bounds::propagate::lookup_array_len(receiver)
    HeapOwned<Array<_>>            → bounds::propagate::lookup_array_len(receiver)
    HeapShared<Array<_>>           → bounds::propagate::lookup_array_len(receiver)
    _                              → IntRange::unknown()
  let idx_range = bounds::infer::infer_range(idx)
  if idx_range.lo >= 0 && idx_range.hi < arr_len_range.lo :
    program.elided_bounds_checks.insert(expr.id)

Côté codegen — mem/index/bounds_check.rs :
  if cg.hir.elided_bounds_checks.contains(&expr.id) :
    skip the icmp + br + abort emit
    optionally emit @llvm.assume(idx >= 0 && idx < len) for LLVM downstream
```

#### 5.3.3 `null_check_elim` (D1)

```
Pré-requis : null_propagate ran.

Pour chaque expression Field, Index, Deref, MethodCall sur ptr :
  receiver_node = expr.receiver
  if null_propagate.is_known_nonnull(receiver_node.id) :
    program.elided_null_checks.insert(receiver_node.id)

Conditions known-nonnull :
  - Local issu de HeapAlloc / SharedAlloc / ArenaAlloc et non-réassigné.
  - Param ty in {HeapOwned, HeapShared, Borrow, ArenaRef}.
  - this dans Method/Constructor/Destructor.
  - flow narrowing : after `if (x != null) { /* ici x non-null */ }`.
  - récursivement : `x.a.b` où `x.a` est known-nonnull.
```

#### 5.3.4 `cse` intra-bloc (A7)

```
Pour chaque function non-native :
  Pour chaque block (en pre-order) :
    value_table : HashMap<CanonicalForm, HirNodeId> = empty
    Pour chaque stmt dans block.stmts :
      walk expressions bottom-up :
        if expr.is_pure() :
          key = canonical_form(expr)
          if let Some(canonical_id) = value_table.get(&key) :
            // expr est redondante — substituer par une référence à un Local frais
            let fresh_local = program.next_local_id()
            // step 1 : si pas déjà fait, hoist canonical en VariableDecl en tête de block
            hoist_canonical_to_local(canonical_id, fresh_local)
            // step 2 : remplacer expr par Local(fresh_local)
            expr.kind = HirExprKind::Local(fresh_local)
          else :
            value_table.insert(key, expr.id)

canonical_form(expr) :
  - Tri opérandes pour ops commutatifs (Add, Mul, And, Or, Eq, Ne).
  - Hash récursif sur arbre normalisé.
  - Inclusion HirType pour désambigüer.
  - Return None pour les non-pures (Calls non-readonly, allocations, etc.) :
    elles ne sont pas CSEables.

is_pure(expr) :
  - Literals / Locals / Params / This : true
  - ArithBinary / BitBinary / CmpBinary / Unary / Cast : si opérandes purs
  - Field / Index : si receiver pur ET aucun write intervenant (conservative : false intra-block si tout write)
  - Call(target, args) :
    - target_purity = hir.purity.get(target.fn_id)
    - target_purity.memory_effect in {None, ReadOnly} → true si args purs
    - else false
```

#### 5.3.5 `licm` (B1)

```
Pré-requis : DominatorTree calculé (analysis::dominator).

Pour chaque function :
  Pour chaque loop (While / DoWhile / ForLoop / ForOf / ForIn) :
    pre_header = get_or_create_preheader(loop)
    loop_mutated_set = scan_loop_body(loop) → Set<LocalId | FieldId>
    Pour chaque expr inside loop body, walk top-down :
      if is_loop_invariant(expr, loop_mutated_set) :
        if can_be_safely_hoisted(expr) :
          fresh_id = program.next_local_id()
          ty = expr.ty.clone()
          pre_header.stmts.push(VariableDecl {
              local: fresh_id,
              ty,
              init: Some(expr.clone()),
              mutability: Const,
          })
          // remplace expr in-place
          expr.kind = HirExprKind::Local(fresh_id)

is_loop_invariant(expr, loop_mutated_set) :
  match &expr.kind :
    Literal     : true
    Local(id) | Param(id) : !loop_mutated_set.contains(id)
    ArithBinary | BitBinary | CmpBinary | Unary | Cast | Logic :
      all_operands_invariant(expr)
    Call(target, args) :
      purity_safe(target) && all args invariant
    Field(rcv, _) | Index(rcv, _) :
      is_loop_invariant(rcv) && !loop_mutated_set.contains_field_or_index(rcv)
    _ : false

can_be_safely_hoisted(expr) :
  - No exception throwable (lookup may_throw on callees).
  - No alloc (would change semantics of OOM if pre-header doesn't run).
  - For Field/Index : no aliasing with loop writes.
```

#### 5.3.6 `tail_call_elim` (F3)

```
Pour chaque function f auto-récursive :
  tail_calls = HirProgram.tail_call_sites filter belongs to f
  if tail_calls.empty :
    continue

  // Wrap body in `loop { … continue avec params réassignés … }`
  param_locals = []
  for p in f.params :
    fresh_local = program.next_local_id()
    param_locals.push(fresh_local)
    // Prepend `let fresh_local : p.ty = p` to body
    body.stmts.insert(0, VariableDecl { local: fresh_local, init: Param(p.id), ... })

  // Wrap body in loop
  body.stmts = vec![InfiniteLoop {
    body: body.stmts (with rewrites below)
  }]

  // Rewrite each Return(Some(Call(self, args))) in tail_calls :
  for tc in tail_calls :
    walk to find tc.node_id
    replace with :
      // assign each arg back to its param_locals[i]
      stmts.push(Assign(param_locals[0], args[0]))
      ...
      stmts.push(Continue)
  
  // Rewrite each Return(Some(e)) where e is not the self-call :
    replace with `break with e`
```

#### 5.3.7 `refcount_elision` (C1)

```
Pré-requis : drop_insert a déjà tourné. Tous les RefcountInc et RefcountDec sont présents dans le HIR.

Pour chaque function body :
  // 1. Identifier les AliasGroups
  alias_groups : Vec<AliasGroup> = build_alias_groups(body)
    où chaque AliasGroup contient les Locals pointant vers la même allocation logique
    (let s = shared_alloc(...); let s2 = s; → s et s2 dans la même group)

  // 2. Pour chaque group, collecter ses Inc et Dec sites
  for group in alias_groups :
    sites = collect_refcount_sites(body, group)
    inc_count = sites.inc.len()
    dec_count = sites.dec.len()

    // 3. Test de no_capture
    if no_capture(group, body) && inc_count == dec_count :
      // Le pair (Inc, Dec) est dispensable
      for site in sites.inc.iter().chain(sites.dec.iter()) :
        mark site as elided in HIR
        // Codegen va les skipper

no_capture(group, body) :
  walk_function_body, return false si :
    - Return de Local du group
    - Assign à Field ou Index avec RHS Local du group
    - Call dans laquelle un arg-Local du group occupe une position capturée
    - spawn(arg from group)
```


---

## 6. Constantes centralisées

### 6.1 `axle_common::limits` (étendu)

```rust
// crates/axle_common/src/limits.rs

// ── Memory tier thresholds ────────────────────────────────────────────────
pub const ARENA_CHUNK_SIZE:    usize = 64 * 1024;   // 64 KiB par chunk
pub const ARENA_ALIGN:         usize = 16;
pub const SHARED_HEADER_SIZE:  usize = 16;          // strong_count + class_id
pub const HUGE_PAGE_THRESHOLD: usize = 2 * 1024 * 1024; // 2 MiB
pub const STACK_PROMOTE_MAX_BYTES: usize = 4 * 1024;   // stack-promote arrays ≤ 4 KiB

// ── Type-hierarchy limits ─────────────────────────────────────────────────
pub const MAX_INHERITANCE_DEPTH: usize = 64;
pub const MAX_GENERIC_DEPTH:     usize = 16;

// ── Diagnostic / panic / message limits ───────────────────────────────────
pub const PANIC_MSG_MAX_LEN: usize = 4096;

// ── Pipeline fixpoint limits ─────────────────────────────────────────────
pub const OWNERSHIP_FIXPOINT_ITERS: usize = 8;
pub const DCE_FIXPOINT_ITERS:       usize = 3;
pub const CSE_FIXPOINT_ITERS:       usize = 2;

// ── Inlining thresholds ──────────────────────────────────────────────────
pub const INLINE_TRIVIAL_MAX_STMTS:   usize = 3;
pub const INLINE_SIZE_BASED_O1_MAX:   usize = 20;  // node-count budget
pub const INLINE_SIZE_BASED_O2_MAX:   usize = 100;
pub const INLINE_SIZE_BASED_O3_MAX:   usize = 250;

// ── Loop optimisation thresholds ─────────────────────────────────────────
pub const LOOP_UNROLL_MAX_TRIP:       usize = 8;
pub const LOOP_FUSION_SAFE_DIST:      usize = 0;   // adjacency only
pub const LOOP_PREFETCH_DISTANCE:     usize = 8;
```

### 6.2 `axle_common::abi::symbol` (à compléter)

Déjà centralisé. Ajouter si manquant :

```rust
pub const STRING_FREE:      &str = "axle_string_free";         // FIX BUG-03
pub const SHARED_FREE:      &str = "axle_shared_free";         // utilisé par FIX BUG-01
pub const RAISE_OOM:        &str = "__axle_raise_oom";         // FIX BUG-06
pub const RUNTIME_INIT:     &str = "axle_runtime_init";        // global_ctors
pub const RUNTIME_SHUTDOWN: &str = "axle_runtime_shutdown";    // global_dtors
```

### 6.3 `axle_codegen::error::msg::leaked_past_sema` (NEW)

```rust
// crates/axle_codegen/src/error/msg/leaked_past_sema.rs (NEW)

pub const LAMBDA_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::Lambda reached codegen — sema's \
     checks::unsupported_features::run should have rejected it (E0700)";

pub const ASYNC_BLOCK_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::AsyncBlock reached codegen (E0701)";

pub const IMPORT_CALL_LEAKED_PAST_SEMA: &str =
    "HIR: HirCallTarget::Import reached codegen (E0702)";

pub const TRY_RESOURCES_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::TryResources reached codegen (E0703)";

pub const UNSET_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::Unset reached codegen (E0704)";

pub const NESTED_TYPE_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::NestedItem(Type) reached codegen (E0705)";

pub const TOP_LEVEL_GLOBAL_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::Global reached codegen (E0706)";

pub const FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA: &str =
    "HIR: ForOf/ForIn over non-Range iterable reached codegen — \
     sema's checks::range_check::check should have emitted E0517";

pub const HIR_EXPR_ERROR_REACHED_CODEGEN: &str =
    "HIR: HirExprKind::Error reached codegen — \
     sema must abort before codegen on errored programs";

pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
    "HIR: HirStmtKind::Error reached codegen";
```

### 6.4 `axle_codegen::labels` (à splitter, déjà centralisé)

Le fichier actuel est 436 LOC. Splitter en sous-modules thématiques :

```
src/labels/
├── mod.rs        (≤ 50 LOC — re-exports + module index)
├── alloc.rs      (LL_HEAP_ALLOC, LL_STACK_ALLOC, LL_ARENA_*, LL_SHARED_ALLOC, LL_MALLOC_ARR)
├── loops.rs      (LL_LOOP_*, LOOP_PREFIX_*)
├── exceptions.rs (LL_THROW_*, LL_CATCH_*, LL_UNWIND_*)
├── runtime.rs    (LL_SYNC_*, LL_REFCOUNT_*, LL_AXLE_*)
├── arith.rs      (LL_SDIV_*, LL_PANIC_MSG_*)
├── aggregates.rs (LL_TUPLE_*, LL_ARRAY_*, LL_STRUCT_*)
└── ctrl.rs       (LL_IF_*, LL_MATCH_*, LL_TERNARY_*, LL_ENTRY_BB, LL_CALL, LL_MCALL)
```

### 6.5 `axle_sema::error::msg::duplicates` (NEW)

```rust
// crates/axle_sema/src/error/msg/duplicates.rs (NEW)

pub fn dup_label_for_function(name: &str)   -> String { format!("top-level fn `{}`", name) }
pub fn dup_label_for_struct(name: &str)     -> String { format!("struct `{}`", name) }
pub fn dup_label_for_class(name: &str)      -> String { format!("class `{}`", name) }
pub fn dup_label_for_method(c: &str, m: &str) -> String { format!("class method `{}::{}`", c, m) }
pub fn dup_label_for_ctor(class: &str)      -> String { format!("constructor `{}`", class) }
pub fn dup_label_for_dtor(class: &str)      -> String { format!("destructor `{}`", class) }
pub fn dup_label_for_interface(name: &str)  -> String { format!("interface `{}`", name) }
pub fn dup_label_for_enum(name: &str)       -> String { format!("enum `{}`", name) }
pub fn dup_label_for_alias(name: &str)      -> String { format!("type alias `{}`", name) }
```

---

## 7. Helpers & classes à introduire — récap consolidé

### 7.1 Côté `axle_codegen`

| Nom | Emplacement cible | Rôle |
|-----|-------------------|------|
| `ProgramCg<'ctx, 'hir>` | `hir_codegen/ctx/lower/program_cg.rs` | Renommage `ProgramCodegen` (alias `pub use as ProgramCodegen` pour transition) |
| `ModuleCg<'ctx>` | `hir_codegen/ctx/lower/module_cg.rs` | LLVM resources (module, builder, type_mapper, functions Vec frozen, string_globals, thunk_counter) |
| `BindingState<'ctx>` | `hir_codegen/ctx/state/bindings.rs` | locals + params + current_this + current_class + slot_classes + entry_block |
| `ScopeStacks<'ctx>` | `hir_codegen/ctx/state/scope_stacks.rs` | loop_stack + defer_stack + try_catch_stack + cleanup_stack |
| `BlockCaches<'ctx>` | `hir_codegen/ctx/state/block_caches.rs` | local_load_cache + heap_ptr_cache + gep_*_cache + arith_cache + load_cache_block |
| **`OptimizationDriver<'cg, 'ctx, 'hir>`** | `hir_codegen/optimization/driver.rs` | **Centralise toutes les attaches metadata/attrs.** API `finish_load / finish_store / finish_call / finish_fp / finish_branch / finish_alloca / finish_function`. |
| `ClassLowerCtx<'a, 'ctx>` | `hir_codegen/ctx/helpers/class_lower.rs` | View typée `{ ty, layout, inits_all, dtor }` construite via `ClassLowerCtx::resolve(cg, ty_id)` |
| `MergeAlloca<'ctx>` | `hir_codegen/ctx/helpers/merge_alloca.rs` | Builder pour le pattern alloca-store-load. **Optionnel** si on adopte phi LLVM. |
| `Diamond<'ctx>` | `hir_codegen/ctx/helpers/diamond.rs` | Builder pour le pattern if-else diamond (12+ sites) |
| `typed_load(cg, ty, ptr, info)` | `hir_codegen/mem/load_store.rs` | Factorise build_load + TBAA + range + nonnull + dereferenceable + align (DRY-01) |
| `typed_store(cg, ptr, val, info)` | `hir_codegen/mem/load_store.rs` | Factorise build_store + TBAA + align + nontemporal (DRY-02) |
| `cg.append_bb(label)` | `hir_codegen/ctx/helpers/llvm_helpers.rs` | append_basic_block(current_function, label) en un appel |
| `cg.branch_if_live(target)` | `hir_codegen/ctx/helpers/llvm_helpers.rs` | si `!is_terminated` → unconditional branch + return true |
| `cg.zero_of_hir(&HirType)` | `hir_codegen/ctx/helpers/llvm_helpers.rs` | shortcut zero_of(map(ty)) |
| `cg.call_user_fn(...)` / `_with_unwind_check` | `hir_codegen/expr/calls.rs` | factorise lower_args + build_call (+ post-call check) |
| `HirAllocBuilder<'cg, ...>` | `hir_codegen/alloc/build.rs` | Clarifie (kind, ty, args, labels) |
| **`ExitChain<'cg, ...>`** | `hir_codegen/ctx/cleanup/exit_chain.rs` | **Regroupe defers + cleanups + arena_reset avec ordering UNIFIÉ (FIX BUG-04)** |
| `cg.lower_for_iter(...)` | `hir_codegen/loops/for_iter.rs` | Factorise ForOf + ForIn |

### 7.2 Côté `axle_sema`

| Nom | Emplacement | Rôle |
|-----|-------------|------|
| `FunctionCtx` | `hir_builder/ctx/function_ctx.rs` | Per-fn state (scope, locals, class, self, bounds, null, counters). **Déjà présent** — vérifier complétude |
| `KindTemplate::Destructor(TypeId)` | `hir_builder/function/builder.rs` | Variant manquant, débloque `convert_destructor` |
| `lower_for_iter(ctx, pattern, iterable, body)` | `hir_builder/stmt/loops/for_iter.rs` | Factorise ForOf+ForIn côté sema |
| `require_compatible_numeric(...)` | `hir_builder/expr/binary/util.rs` | numeric compat pour arith/bit/cmp_binary |
| `trait BinaryLowerer` | `hir_builder/expr/binary/util.rs` | Abstraction commune arith/bit/cmp/logic/range |
| `ctx.with_typed_scope(kind, f)` | `hir_builder/ctx/lower_ctx.rs` | Élargit `with_scope` avec tag (Block/Loop/MatchArm) |
| `DominatorTree::compute(fn)` | `hir_builder/analysis/dominator.rs` (NEW) | Lengauer-Tarjan O(E·α). Partagé entre cse + licm |
| `LastUseSites::compute(fn)` | `hir_builder/analysis/last_use.rs` (NEW) | Per-binding last-use site. Pour move_propagate + drop_sink |
| `CallGraph::compute(program)` | `hir_builder/analysis/call_graph.rs` (NEW) | Sortie : acyclic_fns, scc, depth. Pour norecurse + inline_decision étendu |
| `AliasingMap::compute(program)` | `hir_builder/analysis/aliasing.rs` (NEW) | Per-fn alias groups, pour alias.scope |
| `EscapeParamMask::compute(program)` | `hir_builder/analysis/escape_param.rs` (NEW) | Per-fn nocapture bitmask |
| `ParamMutationMask::compute(program)` | `hir_builder/analysis/param_mutation.rs` (NEW) | Per-fn readonly/writeonly bitmask |

### 7.3 Côté `axle_hir` (cross-crate domain)

| Nom | Rôle |
|-----|------|
| `HirStmtKind::RefcountDec(HirExpr)` | NEW variant pour le drop sema-inserted |
| `HirProgram.elided_bounds_checks: HashSet<HirNodeId>` | Read par codegen pour skip bounds check |
| `HirProgram.elided_null_checks: HashSet<HirNodeId>` | Read par codegen pour skip null check |
| `HirProgram.aliasing: AliasingMap` | Read par codegen pour alias.scope |
| `HirProgram.escape_params: HashMap<FunctionId, ParamEscapeMask>` | Read par codegen pour nocapture |
| `HirProgram.param_mutation: HashMap<FunctionId, ParamMutationMask>` | Read par codegen pour readonly/writeonly |
| `HirProgram.acyclic_fns: HashSet<FunctionId>` | Read par codegen pour norecurse |
| `HirProgram.range_per_node: HashMap<HirNodeId, IntRange>` | Read par codegen pour !range typé (FIX RESP-05) |
| `HirProgram.nonnull_per_node: HashSet<HirNodeId>` | Read par codegen pour !nonnull stamp (FIX RESP-04) |
| `BuiltinId::Abs / Min / Max / Ctlz / Cttz / Popcount / Bswap` | Builtins reconnus par peephole, lowerés en intrinsic |
| `HirType::is_by_value_scalar(&self)` | Classification scalar/pointer-like — helper |
| `naming::fallback_local_label / fallback_param_label / synthetic_arg_name` | Helpers pour labels par défaut |

### 7.4 Côté `axle_common`

| Nom | Rôle |
|-----|------|
| `FrozenVec<T>` | Vec append-only avec freeze() / assert_unfrozen(). Réutilisé par sema (IdTable) et codegen (ModuleCg.functions) — DRY pour les "write-once after pass N" |

---

## 8. Ordre d'exécution recommandé

Le travail se découpe en **8 phases** dont 3 critiques (P0) et 5 qualitatives (P1-P2).

### Phase 0 — Bugs critiques mémoire (P0, ~1.5 sem)

**Pré-requis pour la promesse "aucune merde mémoire" de l'énoncé.**

| Item | Description | Effort | Tests à conserver / ajouter |
|------|-------------|--------|------|
| BUG-01 | `refcount_dec` codegen lit le `i32` retour et émet `axle_shared_free` conditionnel | 1 j | tous les `shared<T>` existants + leak-counter test |
| BUG-02 | Pass sema `drop_insert` (insère `RefcountDec` + `Free` aux scope-exits) | 3 j | nouveaux tests : `let s = shared(...); /* scope-end */` → 1 inc + 1 dec |
| BUG-03 | `AxleString::Drop` + `axle_string_free` ABI + appel auto post-marshal native fn | 1 j | tests stdlib `cwd()`, `args()`, `getenv()` ne fuient plus |
| BUG-04 | Unifier ordering `cleanups → defers → arena_reset` | 0.5 j | non-régression `tests/samples/synchronized_throw.axle` |
| BUG-05 | `axle_native_throw` alloue per-throw au lieu du placeholder TLS partagé | 1 j | nouveaux tests : `e.message` / `e.code` corrects après catch native |
| BUG-06 | OOM → `__axle_raise_oom` au lieu de panic Rust | 0.5 j | test avec ulimit + alloc géant |
| BUG-07 | Field inheritance câblé | 1 j | `class B extends A { y: i32 }` voit aussi `x: i32` |
| BUG-08 | `Runnable` interface dans stdlib metadata blob | 0.5 j | `tests/samples/threadpool.axle` |

### Phase 1 — Splits mécaniques zéro-risque (P0, ~1 sem)

- Centraliser dans `axle_common::limits` (cf §6.1).
- Migrer les 4 `format!()` multi-ligne aux diag → factory dans `error::msg`.
- Move 8 tests inline > 30 % vers `tests/integration_*.rs` (8 fichiers identifiés).
- Externaliser `STDLIB_METADATA` blob check vers tooling CI.

### Phase 2 — Splits > 400 LOC (P1, ~3 sem)

Tableau en §3.5. Ordre suggéré :
1. `axle_hir/src/program.rs` (939) — change ABI public ; **PR isolée avec `pub use` de transition**
2. `axle_hir/src/visitor.rs` (926) — idem
3. `escape/arena.rs` (682) — pur refactor interne
4. `transforms/uninit_alloc.rs` (515)
5. `transforms/inline_trivial.rs` (513)
6. `transforms/monotonic_break.rs` (496)
7. `stdlib_class/mod.rs` (490)
8. `axle_codegen/ctx/emit_state.rs` (405) — God-struct split
9. `axle_codegen/loops/range.rs` (398)
10. `axle_codegen/expr/control.rs` (383)
11. `axle_codegen/ctx/program_codegen.rs` (382)

### Phase 3 — Reclasser dossiers (P1, ~1 sem)

- `hir_codegen/optimization/` → `{metadata, attrs, intrinsics}/` + `driver.rs` (création `OptimizationDriver`)
- `hir_codegen/expr/` → `{arith, ctrl, leaves, calls}/`
- `hir_codegen/ctx/` → `{state, lower, cleanup, stacks, helpers}/`
- `hir_builder/transforms/` → `{phase_a_scalar, phase_b_alloc, phase_c_elim, phase_d_check_elim, phase_e_ctrl_flow, phase_f_annot}/`

Note : avec re-export temporaire (`pub use` au niveau parent), chaque PR reste compatible.

### Phase 4 — Visibility tightening (P2, ~1 sem)

~156 candidats `pub` → `pub(crate)` dans `hir_builder`. Mass-tool puis vérifier `cargo doc --no-deps` + tests.

### Phase 5 — Helpers & DRY (P1, ~1 sem)

1. `typed_load` / `typed_store` (DRY-01, DRY-02) — refactor 10 sites
2. `ClassLowerCtx` (DRY-03) — refactor 3 sites
3. `cg.append_bb` / `branch_if_live` / `zero_of_hir` (DRY-08, DRY-09) — refactor ~50 sites
4. `Diamond<'ctx>` builder (DRY-05) — refactor 12 sites
5. `ExitChain<'ctx>` (BUG-04 ordering) — refactor 4 sites cleanup

### Phase 6 — Émission LLVM enrichie (P1, ~3 sem)

| Item | Effort | Gain estimé |
|---|---|---|
| `OptimizationDriver` introduit et centralise tous les `finish_*` | 4 j | structurel |
| TBAA hiérarchique (Pass 0.5) + consommation dans `mem/field` | 3 j | +4-8 % |
| `!align` + `!dereferenceable` + `!nonnull` étendu sur loads via driver | 2 j | +1-2 % |
| `runtime_attrs::CATALOG` étendu (allocsize / allockind / alloc_family pour 9 symboles) | 1 j | +1-3 % |
| `memory(read/argmem)` proxy étendu en codegen ; lecture `purity` étendue | 2 j | +0.5-1 % |
| `nocapture` / `readonly` / `writeonly` per-param (consume H4 + H5) | 3 j | +1-2 % |
| `target-features` câblé | 0.5 j | +0.5 % |
| `norecurse` câblé | 0.5 j | +0.5 % |
| `cold` câblé sur paths throw + catch dispatch | 0.5 j | +0.5 % |
| `lifetime` scope-précis (vs function-scope) | 2 j | +1 % |
| `@llvm.assume` post-elim | 1 j | +1 % |
| `!alias.scope` + scoped `!noalias` (après H3 sema) | 3 j | +2-3 % |
| `nontemporal` sur ArrayFill/Copy > 64 KB | 0.5 j | +0.5 % |
| `!prof` sur loop back-edge + catch dispatch | 0.5 j | +0.5 % |

### Phase 7 — Passes HIR critiques (P1, ~7 sem)

| Pass | Effort | Pré-requis | Gain |
|---|---|---|---|
| `dce` étendu (dead-store, dead-branch, pure-call) | 2 j | — | +1-3 % |
| `const_propagate` | 2 j | — | +2-5 % |
| `copy_propagate` | 2 j | — | +1-3 % |
| `peephole` 10 patterns supplémentaires | 1 j | — | +1 % |
| `strength_reduce` magic-multiply div par const | 3 j | — | +1-2 % |
| `cse` intra-bloc | 3 j | purity étendu | +3-6 % |
| `bounds_check_elim` | 2 j | `bounds::infer` étendu | +2-5 % |
| `null_check_elim` | 2 j | `null_propagate` | +1-3 % |
| `tail_call_elim` | 4 j | `tail_call` analysis | × 4-10 sur récursif |
| `inline_trivial` 1-3 stmts | 2 j | — | +1-3 % |
| `concat_batch` | 2 j | — | +0.5-1 % |
| `try_drop` | 1 j | `may_throw` | +0.5 % |
| `enum_switch` | 1 j | — | +0.5 % |
| `refcount_elision` | 4 j | `drop_insert` + `escape_param` | +2-5 % |
| `nrvo` | 3 j | escape | +1-2 % |
| `move_propagate` | 4 j | `last_use` | +1-3 % |
| `cse` inter-bloc | 4 j | DominatorTree | +2-5 % |
| `licm` | 5 j | DominatorTree + purity | +5-10 % |
| `reassoc` | 3 j | — | +1-3 % |
| `scev_iv` | 8 j | `loop_shape` + range | +3-6 % |
| `loop_unroll` HIR | 3 j | `loop_shape.const_count` | +1-3 % |
| `loop_fusion` | 5 j | escape | +1-5 % |

### Phase 8 — Polish & micro-optims (P2, ~1.5 sem)

- `axle_arena_*` globals → thread-local TLS via `set_thread_local(true)`.
- Switch lowering depuis if-chain → `enum_switch` extended.
- `@llvm.global_ctors` / `global_dtors` pour runtime init/shutdown.
- Vectorize hint stamping (à -O3 + parallel_accesses + aligned).

### 8.9 Timeline globale

| Phase | Durée | Cumul |
|---|---|---|
| Phase 0 — Bugs mémoire | 1.5 sem | 1.5 sem |
| Phase 1 — Splits mécaniques | 1 sem | 2.5 sem |
| Phase 2 — Splits > 400 LOC | 3 sem | 5.5 sem |
| Phase 3 — Reclasser dossiers | 1 sem | 6.5 sem |
| Phase 4 — Visibility tightening | 1 sem | 7.5 sem |
| Phase 5 — Helpers & DRY | 1 sem | 8.5 sem |
| Phase 6 — Émission LLVM | 3 sem | 11.5 sem |
| Phase 7 — Passes HIR | 7 sem | 18.5 sem |
| Phase 8 — Polish | 1.5 sem | **20 sem** |

**~4-5 mois** de travail consolidé pour atteindre les cibles roadmap (-O0 ≥ C++ -O0 +80 %, -O2 ≥ C++ -O2 +15 %).

---

## 9. Tripwires & invariants — tests à préserver, scripts CI à ajouter

### 9.1 Tests à préserver (régression strictement bloquante)

#### Sema
- Tous les `#[cfg(test)] mod tests` dans `hir_builder/` (~30 fichiers, ~120 tests). Pas de move externe sans vérif.
- Tests négatifs (`result.is_failed()`) : codes E0001-E0008, E0009, E0013-E0019, E0021, E0281-E0282, E0290, E0293-E0295, E0501/E0504/E0505/E0506/E0508, E0509, E0510, E0700-E0706. Tout test qui vérifie un code donné doit continuer à le produire.

#### Codegen
- Tests discriminants : `arena_using_function_emits_axle_arena_reset_before_return`, `arena_free_function_does_not_emit_arena_reset`, `main_returning_42_produces_valid_ir`, `param_passthrough_compiles`, `void_function_returns_void`, `empty_main_compiles_and_verifies`, `i32_returning_function_emits_ret_zero`.
- Tests assignment / mem / ops / stmt / match (~60 tests).

#### Samples
- `tests/samples/` — programmes Axle entiers (régression bout-en-bout). Aucun ne doit régresser ni en compilation ni en runtime (sauf accélération mesurée — c'est l'objectif).

### 9.2 Tests **nouveaux** à ajouter pour les passes nouvelles

| Pass | Nature des tests à ajouter |
|------|----------------------------|
| `drop_insert` | `let s = shared(...); /* scope */` → 1 RefcountInc + 1 RefcountDec ; `if cond { let s = shared(...); }` → 1 dec dans la branche, 0 sinon ; `try { let s = shared(...); throw e; }` → dec routé via cleanup_stack |
| `bounds_check_elim` | `let arr = i32[10]; arr[0]` → check élidé ; `arr[i]` avec `i` non-prouvé → check préservé ; `for i in 0..arr.len { arr[i] }` → check élidé |
| `null_check_elim` | `let x = HeapAlloc(...); x.field` → null-check élidé ; `if (x != null) { x.field }` → idem ; `x.a.b.c` chain → 1 check (sur x) au lieu de 3 |
| `tail_call_elim` | `fib(n)` profondeur 100000 — pas de stack overflow ; rewrite préservé sous toutes les opt levels |
| `refcount_elision` | `let s = shared(...); use(s); /* drop */` → 0 inc / 0 dec si `no_capture` ; `let s = shared(...); return s;` → 1 inc préservé (capture) |
| `cse` intra-bloc | `a[i] + a[i]` → 1 load de `a[i]` ; `f(x) + f(x)` avec `f` pure → 1 call |
| `licm` | `for { let c = N * 2; arr[i] = c; }` → `let c = N * 2; for { arr[i] = c; }` |
| `OptimizationDriver` | Verify le module IR contient `!tbaa`, `!align`, `!nonnull`, `!range` sur les loads structurels |
| `allocsize / allockind / alloc_family` | Verify le module IR sur `axle_arena_alloc_slow` etc. contient les 3 attrs |
| `cold` | Verify les fns reachable only via throw paths portent `cold` |

### 9.3 Scripts CI à ajouter

```bash
# tools/check_emit_via_driver.sh (NEW)
# Garantit que chaque build_load / build_store / build_call dans hir_codegen
# est suivi d'un appel à opt_driver.finish_*. Au fil du temps, il y a un risque
# qu'un nouveau site oublie l'attache et bypass les metadata.
grep -rEn "build_load\(" crates/axle_codegen/src/hir_codegen/ \
  | while read line; do
      # vérifier qu'on trouve un finish_load dans la même fonction
      ...
    done

# tools/check_no_hir_walk_in_codegen.sh (NEW)
# Garantit que aucun nouveau walk HIR n'apparaît dans crates/axle_codegen/
# (les analyses doivent rester en sema).
grep -rE "HirVisit\b" crates/axle_codegen/src/ \
  | grep -v "// EXEMPTION:" && exit 1

# tools/check_no_inline_abi_symbol.sh (NEW)
# Garantit que tous les symboles runtime FFI passent par axle_common::abi::*.
grep -rEn '"axle_[a-z_]+"' crates/axle_codegen/src/ \
  | grep -v "axle_common::abi" \
  | grep -v "// EXEMPTION:" && exit 1

# tools/check_file_lengths.sh (NEW)
# Refuse les fichiers > 450 LOC hors tests.
find crates -name '*.rs' -not -name 'tests.rs' \
  | xargs wc -l \
  | awk '$1 > 450 {print; bad=1} END {exit bad}'

# tools/check_unsupported_in_codegen.sh (NEW)
# Garantit qu'aucun CodegenError::Unsupported n'est dans le path normal.
# (Toute feature unsupported doit être rejetée par sema avec span.)
grep -rEn "CodegenError::Unsupported" crates/axle_codegen/src/hir_codegen/ \
  | grep -v "internal_err" \
  | grep -v "// EXEMPTION:" && exit 1
```

### 9.4 Invariants à formaliser comme assertions

| Invariant | Site | Type |
|---|---|---|
| `mcg.functions` figé après Pass 2 | `mcg.declare_function` | `assert!(!self.functions_frozen)` runtime |
| `IdTable` figé après preregister | `IdTable::assert_unfrozen` | déjà en place |
| `HirProgram.next_node_id` ≥ tous les `HirNodeId.0` | `assert_well_formed` | debug only |
| Tous les `Method/Constructor/Destructor` ont leur `self_param` | `assert_well_formed` | debug only |
| `state.bindings` vide après `EmitFnCtx::drop` | `EmitFnCtx::drop` | debug only |
| `cg.opt_driver.is_some()` pendant emit_body | guard runtime | release |
| Pas de `Span::dummy()` en prod | `tools/check_no_dummy_span.sh` | déjà en place |

---

## 10. Annexe — mapping "avant → après" + budget total

### 10.1 Mapping sema (avant → après)

```
SEMA — hir_builder
───────────────────────────────────────────────────────────────
mod.rs (365 L)
  ├─ build_hir_with_opts ─────────────► pipeline::orchestration::build
  ├─ AnalyzeOptions / build_with_ctx ─► pipeline::options::*
  └─ sort_errors ─────────────────────► pipeline::orchestration::sort_errors

ctx/lower_ctx.rs (393 L)
  ├─ champs per-prog ─────────────────► LowerCtx (réduit)
  └─ champs per-fn ───────────────────► LowerCtx.fn_ctx: FunctionCtx (déjà OK)

function/builder.rs
  └─ KindTemplate::Destructor ────────► AJOUT
function/mod.rs
  └─ convert_destructor ──────────────► .with_self + .pin_class + .with_kind
ctx/snapshot.rs
  └─ FunctionSnapshot ────────────────► + bounds_scope + null_scope

type_def.rs (537 L) ───────────────► type_def/{struct, class, interface, enum, alias}.rs
transforms/uninit_alloc.rs (515) ───► transforms/phase_c_elim/uninit_alloc/{mod, detect, rewrite}.rs
transforms/inline_trivial.rs (513) ─► transforms/phase_b_alloc/inline_trivial/{mod, decide, substitute}.rs
transforms/monotonic_break.rs (496) ► transforms/phase_c_elim/monotonic_break/{mod, pattern, rewrite}.rs
stdlib_class/mod.rs (490) ──────────► stdlib_class/{mod, string, number, exception, handle, …}.rs

NOUVEAUX modules :
  analysis/{aliasing, escape_param, param_mutation, last_use, call_graph, dominator}.rs
  transforms/phase_a_scalar/{const_propagate, copy_propagate, reassoc}.rs
  transforms/phase_b_alloc/drop_insert.rs
  transforms/phase_c_elim/{dse, cse/{intra_block, dom_based}, gvn, licm, tail_call_elim}.rs
  transforms/phase_d_check_elim/{bounds_check_elim, null_check_elim, overflow_check_elim, refcount_elision}.rs
  transforms/phase_e_ctrl_flow/{scev_iv, loop_unroll, loop_fusion, enum_switch, try_drop}.rs
  transforms/phase_f_annot/nrvo.rs
  error/msg/duplicates.rs
```

### 10.2 Mapping codegen (avant → après)

```
CODEGEN — hir_codegen
───────────────────────────────────────────────────────────────
mod.rs (legacy 127 L) ─────────────► ≤ 50 L ; tous les blocs « Phase J.x » disparaissent

ctx/emit_state.rs (405 L) ─────────► ctx/state/{emit_state, bindings, scope_stacks, block_caches, try_scope}.rs
ctx/program_codegen.rs (382 L) ────► ctx/lower/{program_cg, module_cg}.rs ; renommé ProgramCg

functions/arena_reset.rs
  └─ function_body_uses_arena ─────► SUPPRIMÉ (lit f.uses_arena — FIX BUG-16)
functions/return_policy.rs
  └─ effective_return_type ────────► lit f.effective_return_type
functions/emit_body.rs
  └─ current_this = params.first() ► current_this = f.kind.self_param().map(...)
  └─ ajout init opt_driver

alloc/heap.rs (346 L)
  └─ ctor_initializes_all_fields ──► SUPPRIMÉ (lit f.ctor_inits_all — FIX BUG-15)
  └─ build_alloc / runtime_alloc ──► alloc/build.rs
  └─ invoke_ctor / stamp_type_id ──► alloc/ctor.rs

alloc/refcount.rs
  └─ refcount_dec lower ───────────► RÉÉCRIT — lit return i32, émet conditional axle_shared_free (FIX BUG-01)

loops/range.rs (398 L) ─────────────► loops/range/{mod, pattern, compare, induction, idiom_hook}.rs
  └─ body_contains_outer_continue ─► SUPPRIMÉ (lit s.has_outer_continue — FIX BUG-14)
loops/idiom.rs (326 L) ─────────────► SUPPRIMÉ (transforms::array_idioms côté sema)

ops/mod.rs (430 L) ─────────────────► ops/{mod, arith, cmp, bit, unary, float, cache}.rs
expr/control.rs (383 L) ────────────► expr/ctrl/{mod, ternary, if_expr, block_expr, null_coalesce}.rs
expr/match_expr.rs (361 L) ─────────► expr/ctrl/match_expr/{mod, scrutinee, arms, dispatch}.rs
aggregates/mod.rs (362) ────────────► aggregates/{mod, init_const_struct}.rs
mem/index.rs (367) ─────────────────► mem/index/{mod, gep, bounds_check, load, store}.rs

stmt/dispatcher.rs
  └─ ForOf + ForIn doublon ────────► lower_for_iter helper

expr/calls.rs
  └─ Lambda / Import → unsupported ► → internal_err(LEAKED_PAST_SEMA)
stmt/dispatcher.rs
  └─ TryResources/Unset/Nested(Ty) ► → internal_err(LEAKED_PAST_SEMA)
expr/stubs.rs ──────────────────────► SUPPRIMÉ (vide après lot 8)

optimization/ (13 fichiers plats) ─► optimization/{metadata/, attrs/, intrinsics/}/
  └─ NEW : optimization/driver.rs   (OptimizationDriver — facade centrale)

ctx/cleanup/ ─────────────────────► ajout exit_chain.rs avec ordering unifié (FIX BUG-04)

NOUVEAUX modules :
  pipeline/{mod, decl_types, declare_fns, emit_bodies, tbaa_build}.rs
  optimization/metadata/{tbaa, range_md, nonnull_md, invariant_md, align_md, dereferenceable_md, alias_scope, branch_weights, nontemporal}.rs
  optimization/attrs/{fn_attrs, runtime_attrs, inline_hint, memory_effects, param_attrs/{nullness, aliasing, nocapture, mutation, dereferenceable, align}}.rs
  optimization/intrinsics/{lifetime, fast_math, prefetch, assume, tail_call, global_ctors}.rs
  ctx/helpers/{llvm_helpers, class_lower, load_store, diamond, merge_alloca}.rs
  ctx/cleanup/exit_chain.rs
  error/msg/leaked_past_sema.rs
  labels/{mod, alloc, loops, exceptions, runtime, arith, aggregates, ctrl}.rs
  alloc/{build, ctor}.rs
```

### 10.3 Compteur consolidé

| Catégorie | Items identifiés | Items P0 | Items P1 | Items P2 |
|---|---:|---:|---:|---:|
| Bugs S1 (leak / wrong-data / UB) | 8 | **8** | — | — |
| Bugs S2 (correctness ciblé) | 8 | 4 | 4 | — |
| Redondances DRY | 10 | — | 6 | 4 |
| Responsabilités mal placées | 10 | — | 7 | 3 |
| Fichiers > 400 LOC | 30 | — | 11 | 19 |
| Dossiers à reclasser | 5 | — | 4 | 1 |
| Non-opti -O0 (HIR transforms) | 35 | — | 17 | 18 |
| Non-opti -O1+ (LLVM emission) | 40 | — | 22 | 18 |
| Analyses sema manquantes | 6 | — | 5 | 1 |
| Constants à centraliser | 9 | — | 9 | — |
| Helpers manquants | 16 | — | 11 | 5 |
| Scripts CI à ajouter | 5 | — | 3 | 2 |
| **Total** | **~182** | **12** | **99** | **71** |

### 10.4 Budget estimé — vue résumée

```
Phase 0 — Bug fixes mémoire     [~1.5 sem]   ████░░░░░░░░░░░░░░░░░░░░
Phase 1 — Splits mécaniques     [~1.0 sem]   ████░░░░░░░░░░░░░░░░░░░░
Phase 2 — Splits > 400 LOC      [~3.0 sem]   ████████░░░░░░░░░░░░░░░░
Phase 3 — Reclasser dossiers    [~1.0 sem]   ████░░░░░░░░░░░░░░░░░░░░
Phase 4 — Visibility tightening [~1.0 sem]   ████░░░░░░░░░░░░░░░░░░░░
Phase 5 — Helpers & DRY         [~1.0 sem]   ████░░░░░░░░░░░░░░░░░░░░
Phase 6 — Émission LLVM         [~3.0 sem]   ████████░░░░░░░░░░░░░░░░
Phase 7 — Passes HIR critiques  [~7.0 sem]   ████████████████░░░░░░░░
Phase 8 — Polish                [~1.5 sem]   ████░░░░░░░░░░░░░░░░░░░░
                                 ─────────
TOTAL                           [~20 sem]   ████████████████████████  (~4-5 mois)
```

### 10.5 Estimation gain runtime cumulé

| Phase | Gain -O0 | Gain -O2 | Gain -O3 |
|---|---:|---:|---:|
| Phase 0 (correctness) | 0 % | 0 % | 0 % |
| Phase 6 (LLVM annot) | +5 % | +8-12 % | +6-10 % |
| Phase 7 (HIR passes) | +25-50 % | +10-20 % | +5-10 % |
| **Cumul atteignable** | **+30-55 %** | **+18-32 %** | **+11-20 %** |

### 10.6 Conclusion

L'architecture macro d'Axle est **saine**. La dette technique est **concentrée et mesurable** :

1. **3 bugs S1 leak garantis** doivent être fixés en priorité absolue (Phase 0, 1.5 sem).
2. Le pipeline d'optimisations est **sous-armé** — 10 toggles `TransformsToggle` sans pass associée. Les implémenter (Phase 7, 7 sem) débloque +25 à +50 % à -O0.
3. L'émission LLVM est **timide** — `runtime_attrs::CATALOG` incomplet, pas de TBAA hiérarchique, `MetadataFlags::all_off()`. Compléter (Phase 6, 3 sem) débloque +8 à +12 % à -O2.
4. **Architecture** : 30 fichiers > 400 LOC, 2 God-structs (LowerCtx, EmitState), 4 dossiers plats à reclasser. **Mécanique** (Phases 2-5, 6 sem) — risque faible, gain maintenabilité fort.
5. **Contrats préservés** : sema décide, codegen lit ; layering R-01..R-08 ; exhaustivité dispatchers ; tests positifs et négatifs conservés.

Le plan algorithmique (§5) liste l'**intégralité** des call paths sema + codegen avec invariants `[I*]` et conditions d'échec `[F*]`, de sorte qu'aucun cas ne soit laissé à l'imprévu.

---

**Fin du rapport.**
