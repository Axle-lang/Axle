# Codegen bugs — Chemins de free/dealloc

**Date:** 2026-06-29

**Lens:** Deep bug hunt sur les chemins de libération mémoire en codegen —
`free.rs` / `array_free.rs` / `refcount.rs` du dossier `alloc/`. Cible :
`libc::free` aveugle au tier (mmap/arène/shared → mismatched-free),
`alloca` par-itération du compteur de boucle de free (stack overflow),
mismatch `free_size`/header au `munmap` huge (fuite), double-free
drop+free recouvrant, ordre refcount-dec-puis-free. **La mémoire est la
préoccupation n°1.** Audit READ-ONLY ; aucun code modifié, aucun Bash,
aucune branche touchée. Ce rapport **vérifie et étend** l'audit antérieur
`CODEGEN_ALLOC_TIERS_MEMORY_2026-06-29.md` (3 S1) : il en confirme deux,
**réfute le troisième preuve à l'appui**, et ajoute des défauts de
responsabilité que l'audit antérieur n'avait pas tranchés.

Fichiers lus intégralement (citations directes) :
`crates/axle_codegen/src/hir_codegen/alloc/{free.rs,array_free.rs,refcount.rs,transitions.rs,stack.rs,mod.rs}`,
`crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs` (1-200, 310-338),
`crates/axle_codegen/src/hir_codegen/aggregates/array/alloc.rs`.
Cross-read runtime + sema (sous-agent, recoupé) :
`crates/axle_runtime/src/{refcount.rs,memory.rs,arena.rs}`,
`crates/axle_sema/src/hir_analyses/alloc_routing/strategy.rs`,
`crates/axle_sema/src/hir_passes/drop_insertion/{emit_dec.rs,collectors.rs,handle_stmt.rs}`,
`crates/axle_hir/src/stmt/mod.rs`, `crates/axle_common/src/limits.rs`.
Contexte : `.claude/docs/memory/tiers/{dynamic-arrays,huge-alloc,shared-refcount,arena}.md`,
`.claude/docs/memory/runtime/{allocator-routing,destructors}.md`.

---

## Résumé

| Sévérité | Count | Verdict |
|---|---|---|
| **S1** (mismatched-free / stack overflow / corruption) | **2** | ⛔ BLOQUANT (tous deux **confirmés live**) |
| **S2** (logique / architecture / drift) | **2** | ⛔ |
| **S3** (convention / doc / fuite conditionnelle) | **3** | ⚠ |
| **S4** (lisibilité) | **1** | ℹ |

**Headline.** Le free *tier-correct* du buffer n'existe que dans **un seul**
des trois émetteurs de teardown de tableau — `DropArray` (`free.rs:88`).
Les deux autres — `Free` (`free.rs:22`) et `FreeArray` (`array_free.rs:38`)
— émettent un `libc::free` **inconditionnel**. Or :

1. la variante HIR `FreeArray` ne porte **aucun champ de tier** (juste
   `element_cleanup`) — `crates/axle_hir/src/stmt/mod.rs:225-228` ;
2. le routage `alloc_routing` choisit le tier huge **sur la seule taille
   `count × elem_size`, sans regarder le type d'élément**
   (`strategy.rs::decide_malloc_array` / `decide_array_repeat`, recoupé) ;
3. `drop_insertion` émet `FreeArray` pour **tout** `Array{Dynamic, elem}`
   à élément possédant (Shared/dtor), quel que soit le tier
   (`emit_dec.rs:89-102`, recoupé).

Donc un `malloc<Shared<U>>(N)` ou `malloc<ClasseAvecDrop>(N)` avec
`N × 8 ≥ 2 MiB` (≈ 262 144 éléments) est **alloué en `mmap`** mais
**libéré par `libc::free`** → mismatched-free, corruption silencieuse du
tas sous Linux. C'est **S1-001**, déjà soupçonné par l'audit antérieur
mais laissé *(à confirmer)* ; ici **confirmé live** (la variante HIR ne
peut structurellement pas transporter le tier, et le routage huge ignore
le type d'élément).

**Correction de l'audit antérieur — S1-003 est un FAUX POSITIF.** L'audit
antérieur classait S1 le `munmap` huge dont la `free_size` excluait
soi-disant le header de 16 B. **Le code fait l'inverse de ce que dit la
doc** : l'allocation (`malloc_array.rs:161-175`, `array_total_bytes`) **et**
le stamp sema (`strategy.rs::buffer_drop`, recoupé) ajoutent tous deux
`ARRAY_HEADER_SIZE`. Les tailles `mmap`/`munmap` **concordent**. Le défaut
réel est **documentaire** : `huge-alloc.md:44` affirme
`byte_size = count × elem_size` (payload seul), ce qui est faux et a induit
le faux S1-003. → reclassé **S3-001** (doc, CONV-035).

Les chemins mono-tier restent sains : `RefcountInc/Dec` mono-objet
(`refcount.rs`), `own↔Shared` / `Weak` (`transitions.rs`) — l'ordre
dec→fence→dtor→free est correct, exactement-une-fois, et lit les faits
stampés (`class_id`, `free_size`, `has_header`). Aucun `.unwrap()`,
aucune famille `panic!`, aucun `Span::dummy()` ; tous les fichiers ≤ 450
lignes.

---

## Findings

### 🔴 S1-001 — `FreeArray` / `Free` libèrent le buffer en `libc::free` quel que soit le tier → mismatched-free d'un buffer huge `mmap` (CONFIRMÉ LIVE)

`crates/axle_codegen/src/hir_codegen/alloc/array_free.rs:62-69`

```rust
// FreeArray : après la marche par-élément…
let base = crate::hir_codegen::mem::dynamic_array_alloc_base(cg, arr_ptr)?;
let sym = cg.abi().resolve_runtime(fn_name::FREE)?;   // ← toujours libc free
RuntimeCall::new(cg, &sym, RuntimeReturn::Void).arg_ptr(base).build(...)?;
```

Même cécité de tier dans `free.rs:28-37` (`lower_free`, `HirStmtKind::Free`)
qui termine sur `fn_name::FREE` quel que soit l'opérande. Seul
`lower_drop_array` (`free.rs:101-116`) consulte le tier (`free_size`).

**Chaîne de reachability — désormais tranchée (recoupée) :**

1. `crates/axle_hir/src/stmt/mod.rs:225-228` — la variante `FreeArray`
   porte `{ ptr, element_cleanup }` : **pas de `free_size`, pas de
   `has_header`**. Elle ne *peut pas* exprimer le tier huge.
2. `alloc_routing/strategy.rs::decide_malloc_array` — décide `HugeAlloc`
   sur `count × elem_size ≥ HUGE_PAGE_MIN_BYTES`, **sans regarder le type
   d'élément**. Un `Shared<U>` occupe 8 B (pointeur) ; `N ≥ 262 144`
   franchit 2 MiB — plausible pour un grand backing de collection.
3. `drop_insertion/emit_dec.rs:89-102` — pour tout `Array{Dynamic, elem}`
   il classe l'élément (`classify_array_element`) et émet
   `HirStmtKind::FreeArray { element_cleanup }`, **jamais** `DropArray`,
   pour un tableau à élément possédant.

Conséquence : `malloc<Shared<U>>(262144)` (ou un `User<U>[]` avec `drop()`)
est alloué par `__axle_runtime_huge_alloc` (`mmap`, `malloc_array.rs:109-120`)
et libéré, après la marche par-slot, par `libc::free(base)` sur une région
`mmap`. La runtime `__axle_runtime_huge_free` n'est jamais appelée. C'est
exactement l'UB que `huge-alloc.md:44` prétend « impossible by
construction » — vrai uniquement pour le chemin `DropArray` (tableaux POD),
faux pour `FreeArray`.

La marche par-élément elle-même est correcte (chaque slot déc/détruit) ;
**c'est le free terminal du buffer** qui corrompt. À noter : `Free`
(`lower_free`) sur un tableau dynamique d'éléments possédants ne fait
**aucune** marche par-élément (`free.rs:28-37` n'émet qu'un seul
`libc::free`) — fuite des refcounts/ressources des éléments en sus du
mismatched-free huge (cf. S3-003).

**FIX (cf. §Responsabilités) :** doter `FreeArray` du même discriminant
de tier que `DropArray` (`has_header` + `free_size`/`Deallocator`), stampé
par `alloc_routing`, et router le free terminal par l'unique
`emit_buffer_free(cg, base, dealloc)` partagé. Un seul émetteur fait alors
*marche par-élément + free tier-correct*.

---

### 🔴 S1-002 — Le compteur de boucle de `emit_element_walk` est un `alloca` hors entry-block → débordement de pile si un `FreeArray` tombe dans une boucle (CONFIRMÉ — violation d'invariant inconditionnelle)

`crates/axle_codegen/src/hir_codegen/alloc/array_free.rs:229-233`

```rust
let i_slot = cg
    .mcg
    .builder
    .build_alloca(i64_ty, labels::LL_ARR_FREE_I_SLOT)?;   // ← PAS build_entry_alloca
cg.mcg.builder.build_store(i_slot, i64_ty.const_zero())?;
```

L'helper canonique existe et son `//!` est sans appel :
`crates/axle_codegen/src/hir_codegen/alloc/stack.rs:1-19` et `:38-58` —

> « Every `alloca` in an Axle function **MUST** live in the function's
> entry basic block. … Dropping an alloca inside a loop body would
> re-allocate a fresh stack slot per iteration — after ~60 000 iterations
> the process overflows. Every site **must** use this helper rather than
> `self.mcg.builder.build_alloca` directly. »

`array_free.rs:232` est le **seul** site du dossier `alloc/` qui appelle
`build_alloca` en direct (cross-check : `aggregates/array/alloc.rs:81`
utilise bien `cg.build_entry_alloca`). La position d'insertion au moment
de l'appel est le bloc courant — et `FreeArray` est un teardown de
scope-exit inséré par `drop_insertion` : quand un local `Shared<U>[]` /
`T[]`-à-dtor est déclaré **et** libéré dans le corps d'une boucle Axle, la
marche — et donc cet `alloca` — atterrit dans le bloc de boucle. `mem2reg`
ne promeut que les `alloca` de l'entry-block ; le slot est ré-alloué à
chaque tour, récupéré seulement au `ret` → croissance de pile non bornée
→ **SIGSEGV du binaire généré** sous boucle chaude. (Les blocs en diamant
de la marche sont émis une fois — eux ne posent pas problème.)

**FIX :** `let i_slot = cg.build_entry_alloca(i64_ty.into(), labels::LL_ARR_FREE_I_SLOT)?;`
puis `store 0` à la position courante ; ou mieux, induction par `phi`
(zéro `alloca`), comme la fast-path arène d'`arena_inline.rs`. La
*reachability* (FreeArray dans une boucle) reste *(à confirmer)* côté
forme HIR émise, mais la violation d'invariant est inconditionnelle et le
mode de défaillance est un crash.

---

### 🟠 S2-001 — Trois variantes de teardown disjointes ; aucune ne fait *à la fois* free tier-correct *et* nettoyage par-élément

`free.rs` (`Free`, `DropOwnedObject`, `DropArray`) + `array_free.rs` (`FreeArray`).

| Variante | Nettoyage par-élément | Free tier-correct |
|---|---|---|
| `Free` (`free.rs:22`) | ❌ libc free seul | ❌ libc free seul |
| `FreeArray` (`array_free.rs:38`) | ✅ refcount-dec / dtor | ❌ **`libc::free` codé en dur** |
| `DropArray` (`free.rs:88`) | ❌ aucun | ✅ huge vs libc |

Trou sur la diagonale : **tier huge × éléments possédants** n'a aucun
émetteur correct. Le router par `FreeArray` → S1-001 (mismatched-free) ;
le router par `DropArray` → les éléments `Shared`/dtor ne sont jamais
libérés (fuite). C'est la **racine structurelle** de S1-001 et la raison
pour laquelle la garantie « impossible by construction » de `huge-alloc.md`
ne tient que pour les tableaux POD. (Confirmé par la lecture des trois
émetteurs + l'absence de champ de tier sur `FreeArray`.)

**FIX :** unifier le free de buffer dans un helper tier-aware consommé par
les trois variantes, et donner à `FreeArray` le discriminant de tier
(cf. §Responsabilités).

---

### 🟠 S2-002 — Le diamant « dec-puis-drop-conditionnel » dupliqué (2× verbatim, 1× partiel) → risque de divergence sur la logique de free la plus critique

- `refcount.rs:67-124` — `emit_dec_with_drop` (mono-objet)
- `array_free.rs:80-145` — `emit_refcount_dec_slot` (par-slot ; le `//!`
  ligne 127 dit explicitement « Mirrors `alloc::refcount::emit_dec_with_drop` »)
- `transitions.rs:132-172` — `emit_try_unwrap` (squelette partiel : même
  `dec` + branche `== 1`, corps de drop différent)

Les deux premiers sont structurellement identiques :
`axle_refcount_decrement(ptr)` → `icmp eq i32 %rc, 1` →
`drop_bb { dtor? + axle_shared_free }` / `end_bb`. C'est la séquence la
plus critique du module (dernier-strong → destructeur → release storage),
copiée. La sentinelle `== 1` est un **fait du contrat runtime** (recoupé :
`axle_refcount_decrement` renvoie `1` quand le compte vient d'atteindre 0,
`refcount.rs` runtime ligne ~226). Si la sentinelle ou l'ordre dtor/free
change d'un côté et pas de l'autre → **double-free ou fuite sans
diagnostic**. Exactement le drift que le contrat interdit (esprit CONV-001).

**FIX :** extraire `emit_refcount_dec_with_drop(cg, ptr, class_id)` (le
corps de `refcount.rs::emit_dec_with_drop`) et l'appeler depuis la closure
par-slot de `FreeArray` ; partager le prologue `dec + compare` de
`try_unwrap` via `emit_dec_is_last(cg, ptr) -> IntValue`.

---

### 🟡 S3-001 — `huge-alloc.md:44` ment sur la taille `munmap` (origine du faux S1-003 antérieur)

`.claude/docs/memory/tiers/huge-alloc.md:44` :

> « stamps each scope-exit `DropArray` with `free_size … = count × elem_size` »

C'est **faux**. Code réel :

- Allocation : `mem/malloc_array.rs:161-175` (`array_total_bytes`) —
  `count·sz` **`+ ARRAY_HEADER_SIZE`** (chemin const **et** dynamique via
  `emit_checked_total_bytes(…, Some(ARRAY_HEADER_SIZE))`).
- Stamp free_size (sema) : `alloc_routing/strategy.rs::buffer_drop`
  (recoupé) — `total = payload.checked_add(if has_header { ARRAY_HEADER_SIZE } else { 0 })`.

Les deux côtés sont **header-inclusive** : `__axle_runtime_huge_alloc(total)`
mappe `round_up_to_huge(total)`, `__axle_runtime_huge_free(base, total)`
`munmap`e la même longueur. **Pas de fuite, pas de partial unmap.** Le
tableau header-less `T[N](v)` (`aggregates/array/alloc.rs:232`) est
cohérent dans l'autre sens (payload seul, `has_header=false` au free).

**Impact :** zéro bug mémoire — mais la doc a induit un faux S1 dans
l'audit antérieur (preuve qu'une doc fausse est pire qu'absente, CONV-035).

**FIX :** corriger `huge-alloc.md:44` →
`free_size = ARRAY_HEADER_SIZE + count × elem_size` (header inclus) pour
`malloc<T>(N)`, `count × elem_size` pour le `T[N](v)` header-less.

---

### 🟡 S3-002 — `__axle_runtime_huge_free` re-dérive le tier depuis `size ≥ HUGE_THRESHOLD` au lieu de faire confiance à l'appelant

`crates/axle_runtime/src/memory.rs` (recoupé), `__axle_runtime_huge_free(ptr, size)` :

```rust
if size >= HUGE_THRESHOLD { libc::munmap(ptr, round_up_to_huge(size)); return; }
let _ = size; libc::free(ptr);
```

La décision *munmap-vs-free* est encodée **trois fois** : (1) le stamp
sema `HugeAlloc`/`LibcMalloc`, (2) le `match free_size { Some => huge, None => libc }`
codegen (`free.rs:101-116`), (3) ce `size >= HUGE_THRESHOLD` runtime.
Codegen *sait déjà* que c'est huge (`free_size = Some`) mais transmet une
taille et laisse la runtime re-trancher — un fait re-dérivé à travers la
frontière FFI. Sain aujourd'hui (huge ne tire qu'à `≥ 2 MiB`, et le header
ne fait que *grossir* la taille, donc le côté free ne peut pas retomber
sous le seuil), mais c'est un canal de couplage : si jamais un buffer huge
était stampé avec une `free_size` sous le seuil, la runtime choisirait
`libc::free` sur une région `mmap` → mismatched-free.

**FIX :** soit un `__axle_runtime_munmap(ptr, size)` qui `munmap`e
inconditionnellement (codegen choisit déjà le symbole), soit documenter
explicitement que la runtime est l'unique point de décision et que codegen
ne fait que router `Some/None`. Une seule autorité par décision.

---

### 🟡 S3-003 — `free(buf)` conditionnel : la suppression de l'auto-drop est globale-fonction → fuite sur la branche sans free explicite (sema, hors périmètre codegen)

`crates/axle_sema/src/hir_passes/drop_insertion/collectors.rs:186-199` (recoupé) :
`ExplicitFreeCollector` collecte **tout** local apparaissant dans un
`HirStmtKind::Free` dans un `HashSet<LocalId>` (sans tenir compte de la
branche). `handle_stmt.rs:159-182` (recoupé) ajoute `explicit_freed.contains(local)`
au prédicat `skip`, ce qui **désenregistre l'auto-`FreeArray`** dès qu'un
`free(buf)` existe *n'importe où* dans la fonction.

Conséquence : un `free(buf)` placé dans une seule branche
(`if cond { free(buf) }`) supprime l'auto-drop sur **toutes** les branches
→ sur le chemin où le `free` explicite n'est pas atteint, le buffer
**fuit**. Ce n'est pas un double-free (la suppression est globale, donc
l'auto-drop ne refire jamais), mais une fuite conditionnelle. Le codegen
n'a aucune défense : ses trois émetteurs de free sont sans idempotence et
sans null-after-free — la sûreté repose **entièrement** sur le fait que
`drop_insertion` ne stampe jamais deux frees pour le même pointeur vivant
(et ici, jamais zéro non plus).

**FIX (sema) :** *(à confirmer)* rendre la suppression sensible au flot
(ne désenregistrer que si le `free` explicite domine tous les exits), ou
rejeter un `free(buf)` conditionnel sur un local auto-géré.

---

### ⚪ S4-001 — La sentinelle de dernier-drop `== 1` reste un littéral magique sur 3 sites

`refcount.rs:97-103`, `array_free.rs:112-118`, `transitions.rs:152-158` :
la valeur nommée `is_zero` / `is_unique` est `icmp eq %rc, 1`. Correct
(contrat runtime : dec renvoie `1` au dernier drop) mais l'écart `1`-vs-
« zéro » est un piège de lecture, et le `1` se lit comme une constante
magique. Un `const REFCOUNT_LAST_DROP_SENTINEL` partagé (ou un commentaire
au site) lèverait l'ambiguïté — et serait l'ancrage unique si jamais le
contrat runtime change (cf. S2-002).

---

## Responsabilités mal placées

**R-1 — La décision « libérer le buffer backing » est ré-encodée trois fois
en codegen, avec des capacités divergentes.** `lower_free` (libc seul),
`lower_drop_array` (libc OU huge, header-aware), `lower_free_array`
(libc seul, header-aware, marche par-élément). « Free the backing storage »
est **une** préoccupation ; elle est éclatée en trois et seule une des
trois connaît le tier huge. C'est la cause-racine de S1-001 et S2-001.

**Le résolveur unique tier→dealloc demandé (proposition).**

1. *Donnée HIR.* Doter **les trois** statements porteurs de free du même
   discriminant. Le plus simple : réutiliser la struct sema déjà calculée
   pour `DropArray` — `ArrayBufferDrop { has_header: bool, huge_size: Option<u64> }`
   (`strategy.rs::buffer_drop`, recoupé) — et l'attacher aussi à
   `FreeArray` (qui n'a aujourd'hui que `element_cleanup`,
   `hir/stmt/mod.rs:225-228`) et au `Free` opérant sur tableau dynamique.
   `alloc_routing` la stampe déjà pour `DropArray` ; étendre au reste.
2. *Helper codegen unique.* 
   ```text
   fn emit_buffer_free(cg, base: PointerValue, drop: &ArrayBufferDrop) -> Result<()>
       match drop.huge_size {
           Some(n) => huge_free(base, n)   // __axle_runtime_huge_free
           None    => libc_free(base)
       }
   ```
   consommé par `lower_free` (cas tableau), `lower_drop_array`, et le free
   terminal de `lower_free_array`. `base` reste calculé par l'unique
   `dynamic_array_alloc_base` selon `has_header` (déjà centralisé,
   `malloc_array.rs:310-338`).
3. *Effet.* Le trou « huge × éléments possédants » disparaît
   structurellement (S1-001/S2-001 fermés), et le free de buffer cesse
   d'être codé trois fois (Doublon #2). Le compilateur impose alors le
   tier-correct par construction, exactement comme côté allocation
   (`aggregates/array/alloc.rs::HugeChoice` et `malloc_array.rs::emit_buffer_alloc`
   énumèrent déjà la stratégie sans wildcard pour forcer une décision
   explicite).

**R-2 — `emit_dtor_then_free` vit dans `array_free.rs` mais est partagé avec
`free.rs::lower_drop_owned_object`.** `array_free.rs:157-175` est
`pub(super)` et appelé par `free.rs:57,75` (teardown mono-objet). Un
lecteur cherchant le helper dtor+free mono-objet l'attend dans `free.rs`,
pas dans `array_free.rs` (« array »). À hisser vers `free.rs` ou un petit
`dtor.rs` neutre lors de la réorganisation R-1/S2-002.

**R-3 — Le triplet « lookup destructeur + resolve_function + build_call »
est copié trois fois.** `array_free.rs:128-137` (slot refcount),
`array_free.rs:162-168` (`emit_dtor_then_free`), `refcount.rs:109-116`
(mono-objet). Même danse `cg.indices.destructors.get(&class)` →
`resolve_function` → `build_call(dtor_fn, &[ptr.into()], LL_REFCOUNT_DTOR_CALL)`.
Un `emit_dtor_call(cg, class, ptr)` unique supprimerait la redite (et
absorberait la moitié dtor de S2-002).

**R-4 — Décision de tier ré-dérivée côté runtime (S3-002).** Le runtime
`__axle_runtime_huge_free` re-tranche munmap-vs-free ; la responsabilité
« quel désallocateur » est partagée sema↔codegen↔runtime au lieu d'être
tenue une fois. Voir S3-002.

**R-5 — Aucune défense codegen contre un pointeur arène atteignant un free.**
Les trois émetteurs `libc::free`/`huge_free` sans garde présument que
`drop_insertion` ne stampe jamais `Free`/`DropArray`/`FreeArray` sur un
`ArenaAlloc`. Sain par construction aujourd'hui — les tableaux dynamiques
ne sont **jamais** alloués en arène (`dynamic-arrays.md:141`, « Why not
`axle_arena_allocate` ») et l'arène se libère en masse au reset
(`arena.md`) — mais c'est une garantie non assertée : un `libc::free` sur
un pointeur interne d'arène serait une corruption. *(à confirmer)* qu'aucun
chemin sema ne stampe un free sur un alloc arène ; sinon, garde explicite.

---

## Doublons

1. **Diamant dec-puis-drop** — `refcount.rs:67-124` ≡ `array_free.rs:80-145`
   (verbatim), 3ᵉ copie partielle `transitions.rs:132-172`. → **S2-002 /
   R-3.** Extraire `emit_refcount_dec_with_drop` + `emit_dec_is_last`.
2. **Émission du free de buffer** — `free.rs:33-37`, `free.rs:110-115`,
   `array_free.rs:65-68` open-codent « resolve `FREE`, RuntimeCall void
   avec base ptr ». → se replie dans `emit_buffer_free` (R-1).
3. **Fetch fonction-parente `get_insert_block().and_then(get_parent)`** —
   `refcount.rs:83-88`, `array_free.rs:99-104`, `array_free.rs:207-212`,
   tandis que `free.rs:60` et `transitions.rs:141` utilisent le plus propre
   `cg.current_function()?`. Converger sur `current_function()?` partout.
4. **Lookup+call destructeur** — 3 copies (R-3) :
   `array_free.rs:128-137`, `:162-168`, `refcount.rs:109-116`.
5. **Accès SSOT mixte `symbol::*` direct vs `resolve_runtime(fn_name::*)`**
   — chemin résolveur : `free.rs:33,103,111`, `refcount.rs:44,74,75`,
   `array_free.rs:65,86,87,170`. Chemin const direct : `transitions.rs:81,104,136,169`,
   `heap.rs` (hors périmètre). `transitions.rs:104` libère via `symbol::FREE`
   un buffer mono-objet (toujours libc — sain ici), mais si le résolveur
   mappait un jour `FREE` vers un symbole instrumenté, ce site divergerait.
   Aucun n'est un littéral brut (CONV-005 respecté) ; converger sur le
   résolveur (canonique). *Latent, classé avec S3.*

---

## Synthèse priorisée

| # | Sév | Fichier:ligne | Une ligne | Action |
|---|---|---|---|---|
| S1-001 | 🔴 | `array_free.rs:62-69` (+`free.rs:28-37`) | `FreeArray`/`Free` libèrent en libc seul → mismatched-free d'un `malloc<Shared\|dtor>(N≥262144)` huge `mmap` | **CONFIRMÉ live** ; doter `FreeArray` du tier, `emit_buffer_free` unifié (R-1) |
| S1-002 | 🔴 | `array_free.rs:229-233` | compteur de boucle `build_alloca` hors entry-block → stack overflow si `FreeArray` en boucle | `build_entry_alloca` (ou compteur `phi`) |
| S2-001 | 🟠 | `free.rs` + `array_free.rs` | 3 teardowns, aucun ne fait free tier-correct *et* nettoyage par-élément | unifier le free de buffer ; `free_size` sur `FreeArray` (R-1) |
| S2-002 | 🟠 | `refcount.rs:67` / `array_free.rs:80` / `transitions.rs:132` | diamant dec-drop dupliqué 2×+1 → drift double-free/fuite | extraire `emit_refcount_dec_with_drop` (R-3) |
| S3-001 | 🟡 | `huge-alloc.md:44` | doc dit `free_size = payload` ; code = header-inclusive → **faux S1-003 antérieur réfuté** | corriger la doc (CONV-035) |
| S3-002 | 🟡 | `runtime/memory.rs` (`__axle_runtime_huge_free`) | tier re-dérivé `size ≥ HUGE_THRESHOLD` à travers le FFI | `munmap` inconditionnel, ou doc « runtime = autorité unique » (R-4) |
| S3-003 | 🟡 | `drop_insertion/collectors.rs:186` + `handle_stmt.rs:159` | `free(buf)` conditionnel supprime l'auto-drop globalement → fuite sur l'autre branche | *(à confirmer)* suppression sensible au flot (sema) |
| S4-001 | ⚪ | `refcount.rs:97`, `array_free.rs:112`, `transitions.rs:152` | sentinelle `== 1` littéral magique sur 3 sites | `const REFCOUNT_LAST_DROP_SENTINEL` ou commentaire |

**Vérification de l'audit antérieur (`CODEGEN_ALLOC_TIERS_MEMORY_2026-06-29.md`) :**
S1-001 **confirmé live** (était *(à confirmer)*) ; S1-002 **confirmé**
(violation inconditionnelle) ; S1-003 **RÉFUTÉ** — alloc et stamp sont tous
deux header-inclusive (`malloc_array.rs:161-175` + `strategy.rs::buffer_drop`),
les tailles `mmap`/`munmap` concordent ; le défaut réel est documentaire
(S3-001). S2-001 et S2-002 confirmés.

**Contrat de test préservé :** aucune modification proposée ne touche
`tests/samples/*` ni `crates/axle_sema/tests/invariants.rs` ; les gardes
IR anti-double-free / OOM-poll du dossier restent intactes. Le travail
bloquant est la **matrice de teardown de tableau** (S1-001, S1-002, S2-001) —
l'unique zone où allocateur et désallocateur peuvent se désynchroniser par
tier.

**VERDICT : BLOCKED** — 2 S1 confirmés live (mismatched-free huge ×
éléments possédants ; stack overflow du compteur de free) + 2 S2 sur la
surface de teardown de tableau.
