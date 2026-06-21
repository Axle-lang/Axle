# Audit sprint-08 — `axle_sema::hir_analyses` (fichiers de tête) + `alloc_routing/`

**Thématique** : passes d'analyse qui *stampent* des faits pour codegen (le cœur du contrat CONV-001 « sema décide, codegen transcrit ») ; routage des allocations vers le bon tier mémoire (stack / arena / shared / heap-libc / heap-huge) et appairage alloc-site ↔ free-site.

**Sévérité dominante** : S2 (drift latent du sens des stamps / future-variant ; recomputation structurelle). Aucun S1 confirmé sur cet axe : l'appairage tier-alloc / tier-free — le point de sûreté mémoire n°1 — est correct dans les deux directions (voir §Calibrage).

**Risque de régression des corrections proposées** : faible. Tout est iso-sémantique (remplacement de bras `_` par une énumération exhaustive, extraction d'une lookup-table, mise à jour de docs/pointeurs). Aucune ne change un seuil, un tier émis, ni un ordre de passe.

**Périmètre lu intégralement** : `mod.rs`, `alloc_routing/{mod,strategy,tests}.rs`, `index_signedness/{mod,nonneg,stamp}.rs`, `ffi_string_ownership.rs`, `ctor_init.rs`, `zero_init.rs`, `arena_usage.rs`, `may_throw.rs`, `returns_owned_string.rs`, `call_effects.rs`. Vérifications croisées dans `axle_codegen` (`mem/malloc_array.rs`, `aggregates/array/{alloc,repeat}.rs`, `mem/index/gep.rs`, `loops/range.rs`), `axle_sema/hir_passes/drop_insertion/{mod,emit_dec}.rs`, `axle_runtime/marshal.rs`, `axle_common/{limits.rs, abi/symbol.rs}`, `axle_hir/{ty/classify.rs, program/alloc_strategy.rs}`.

---

## Finding 1 — Le walk de stamping `alloc_routing` masque tout futur variant d'allocation sous un `_ => {}` (le côté sema n'a pas l'exhaustivité que le côté codegen a)

**Le fait.**
`alloc_routing/mod.rs:34-71`, le `HirVisitMut` qui stampe les stratégies :

```rust
match &mut expr.kind {
    HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => { a.strategy = HirAllocStrategy::LibcMalloc; }
    HirExprKind::SharedAlloc(a) => { a.strategy = HirAllocStrategy::SharedAlloc; }
    HirExprKind::ArenaAlloc(a) => { a.strategy = HirAllocStrategy::ArenaBump; }
    HirExprKind::MallocArray(m) => { /* decide_malloc_array */ }
    HirExprKind::ArrayRepeat { .. } => { /* decide_array_repeat */ }
    _ => {}            // <-- tout le reste
}
```

Côté codegen, `aggregates/array/repeat.rs:40-78` et `mem/malloc_array.rs:99-108` énumèrent **explicitement** les 8 variantes de `HirAllocStrategy` (sans `_`), avec un commentaire qui revendique la garantie : « Enumerated (no wildcard) so a future `HirAllocStrategy` variant forces an explicit decision here rather than silently defaulting to libc malloc and risking a deallocator mismatch ».

**Pourquoi c'est un risque.**
La protection anti-drift est asymétrique. Côté **codegen** un nouveau *variant de stratégie* casse la compilation (bien). Mais côté **sema**, l'introduction d'un futur *variant d'expression-allocation* (p. ex. un hypothétique `HirExprKind::PinnedAlloc` ou un `ArenaArray`) tombera dans `_ => {}` : le nœud gardera le `HirAllocStrategy::default()` = `LibcMalloc` (`alloc_strategy.rs:67`). Or `LibcMalloc` ⇒ free via `libc::free`. Si le nouveau variant alloue ailleurs (arène, mmap, handle FFI), on a un **deallocator mismatch silencieux** — exactement le scénario que le commentaire codegen prétend empêcher, mais que rien n'empêche en amont parce que c'est *sema* qui décide de stamper. Le défaut conservateur (`LibcMalloc`) est sûr pour un heap-libc, jamais pour les autres tiers.

**Correction/durcissement proposé (iso-sémantique).**
Remplacer le bras `_ => {}` par une énumération exhaustive des `HirExprKind` *qui ne sont pas des sites d'allocation* (les littéraux, `Local`, `Field`, `Call`, …) terminée par les seuls variants alloc déjà traités, de sorte que l'ajout d'un futur variant alloc casse la compilation de cette passe. Le coût est un long bras `| … | … => {}` — mais c'est précisément le prix de l'exhaustivité que le projet paie déjà partout ailleurs (cf. `index_signedness/nonneg.rs` qui énumère tous les `HirExprKind` à la main, sans `_`). Aucun changement de comportement : les nœuds non-alloc continuent de ne rien stamper. Sévérité **S2**.

---

## Finding 2 — Quatre pointeurs de doc cassés vers `axle_sema::hir_builder::analysis::alloc_routing` (chemin inexistant)

**Le fait.**
Le module a son adresse réelle à `axle_sema::hir_analyses::alloc_routing`. Quatre doc-comments le désignent encore sous un chemin disparu `hir_builder::analysis::alloc_routing` :

- `axle_hir/src/program/alloc_strategy.rs:9` : « See `axle_sema::hir_builder::analysis::alloc_routing` for the classifier that fills these fields. »
- `axle_hir/src/expr/mod.rs:197` : `…hir_builder::analysis::alloc_routing::decide_array_repeat`.
- `axle_hir/src/expr/payloads.rs:32` et `:255` : idem (`…alloc_routing` et `…decide_malloc_array`).

(`hir_builder/analysis/` n'existe pas ; vérifié.) Ces doc décrivent directement la surface que stampe le périmètre audité (`HirAllocStrategy`, `decide_array_repeat`, `decide_malloc_array`).

**Pourquoi c'est un risque.**
CONV-036 : « la référence pointe vers une cible existante ; une référence cassée envoie [le lecteur/agent] nulle part ». Un agent qui suit le pointeur depuis `axle_hir` pour comprendre *qui* remplit `strategy` aboutit sur un chemin mort et peut conclure que la passe a été supprimée. Dette de cohérence doc/code (CONV-035/036).

**Correction/durcissement proposé (iso-sémantique).**
Remplacer les 4 occurrences par `axle_sema::hir_analyses::alloc_routing[::decide_*]`. Pur commentaire ; zéro impact runtime. Sévérité **S3**.

---

## Finding 3 — `may_throw::compute` construit `ctor_lookup` en O(types × functions) (recherche linéaire imbriquée), contredisant le O(N+E) annoncé

**Le fait.**
`may_throw.rs:63-80` :

```rust
let ctor_lookup = program.types.iter().filter_map(|(class_id, def)| match def {
    HirTypeDef::Class { name, .. } => {
        let qualified = ctor_of(name);
        program.functions.iter()
            .find(|f| f.name == qualified)            // <-- scan linéaire de TOUTES les fonctions
            .map(|ctor_fn| (*class_id, ctor_fn.id))
    }
    _ => None,
}).collect();
```

Pour chaque classe, on re-scanne l'intégralité de `program.functions`. Coût = O(classes × fonctions). Le docstring du module (lignes 38-45) revendique pourtant « Algorithmic shape: `O(N + E)` ».

**Pourquoi c'est un risque.**
Pas un bug de correction — c'est une recomputation évitable qui devient quadratique sur la stdlib (beaucoup de classes × beaucoup de fonctions). Le `method_lookup` juste en dessous (lignes 90-103) est déjà construit *correctement* en une passe via `flat_map` indexé ; seul `ctor_lookup` garde le scan imbriqué. La complexité réelle ne correspond pas à la complexité documentée (la doc ment, CONV-035 esprit).

**Correction/durcissement proposé (iso-sémantique).**
Construire d'abord une `HashMap<&str, FunctionId>` `name → id` en une passe sur `program.functions`, puis résoudre chaque `ctor_of(name)` par lookup O(1). Ramène la construction à O(F + T). Résultat strictement identique (même paire `(class_id, ctor_id)`), seul l'algo de recherche change. Sévérité **S3**.

---

## Finding 4 — `ffi_string_ownership` ne consulte pas l'ownership des paramètres de callee : un `own String` passé par valeur pourrait double-free

**Le fait.**
`ffi_string_ownership.rs:178-187` + le commentaire lignes 238-239 : « a plain call argument is a borrow and stays owned ». Le disqualifier traite **tout** argument d'appel comme un emprunt ; il ne disqualifie un candidat que sur réassignation, retour, ou stockage dans un agrégat / lvalue non-locale. Il n'existe aucune consultation d'une table d'ownership de paramètres de callee — contrairement à `drop_insertion`, qui, lui, collecte `moved_out` via `collect_moved_out(&f.body, callee_ownership, method_fids)` (`drop_insertion/mod.rs:220`) précisément pour distinguer un argument *emprunté* d'un argument *déplacé (own)*.

**Pourquoi c'est un risque.**
Si une fonction accepte un paramètre `own String` (sémantique de *move* : le callee prend la propriété et libère le buffer), alors un candidat FFI-string passé comme cet argument serait libéré par le callee — puis une seconde fois par le `axle_string_free` de sortie de scope que cette passe stampe. C'est un **double-free** (S1 *si* le cas est atteignable). Je ne l'ai **pas confirmé atteignable** : il faut établir que (a) Axle expose des paramètres `own String` qui libèrent côté callee, et (b) un tel argument peut recevoir un `let s = <native String call>`. La direction conservatrice de la passe (drop = leak, jamais dangle) protège l'autre canal (escape), mais pas celui-ci, car ici le danger n'est pas que le buffer survive — c'est qu'il soit libéré *deux* fois.

**Correction/durcissement proposé (iso-sémantique en l'absence de cas `own String`, durcissante sinon).**
Aligner le disqualifier sur `drop_insertion` : consulter la même `CalleeOwnershipMap` et disqualifier (drop du flag → leak, sûr) tout candidat passé en position d'argument `own`. Si l'analyse révèle qu'aucun paramètre `String own` n'existe dans le langage/stdlib, le finding se réduit à documenter explicitement cette pré-condition dans le `//!` (« repose sur l'absence de paramètres `own String` ») pour que l'invariant soit visible si la situation change. **À vérifier en priorité avant toute autre action.** Sévérité **S2** (latent ; **S1** si atteignable).

---

## Finding 5 — Doc trompeuse : `arena_usage` dit « reachable ArenaAlloc » mais détecte aussi le code mort

**Le fait.**
`arena_usage.rs:8` et `:29` parlent d'un « *reachable* `HirExprKind::ArenaAlloc` ». Le détecteur (`body_uses_arena`, lignes 32-52) visite tout le corps sans modèle de reachability : un `ArenaAlloc` situé après un `return` inconditionnel (code mort) met `uses_arena = true`.

**Pourquoi c'est un risque.**
Pas un bug de sûreté : `uses_arena = true` à tort fait émettre un `axle_arena_reset` superflu sur un chemin de sortie, et reset d'une arène vide est un no-op (donc iso-comportement observable). C'est uniquement la **doc qui est fausse** (le mot « reachable »), ce qui peut induire en erreur un futur mainteneur qui croirait pouvoir s'appuyer sur une garantie de reachability inexistante. CONV-029/035 (le commentaire doit décrire l'état réel).

**Correction/durcissement proposé (iso-sémantique).**
Remplacer « reachable `ArenaAlloc` » par « any `ArenaAlloc` (y compris en code mort — l'over-approximation est sûre : un reset d'arène vide est un no-op) ». Pur commentaire. Sévérité **S4**.

---

## Finding 6 — `decide_malloc_array` arbitre le tier huge sur `payload` (sans header) alors que l'allocation réelle est `payload + ARRAY_HEADER_SIZE`

**Le fait.**
`strategy.rs:215-228`, `decide_malloc_array` décide `HugeAlloc` via `use_huge_allocator(total)` où `total = elem_size * count_const` (ligne 222, **sans** les 16 octets d'en-tête). Mais l'allocation effective côté codegen (`mem/malloc_array.rs:164` → `array_total_bytes`) demande `count*elem + ARRAY_HEADER_SIZE`, et le free reconstruit `payload + ARRAY_HEADER_SIZE` (`strategy.rs:96`, `buffer_drop` avec `has_header=true`).

**Pourquoi c'est un risque.**
Ce n'est **pas** un bug de sûreté (cf. Calibrage : l'appairage reste cohérent parce que `HUGE_FREE` se re-route sur la taille passée, et `payload ≥ THRESH ⇒ payload+header ≥ THRESH`). Le seul effet est une **incohérence de frontière de tier** : un `malloc<T>(N)` dont `payload` vaut exactement `HUGE_PAGE_MIN_BYTES - k` (avec `0 < k ≤ header`) reste `LibcMalloc` alors que l'octet-count réellement demandé (`payload + header`) franchit le seuil. Effet purement de perf/heuristique (on rate le huge-page d'un cheveu sur une allocation pile sous le seuil), jamais de correction. Documenté ici pour traçabilité ; à laisser tel quel si l'intention est « le seuil porte sur la charge utile, pas sur l'en-tête ».

**Correction/durcissement proposé (iso-sémantique au sens correction, micro-changement de tier sinon).**
Soit (a) ne rien faire et **documenter** que le seuil huge s'applique à la charge utile hors en-tête (intemporel, une ligne dans `strategy.rs`), soit (b) si l'on veut que la décision suive la taille réellement allouée, comparer `total + ARRAY_HEADER_SIZE` au seuil — mais (b) déplace une poignée d'allocations frontière vers le tier huge et n'est donc **pas** strictement iso-comportemental ; je recommande (a). Sévérité **S4**.

---

## Calibrage — ce qui est SAIN (pour éviter une « correction » destructrice)

Ces points ont été examinés en se mettant dans le rôle du bug et se sont révélés **corrects** ; ne pas y toucher.

- **Appairage tier-alloc ↔ tier-free (sûreté mémoire n°1) : CORRECT dans les deux directions.**
  - `malloc<T>(N)` (`has_header=true`) : alloc choisit `HugeAlloc` ssi `payload ≥ THRESH` ; la taille mmap réelle est `payload+header` ; le free passe `huge_size = payload+header` à `HUGE_FREE`, qui fait `munmap` ssi cette taille `≥ THRESH` — toujours vrai quand `payload ≥ THRESH`. Et `LibcMalloc ⇒ free_size = None ⇒ libc::free`, sans jamais consulter `HUGE_FREE`. Aucun chemin où mmap est libéré par `libc::free` ou inversement.
  - `T[N](v)` (`has_header=false`) : alloc-site et free-site calculent tous deux `total = payload` (même formule, même constante), donc le tier est identique des deux côtés.
  - La constante de seuil est un **vrai SSOT** : `axle_common::limits::HUGE_PAGE_MIN_BYTES`, re-exportée par `abi::symbol` (`symbol.rs:60`) ; pas de copie locale (CONV-007 respecté). `STACK_ALLOC_BYTES_MAX` et `ARRAY_HEADER_SIZE` idem, avec des `const _: () = assert!(…)` qui verrouillent les relations (`limits.rs:146-168`).

- **`index_signedness` : le choix `zext`/`sext` reste memory-safe même sur une mauvaise classification.** Sous `BoundsCheckPolicy::Checked`, le garde est un `icmp uge idx, len` ; un index réellement négatif mal classé `KnownNonNeg` est `zext` en un énorme non-signé `≥ len` → trap quand même (`mem/index/gep.rs:140-166`, `256-277`). Le *seeding* `ForOf` (`nonneg.rs:49-59`) reste sain : la variable d'induction vaut toujours `≥ lo ≥ 0` quand le corps s'exécute, quelle que soit la direction/dynamicité de `hi` (le compare `i < hi` rend le corps vide si `hi < lo`). La démotion sur toute écriture (`Assign`/`Compound`/`IncDec`/`&local`) est conservatrice et correcte.

- **`ctor_init` / `zero_init` (skip du pre-ctor memset) : bien gardé.** `body_writes_every_field` casse sur le premier `return`/`throw` top-level (`ctor_init.rs:80`) pour ne pas compter une init en code mort ; classes à base et zéro-champ restent `false` ; seules les affectations top-level `this.field = …` comptent (les conditionnelles ne comptent pas). `zero_init` lit `ctor_inits_all` et défaut conservateur = memset (clé absente ⇒ `true`).

- **`returns_owned_string` + `axle_string_free` : cohérents.** Inclure `StringLiteral` comme « owning producer » est sûr car `axle_string_free` (`axle_runtime/marshal.rs:385-399`) teste `STRING_STATIC_LEN_TAG` et **skippe** `libc::free` sur un buffer rodata. Le fixpoint est monotone et l'ensemble mixte (un retour owning + un retour emprunté) reste `false`.

- **`call_effects::preserves_caller_locals` : wildcard `_ => false` SÛR.** Le défaut conservateur (`false` = ne pas garder le cache) ne peut jamais corrompre ; la note sur l'ordre `call_effects` avant `purity` (et pourquoi ne PAS lire `program.purity` ici) est explicite et juste (`call_effects.rs:82-85`).

- **Famille panic / spans : propre.** Aucun `.unwrap()`/`panic!`/`unreachable!`/`Span::dummy()`/`TypeId::new(0)` en code de production dans le périmètre (toutes les occurrences sont sous `#[cfg(test)]`, sauf l'unique `NonZeroU32::new(8).expect("8 is non-zero")` de `loop_unroll/mod.rs:107`, dont le message *est* l'invariant — CONV-022 respecté).

- **`may_throw` (hors construction `ctor_lookup`) : précis et conservateur.** Résolution précise des `Method`/`Constructor` (évite de tainter tout appelant de méthode), taint conservateur sur `InterfaceMethod`/`Await`/handle-ctor non résolu, fixpoint worklist sur le graphe inverse — O(N+E) une fois `ctor_lookup` corrigé (Finding 3).

- **`run_all` (orchestrateur, `mod.rs`) : ordonnancement documenté et cohérent.** Les dépendances inter-passes (`zero_init` après `ctor_init` ; `tail_expr` après `main_signature` ; `call_effects` après `tail_call`+`may_throw` ; `alloc_routing` après `uninit_alloc`) sont énoncées sur chaque site et respectées par l'ordre d'appel.

### Lacunes de tests notées (CONV-032/033)

- `alloc_routing/mod.rs` (le `HirVisitMut` qui *stampe* — par opposition aux classifieurs purs déjà testés dans `tests.rs`) n'a **aucun test** vérifiant que `run()` écrit bien la stratégie sur chaque variante de nœud (HeapAlloc→LibcMalloc, SharedAlloc→SharedAlloc, ArenaAlloc→ArenaBump). Ajouter un test de bout-en-bout du router fermerait le trou et matérialiserait l'invariant du Finding 1.
- `arena_usage` : pas de cas couvrant un `ArenaAlloc` imbriqué profond (dans un bras de `match`/`if`) — seul le top-level est testé.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 4 | `ffi_string_ownership` ignore l'ownership `own` des params callee → double-free possible | `ffi_string_ownership.rs:178-187,238` | **S2** (S1 si atteignable) | **Vérifier d'abord** l'existence de params `own String` ; sinon aligner sur `CalleeOwnershipMap` (drop=leak, sûr) ou documenter la pré-condition |
| 1 | Walk de stamping `alloc_routing` masque tout futur variant alloc sous `_ => {}` (asymétrie d'exhaustivité vs codegen) | `alloc_routing/mod.rs:67` | **S2** | Énumérer exhaustivement les `HirExprKind` non-alloc ; le bras `_` disparaît |
| 3 | `ctor_lookup` en O(classes × fonctions), doc annonce O(N+E) | `may_throw.rs:63-80` | **S3** | HashMap `name→id` en une passe, lookup O(1) |
| 2 | 4 pointeurs de doc cassés `hir_builder::analysis::alloc_routing` | `axle_hir/src/program/alloc_strategy.rs:9`, `expr/mod.rs:197`, `expr/payloads.rs:32,255` | **S3** | Pointer vers `hir_analyses::alloc_routing` |
| 5 | Doc `arena_usage` dit « reachable » mais inclut le code mort | `arena_usage.rs:8,29` | **S4** | Corriger le commentaire (over-approx sûre) |
| 6 | Seuil huge de `malloc<T>(N)` sur `payload` sans en-tête | `strategy.rs:222` | **S4** | Documenter (recommandé) ou comparer `total+header` (non iso) |
| — | Lacunes tests : router `alloc_routing::run`, `arena_usage` imbriqué | — | S4 | Ajouter les tests manquants |

**Conclusion.** Le cœur sûreté-mémoire de cet axe — le routage de tier et son appairage avec la libération — est **correct**, y compris sur les cas-frontière mmap/libc et sur la robustesse du garde de bornes face à une mauvaise classification de signedness. Les risques résiduels sont (i) un double-free *latent et non confirmé* dépendant du modèle d'ownership des paramètres `String` (Finding 4, à trancher en priorité), et (ii) une asymétrie d'exhaustivité qui laisserait un futur variant d'allocation non stampé côté sema (Finding 1). Le reste est de la dette de doc/perf.
