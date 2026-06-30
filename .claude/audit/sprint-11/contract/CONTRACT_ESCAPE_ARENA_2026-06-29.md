# Contrat sema↔codegen — Escape & Arène

**Date:** 2026-06-29
**Lens:** CONTRACT pour ESCAPE / ARENA SCOPING. L'escape analysis de sema décide arène-vs-heap ; `loop_arena_scope` décide les points de reset par-itération ; codegen émet `arena_mark` / `arena_reset` / `arena_reset_to_mark` en conséquence. Audit : les faits par-itération (`arena_per_iteration`) et le fait `uses_arena` produits par sema sont-ils lus fidèlement par codegen ; une valeur arène auto-promue qui traverse les itérations est-elle jamais reset alors qu'elle est vivante ; le gap rapporté `arena_mark: None` / `arena_per_iteration` hardcodé est-il un drift ou une dette documentée.

---

## Résumé

Le contrat sema→codegen au **niveau HIR** est globalement sain et fidèle :

- **`uses_arena`** est stampé par `hir_analyses::arena_usage::compute` (un seul `HirVisit` cherchant un `ArenaAlloc`, sur-approximation sûre) puis lu une seule fois dans `emit_body` (`current_fn_uses_arena = f.uses_arena`) et consommé par `emit_arena_reset_if_used`. Codegen ne re-walk jamais le HIR pour cette décision (CONV-001 respecté).
- **`arena_per_iteration`** est stampé par `hir_analyses::loop_arena_scope::compute` sur `While` / `DoWhile` / `ForLoop` (jamais sur `ForOf`, toujours `false`), et lu par `HirLoopBuilder::with_arena_per_iteration` → `emit_arena_mark` avant le corps + `emit_arena_reset_to_mark` sur l'arête fall-through, et sur `break` / `continue`. Le miroir codegen est exact, la qualification sema est correctement conservative (return/throw, ref arène typée passée en arg, assignée à un local externe, embarquée dans un agrégat/`&`, boucle imbriquée porteuse d'`ArenaAlloc`).
- Le **gap rapporté** (`arena_mark: None` dans `range.rs:307` + `ForOf.arena_per_iteration = false` hardcodé dans `loop_arena_scope.rs:90`) **n'est PAS un drift** : les deux côtés s'accordent (codegen n'émet aucun mark/reset par-itération pour `for-of`, sema ne le promet jamais). C'est une **dette documentée** (S3) : les allocations arène d'une boucle `for-of` ne sont bornées que par le reset de sortie de fonction, pas par itération.

En revanche, la **frontière codegen↔runtime du mécanisme par-itération** (`axle_arena_mark` / `axle_arena_reset_to_mark`) présente **deux trous de contrat sérieux** (à confirmer) où la sémantique des globals fast-path (`@axle_arena_cursor` / `@axle_arena_chunk_end`) diverge entre le chemin slow-path/fast-path et le chemin `reset_to_mark`. Ces deux divergences peuvent corrompre l'arène d'une boucle `arena_per_iteration` qualifiée — c'est-à-dire le cas même que la passe sema vient d'autoriser comme « sûr ».

Verdict : le contrat **HIR** est fidèle ; le contrat **reset_to_mark↔fast-path** est cassé (S1/S2 à confirmer).

---

## Matrice de couverture

| Décision sema (arène) | Champ stampé | Passe sema | Lecture codegen | Site runtime | Statut |
|---|---|---|---|---|---|
| Fonction touche l'arène | `HirFunction.uses_arena` | `hir_analyses::arena_usage::compute` (arena_usage.rs:22-29) | `emit_body.rs:81` → `current_fn_uses_arena` ; `arena_reset.rs:45` | `axle_arena_reset(cursor,base,end)` | ✅ fidèle |
| Heap→Stack (no escape) | variant `StackAlloc` | `escape::promoter::StackPromoter` | `alloc/heap.rs::lower_alloc` (AllocKind::Stack) | `alloca` | ✅ (hors scope direct) |
| Scope-only escape | variant `ArenaAlloc` | `escape::arena::promote_arena_allocations` (arena/mod.rs:62) | dispatcher → `emit_arena_alloc` (arena_inline.rs:200) | inline bump + `axle_arena_alloc_slow` | ✅ promotion correcte |
| Reset par-itération (While/DoWhile/For) | `Hir*Stmt.arena_per_iteration` | `loop_arena_scope::compute` (loop_arena_scope.rs:40) | `loops/mod.rs:78-81,163-186,248,260,288` | `axle_arena_mark` / `axle_arena_reset_to_mark` | ⚠️ HIR fidèle ; runtime divergent (F-01/F-02) |
| Reset par-itération (ForOf) | `HirForOfStmt.arena_per_iteration = false` (toujours) | `loop_arena_scope.rs:82-93` | `range.rs:307` `arena_mark: None` | — | ✅ consistant (dette S3, F-03) |
| Reset par-itération sur break/continue | `LoopContext.arena_mark` | (porté en codegen) | `break_continue.rs:39-41, 66-68` | `axle_arena_reset_to_mark` | ⚠️ idem F-01/F-02 |
| Classe à dtor / handle stdlib | jamais promu arène | `arena::promote` safety rails (arena/mod.rs:96-105) | — | — | ✅ |
| Reset au throw non-catché | — | — | `exception::axle_unhandled_exception` → `axle_arena_free_all` | arena.rs:692 | ✅ (ne touche pas les TLS globals, process exit immédiat) |

Globals fast-path partagés (la « source de vérité » du protocole) :

| Global | Sémantique attendue (slow/fast path) | `axle_arena_reset` | `axle_arena_reset_to_mark` |
|---|---|---|---|
| `@axle_arena_cursor` | **offset** d'octets utilisés dans le chunk actif (slow: `new_cursor`, arena.rs:378) | `0` (arena.rs:508) | `mark & 0xFFFF_FFFF` (arena.rs:648) — voir F-02 |
| `@axle_arena_chunk_base` | pointeur début du chunk actif (slow: `base`, arena.rs:379) | `null` (arena.rs:512) | `chunk.ptr` (arena.rs:660) — ✅ |
| `@axle_arena_chunk_end` | **offset** = `CHUNK_SIZE` (slow: arena.rs:380) | `0` (arena.rs:516) | `chunk.ptr + size` = **adresse absolue** (arena.rs:667) — voir F-01 |

C'est cette dernière ligne qui crève la cohérence.

---

## Findings

### [F-01] S1 (à confirmer) — `reset_to_mark` écrit `@axle_arena_chunk_end` en adresse absolue, défait le test « chunk plein » du fast-path

**Fichiers :** `crates/axle_runtime/src/arena.rs:662-670` vs `arena.rs:378-380` ; protocole fast-path `crates/axle_codegen/src/hir_codegen/alloc/arena_inline.rs:239-307`.

Le fast-path inliné (émis par codegen pour chaque `ArenaAlloc`) calcule :

```
cur     = load i64 @axle_arena_cursor      ; offset
aligned = align_up(cur)                    ; offset
new_cur = aligned + size                   ; offset
end     = load i64 @axle_arena_chunk_end
fits    = new_cur ULE end                  ; OFFSET vs end
ptr     = gep i8, @axle_arena_chunk_base, [aligned]   ; base + offset
```

`cur`, `aligned`, `new_cur` sont des **offsets** relatifs à `base` (le pointeur `ptr = base + aligned`). Pour que `fits` soit correct, `end` doit donc être l'**offset** `CHUNK_SIZE`. C'est exactement ce que pose le slow-path : `*out_end = CHUNK_SIZE as i64` (arena.rs:380) et ce que pose `axle_arena_reset` : `*out_end = 0` (arena.rs:516).

Mais `axle_arena_reset_to_mark` pose :

```rust
let end = with_state(|state| {
    state.chunks.last()
        .map(|chunk| chunk.ptr as i64 + chunk.layout.size() as i64)  // ADRESSE ABSOLUE
        .unwrap_or(0)
});
*out_end = end;                                                       // arena.rs:667-670
```

soit `chunk.ptr + CHUNK_SIZE` (≈ 2⁴⁶), pas l'offset `CHUNK_SIZE` (65536). Après n'importe quel `reset_to_mark` par-itération avec un chunk survivant, le global `@axle_arena_chunk_end` vaut une adresse absolue énorme. Le test `fits = new_cur(offset, ≤ ~65536) ULE end(~2⁴⁶)` devient **toujours vrai** → le fast-path ne bascule plus jamais vers le slow-path → **aucun swap de chunk n'a lieu quand le chunk est plein**.

Conséquence : une itération de boucle `arena_per_iteration` qualifiée dont l'empreinte arène dépasse l'espace restant du chunk actif (`> CHUNK_SIZE − mark_offset`) continue de bumper au-delà de la fin du chunk → `ptr = base + aligned` pointe hors du chunk → **écritures hors-bornes / corruption du tas** au lieu du swap de chunk attendu. Le cas où chaque itération reste sous la capacité restante « marche par accident » (le `reset_to_mark` restaure `cursor` à chaque tour, donc l'offset ne croît pas), ce qui masque le bug dans la boucle canonique du doc (`Pair`/`Wrap`).

**Pourquoi non capté :** aucun test runtime n'exerce `reset_to_mark` avec un chunk survivant **via le fast-path inliné**. `reset_to_mark_rewinds_intra_chunk_allocations` (arena.rs:843) alloue par `axle_arena_allocate` (chemin **legacy**, `legacy_cursor`) et n'assert jamais la valeur de `end`. `mark_at_start_reset_to_start_is_a_noop` (arena.rs:825) ne couvre que `mark == 0` (aucun chunk → `end = 0`).

**FIX :** aligner `reset_to_mark` sur le slow-path — poser `*out_end = CHUNK_SIZE as i64` (offset), pas `chunk.ptr + size`. Ajouter un test runtime qui, après `axle_arena_alloc_slow` (le vrai chemin codegen) puis `reset_to_mark` avec chunk survivant, assert `end == CHUNK_SIZE` et `base == chunk.ptr`.

---

### [F-02] S1 (à confirmer) — `axle_arena_mark` lit `legacy_cursor`, jamais `@axle_arena_cursor` ; codegen ne snapshote pas le curseur fast-path → `reset_to_mark` rembobine le curseur trop bas

**Fichiers :** `crates/axle_runtime/src/arena.rs:537-561` (mark) + `arena.rs:533-535` (doc-contrat) ; `crates/axle_codegen/src/hir_codegen/alloc/arena_inline.rs:156-168` (`emit_arena_mark`).

`axle_arena_mark` encode dans ses bits 0..32 le `legacy_cursor` du chunk actif :

```rust
let cursor = state.chunks.last().map(|c| c.legacy_cursor as u64).unwrap_or(0);  // arena.rs:553-557
```

Or le **fast-path inliné n'avance jamais `legacy_cursor`** — il bumpe `@axle_arena_cursor`. Le slow-path **remet `legacy_cursor` à 0** quand il installe un chunk (`chunk.reset_legacy_cursor()`, arena.rs:364). Dans un binaire codegen, les allocations passent par le fast-path inliné ; le `legacy_cursor` du chunk actif reste donc ≈ 0, alors que le vrai curseur vivant (`@axle_arena_cursor`) a avancé.

La doc de `axle_arena_mark` l'admet explicitement (arena.rs:533-535) :

> « **Inlined-fast-path globals are read separately:** the LLVM `@axle_arena_cursor` snapshot must be taken at the call site (codegen passes the captured value to `reset_to_mark`). »

**Mais codegen ne le fait pas.** `emit_arena_mark` (arena_inline.rs:156-168) se contente d'appeler `axle_arena_mark()` et de capturer le `u64` retourné ; il ne lit jamais `@axle_arena_cursor`, et `emit_arena_reset_to_mark` (arena_inline.rs:175-195) passe l'**adresse** du global en out-param — donc le runtime y **réécrit** `mark & 0xFFFF_FFFF` (arena.rs:648), c'est-à-dire le `legacy_cursor` capturé (≈ 0).

Conséquence : à la fin de chaque itération, `@axle_arena_cursor` est restauré à ≈ 0 (et non à sa valeur réelle au moment du mark). L'itération suivante recommence à bumper depuis l'offset 0 du chunk → elle **écrase toute allocation arène vivante située avant le mark dans le même chunk** (données de prologue de fonction, ou allocations d'un scope englobant qui partagent le chunk). C'est précisément le scénario « valeur arène vivante reset alors qu'elle traverse les itérations » que le lens cible.

Le cas canonique (aucune alloc arène avant la boucle, chunk vierge à l'offset 0) marche par accident : le mark à 0 est alors « correct ». Le bug mord dès qu'il existe une alloc arène vivante avant la boucle par-itération dans le chunk actif.

**FIX (deux options, l'une OU l'autre, cohérentes entre elles) :**
1. **Côté codegen** (conforme à la doc runtime) : `emit_arena_mark` doit aussi `load @axle_arena_cursor` et le threader jusqu'à `reset_to_mark` comme valeur de restauration du curseur — au lieu de laisser `reset_to_mark` réécrire le `legacy_cursor`.
2. **Côté runtime** : faire que `axle_arena_mark` reçoive (ou lise via un mécanisme partagé) le vrai `@axle_arena_cursor`. Puisque `mark` est `extern "C"` sans paramètre, l'option 1 est la plus propre.

Ce finding et F-01 sont **indépendants** mais se composent : F-02 restaure le curseur trop bas (écrase l'avant-mark), F-01 corrompt `end` (empêche le swap). Tous deux concernent le seul chemin par-itération que sema autorise.

---

### [F-03] S3 — `for-of` : reset par-itération non câblé (dette documentée, pas un drift)

**Fichiers :** `crates/axle_sema/src/hir_analyses/loop_arena_scope.rs:82-93` ; `crates/axle_codegen/src/hir_codegen/loops/range.rs:298-308` (`arena_mark: None`).

Sema pose **inconditionnellement** `ForOf.arena_per_iteration = false` parce que `for-of`/`for-in` sur un `Range` est abaissé hors de `HirLoopBuilder` (`for_of_range` construit son phi d'induction lui-même) et ne porte aucun `arena_mark`. Codegen, en miroir, pousse un `LoopContext { arena_mark: None }` (range.rs:307). Les deux côtés **s'accordent** : aucune promesse de reset par-itération, donc **aucun drift de flag**. C'est l'exemple textbook d'un flag honnête (le doc `arena.md` §Scoping l.102-109 le décrit comme tel).

**Dette résiduelle :** une boucle `for i of (0..n) { let x = arena T(); … }` voit ses allocations arène ne croître que jusqu'au reset de sortie de fonction — le pic RSS arène est borné par `n` itérations, pas par 1. Pour une boucle `for-of` chaude à grand `n`, c'est une régression mémoire silencieuse par rapport à l'équivalent `while`. Acceptable tant que c'est documenté et tant que F-01/F-02 ne sont pas corrigés (câbler `for-of` aujourd'hui propagerait F-01/F-02 à un chemin de plus).

**FIX (différé) :** une fois F-01/F-02 réglés, câbler `for_of_range` sur `emit_arena_mark`/`emit_arena_reset_to_mark` (en miroir de `HirLoopBuilder::build` l.163-186) et faire qualifier `ForOf` dans `loop_arena_scope` sous la même règle conservative que `While`.

---

### [F-04] S2 (à confirmer) — `loop_arena_scope` ne disqualifie pas une boucle dont un `defer` lit une projection non-arène d'un objet arène

**Fichiers :** `crates/axle_sema/src/hir_analyses/loop_arena_scope.rs:237-340` (Checker) ; sémantique defer : `crates/axle_codegen/src/hir_codegen/stmt/dispatcher.rs:124-137` + `arena.md` §destructeurs.

Les `defer` d'Axle sont **scopés à la fonction** (flush LIFO à la sortie de fonction par `lower_return`/`emit_body`, dispatcher.rs:124-126), **pas** par itération. Le `Checker` de `loop_arena_scope` descend bien dans le corps d'un `defer` (`visit_stmt` tombe sur `_ => {}` puis `walk_hir_stmt` → `visit_stmt(inner)`, visit.rs:183), et il **attrape** une ref arène-**typée** passée en argument d'appel (Call), assignée à un local externe, ou embarquée dans un agrégat/`&` (loop_arena_scope.rs:286-336).

**Le trou :** la détection d'escape est **par forme de type** (`is_arena_typed` = `HirType::ArenaRef(..)`). Un `defer` qui lit une **projection non-arène** d'un objet arène — p. ex. `defer log(p.id)` où `p : ArenaRef<…>` mais `p.id : i64` — produit un argument de type `i64`, jamais vu par le gate `is_arena_typed`. La boucle **qualifie** `arena_per_iteration = true`. Le `defer` s'exécute à la sortie de fonction (après que chaque itération a déjà `reset_to_mark` la valeur de `p`, et avant le reset final), donc il lit de la mémoire arène rembobinée → valeur périmée / use-after-reset (à confirmer : suppose que `p` est effectivement promu arène malgré sa capture par un `defer` ; à vérifier dans `escape::arena::FrameWalker`).

**FIX :** dans le `Checker`, traiter tout `defer` dont le corps **référence** un local de type `ArenaRef` (ou un projeté d'un tel local), pas seulement les positions arène-typées, comme disqualifiant. Plus simple et sûr : si le corps de boucle contient un `Defer` qui touche un local arène vivant, poser `escapes = true`.

---

### [F-05] S4 (à confirmer) — `reset_to_mark` sur un `break`/`continue` précédant la première `ArenaAlloc` du module peut passer des globals null

**Fichiers :** `crates/axle_codegen/src/hir_codegen/stmt/break_continue.rs:39-41, 66-68` ; `arena_inline.rs:175-187` (`arena_globals_if_present`).

Les globals fast-path sont créés **paresseusement** au premier `emit_arena_alloc` du module (arena_inline.rs:81-105). Un `break`/`continue` situé **avant** la première `ArenaAlloc` dans l'ordre d'abaissement (ex. `while(c){ if(x){break;} let p = arena T(); }`, où ce `while` est le tout premier usage arène du module) émet `emit_arena_reset_to_mark` avec `arena_globals_if_present == None` → pointeurs null → le runtime saute la réécriture des globals (arena.rs:647-671 gardés par `!is_null`). Le rembobinage runtime (`legacy_cursor`, pop de chunks) a quand même lieu, mais les globals TLS ne sont pas resynchronisés. Comme aucune `ArenaAlloc` n'a été exécutée sur ce chemin avant le `break`, le mark ≈ état courant et le rembobinage est quasi no-op → **impact pratique faible**, mais l'invariant « tout reset resynchronise les globals » est localement violé.

**FIX :** mineur — soit forcer la création des globals dès qu'un `arena_per_iteration` est armé (`emit_arena_mark` pourrait toucher les globals), soit documenter que le mark/reset par-itération n'est sûr que parce que le corps qualifié **contient** une `ArenaAlloc` (garantie par `body_qualifies` l.157, `has_arena_alloc && !escapes`) — donc les globals existent forcément au plus tard à la fin du corps, et le seul chemin null est un break/continue antérieur sans alloc, où le rembobinage est vide.

---

## Canaux de drift

1. **Double monde de curseur (fast-path inliné vs `legacy_cursor`).** C'est la racine de F-01 et F-02. Deux curseurs indexent le **même** pool de chunks : `@axle_arena_cursor` (offset, autorité du fast-path) et `ArenaChunk.legacy_cursor` (offset, autorité de `axle_arena_allocate`). `axle_arena_mark` lit le second, le fast-path n'avance que le premier, le slow-path remet le second à 0. Tant que `mark`/`reset_to_mark` mélangent les deux mondes sans contrat unique, tout reset par-itération est suspect. **Recommandation :** un seul SSOT documenté — `mark` doit refléter le curseur **réellement utilisé par le chemin appelant** ; pour codegen c'est `@axle_arena_cursor`, à snapshotter au site (comme le dit déjà la doc runtime arena.rs:533-535, non honorée).

2. **Sémantique offset-vs-absolu de `@axle_arena_chunk_end`.** F-01. `CHUNK_SIZE` (offset) côté slow/reset, `chunk.ptr + size` (absolu) côté `reset_to_mark`. Aucun newtype ne distingue offset et adresse à la frontière FFI : un `i64` brut transporte les deux conventions. **Recommandation :** commentaire de protocole unique au-dessus des trois globals + assert de test croisé (slow vs reset vs reset_to_mark posent la même valeur de `end`).

3. **Scope du `defer` (fonction) vs scope du reset par-itération.** F-04. Le `Checker` de `loop_arena_scope` raisonne en positions arène-**typées** ; un `defer` survit à l'itération et peut lire une projection scalaire d'un objet arène rembobiné. **Recommandation :** disqualifier toute boucle dont un `defer` du corps touche un local arène.

4. **Création paresseuse des globals.** F-05. La nullité possible des globals au site de reset est gérée côté runtime (`!is_null`) mais repose sur l'invariant non écrit « un corps qualifié contient une `ArenaAlloc` ». **Recommandation :** documenter cet invariant à côté de `body_qualifies`.

5. **Absence de couverture e2e du chemin fast-path × reset_to_mark.** Tous les tests `reset_to_mark` passent par `axle_arena_allocate` (legacy). Le chemin réellement émis par codegen (inline bump + slow swap) n'a aucun test croisé avec `reset_to_mark`. **Recommandation :** un sample `compile_pass` qui exécute (via `cargo test -p axle_cli --test integration`) une boucle `while` `arena_per_iteration` à forte empreinte par itération (dépassant un chunk) — un overrun se manifesterait en exit None/SIGSEGV, le tripwire anti-double-free existant.

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Essence | Fix |
|---|---|---|---|---|
| F-01 | **S1** (à confirmer) | `axle_runtime/src/arena.rs:667` | `reset_to_mark` pose `@axle_arena_chunk_end` en adresse absolue (`chunk.ptr+size`) au lieu de l'offset `CHUNK_SIZE` → fast-path « fits » toujours vrai → pas de swap → overrun si une itération dépasse le chunk | `*out_end = CHUNK_SIZE as i64` + test croisé fast-path |
| F-02 | **S1** (à confirmer) | `axle_runtime/src/arena.rs:553-557`, `arena_inline.rs:156-168` | `mark` lit `legacy_cursor` (≈0 pour le fast-path) ; codegen ne snapshote pas `@axle_arena_cursor` malgré le contrat (arena.rs:533-535) → `reset_to_mark` restaure le curseur trop bas → écrase l'arène vivante avant le mark | snapshoter `@axle_arena_cursor` au site et le threader dans `reset_to_mark` |
| F-04 | **S2** (à confirmer) | `loop_arena_scope.rs:237-340` | un `defer` lisant une projection non-arène d'un objet arène échappe au gate `is_arena_typed` → boucle qualifiée à tort → defer lit de l'arène rembobinée à la sortie de fonction | disqualifier toute boucle dont un `defer` touche un local arène |
| F-03 | **S3** | `loop_arena_scope.rs:90`, `range.rs:307` | `for-of` : pas de reset par-itération — **consistant** (sema `false` ↔ codegen `None`), dette mémoire documentée, pas un drift | câbler après F-01/F-02 |
| F-05 | **S4** (à confirmer) | `break_continue.rs:39-41,66-68` | reset par-itération sur break/continue antérieur à la 1ʳᵉ `ArenaAlloc` du module → globals null, rembobinage vide (impact faible) | documenter l'invariant `body_qualifies` `has_arena_alloc` |

**Ce qui est sain et n'a PAS besoin de toucher :** la chaîne HIR `uses_arena` (arena_usage → emit_body → arena_reset) ; le miroir `arena_per_iteration` While/DoWhile/ForLoop (HirLoopBuilder) ; la qualification conservative de `loop_arena_scope` (return/throw/arg arène/assign-externe/agrégat/`&`/boucle-imbriquée) ; les safety-rails de la promotion arène (classe à dtor, handle stdlib, async/native skippés) ; l'exhaustivité (pas de `_`) des walks sema (loop_arena_scope.rs:117-136). Le contrat **niveau HIR** est fidèle ; seule la **frontière codegen↔runtime du reset par-itération** est cassée (F-01, F-02) et doit être corrigée avant tout élargissement du périmètre par-itération (y compris F-03).
