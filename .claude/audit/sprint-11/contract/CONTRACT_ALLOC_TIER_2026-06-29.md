# Contrat sema↔codegen — Tier d'allocation

**Date:** 2026-06-29
**Lens:** Le contrat tier d'allocation. Sema stampe un tier (stack / arena / shared-refcount / heap / huge) sur chaque site d'allocation ; codegen doit lire ce tier et émettre l'allocateur ET le désallocateur qui correspondent. On audite la COMPLÉTUDE (chaque valeur de tier que sema peut stamper est traitée par codegen) et le DRIFT (tout endroit où codegen re-dérive le tier, collapse des tiers, ou appaire un mauvais free). Matrice de couverture tier → {alloc émis, free émis, paire correcte}, repérage des collapses de tier et des seuils re-dérivés au lieu d'être lus depuis `axle_common::limits`.

---

## Résumé

| Sévérité | Count | Sujet |
|---|---|---|
| **S1** | 0 | Aucun mismatched-free / miscompile **actif** trouvé sur HEAD. |
| **S2** | 2 | (1) Le tier de **free** des buffers-tableau est calculé en phase 3 (`drop_insertion`) tandis que le tier d'**alloc** est stampé en phase 5 (`alloc_routing`) — deux évaluations du même classifieur à deux phases, séparées par les transforms de phase 4 ; canal de drift latent vers un mismatch munmap/free. (2) `ShareOwned` émet un `libc::free(src)` en dur, correct seulement si l'opérande n'a jamais été stack-/arena-promu — invariant cross-pass non gardé côté codegen. |
| **S3** | 3 | Champ `.strategy` stampé mais **mort** (jamais lu) sur les 4 variants `*Alloc` mono-objet, dont la valeur `StackAlloc.strategy = LibcMalloc` est sémantiquement contradictoire ; variant `StdlibFfiHandle` jamais stampé par aucun classifieur (enum mort, traité défensivement partout) ; fallback dynamique « libc-only par construction » de `malloc_array_buffer` reposant sur un invariant non assert. |
| **S4** | 2 | Seuil `HUGE_PAGE_MIN_BYTES` lu via le ré-export `abi::symbol` plutôt que directement depuis `limits` (un seul SSOT, mais deux chemins d'accès) ; `is_zero_fill` threadé jusqu'à `try_stack_alloc_buffer` puis ignoré (`let _ = is_zero_fill;`). |

**Verdict global :** le contrat est, sur HEAD, **sain** — chaque tier réellement stampé est apparié à un free correct, et codegen ne re-dérive jamais le seuil huge (il lit le `HirAllocStrategy` / `HugeChoice` stampé). Les risques sont **structurels et latents**, pas des bugs présents : la séparation alloc-tier (phase 5) / free-tier (phase 3) viole le principe « un stampeur, un lecteur » et constitue le canal de drift principal à surveiller.

---

## Matrice de couverture tier

Le contrat a **deux axes** distincts (la doc `allocator-routing.md` le dit : « la variante seule donne le tier » pour les mono-objets, le champ `HirAllocStrategy` pour les tableaux).

### Axe A — allocation mono-objet (`new T(...)`), tier porté par la **variante HIR**

Dispatch : `expr/dispatcher.rs:93-96` route purement sur la variante (`a.strategy` **non lu**). Alloc : `alloc/heap.rs::lower_alloc` via `AllocKind`. Free : inséré par `drop_insertion`.

| Tier (variante) | Sema stampe où | Codegen alloc | Codegen free | Match ? |
|---|---|---|---|---|
| **Stack** (`StackAlloc`) | `escape::promote_stack` réécrit la variante | `build_entry_alloca` (`heap.rs:156`) | frame pop (aucun free émis) | ✅ |
| **Arena** (`ArenaAlloc`) | passe escape/arena réécrit la variante | bump inliné `arena_inline.rs` (`heap.rs:157`) | `axle_arena_reset` au retour | ✅ |
| **Heap-owned** (`HeapAlloc`) | défaut (`new T`) | `emit_struct_malloc` → `libc::malloc` (`heap.rs:155`) | `DropOwnedObject` → dtor + `libc::free` (`free.rs:48`) ; `free()` explicite (`free.rs:22`) ; `ShareOwned` (`transitions.rs:104`) | ✅ |
| **Shared** (`SharedAlloc`) | `new shared T` / annotation `Shared<T>` | `axle_shared_alloc` (`heap.rs:174`) | `RefcountDec` → dtor + `axle_shared_free` (`refcount.rs:117`) | ✅ |
| **Stdlib handle** | court-circuit `is_stdlib_handle` (`heap.rs:50`) | `<Class>_new` FFI, aucun struct alloué | runtime FFI possède le cycle de vie | ✅ |

### Axe B — buffer **tableau** (`T[N](v)` / `malloc<T>(n)`), tier = `HirAllocStrategy` stampé

Stampe : `alloc_routing/mod.rs` (phase 5). Dispatch alloc : `array/repeat.rs::array_repeat` + `mem/malloc_array.rs`. Free : `DropArray` / `FreeArray` (plan figé par `drop_insertion`, phase 3).

| `HirAllocStrategy` | Sema stampe où | Codegen alloc | Codegen free | Match ? |
|---|---|---|---|---|
| `StackAlloca` | `decide_array_repeat` (`strategy.rs:224`) | `try_stack_alloc_buffer` alloca (`repeat.rs:50`) | `buffer_drop`→`None` : pas de free (`strategy.rs:83`) | ✅ |
| `LibcCalloc` | `decide_array_repeat` (`strategy.rs:232`) | `try_calloc_buffer`/`Libc` (`repeat.rs:61`) | `DropArray` `free_size=None` → `libc::free` (`free.rs:110`) | ✅ |
| `HugeCalloc` | `decide_array_repeat` (`strategy.rs:230`) | `try_calloc_buffer`/`Huge` (`repeat.rs:61`) | `DropArray` `free_size=Some` → `huge_free` munmap (`free.rs:102`) | ✅ |
| `LibcMalloc` | `decide_array_repeat`/`decide_malloc_array` | `malloc_array_buffer`/`Libc` (`repeat.rs:71`, `malloc_array.rs:121`) | `DropArray` `libc::free` | ✅ |
| `HugeAlloc` | `decide_*` total ≥ seuil (`strategy.rs:237,264`) | `malloc_array_buffer`/`Huge` ; `emit_buffer_alloc` huge (`malloc_array.rs:109`) | `DropArray` `huge_free` munmap | ✅ |
| `ArenaBump` | jamais stampé sur un tableau | `internal_err` (`repeat.rs:85`) ; collapse libc (`malloc_array.rs:106`) | n/a | ⚪ N/A |
| `SharedAlloc` | jamais stampé sur un tableau | `internal_err` (`repeat.rs:85`) | n/a | ⚪ N/A |
| `StdlibFfiHandle` | **jamais stampé nulle part** | `internal_err`/collapse libc | n/a | ⚠️ mort (S3-2) |

Conclusion matrice : **toutes les valeurs réellement stampées sont apparariées correctement et exhaustivement** (aucun `_` masquant un tier ; chaque arm énumère les 8 variants). Aucun collapse erroné `tout-vers-libc::free`. Le seul collapse présent (`emit_buffer_alloc`/`malloc_tier` rabattent les tiers non-huge sur libc) ne concerne que des combinaisons **jamais stampées** sur la branche concernée.

---

## Findings

### [S2] Tier de free figé en phase 3, tier d'alloc stampé en phase 5 — canal de drift par fenêtre de transforms — **crates/axle_sema/src/hir_passes/drop_insertion/handle_stmt.rs:265** + **crates/axle_sema/src/hir_analyses/alloc_routing/mod.rs:61-67**

**Problème.** Le plan de free d'un buffer-tableau (`ArrayBufferDrop { has_header, huge_size }`) est calculé par `drop_insertion` (phase 3, blocking checks) via `classify_array_buffer_init(init)`, qui **re-exécute** `decide_array_repeat(value, count, *uninit_ok)` / `decide_malloc_array(m)`. Le tier d'**allocation**, lui, est stampé par `alloc_routing::run` (phase 5, analyses) en réinvoquant *le même* classifieur. Entre les deux tournent : `uninit_alloc` (phase 4, qui *flippe* `ArrayRepeat.uninit_ok`) **et** les transforms de phase 4 (`strength_reduce`, `licm`, `cse`, `dce`). Le free-site voit donc la forme *pré-phase-4* (`uninit_ok=false`), l'alloc-site la forme *post-phase-4* (`uninit_ok=true`). C'est le classifieur invoqué **deux fois à deux instants**, pas un fait stampé-une-fois-lu-une-fois.

**Pourquoi (risque).** Aujourd'hui c'est sain car (a) `uninit_alloc` ne flippe que quand `array_repeat_freed_when_uninit` confirme que la forme pré-flip était déjà freed (`buffer_drop`→`Some`), et un buffer `StackAlloca` n'est jamais flippé ; (b) zéro-fill ≥ seuil → `HugeCalloc`(false)/`HugeAlloc`(true), tous deux huge même `huge_size` ; sous seuil → `LibcCalloc`/`LibcMalloc`, tous deux libc. La classe libc-vs-huge est préservée par le flip. **Mais** la robustesse repose entièrement sur le fait qu'*aucune* transform de phase 4 ne modifie la const-ité de `count` ni `storage_size_bytes(elem)` d'un `ArrayRepeat`/`MallocArray` déjà classé. Si un `cse`/`strength_reduce` rendait un `count` dynamique constant (ou inversement) entre phase 3 et phase 5, l'alloc passerait huge (munmap-able) pendant que le plan de free figé reste `libc::free` → **désallocateur mismatch silencieux (corruption tas)**. Rien côté codegen ne re-valide la paire ; `DropArray.free_size` est cru sur parole. (à confirmer : qu'aucune transform de phase 4 ne touche la const-ité de `count` — `const_fold` étant en phase 2, c'est *probablement* vrai aujourd'hui, mais non garanti par construction.)

**Correction proposée.** Faire d'`alloc_routing` (phase 5) le **stampeur unique** du plan de free : stamper sur le nœud (ou sur `HirLocal`) à la fois la stratégie d'alloc **et** le `ArrayBufferDrop` apparié, puis émettre le `DropArray` à partir de ce champ stampé — au lieu que `drop_insertion` re-calcule en phase 3 sur une forme antérieure. Si l'ordre l'interdit (drop_insertion doit précéder), au minimum ajouter en phase 5 un `debug_assert` qui re-classe et compare au plan figé (`assert_analyses_ran`-style), de sorte qu'une divergence casse les invariants en debug plutôt que de corrompre le tas en release. CONV-001 (un fait, un stampeur), CONV-027 (write-once gelé entre passes).

### [S2] `ShareOwned` émet `libc::free(src)` en dur — valide uniquement si l'opérande est resté heap — **crates/axle_codegen/src/hir_codegen/alloc/transitions.rs:104-106**

**Problème.** `emit_share_owned` alloue un slot shared, memcpy le payload depuis `src`, puis libère l'ancien buffer par `RuntimeCall::new(cg, symbol::FREE, ...)` — c.-à-d. `libc::free(src)` inconditionnel. `src` est le pointeur de l'opérande `own x`. Le commentaire (l.16-17) reconnaît la précondition : « Escape analysis keeps the operand heap-resident so the `free` is valid ».

**Pourquoi (risque).** Si `escape::promote_stack` (ou la promotion arena) réécrivait le site d'allocation de l'opérande d'un `wrap` en `StackAlloc`/`ArenaAlloc`, alors `src` serait une `alloca` (ou un bump arena) et `libc::free(src)` sur un pointeur de pile = **corruption / crash** (un free d'une adresse non-malloc). Le contrat tier est ici porté par un invariant inter-passe (« escape ne promeut jamais l'opérande d'un `ShareOwned` ») qui n'est ni stampé ni gardé côté codegen ; codegen ne lit aucun champ de tier sur l'opérande, il *suppose* heap. C'est exactement le type de supposition de forme que le contrat veut éliminer.

**Correction proposée.** Soit stamper sur le `ShareOwned` (ou vérifier via le tier de l'opérande déjà stampé) que la source est `Heap`-tier et router le free sur le bon désallocateur ; soit, si l'invariant escape est réellement garanti, le matérialiser par un `debug_assert` lisant le tier de l'opérande au site `emit_share_owned`, plutôt qu'un commentaire. (à confirmer : que `escape` exclut explicitement les opérandes de `ShareOwned` de la promotion stack/arena.) CONV-001/CONV-004.

### [S3] Champ `.strategy` stampé mais jamais lu sur les 4 `*Alloc` mono-objet ; `StackAlloc.strategy = LibcMalloc` est contradictoire — **crates/axle_sema/src/hir_analyses/alloc_routing/mod.rs:43-55**

**Problème.** `alloc_routing` stampe `a.strategy` sur `HeapAlloc`/`StackAlloc`(→`LibcMalloc`), `SharedAlloc`(→`SharedAlloc`), `ArenaAlloc`(→`ArenaBump`). Or `expr/dispatcher.rs:93-96` route ces 4 variants **uniquement sur la variante** (`allocation::*_alloc(cg, a.ty, &a.args, expr.id)`) — `a.strategy` n'est jamais relu côté codegen pour un mono-objet. Le champ est donc **mort** pour cet axe. Pire, `StackAlloc(a) => a.strategy = LibcMalloc` est sémantiquement faux : une alloc de pile estampillée « malloc libc ».

**Pourquoi (risque).** Pas de bug actif (le champ n'est pas lu), mais c'est un **piège à drift** : un futur lecteur qui ferait confiance à `StackAlloc.strategy` émettrait un `libc::malloc`/`libc::free` pour un objet de pile → mismatched-free. Le payload `expr/payloads.rs:34-36` documente même « `LibcMalloc` is overridden by sema » alors qu'il ne l'est jamais pour `StackAlloc`. État incohérent et trompeur.

**Correction proposée.** Soit ne pas stamper `.strategy` sur les variants mono-objet (le laisser hors du champ, ou ne le porter que sur `MallocArray`/`ArrayRepeat` qui le lisent réellement), soit stamper une valeur cohérente avec la variante (`StackAlloca` pour `StackAlloc`, `SharedAlloc` pour `SharedAlloc`, `ArenaBump` pour `ArenaAlloc`) afin que le champ ne mente jamais. Documenter que pour les mono-objets le tier est la variante (déjà dit dans `allocator-routing.md`, mais le code stampe quand même). CONV-001/CONV-029.

### [S3] Variant `HirAllocStrategy::StdlibFfiHandle` jamais stampé par aucun classifieur — enum mort — **crates/axle_hir/src/program/alloc_strategy.rs:57-60**

**Problème.** `StdlibFfiHandle` est défini, documenté, et traité défensivement dans **les trois** dispatchers codegen (`repeat.rs:87,106,124`, `malloc_array.rs:107`) et dans `buffer_drop` (`strategy.rs:86`). Mais aucune passe sema ne l'assigne jamais : la construction d'un handle stdlib est court-circuitée *en amont* du routing par `is_stdlib_handle` (`heap.rs:50`), et `alloc_routing/mod.rs` stampe `HeapAlloc`→`LibcMalloc` même pour ces classes (commentaire l.44-49). Le grep confirme : zéro affectation de `StdlibFfiHandle`.

**Pourquoi (risque).** Dette / bruit : une valeur d'enum non atteignable force du code de gestion exhaustif partout (correct au sens CONV-003, mais inerte) et suggère un chemin de tier qui n'existe pas, ce qui peut induire en erreur lors d'une revue du contrat tier. Pas de risque mémoire.

**Correction proposée.** Soit retirer le variant et la branche associée (si le court-circuit `is_stdlib_handle` reste l'unique mécanisme), soit, si on veut faire du tier la SSOT, faire réellement stamper `StdlibFfiHandle` par `alloc_routing` pour les classes handle et router `heap.rs` sur ce tier plutôt que sur `is_stdlib_handle`. Trancher pour supprimer la zone morte. CONV-003 (exhaustivité réelle vs cosmétique).

### [S3] Fallback dynamique « libc-only par construction » de `malloc_array_buffer` reposant sur un invariant non assert — **crates/axle_codegen/src/hir_codegen/aggregates/array/alloc.rs:283-287**

**Problème.** Le chemin dynamique (count non constant) de `malloc_array_buffer` rabat sur `emit_libc_malloc` et son commentaire affirme « This path is libc-only by construction : sema stamps `HugeAlloc` only when the count is a positive constant ». C'est vrai (`decide_array_repeat`/`decide_malloc_array` ne renvoient `Huge*` que sous `const_count`), mais le `tier == HugeChoice::Huge` arrivant ici est **silencieusement ignoré** : aucune assertion ne casse si l'invariant venait à être violé en amont.

**Pourquoi (risque).** Si une évolution de sema stampait `HugeAlloc` sur un count dynamique, le buffer serait alloué libc tandis que le free apparié resterait... libc aussi (car `classify_array_buffer_init`→`huge_size=None` pour count non-const, `strategy.rs:95`) — donc paire libc/libc, **sain par coïncidence**. La sûreté tient mais par accident de deux collapses indépendants ; un seul des deux côtés qui changerait casserait la paire. Surface de drift sans garde.

**Correction proposée.** Remplacer le `tier` ignoré par un `debug_assert!(tier == HugeChoice::Libc, "huge stamped on dynamic-count array")` dans la branche fallback, pour transformer une violation future en échec d'invariant debug plutôt qu'en mismatch potentiel. CONV-001.

### [S4] `HUGE_PAGE_MIN_BYTES` lu via `abi::symbol` au lieu de `limits` — deux chemins pour un seul SSOT — **crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs:108**

**Problème.** `use_huge_allocator` lit `axle_common::abi::symbol::HUGE_PAGE_MIN_BYTES`, qui n'est qu'un `pub use crate::limits::HUGE_PAGE_MIN_BYTES` (`abi/symbol.rs:60`). Le même fichier importe déjà `STACK_ALLOC_BYTES_MAX` directement depuis `limits` (l.23). Deux chemins d'accès pour deux seuils sœurs.

**Pourquoi (risque).** Aucun risque de valeur (un seul `const`, ré-exporté). Pure cohérence SSOT : la doc `allocator-routing.md:37` annonce `axle_common::limits::{STACK_ALLOC_BYTES_MAX, HUGE_PAGE_MIN_BYTES}`, mais le code lit le second via `abi::symbol`. Lecture incohérente du même SSOT.

**Correction proposée.** Lire `axle_common::limits::HUGE_PAGE_MIN_BYTES` directement, comme `STACK_ALLOC_BYTES_MAX`. CONV-007.

### [S4] `is_zero_fill` threadé jusqu'à `try_stack_alloc_buffer` puis ignoré — **crates/axle_codegen/src/hir_codegen/aggregates/array/alloc.rs:91**

**Problème.** `try_stack_alloc_buffer` reçoit `is_zero_fill: bool` mais l'annule aussitôt (`let _ = is_zero_fill; // both branches collapse to the same memset call today`). Le paramètre est mort.

**Pourquoi (risque).** Dette mineure + `bool` positionnel non utilisé (frôle CONV-015). Aucun risque mémoire.

**Correction proposée.** Retirer le paramètre tant que les deux branches collapsent sur le même `build_memset`, ou l'utiliser pour la séquence courte annoncée. CONV-015/CONV-029.

---

## Canaux de drift

1. **Le classifieur invoqué deux fois (phase 3 free, phase 5 alloc)** — canal principal (S2-1). Le principe « un stampeur, un lecteur » est violé : `decide_array_repeat`/`decide_malloc_array` sont des fonctions pures appelées à deux phases distinctes, séparées par `uninit_alloc` + transforms phase 4. La cohérence repose sur des invariants non gardés (uninit_ok ne change pas la classe libc/huge ; aucune transform phase 4 ne touche la const-ité du count).
2. **Tier mono-objet = variante, mais `.strategy` stampé en parallèle** (S3-1) — double source pour le même fait (la variante ET le champ), le champ étant mort et contradictoire pour `StackAlloc`.
3. **`ShareOwned` suppose heap sans lire de tier** (S2-2) — codegen prend une décision de désallocateur (`libc::free`) sur une supposition de forme de l'opérande, au lieu de lire un tier stampé.
4. **Double collapse libc qui se rattrape mutuellement** (S3-3) — le fallback dynamique alloc et le `huge_size=None` du free collapsent tous deux sur libc ; sain mais par coïncidence, pas par contrat explicite.
5. **`StdlibFfiHandle` : tier hors-bande** (S3-2) — la construction handle court-circuite le routing (`is_stdlib_handle`) au lieu de passer par un tier stampé ; le variant d'enum dédié reste mort.

Points **positifs** notables (le contrat tient là où ça compte) : le seuil huge n'est **jamais** re-dérivé côté codegen (lu via `HugeChoice` stampé) ; les trois dispatchers tableau sont **exhaustifs sans `_`** (un nouveau tier casse la compilation) ; `array_free.rs`/`refcount.rs` appliquent le dtor avant `shared_free`/`free` de façon cohérente single-objet et per-élément ; `classify_array_buffer_init` réutilise *littéralement* les classifieurs d'`alloc_routing` (pas de seuil dupliqué — CONV-007 respecté), ce qui borne le drift à l'axe temporel (S2-1) et non à des valeurs divergentes.

---

## Synthèse priorisée

1. **(S2-1) Unifier le stampage alloc/free des buffers-tableau.** Faire produire le `ArrayBufferDrop` par `alloc_routing` (phase 5) et émettre `DropArray` depuis ce champ stampé, ou à défaut ajouter un `debug_assert` de re-classification en phase 5. C'est le canal de drift le plus susceptible de devenir un S1 (mismatch munmap/libc) lors d'une évolution des transforms phase 4. — *handle_stmt.rs:265 / alloc_routing/mod.rs / emit_dec.rs:56-61*
2. **(S2-2) Sécuriser le `free` de `ShareOwned`.** Lire le tier de l'opérande (ou stamper `Heap`) avant le `libc::free(src)`, ou matérialiser l'invariant escape par un assert. — *transitions.rs:104*
3. **(S3-1) Assainir le champ `.strategy` mono-objet.** Ne pas stamper (ou stamper cohérent) sur `StackAlloc`/`ArenaAlloc`/`SharedAlloc`/`HeapAlloc` ; supprimer la valeur contradictoire `StackAlloc.strategy = LibcMalloc`. — *alloc_routing/mod.rs:43-55 / payloads.rs:34*
4. **(S3-2) Trancher sur `StdlibFfiHandle`.** Le supprimer (zone morte) ou le faire réellement stamper. — *alloc_strategy.rs:57*
5. **(S3-3) Assert dans le fallback dynamique libc-only.** — *array/alloc.rs:283*
6. **(S4) SSOT du seuil + paramètre mort `is_zero_fill`.** — *strategy.rs:108 / array/alloc.rs:91*

Aucune action sur le corpus de tests ni sur le contrat de langage n'est requise ni proposée : tous les findings sont internes au pipeline alloc/free et n'altèrent pas la sémantique observable des samples.
