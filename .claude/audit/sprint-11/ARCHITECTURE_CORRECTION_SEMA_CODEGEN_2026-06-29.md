# Correction d'architecture — Sema & Codegen

**Date:** 2026-06-29

Document de consolidation : 28 audits thématiques de sprint-11 (10 `CODEGEN_*`, 18
`SEMA_*`) fondus en **une** architecture corrigée pour `axle_sema` (L2) +
`axle_codegen` (L3). Aucune feature nouvelle. Le contrat fondateur reste la grille de
lecture : **sema decides, codegen transcribes** (CONV-001…004). Les corrections sont
des *replacements de faits* et des *centralisations*, jamais des ajouts de surface.

---

## Constat global

Les 28 rapports, lus ensemble, ne décrivent pas 28 problèmes isolés. Ils décrivent
**six pathologies systémiques** qui se répètent d'un module à l'autre. Ce qui
ressemble localement à « un petit doublon » est, à l'échelle du compilateur, le même
défaut structurel réinstancié.

1. **Le pelage d'alias/échappement est ré-implémenté, à chaque fois plus
   incomplètement, dans six passes.** Le `OriginMap` de `escape/` pèle correctement
   `Cast / Local / Field / SafeField / Index / Deref / AddrOf`. Mais
   `drop_insertion::peel_to_local` ne pèle que `Local/Cast` ; `ffi_string_ownership`,
   `loop_arena_scope`, `array_idioms/alias` ne reconnaissent que le `Local` nu ;
   `borrow_escape` ne descend pas dans le tail d'un value-`Block` ; et la
   stack-promotion des tableaux `T[N]` court-circuite l'escape analysis entièrement.
   **Chaque passe qui pèle moins que la référence ouvre un trou mémoire** :
   double-free, use-after-return, use-after-free, fuite. C'est la pathologie centrale,
   et la seule qui produit des findings **S1**.

2. **Des faits que sema connaît déjà sont re-dérivés ou dupliqués** — soit entre deux
   sites sema, soit (pire) entre sema et codegen, ce qui est exactement le canal de
   drift que CONV-001 interdit. Prédicat « strong-refcounted » écrit 3 fois ; forme
   « static array → par pointeur » écrite dans le callee ET le call-site ;
   byte-replicabilité calculée en sema ET en codegen ; signedness scalaire codée en dur
   `signed = true` en codegen alors qu'elle est stampée pour les vecteurs ; `INT_MIN`
   par largeur réécrit ; lookup `(class, method) → FunctionId` triplé.

3. **L'exhaustivité que le langage Rust et les watchdogs sont censés garantir est
   neutralisée par des `_ =>` placés *à l'intérieur* des `impl HirVisit`.** Les gardes
   `check_no_hir_stmt_walk_wildcard.sh` / `check_no_manual_full_hir_walk.sh` excluent
   délibérément les corps `impl HirVisit*`. Résultat : `definite_assignment` saute les
   branches `TryCatch` / court-circuit / `Defer` ; `async_lowering::child_exprs_mut`
   masque tout nouveau variant porteur d'`await` derrière `_ => Vec::new()`. Un nouveau
   `HirExprKind`/`HirStmtKind` est silencieusement ignoré au lieu de casser la
   compilation.

4. **Codegen prend des décisions de tier mémoire alors qu'il devrait les transcrire.**
   `FreeArray` et `free` appellent toujours `libc::free` quel que soit le tier ;
   `emit_buffer_alloc` et `malloc_array` rabattent six tiers sur libc-malloc
   silencieusement ; le layout d'un variant d'enum est reconstruit en deux endroits.
   Un mauvais stamp sema (ou un futur tier) n'est pas rejeté — il corrompt.

5. **Les invariants inter-crates les plus critiques ne vivent que dans des
   commentaires.** « le domaine sema ⊆ le domaine codegen » (trois tables de tailles
   divergentes), « `arena_per_iteration` est toujours `false` sur le moteur
   `for_of_range` », « la valeur insérée domine ses usages », « ce callee ne throw
   jamais ». Aucun n'est encodé en `internal_err` / `assert!` / fait stampé. Une dérive
   ne déclenche rien.

6. **Des objets-dieu et des walkers id miroirs.** `LowerCtx` porte 19 champs en 5
   grappes ; `BodySubstituter`, `StdlibBodyRemapper` et le collecteur
   `generic_body_refs` énumèrent les **mêmes** sites porteurs d'id en ~440 lignes
   mirrorées à la main — un nouveau variant porteur d'id doit être ajouté à trois
   endroits, et un fallback identité silencieux sur un `StringId` absent corrompt.

Deux constats transversaux *rassurants* recadrent le travail :

- **La quasi-totalité des alertes « fichier trop long » sont des faux positifs** : les
  comptes bruts incluent les `#[cfg(test)]`. En lignes de **production**, seuls ~7
  fichiers frôlent ou dépassent le cap CONV-017. Les découpages ne se justifient que
  pour ceux-là.
- **La centralisation SSOT est déjà exemplaire** sur les seuils (`axle_common::limits`),
  les labels (`labels.rs`), les symboles ABI (`axle_common::abi`) et les messages
  (`error::msg` / `SemanticError::*`). Les trous restants sont *ponctuels* (noms
  d'intrinsics, un littéral `"align"`, quelques messages de guard inline), pas
  structurels.

La conclusion d'architecture : **la dette n'est pas dispersée, elle est répétée.** Une
poignée de modules canoniques absorbe la majorité des 28 rapports.

---

## Carte actuelle (ASCII)

Flux des faits sema → codegen, avec les points de drift et de mauvais placement
marqués. Légende :

```
  ──▶   flux de donnée / lecture de champ stampé
  ⚠     canal de drift (un fait calculé/dupliqué à ≥2 endroits qui peuvent diverger)
  ╳     responsabilité mal placée (décision de forme prise hors de son étage)
  ☠     trou mémoire prouvé ou probable (S1/S2 escaladable)
```

```
                         AST (axle_ast, L1)
                              │
                              ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ axle_sema (L2)                                                              │
│                                                                             │
│  hir_builder/  ── LowerCtx (19 champs, 5 grappes) ╳ god-object              │
│      │            tables.rs IdTable "read-only" (doc fausse) ⚠              │
│      ▼                                                                       │
│  ESCAPE  escape/origin.rs : OriginMap  ── pèle Cast/Local/Field/SafeField/  │
│      │      Index/Deref/AddrOf  ◀── LA RÉFÉRENCE (complète)                  │
│      │                                                                       │
│      │   ┌─ collector.rs  : EscapeCollector  (walker évasion #1)            │
│      │   └─ arena/escape.rs: FrameWalker      (walker évasion #2) ⚠ divergent│
│      │      loop_arena_scope.rs : détecte par TYPE, pas par origine ☠       │
│      │      (auto-promo n'estampille jamais ArenaRef → reset unsound)        │
│      ▼                                                                       │
│  CHECKS (CheckRegistry, ordre = data)                                       │
│   ownership ──▶ refcount_balance ⟂ ──▶ drop_insertion ⟂ ──▶ exception_check │
│      │              │                       │                    ▲          │
│      │              │ is_inc_balanced_shared │ is_strong_shared   │          │
│      │              └─────────⚠ strong-refcounted prédicat ×3 ────┘          │
│      │   borrow_escape : ne descend pas dans Block tail ☠                    │
│      │   drop_insertion::peel_to_local : Local/Cast SEULEMENT ☠              │
│      │       └ projection let b=obj.buf non reconnue → double-free ☠        │
│      │   exception_check ⚠ PAS de requires(DropInsertion)                   │
│      │   definite_assignment : _ => dans impl HirVisit (TryCatch,&&,Defer) ☠ │
│      ▼                                                                       │
│  ANALYSES (run_all)  ── stampent les champs lus par codegen                 │
│   alloc_routing (strategy.rs) ⚠ byte-replicability recalc + array stack     │
│       promote SANS escaped-set ☠                                            │
│   index_signedness  ── stampe idx_signedness (scalaire OK, vecteur OK)      │
│   ffi_string_ownership : peel Local-nu seulement ☠ (Ternary/match/rebind)   │
│   may_throw : Import/Lambda = non-throwing (sous-taint) ☠                   │
│   subclass_closure, param_abi_attrs, load_abi_attrs … (sains)               │
│                                                                             │
│  stdlib_class/  body_subst.rs ┐                                             │
│                 body_remap.rs ├─ ⚠ MÊME walker id, ~440 lignes mirrorées ×3 │
│   (build) generic_body_refs.rs┘   fallback StringId identité silencieux ☠   │
└───────────────────────────────────────────────────────────────────────────┘
                              │  HirProgram (immutable, champs stampés)
                              ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ axle_codegen (L3) — lit HIR seulement (R-06)                                │
│                                                                             │
│  expr/dispatcher · stmt/dispatcher  (exhaustifs, sains)                     │
│      │                                                                       │
│      ▼                                                                       │
│  alloc/heap.rs lower_alloc ◀── lit HirAllocStrategy (bon)                   │
│      │   malloc_array.rs emit_buffer_alloc ╳ rabat 6 tiers → libc, silencieux│
│      ▼                                                                       │
│  free.rs / array_free.rs / refcount.rs                                      │
│      │   FreeArray + Free ╳ TOUJOURS libc::free (tier-blind) ☠              │
│      │   DropArray munmap 16B trop court (header) ☠                         │
│      │   dec-drop diamond ⚠ dupliqué ×2 (+ ×½)                               │
│      │   counter alloca HORS entry-block (boucle) → stack overflow ☠        │
│      ▼                                                                       │
│  ops/arith,cmp ╳ signedness scalaire codée en dur signed=true ☠(latent)     │
│      INT_MIN ⚠ dupliqué ; byte size ⚠ 3 tables divergentes (sema⊆codegen ⚠) │
│  aggregates/enum ⚠ layout variant reconstruit ×2 (ctor vs match)            │
│  ctx/cache_api ⚠ 3 listes de cache-clear ; dominance non vérifiée ☠         │
└───────────────────────────────────────────────────────────────────────────┘
```

---

## Architecture cible (ASCII)

Les faits naissent **une fois**, au bon étage, et sont lus sans recalcul. Les helpers
centralisés sont encadrés ; chaque flèche d'un consommateur vers un helper remplace une
ré-implémentation locale.

```
  Légende :  ◆ helper/ module canonique (un seul producteur)
             ──▶ consommateur lit le helper / le champ (plus de re-dérivation)
             ✔ exhaustif sans wildcard (casse la compil si un variant manque)
             ⛔ internal_err sur cas impossible (l'invariant verbal devient mécanique)
```

```
 axle_hir (L1)  ◆ HirType helpers (faits structurels, purs, sans état) :
                   ◆ is_strong_refcounted()   ◆ is_static_array()
                   ◆ is_dynamic_array()        ◆ is_integer() (déjà là)
                   ◆ int_min_u64(width)        ◆ is_nonnull_pointer() (déjà là)
                        ▲            ▲            ▲           ▲
        ┌───────────────┘            │            │           └──────────────┐
        │ (sema)                     │ (sema+codegen)          (codegen)      │
        │                           │                                        │
┌───────┴────────────────────────────────────────────────────────────────────┐
│ axle_sema (L2)                                                              │
│                                                                             │
│  ◆ hir_passes/alias/  (NOUVEAU — extrait de OriginMap)                       │
│     peel_alias_chain(expr) -> AliasRoot   (Cast/Local/Field/SafeField/      │
│                                            Index/Deref/AddrOf)               │
│  ◆ hir_passes/escape/positions.rs  EscapePositions trait                    │
│     classify_escape(expr|lvalue) -> EscapeKind  (Return/Field/Index/Deref/  │
│                                                  Arg-retaining/Spawn/Branch) │
│        ▲      ▲        ▲        ▲          ▲            ▲                     │
│        │      │        │        │          │            │ (un seul classifieur)│
│   escape   drop_     ffi_str  loop_      array_       borrow_                 │
│   collector insertion ownersh arena_     idioms/      escape                 │
│   +arena/   peel→     candidate scope    alias        (Block tail ✔)         │
│   (1 walker)alias     reads    (origine!) (write-set)                        │
│             ──▶       ──▶       ──▶        ──▶          ──▶                    │
│                                                                             │
│  ◆ MethodResolution helper   ──▶ may_throw, ffi_string_ownership, calls,    │
│     resolve(class,method)->fid   autovec  (lookup (class,method)→fid ×1)     │
│                                                                             │
│  CHECKS : exception_check  ── requires(DropInsertion) ✔ (arête ajoutée)     │
│  definite_assignment / async child_exprs / type resolve : walkers ✔ sans _  │
│                                                                             │
│  ANALYSES : alloc_routing ◆ stampe fill_byte (byte pattern décidé ici)      │
│             + array stack-promote consomme l'escaped-set ──▶ alias/escape   │
│             ◆ scalar_signedness stampé (comme idx_signedness / Vec.signed)  │
│                                                                             │
│  ◆ stdlib_class/id_rewriter.rs  IdRewriter trait + 1 walker générique       │
│     ◀── body_subst, body_remap, generic_body_refs (collector) le partagent  │
│         (~440 lignes → 1) ; StringId absent ⛔ internal_err                  │
│                                                                             │
│  ◆ LowerCtx éclaté : GenericInstState · CrateResolution · LowerFlags        │
└───────────────────────────────────────────────────────────────────────────┘
                              │ HirProgram (champs : fill_byte, scalar_signedness,
                              │             HirAllocStrategy, …)
                              ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ axle_codegen (L3)                                                           │
│                                                                             │
│  ◆ alloc/tier_resolver.rs  (NOUVEAU)                                         │
│     tier_allocators(strategy) -> (allocator_sym, deallocator_sym, hdr_size) │
│        ▲          ▲            ▲              ▲                              │
│   emit_buffer  malloc_array  FreeArray / free / DropArray                   │
│   _alloc       ──▶           ──▶ (tier-correct buffer free) ✔               │
│   ──▶          tier impossible ⛔ internal_err (plus de rabat silencieux)    │
│                                                                             │
│  ◆ emit_refcount_dec_with_drop(cg, ptr, class)  ◀── refcount, array_free,   │
│     (diamant dec-then-drop unique)                  transitions             │
│  ◆ variant_payload_struct(cg, enum, idx)  ◀── enum_ctor, match_enum         │
│                                                                             │
│  ops/arith,cmp ──▶ lit scalar_signedness (plus de signed=true en dur)       │
│                ──▶ HirType::int_min_u64 / is_static_array (plus d'inline)    │
│  ctx/cache_api : ◆ BlockCacheRegistry seul pilote tous les clear ✔          │
│                  record_heap_ptr_dominator_stable ⛔ debug_assert(domine)    │
│  RuntimeCall::arg_int ⛔ largeur canonique par symbole (plus d'inférence)    │
└───────────────────────────────────────────────────────────────────────────┘
```

---

## Corrections par thème

### 1. Module canonique de pelage d'alias + classifieur de position d'échappement (LE fix mémoire central — S1)

**Problème systémique.** Le pelage d'alias et la détection de position d'échappement
sont réimplémentés dans au moins six passes, chacune couvrant un sous-ensemble
*différent* et *incomplet* des formes que `OriginMap` traite correctement. Toute passe
qui pèle moins que la référence laisse un alias non reconnu, donc un cleanup posé en
trop (double-free) ou en moins (fuite), ou une promotion de tier sur une valeur qui
échappe (use-after-return / use-after-free).

Inventaire des sous-couvertures (toutes convergent vers la même cause) :

- `drop_insertion::peel_to_local` pèle `Local/Cast` seulement ; une init de backing par
  **projection** (`let b = obj.buf` avec `buf : T[]`, `let b = arr[i]`) n'est pas
  reconnue comme alias → double-free (`SEMA_DROP_INSERTION_REFCOUNT` F1, F13).
- `ffi_string_ownership` ne reconnaît que le `Local` nu ; les disqualifications via
  `Ternary` / `null-coalesce` / `match` / rebind ne sont pas captées → `owns_ffi_string`
  reste vrai → double-free/use-after-free (`SEMA_ANALYSES_STAMPED_FACTS` S2-001).
- `loop_arena_scope` détecte l'échappement **par type** (`is_arena_typed`) au lieu de
  **par origine** ; une alloc auto-promue en arène n'estampille jamais `ArenaRef`, donc
  le reset per-itération est posé alors que la valeur survit → use-after-free
  (`SEMA_ESCAPE_ARENA_ANALYSIS` S1-01, S2-01).
- `array_idioms/alias` re-roule une write-detection qui rate les sous-expressions
  d'assignment et les `Compound`/`IncDec` → memcpy avec overlap = UB
  (`SEMA_HIR_OPTIMIZATION_PASSES` S2-1, S3-4).
- `borrow_escape` ne descend pas dans le tail d'un value-`Block` (`Block => {}`) → un
  borrow retourné via une arm de `match` échappe sans E0513
  (`SEMA_OWNERSHIP_BORROW_CHECK` S1-1).
- La stack-promotion de buffer `T[N]` (`alloc_routing`) décide « assez petit pour la
  pile » **sans passer par l'escaped-set** → use-after-return
  (`SEMA_MEM_ALLOCATION_ROUTING` S1-F1 ; côté lecture : `CODEGEN_MEM_INDEX_GEP` S2-002,
  `CODEGEN_AGGREGATES_ARRAY_ENUM` S3-001).
- Deux walkers d'évasion quasi-identiques mais à sémantique de marquage divergente :
  `escape/collector.rs::EscapeCollector` vs `escape/arena/escape.rs::FrameWalker`
  (`SEMA_ESCAPE_ARENA_ANALYSIS` S2-02).
- Écriture champ/index d'une valeur refcountée sans inc/dec apparent
  (`SEMA_ASSIGNMENT_LVALUE` S2-1) — même racine : le site d'écriture n'est pas reconnu
  comme alias par le pelage.

**Rapports concernés.** `SEMA_DROP_INSERTION_REFCOUNT`, `SEMA_ANALYSES_STAMPED_FACTS`,
`SEMA_ESCAPE_ARENA_ANALYSIS`, `SEMA_HIR_OPTIMIZATION_PASSES`,
`SEMA_OWNERSHIP_BORROW_CHECK`, `SEMA_MEM_ALLOCATION_ROUTING`, `SEMA_ASSIGNMENT_LVALUE`,
et côté lecture `CODEGEN_MEM_INDEX_GEP`, `CODEGEN_AGGREGATES_ARRAY_ENUM`.

**Cible.** Deux modules canoniques dans `axle_sema` (L2), extraits de l'implémentation
de référence (`hir_passes/escape/origin.rs`) :

- `crates/axle_sema/src/hir_passes/alias/mod.rs` — `peel_alias_chain(expr) -> AliasRoot`
  pelant l'**ensemble complet** `Cast / Local / Field / SafeField / Index / Deref /
  AddrOf`, plus une variante `lvalue_write_target(&HirLValue) -> Option<AliasRoot>` pour
  les sites d'écriture (consommée par `array_idioms`, `assignment`, et l'init
  single-owner de `drop_insertion`).
- `crates/axle_sema/src/hir_passes/escape/positions.rs` — un trait `EscapePositions` +
  `classify_escape(node) -> EscapeKind` (`Returned / StoredField / StoredIndex /
  StoredDeref / RetainingArg / Spawn / Branch / InFrame`). Les deux walkers d'évasion
  (`EscapeCollector`, `FrameWalker`) et `borrow_escape` l'implémentent au lieu de leurs
  matchs ad hoc ; la descente dans le tail de value-`Block` y est traitée une fois.

Migrants : `escape/collector.rs`, `escape/arena/escape.rs`, `drop_insertion`
(`peel_to_local` → `alias::peel_alias_chain`), `ffi_string_ownership`,
`loop_arena_scope` (passe de la détection par type à la détection par origine via
l'`OriginMap`/escaped-set), `array_idioms/alias`, `borrow_escape`, et
`alloc_routing::strategy` (la stack-promotion array consomme l'escaped-set au lieu de
décider seule).

**Bénéfice anti-bug.** Un seul endroit pèle ; un seul endroit classe une position
d'échappement. Une forme d'alias supplémentaire (futur variant) est traitée une fois
pour tous les consommateurs. Les findings S1 (use-after-free arène, double-free
projection, use-after-return array, borrow échappé via Block) disparaissent en bloc
parce qu'ils partagent la même cause. C'est la correction à plus fort levier du sprint.

### 2. Prédicats/faits dupliqués → helpers `HirType` (L1) ou champs stampés

**Problème systémique.** Des faits que sema connaît sont recalculés à plusieurs sites,
parfois des deux côtés de la frontière sema/codegen — le canal de drift exact que
CONV-001 interdit. Une divergence ne produit aucun diagnostic : elle corrompt l'IR.

**Rapports concernés & inventaire :**

- *Prédicat « strong-refcounted » ×3* — `is_inc_balanced_shared` (`refcount_balance`)
  vs `is_strong_shared` (`drop_insertion`), copiés textuellement
  (`SEMA_DROP_INSERTION_REFCOUNT` F2). → **`HirType::is_strong_refcounted()`** (L1).
- *Static/dynamic array* — `matches!` inline (gep.rs), `is_static_array` local
  (receiver.rs), dynamic hand-rolled à côté de la méthode `is_dynamic_array()`
  existante (`CODEGEN_MEM_INDEX_GEP` S3-001) ; et la forme « static array → par
  pointeur » dupliquée callee (`types.rs::param_abi_type`) vs call-site
  (`args.rs::lower_arg`) (`CODEGEN_DISPATCH` S2). →
  **`HirType::is_static_array()` / `is_dynamic_array()`** + un
  **`is_static_array_by_pointer(ty)`** dérivé, lus des deux côtés ABI.
- *INT_MIN par largeur* — `1u64 << 63` / `1u64 << (w-1)` dupliqué arith.rs ≡
  vector_div_guard.rs (`CODEGEN_OPS_CASTS_NUMERIC` S3-01). →
  **`HirType::int_min_u64(width)`** (ou helper `axle_common`).
- *Signedness scalaire* — codée en dur `signed = true` (`arith_int` toujours signé,
  `scalar_cmp` toujours `S*`, `match_int_width` toujours `sext`/`sitofp`) alors que la
  signedness vectorielle est correctement stampée (`HirType::Vec { signed }`)
  (`CODEGEN_OPS_CASTS_NUMERIC` S2-01). C'est le **seul levier** de miscompilation le
  jour où un scalaire non signé apparaît. → **champ stampé `scalar_signedness`** (même
  modèle que `idx_signedness`), lu par `ops::arith`/`ops::cmp`/`casts`.
- *Byte-replicability / fill byte* — calculée en sema (`alloc_routing::strategy`) ET en
  codegen (`fill.rs::scalar_byte_size`) (`SEMA_MEM_ALLOCATION_ROUTING` F3 +
  `CODEGEN_AGGREGATES_ARRAY_ENUM` S2-002). → **champ stampé `fill_byte: Option<u8>`** ;
  codegen lit, ne recompute pas.
- *Lookup `(class, method) → FunctionId` triplé* — `may_throw`,
  `ffi_string_ownership`, et les calls (`SEMA_ANALYSES_STAMPED_FACTS` S3-001,
  `SEMA_AUTOVEC_ASYNC_LOWERING`, `SEMA_EXPR_CALL_DISPATCH`). → helper sema partagé
  **`MethodResolution::resolve(class, method)`**.
- *Prédicat de trivialité inline* — `inline_trivial::is_trivial` miroir d'un test
  codegen sans SSOT (`SEMA_HIR_OPTIMIZATION_PASSES` S3-1). → prédicat partagé dans
  `axle_hir`.
- *Re-énumération « integer »* — `require_integer_index` réénumère au lieu d'appeler
  `HirType::is_integer()` (`SEMA_ASSIGNMENT_LVALUE` S3-1). → déléguer.

**Cible.** Les faits *structurels purs* (dérivables du seul `HirType`) deviennent des
méthodes sur `axle_hir::HirType` (L1) : `is_strong_refcounted`, `is_static_array`,
`is_dynamic_array`, `int_min_u64`. Les faits *contextuels* (dépendent du programme ou
du flot) deviennent des **champs stampés** lus par codegen : `scalar_signedness`
(par nœud d'op, comme `idx_signedness`), `fill_byte` (sur le nœud d'alloc, par
`alloc_routing`). Le lookup `(class, method)` devient un helper sema réutilisable.

**Bénéfice anti-bug.** Le placement en L1 garantit que sema ET codegen lisent la même
définition (R-03/R-06 : codegen ne dépend que de `axle_common` + `axle_hir`, donc un
helper `HirType` est lisible des deux côtés sans violer le layering). La signedness
scalaire stampée ferme le seul canal de miscompilation latent identifié. Plus aucun
`fn(&HirType) -> bool` re-dérivant un fait en codegen (CONV-001).

### 3. Walkers `impl HirVisit` exhaustifs (wildcard-free) + extension du watchdog

**Problème systémique.** Les watchdogs d'exhaustivité
(`check_no_hir_stmt_walk_wildcard.sh`, `check_no_manual_full_hir_walk.sh`) excluent
explicitement les corps `impl HirVisit*`, partant du principe qu'un `impl HirVisit` est
exhaustif par construction. Mais un `_ =>` placé *dans* une méthode de visite réintroduit
exactement le trou que les gardes ferment ailleurs — et il échappe au grep. Conséquence
double : faux négatifs de correction (uninit non détecté) et fragilité d'évolution (un
nouveau variant est silencieusement sauté).

**Rapports concernés & sites :**

- `definite_assignment` : `TryCatch => walk linéaire` rate le faux négatif uninit sur le
  chemin `catch` ; les opérateurs court-circuit (`&&`/`||`/`??`) délégués au walk
  linéaire ratent le RHS conditionnel ; `Defer(_) => {}` saute le corps ; deux `_ =>`
  dans `impl HirVisit` neutralisent CONV-003/028 (`SEMA_FLOW_DEFINITE_ASSIGN` S1-F1,
  S1-F2, S2-F4, S2-F5).
- `async_lowering::child_exprs_mut` : `_ => Vec::new()` masque tout nouveau variant
  porteur d'`await` (`SEMA_AUTOVEC_ASYNC_LOWERING` AS-3/AV-3).
- `types/mod.rs::resolve_with_type_params` : `_ => None` vs l'exhaustif
  `collect_named_refs` voisin (`SEMA_TYPES_BOUNDS_ASSIGNABILITY` F2).
- `exception_check` : `HirCallTarget::TraitMethod => None` rend silencieux les sites
  d'appel de méthode de trait (`SEMA_EXCEPTION_ASYNC_CHECKS` F-03) ; `may_throw` traite
  `Import` et `Lambda` comme non-throwing (`SEMA_ANALYSES_STAMPED_FACTS` S2-003/004).
- Côté codegen, le symétrique : `widen_value_to_i64` / `narrow_i64_to_hir_type` matchent
  `_other` en prétendant être exhaustifs (`CODEGEN_EXCEPTIONS_CONCURRENCY` F-07).

**Cible.** Rendre ces walkers wildcard-free (énumération nommée de chaque variant,
quitte à `=> {}` *explicite* par variant inerte documenté). Puis **étendre le watchdog**
`check_no_hir_stmt_walk_wildcard.sh` pour couvrir aussi les corps `impl HirVisit* /
HirVisitMut` : un `_ =>` y devient une violation, sauf liste blanche justifiée à une
ligne. Modules touchés : `hir_checks/flow/definite_assignment.rs`,
`hir_passes/async_lowering/normalize.rs`, `hir_builder/types/mod.rs`,
`hir_checks/exception_check.rs`, `hir_analyses/may_throw.rs`, et côté codegen
`concurrency/await_op.rs`.

**Bénéfice anti-bug.** L'ajout d'un `HirExprKind`/`HirStmtKind`/`HirCallTarget` casse la
compilation de tout consommateur (le principe CONV-003/028 enfin appliqué *partout*).
Les faux négatifs d'uninit (`definite_assignment`) et les exceptions avalées
(`exception_check`/`may_throw`) sont traités à leur source.

### 4. `IdRewriter` trait + un walker générique (fin des ~440 lignes mirrorées)

**Problème systémique.** Trois walkers énumèrent le **même** ensemble de sites porteurs
d'id sur un `HirFunction` : `instantiate::BodySubstituter` (substitue
`TypeParam`/`User`), `stdlib_class::body_remap::StdlibBodyRemapper` (re-mappe
build-relative → user par nom), et le collecteur de build
`generic_body_refs::collect_generic_body_refs` (lit les id → noms). La doc reconnaît
explicitement que le collecteur est le « miroir read-only » du remapper. ~440 lignes de
`match` mirroré à la main : un nouveau variant porteur d'id doit être ajouté aux trois,
et le moindre désaccord casse le build stdlib ou corrompt une instanciation.

Aggravant : `body_remap.rs` a un **fallback identité silencieux** sur un `StringId`
absent de la map → un id stale persiste → corruption d'index
(`SEMA_STDLIB_CLASS_SYNTHESIS` F-1).

**Rapports concernés.** `SEMA_STDLIB_CLASS_SYNTHESIS` (F-2 walker id ×3, F-6
`rebind_kind_class` ×2, F-7 `remap_pattern`/`remap_array_cleanup` ×2, F-1 fallback
silencieux).

**Cible.** `crates/axle_sema/src/hir_builder/stdlib_class/id_rewriter.rs` — un trait
`IdRewriter` exposant `rewrite_type_id`, `rewrite_function_id`, `rewrite_string_id`,
`rewrite_method_slot`, et **un** walker générique `rewrite_function_body<R: IdRewriter>`
qui descend exhaustivement (sans `_`) tous les sites porteurs d'id. Les trois passes
deviennent trois implémentations du trait : `BodySubstituter` (substitution),
`StdlibBodyRemapper` (remap par nom), et le collecteur (collecte). Le fallback identité
`StringId` devient un `internal_err` (id absent = bug, pas un no-op). `rebind_kind_class`
et `remap_pattern`/`remap_array_cleanup` sont absorbés par le walker partagé.

**Bénéfice anti-bug.** Un seul walker exhaustif : impossible qu'un site soit traité par
deux des trois et oublié par la troisième. Un nouveau variant porteur d'id casse les
trois en même temps (à la compilation). Le `internal_err` sur `StringId` absent
transforme une corruption silencieuse en échec net et localisé. ~440 lignes → ~1 walker.

### 5. Résolveur de tier codegen unique + `internal_err` sur tier impossible

**Problème systémique.** Codegen prend des décisions de tier mémoire qu'il devrait
transcrire, et les rabats silencieux masquent un mauvais stamp sema au lieu de le
rejeter. Le free n'est pas tier-correct ; l'alloc rabat plusieurs tiers sur libc ; le
diamant dec-then-drop est copié ; le layout d'enum est reconstruit deux fois.

**Rapports concernés & sites :**

- `FreeArray` (array_free.rs) et `free` (free.rs) appellent **toujours** `libc::free`,
  ignorant le tier ; seul `DropArray` route le huge via `__axle_runtime_huge_free`. Un
  tableau huge d'éléments `Shared<U>` atteignant `FreeArray` est libéré avec le mauvais
  désallocateur → corruption (`CODEGEN_ALLOC_TIERS_MEMORY` S1-001, S2-001).
- `DropArray` huge ajuste la base pour le header (`ptr - 16`) mais `free_size` exclut le
  header → `munmap` 16 octets trop court → fuite (`CODEGEN_ALLOC_TIERS_MEMORY` S1-003).
- `emit_buffer_alloc` (malloc_array.rs) rabat six tiers non-huge sur `use_huge = false`
  → libc-malloc, collapsant la paire allocateur/désallocateur silencieusement
  (`CODEGEN_MEM_INDEX_GEP` S2-001) ; idem fallback `malloc_array_buffer` qui ne lit
  jamais son paramètre `tier` (`CODEGEN_AGGREGATES_ARRAY_ENUM` S2-003).
- Diamant dec-then-drop identique ×2 (`refcount.rs` ≡ `array_free.rs`) + partiel
  (`transitions.rs`) (`CODEGEN_ALLOC_TIERS_MEMORY` S2-002).
- Layout du variant-struct d'enum reconstruit en deux endroits (`enum_ctor.rs` vs
  `match_enum.rs`) → drift d'offset GEP write-side/read-side
  (`CODEGEN_AGGREGATES_ARRAY_ENUM` S2-001).
- Counter alloca de la boucle d'element-walk **hors entry-block** → re-alloc par
  itération → stack overflow (`CODEGEN_ALLOC_TIERS_MEMORY` S1-002).

**Cible.** `crates/axle_codegen/src/hir_codegen/alloc/tier_resolver.rs` —
`tier_allocators(strategy: HirAllocStrategy) -> TierOps { allocator, deallocator,
header_size }`, consommé par `emit_buffer_alloc`, `malloc_array`, `FreeArray`, `free`,
`DropArray`. Un tier qui ne peut pas atteindre un site donné retourne un
**`internal_err`** (CONV-023) au lieu d'un rabat silencieux. Plus :
`emit_refcount_dec_with_drop(cg, ptr, class_id)` (diamant unique, le sentinelle
last-drop nommé en `const`), et `variant_payload_struct(cg, enum_ty, variant_index)`
(layout d'enum unique, write & read). Le counter de la boucle d'element-walk passe par
`build_entry_alloca` (invariant entry-block respecté).

**Bénéfice anti-bug.** Le tier est lu, jamais rabattu : un mauvais stamp sema échoue
proprement (`internal_err`) au lieu de corrompre via le mauvais désallocateur. Le header
huge est inclus dans le `munmap` (plus de fuite). Le layout d'enum a une seule source
(plus de drift GEP). Le diamant dec-then-drop a une seule définition (le jour où le
sentinelle change, un seul site bouge).

### 6. Invariants inter-crates verbaux → `internal_err` / `assert!` / faits stampés

**Problème systémique.** Les invariants qui *garantissent* la correction inter-crates ne
vivent que dans des commentaires. Une dérive ne déclenche rien — elle miscompile.

**Rapports concernés & invariants à mécaniser :**

- *« domaine sema ⊆ domaine codegen »* : trois tables de tailles divergentes
  (`static_size_bytes`, `scalar_byte_size`, sema `storage_size_bytes`) divergent sur
  pointeurs/f16 (`CODEGEN_AGGREGATES_ARRAY_ENUM` S3-003, S2-002). → unifier les tables
  codegen + un test/`debug_assert` actant l'inclusion ; ajouter `PointerType => Some(8)`.
- *« `arena_per_iteration` toujours `false` sur `for_of_range` »* : le moteur range
  réimplémente le scaffolding et code `arena_mark: None`, mais si sema stampe `true`, le
  reset est sauté → fuite (`CODEGEN_LOOPS_MATCH_CONTROL` S2-002). → `internal_err` si
  `arena_per_iteration == true` atteint ce moteur, ou convergence des deux moteurs de
  boucle.
- *« la valeur insérée domine ses usages »* : `record_heap_ptr_dominator_stable` fait
  confiance sans vérifier → use-before-def (`CODEGEN_CTX_STATE_CARRIERS` S3-003). →
  `debug_assert!` que l'instruction définissante est dans l'entry-block.
- *« ce callee ne throw jamais »* : `task_is_alive`/`future_is_done` n'émettent pas de
  post-call check (`CODEGEN_EXCEPTIONS_CONCURRENCY` F-06) ; `RuntimeCall::arg_int` infère
  la largeur depuis la valeur, pas la signature du symbole → mauvaise largeur passée au
  callee (`CODEGEN_FUNCTIONS_RUNTIME_BUILTINS` F1). → contrat documenté + table de
  largeurs canoniques par symbole (`debug_assert` dans `arg_int`).
- *Panics inkwell `into_pointer_value()`/`into_int_value()`* sur mismatch de type
  (`CODEGEN_FUNCTIONS_RUNTIME_BUILTINS` F2, `CODEGEN_AGGREGATES_ARRAY_ENUM` S4-003) →
  helpers `cg.expect_ptr(v, msg)` / `cg.expect_int(v, msg)` retournant `Result`
  (`internal_err`) plutôt qu'un crash (CONV-021/023).
- *Cache-clear ×3 listes* : `rotate_for_new_block` / `clear_local_load_cache` /
  `invalidate_loads_through_buffer` énumèrent à la main des sous-ensembles chevauchants
  sans SSOT typé → un cache ajouté demain, câblé dans le registry mais oublié dans
  `clear_local_load_cache`, ressort une SSA stale après un call alias-leaking →
  miscompile (`CODEGEN_CTX_STATE_CARRIERS` S2-001, S3-001). → tout passe par
  `BlockCacheRegistry` (catégories de cache typées), couvert par le test existant.
- *`handle_type_is_portable` miroir codegen sans lien mécanique*
  (`SEMA_EXCEPTION_ASYNC_CHECKS` F-08). → commenter le fichier/fonction codegen
  jumeau, ou prédicat partagé.

**Cible.** Chaque invariant verbal devient soit un `internal_err` (cas impossible
atteint = bug sema↔codegen), soit un `debug_assert!` (invariant de dominance/largeur),
soit un fait stampé. Le `BlockCacheRegistry` devient le seul pilote des invalidations de
cache (catégories typées). Placement : tout en `axle_codegen`, sauf le prédicat de
portabilité de handle qui reste un miroir sema documenté.

**Bénéfice anti-bug.** Une dérive sema↔codegen échoue net (CI / debug) au lieu de
miscompiler en silence. La troisième liste de cache-clear oubliée devient impossible
(une seule source). Les panics inkwell deviennent des erreurs propagées.

### 7. God-object `LowerCtx` → param-objects CONV-014

**Problème systémique.** `LowerCtx` porte 19 champs regroupables en 5 grappes
fonctionnelles ; il est passé partout, et chaque grappe pollue tous les sites qui n'en
utilisent qu'une autre. C'est l'anti-pattern CONV-014 (un groupe qui voyage ensemble
doit devenir une struct nommée).

**Rapports concernés.** `SEMA_LOWER_CTX_TABLES` (S2 god-object 19 champs ;
S2 doc `IdTable` « read-only after pre-pass » fausse car les fns imbriquées mutent ;
S4 `type_ids: HashSet<u32>` au lieu de `HashSet<TypeId>` CONV-016).

**Cible.** Éclater `crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs` en grappes :
`GenericInstState` (état d'instanciation générique), `CrateResolution` (résolution
cross-crate / vues d'id), `LowerFlags` (mode-flags). `LowerCtx` agrège ces sous-structs.
Corriger la doc de `tables.rs` (l'`IdTable` n'est pas read-only — router les écritures
tardives via `try_insert` avec invariant explicite) et typer `type_ids` en
`HashSet<TypeId>` (CONV-016).

**Bénéfice anti-bug.** Réduit la surface de mutation accessible depuis chaque site
(moins de couplage = moins d'invariants violables) ; un `bool` positionnel sémantique
devient un type nommé (CONV-015/016) ; la doc cesse de mentir sur le cycle de vie de
l'`IdTable`.

### 8. Invariant d'ordre de passe encodé (`ExceptionCheck requires(DropInsertion)`)

**Problème systémique.** L'ordre `drop_insertion` *avant* `exception_check` est un
invariant documenté (drop-insertion pousse des decs/frees qui doivent être comptés dans
la propagation d'exception), mais l'arête `requires()` n'existe pas dans le
`CheckRegistry`. `assert_topological` ne peut donc pas le vérifier ; un réordonnancement
futur passerait silencieusement.

**Rapports concernés.** `SEMA_HIR_BUILDER_PIPELINE` (S2 arête manquante ; S3 bit
`analyses_run` posé séparément de `compute` → drift CONV-001 ; S3 doc « fifteen/twelve »
checks vs 14/11 réels CONV-035).

**Cible.** Ajouter `requires(DropInsertion)` à l'adaptateur `ExceptionCheck` dans
`crates/axle_sema/src/hir_builder/pipeline/checks_run.rs`. Faire poser à chaque
`compute()` son propre bit `analyses_run` (au lieu d'un câblage séparé dans
`orchestrate.rs`). Corriger le compte de checks dans `sema/pipeline/overview.md`
(14 adaptateurs, 11 read-only + 3 interleaved).

**Bénéfice anti-bug.** `assert_topological` (debug) verrouille l'ordre : tout
réordonnancement qui violerait l'invariant casse en CI. Le bit `analyses_run` posé par
le `compute` lui-même supprime le drift « passe exécutée mais bit non posé » (et
inversement).

### 9. Doc drift (CONV-035) — réaligner spec et code dans le même registre

**Problème systémique.** Plusieurs docs d'aire décrivent un comportement que le code ne
tient pas (ou plus). Une doc qui ment est pire qu'absente (CONV-035).

**Rapports concernés & divergences :**

- `memory/runtime/destructors.md` affirme qu'un `drop()` explicite auto-libère les
  champs heap ; le code (`synth_dtor`) ne synthétise le free de champs que pour une
  classe **sans** `drop()` (`SEMA_CTOR_DTOR_SYNTHESIS` S2-001). → trancher l'intention
  (fuite probable si la doc est juste) puis aligner.
- `sema/checks/exception-and-return.md` dit « name-based coverage » ; la couverture est
  décidée par chaîne de noms mais le *catch* runtime est id-based — la doc doit décrire
  l'équivalence exacte, pas affirmer un seul modèle (`SEMA_EXCEPTION_ASYNC_CHECKS`
  F-04).
- `memory/tiers/shared-refcount.md` dit qu'un argument passé à un paramètre `HeapShared`
  est inc'd ; le code ne le fait pas (`SEMA_DROP_INSERTION_REFCOUNT` F3). → corriger la
  doc (les params ne sont pas dec'd).
- Docs match (`match_expr/mod.rs`, `axle_hir/pattern.rs`) : « AST verbatim, no
  HirPattern » / variants « Unsupported » — faux (`SEMA_MATCH_PATTERN_LOWERING` F4, F5).
- `tables.rs` doc « read-only after pre-pass » fausse (`SEMA_LOWER_CTX_TABLES` S2) ;
  narration temporelle « pre-refactor behaviour » (CONV-031) dans `stmt/loops.rs`.
- Commentaires `enum_.rs` « `checked_add` » alors que le code fait `saturating_add`
  (`SEMA_TYPES_BOUNDS_ASSIGNABILITY` F8) ; `target.rs` « pure — no I/O » alors que
  `host()` fait `eprintln!` (`CODEGEN_OPTIMIZATION_BINARY_SSOT` S3-005).

**Cible.** Mettre à jour chaque doc dans le même esprit que le code corrigé, au présent
intemporel (CONV-031/035). Pour `destructors.md`, l'alignement dépend de la tranche du
finding S2-001 (cf. séquencement) — c'est une correction de *correction mémoire*, pas
qu'une doc.

**Bénéfice anti-bug.** Un agent (humain ou LLM) lisant l'aire trouve la vérité ;
l'invariant « name ≡ id » d'exception cesse d'être une affirmation non vérifiée.

---

## Découpages de fichiers (sur lignes PRODUCTION)

La majorité des alertes « trop long » des 28 rapports sont des **faux positifs** : les
comptes bruts incluent les `#[cfg(test)]`. Seuls les fichiers ci-dessous frôlent ou
dépassent réellement le cap CONV-017 (450 lignes de production). Aucun autre découpage
n'est justifié.

| Fichier | Lignes prod | Sous-modules proposés |
|---|---|---|
| `crates/axle_codegen/src/error/msg/invariants.rs` | 458 (> cap) | Vérifier l'allowlist du watchdog ; sinon scinder `invariants.rs` (asserts de forme) vs `gate_violations.rs` (messages de feature non-supportée) — `CODEGEN_OPTIMIZATION_BINARY_SSOT` S3-006 |
| `crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs` | ~448 (au cap) | `scope_guards.rs` (RAII `with_*`) + `queries.rs` ; aligne le thème 7 (éclatement en grappes) — `SEMA_LOWER_CTX_TABLES` |
| `crates/axle_sema/src/hir_builder/tables.rs` | ~449 (au cap) | `id_table.rs` + `signature_table.rs` + `mod.rs` (wiring) — `SEMA_LOWER_CTX_TABLES` |
| `crates/axle_sema/src/hir_passes/async_lowering/segments.rs` | ~450, **0 test** (au cap) | `suspension.rs` / `dispatch.rs` / `extract.rs` / `mod.rs` (6 responsabilités) — `SEMA_AUTOVEC_ASYNC_LOWERING` ARCH-1 |
| `crates/axle_sema/src/hir_passes/escape/arena/escape.rs` | 444, **0 test** (à 6 du cap) | extraire `fixpoint.rs` (double-boucle `held_by_local`) ; se combine avec le trait `EscapePositions` du thème 1 — `SEMA_ESCAPE_ARENA_ANALYSIS` S3-02 |
| `crates/axle_codegen/src/hir_codegen/ops/cmp.rs` | 430 (à 20 du cap) | `cmp/nullable.rs` + `cmp/strings.rs` (proactif) — `CODEGEN_OPS_CASTS_NUMERIC` S3-04 |
| `crates/axle_codegen/src/hir_codegen/loops/range.rs` | 419, **100% prod** | `range_induction.rs` (`build_induction_inc`, `emit_latch`, update) — `CODEGEN_LOOPS_MATCH_CONTROL` S3-003 |
| `crates/axle_sema/src/hir_builder/types/mod.rs` | ~428 | proche cap ; surveiller, pas de split impératif — `SEMA_TYPES_BOUNDS_ASSIGNABILITY` |

Cas « tests inline gonflent le compte » à **ne pas** découper (faux positifs explicites
dans les rapports) : `aggregates/.../mod.rs` (754 brut / 118 prod),
`program_codegen.rs` (720/433), `emit_state.rs` (483/435), `builtins/mod.rs` (614/184),
`call_builder.rs` (360/284), `casts.rs` (463/245), `runtime_attrs.rs` (630/432),
`async_lowering/mod.rs` (1044/~152 — extraire plutôt `tests.rs`), `type_ops.rs`
(794/358), `synth_dtor.rs` (538/358), `function/mod.rs` (546/260), `assignment.rs`
(644/377), `lvalue.rs` (533/285), `drop_insertion/mod.rs` (~407),
`exception_check.rs` (520/401), `pattern_lower.rs` (501/364),
`instantiate/mod.rs`/`body_subst.rs`/`register.rs` (~426-442 — le levier est le trait
`IdRewriter` du thème 4, pas un split mécanique).

---

## Tableau de centralisation SSOT

| Symbole / prédicat / fait | Sites actuels | Maison canonique |
|---|---|---|
| Pelage d'alias (`Cast/Local/Field/SafeField/Index/Deref/AddrOf`) | `escape/origin.rs` (réf.), `drop_insertion::peel_to_local` (partiel), `ffi_string_ownership`, `loop_arena_scope`, `array_idioms/alias`, `borrow_escape` | ◆ `axle_sema::hir_passes::alias::peel_alias_chain` (L2) |
| Classification de position d'échappement | `escape/collector.rs`, `escape/arena/escape.rs`, `borrow_escape` | ◆ `axle_sema::hir_passes::escape::positions::EscapePositions` (L2) |
| Prédicat strong-refcounted | `refcount_balance::is_inc_balanced_shared`, `drop_insertion::is_strong_shared` (×3) | ◆ `axle_hir::HirType::is_strong_refcounted()` (L1) |
| Static / dynamic array | `gep.rs` inline `matches!`, `receiver.rs::is_static_array`, dynamic hand-rolled, `types.rs`+`args.rs` (par pointeur) | ◆ `axle_hir::HirType::{is_static_array, is_dynamic_array}` + `is_static_array_by_pointer` (L1) |
| `INT_MIN` par largeur | `arith.rs`, `vector_div_guard.rs` | ◆ `axle_hir::HirType::int_min_u64(width)` (L1) |
| Signedness scalaire | codée en dur `signed=true` (`arith_int`, `scalar_cmp`, `match_int_width`) | ◆ champ stampé `scalar_signedness` (sema → codegen lit) |
| Byte-replicability / fill byte | `alloc_routing::strategy` (sema) + `fill.rs::scalar_byte_size` (codegen) | ◆ champ stampé `fill_byte: Option<u8>` (`alloc_routing`) |
| Lookup `(class, method) → FunctionId` | `may_throw`, `ffi_string_ownership`, calls, autovec | ◆ helper sema `MethodResolution::resolve` (L2) |
| Prédicat trivialité inline | `inline_trivial::is_trivial` + miroir codegen | ◆ prédicat partagé `axle_hir` (L1) |
| Tier → (allocateur, désallocateur, header) | `emit_buffer_alloc`, `malloc_array`, `FreeArray`, `free`, `DropArray` | ◆ `axle_codegen::alloc::tier_resolver::tier_allocators` (L3) |
| Diamant refcount-dec-then-drop | `refcount.rs`, `array_free.rs`, `transitions.rs` | ◆ `axle_codegen::…::emit_refcount_dec_with_drop` (L3) |
| Layout variant-struct d'enum | `enum_ctor.rs`, `match_enum.rs` | ◆ `axle_codegen::…::variant_payload_struct` (L3) |
| Walker id (subst / remap / collect) | `body_subst.rs`, `body_remap.rs`, `generic_body_refs.rs` (~440 l. ×3) | ◆ `axle_sema::…::id_rewriter::{IdRewriter, rewrite_function_body}` (L2) |
| Invalidation de caches codegen | `rotate_for_new_block`, `clear_local_load_cache`, `invalidate_loads_through_buffer` (3 listes) | ◆ `BlockCacheRegistry` (catégories typées) |
| Index champ `__state` async | en dur `0` ×3 (`frame.rs`, `rewrite.rs`, `segments.rs`) | ◆ `const ASYNC_STATE_FIELD_INDEX` |
| Noms d'intrinsics LLVM | `labels.rs` (`ll_*_intrinsic`) + `const` épars (`assume.rs`, `lifetime.rs`, `memcpy_inline.rs`) | `axle_codegen::labels` (sous-module `intrinsics`) |
| Attribut `"align"` / messages de guard runtime inline | `memcpy_inline.rs`, `arith.rs`, `malloc_array.rs` | `attr::names::*` / `error::msg::guard_msg::*` |
| Tags dimension `"i64"/"i32"/"f64"` | `instantiate/mod.rs`, `ty/dimension.rs` | `pub const` dans `axle_common` |

---

## Séquencement

Ordre d'application, mémoire-safety d'abord, avec les dépendances entre corrections. Les
corrections « tier » et « pelage » sont indépendantes l'une de l'autre et peuvent être
menées en parallèle, mais chacune doit précéder ses lectures docs.

```
 PHASE A — Mémoire-safety (S1) — la priorité absolue
 ─────────────────────────────────────────────────────────────────────
 A1. ◆ alias/ + escape/positions  (thème 1)        ← fondation
        └─ migrent: drop_insertion, ffi_string_ownership, loop_arena_scope,
           array_idioms/alias, borrow_escape, escape collector/arena
        dépend de: rien.  Débloque: A2 (alloc_routing array stack-promote
        consomme l'escaped-set), et le découpage escape/arena/escape.rs.
 A2. alloc_routing : array stack-promote via escaped-set + champ fill_byte
        dépend de: A1.
 A3. ◆ tier_resolver + emit_refcount_dec_with_drop + variant_payload_struct
        + counter entry-block + munmap header  (thème 5)
        dépend de: rien (codegen pur).  Indépendant de A1/A2, parallélisable.

 PHASE B — Anti-drift & exhaustivité (S2)
 ─────────────────────────────────────────────────────────────────────
 B1. ◆ HirType helpers: is_strong_refcounted, is_static_array,
        is_dynamic_array, int_min_u64  (thème 2, partie L1)
        dépend de: rien.  Débloque les lectures codegen (B2).
 B2. champ stampé scalar_signedness + MethodResolution helper  (thème 2)
        dépend de: B1.
 B3. walkers wildcard-free + extension watchdog impl HirVisit*  (thème 3)
        dépend de: rien.  À faire tôt — verrouille l'évolution future.
 B4. ◆ IdRewriter trait + walker générique + internal_err StringId (thème 4)
        dépend de: B3 (le walker partagé doit être exhaustif).
 B5. invariants verbaux → internal_err/assert + BlockCacheRegistry  (thème 6)
        dépend de: A3 (tier_resolver pose les internal_err de tier).

 PHASE C — Structure & ordonnancement (S2/S3)
 ─────────────────────────────────────────────────────────────────────
 C1. ExceptionCheck requires(DropInsertion) + bit analyses_run par compute (thème 8)
        dépend de: rien.  Verrouille A-phase contre un futur réordonnancement.
 C2. LowerCtx éclaté en grappes + tables.rs typage  (thème 7)
        dépend de: rien.
 C3. découpages de fichiers production  (table dédiée)
        dépend de: A1 (escape/arena), thème 7 (lower_ctx/tables), thème 4
        (stdlib_class) — faire APRÈS les refactors qui réduisent déjà la taille.

 PHASE D — Docs (CONV-035)
 ─────────────────────────────────────────────────────────────────────
 D1. réaligner destructors.md (dépend de la tranche A/synth_dtor S2-001),
     exception-and-return.md (dépend de C1 + thème 3 exception_check),
     shared-refcount.md, match docs, tables.rs doc, commentaires divers.
        dépend de: les corrections de code qu'elles décrivent (chaque doc
        bouge dans le MÊME commit que son comportement — CONV-035).
```

Règle de séquencement transverse : aucune doc n'est mise à jour avant la correction de
code qu'elle décrit (CONV-035 impose le même commit). Les corrections S1 (Phase A)
passent avant tout le reste : ce sont les seules qui produisent des trous mémoire
prouvés.
