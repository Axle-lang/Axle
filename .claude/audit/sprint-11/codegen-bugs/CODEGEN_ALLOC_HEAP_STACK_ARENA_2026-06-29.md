# Codegen bugs — Alloc heap/stack/arène

**Date:** 2026-06-29
**Lens:** DEEP BUG HUNT dans le codegen d'allocation (heap/stack/arène/transitions). Cible : l'invariant alloca en entry-block, la taille/alignement passés à malloc, l'arithmétique du bump-pointer arène, la correction des transitions de tier, l'offset header. Mémoire : stack overflow, mauvaise taille, corruption header, sous-alignement, OOM non poléé.

Périmètre audité :
- `crates/axle_codegen/src/hir_codegen/alloc/heap.rs` (pipeline 3-phases + 4 entry points + bypass handle stdlib)
- `crates/axle_codegen/src/hir_codegen/alloc/stack.rs` (helpers entry-block alloca)
- `crates/axle_codegen/src/hir_codegen/alloc/arena_inline.rs` (fast-path bump inliné + slow-path)
- `crates/axle_codegen/src/hir_codegen/alloc/transitions.rs` (`Shared::wrap` / `try_unwrap` / `downgrade` / `upgrade` / `weak_dec`)

Contexte croisé (lecture, hors périmètre d'édition) :
- `.claude/docs/memory/tiers/{heap,stack,arena}.md`
- `crates/axle_runtime/src/refcount.rs` (contrat `axle_shared_alloc` / `axle_refcount_decrement` / `axle_shared_free`)
- `crates/axle_runtime/src/arena.rs` (contrat `axle_arena_alloc_slow` / `ArenaChunk::new` / `big_alloc`)
- `crates/axle_common/src/abi/symbol.rs` (`ARENA_ALIGN = 16`)

---

## Résumé

L'invariant central (« tout `alloca` vit dans l'entry-block ») est **respecté** : le seul `build_alloca` du périmètre passe par `ProgramCodegen::build_entry_alloca` (stack.rs:38-67) qui repositionne le builder sur l'entry block puis le restaure. Pas de croissance de pile par itération sur le chemin audité. Aucun `.unwrap()` nu de production dans les 4 fichiers (les `.unwrap_or` / `.ok_or_else(... ?)` sont conformes CONV-021).

La faille **structurante** est ailleurs : le runtime arène (`arena.rs`) a été durci pour rendre l'OOM **catchable** — `ArenaChunk::new()` et `big_alloc()` lèvent `IllegalStateException` puis retournent `null` « so the call site can fall through to a null return rather than aborting the process » (arena.rs:123-136, 276-298). **Mais le codegen ne polle pas l'exception après une allocation arène.** `lower_alloc` (heap.rs:114-141) n'émet `emit_post_call_unwind_check` que pour `AllocKind::Shared` (heap.rs:130-132), en s'appuyant sur un commentaire qui affirme — à tort — que l'arène « cannot fail (alloca / arena bump) » (heap.rs:126-129). Sur OOM arène, le phi de merge rend `null`, puis `emit_memset_zero(null, st)` (ou le ctor avec `self = null`) écrit à travers le pointeur nul → **SIGSEGV** au lieu d'une exception catchable/propagée. C'est exactement le scénario que le tier `Shared` gère correctement, oublié pour l'arène.

Deux autres axes de risque mémoire :
1. **Plafond d'alignement à 16 octets** pour arène (masque `& ~(ARENA_ALIGN-1)`, ARENA_ALIGN=16), heap (libc `malloc` → 16) et shared (`layout_for` → ALIGN). Tout type dont l'alignement naturel dépasse 16 (vecteur SIMD 256/512 bits, champ `repr(align)`) serait **sous-aligné** sur ces trois tiers — seul `stack` (alloca) honore l'alignement naturel via LLVM. Impact réel conditionné à la promotion arène/heap d'un type sur-aligné (à confirmer).
2. Le commentaire de `lower_alloc` décrit faussement les deux tiers libc-backed : heap « aborts the process » (faux — null deref → SIGSEGV) et arène « cannot fail » (faux — slow-path lève + retourne null). Documentation trompeuse exactement sur les chemins fatals.

Verdict synthétique : **1 bug S2 net (OOM arène non poléé → null deref)**, plus des risques S2/S3 conditionnés (sous-alignement, OOM heap, store-aggregate vs memset). Pas de S1 dur prouvé dans le périmètre (l'OOM arène n'est fatal que sur l'arête OOM, pas sur le chemin nominal).

---

## Findings

### [S2-001] arena_inline.rs / heap.rs — OOM arène **non poléé** → écriture dans `null` au lieu d'une exception catchable
**Fichiers :** `heap.rs:114-141` (`lower_alloc`), `heap.rs:164-170` + `arena_inline.rs:200-210/320-344` (`emit_arena_alloc` / `emit_slow_path`).

Le runtime rend l'OOM arène **catchable et non-fatal** :
- `arena.rs:126-136` — `ArenaChunk::new()` : sur `alloc()` nul, `marshal::raise(ILLEGAL_STATE, "arena: out of memory allocating chunk")` puis `return None` → `axle_arena_alloc_slow` retourne `null` (arena.rs:354-359).
- `arena.rs:276-298` — `big_alloc()` (taille > 64 KiB) : idem, `raise(...)` + `null`.

Côté codegen, `lower_alloc` ne polle l'exception **que** pour le tier partagé :
```
if matches!(kind, AllocKind::Shared) {
    exceptions::emit_post_call_unwind_check(cg, Some(unwind_id))?;   // heap.rs:130-132
}
if needs_zero_init(cg, ty) {
    cg.emit_memset_zero(ptr, st)?;                                    // heap.rs:133-135
}
invoke_ctor(cg, ty, ptr, args, unwind_id)?;                          // heap.rs:136
```
Le commentaire heap.rs:123-129 justifie l'omission : « The other tiers either abort the process … or cannot fail (alloca / arena bump), so only the shared tier needs the poll. » **C'est faux pour l'arène** depuis que le runtime lève au lieu d'aborter.

Conséquence sur l'arête OOM arène (chunk frais ou big-alloc qui échoue) :
1. `emit_slow_path` (arena_inline.rs:329-341) reçoit `null` de `axle_arena_alloc_slow` ; aucun poll n'est émis dans `emit_slow_path` ni dans `emit_merge_phi`.
2. Le phi de `arena.done` (arena_inline.rs:349-364) rend `null`.
3. De retour dans `lower_alloc`, soit `emit_memset_zero(null, st)` (store agrégé dans `null`), soit `invoke_ctor` exécute le ctor avec `self = null` et écrit les champs à travers `null`.
4. → **SIGSEGV**, alors que l'exception `IllegalStateException` pendante aurait dû être propagée/catchée.

C'est un **drift runtime↔codegen** (la garantie mémoire « OOM arène : IllegalStateException + null, pas de crash » est honorée par le runtime, ignorée par le codegen) et une **régression de résilience** : un OOM devient un segfault non diagnostiqué.

**FIX :** émettre le poll post-allocation pour l'arène comme pour le shared. Le plus propre : sortir le `emit_post_call_unwind_check` du `if matches!(kind, Shared)` pour qu'il couvre `Shared | Arena` (l'arène a aussi besoin d'un `unwind_id` — déjà disponible dans la signature). Variante locale : poller dans `emit_arena_alloc` juste après le merge phi, sur l'arête slow uniquement (le fast-path ne peut pas lever). Sur le chemin nominal (succès) aucune exception n'est pendante et le check se replie en un load + branche froide — coût nul, exactement comme pour le shared.

---

### [S2-002] heap.rs / arena_inline.rs — plafond d'alignement à 16 o : un type sur-aligné est sous-alloué (à confirmer reachability)
**Fichiers :** `arena_inline.rs:246-249` (masque `& ~(ARENA_ALIGN-1)`), `heap.rs:155` (`emit_struct_malloc` → libc malloc), `heap.rs:174-190` (`emit_shared_alloc`). ABI : `axle_common::abi::symbol::ARENA_ALIGN = 16` (symbol.rs:109-111), runtime `ALIGN = 16` (arena.rs:82, épinglé par `tests::abi_align_matches`).

L'arène aligne le curseur **uniquement** à `ARENA_ALIGN = 16` :
```
align_minus_one = 16-1; neg_align = !(16-1);
aligned = (cur + 15) & ~15;     // arena_inline.rs:246-249
ptr = base + aligned;            // arena_inline.rs:305-307
```
La taille passée (`struct_size_i64`, heap.rs:339-351) ne transporte **pas** l'alignement du type — seule la taille. Le `big_alloc` runtime utilise lui aussi `Layout::from_size_align(size, ALIGN=16)` (arena.rs:277). Donc tout `ArenaAlloc` d'un type dont l'alignement naturel > 16 est rendu sur un pointeur 16-aligné → accès aligné (ex. `vmovaps` AVX, `movaps` 16→32) **fautif**.

Le même plafond touche **heap** (glibc `malloc` ne garantit que `max_align_t` = 16 o sur x86-64) et **shared** (`axle_shared_alloc` → `layout_for(size)` → ALIGN, refcount.rs). Seul **stack** échappe (l'`alloca` LLVM porte l'alignement naturel du type, stack.rs:58).

Impact **conditionné** à la possibilité qu'un type sur-aligné (struct contenant un `Vec<f32,8>` / `Vec<f64,4>` SIMD = 32 o d'alignement, ou un futur `@align`) atteigne le tier arène/heap/shared. La promotion arène saute déjà les classes à destructeur et les handles stdlib (arena.md:84) mais **pas** les classes à champ SIMD. À confirmer :
- si une classe peut porter un champ vectoriel SIMD `HirType::Vec` (à confirmer côté sema/typing) ;
- si le codegen émet pour ces champs des loads/stores en alignement naturel (32) plutôt qu'unaligned.

Si les deux sont vrais → corruption/segfault sur arène & heap & shared. Si aucun type > 16 o d'alignement n'est constructible/promouvable, le finding est latent (dette à documenter, pas un bug actif).

**FIX :** soit (a) router les types sur-alignés hors arène/heap-libc (les forcer sur un allocateur aligné ou rejeter la promotion arène — décision sema, fait stampé), soit (b) propager l'alignement du type jusqu'au masque arène (`aligned = (cur + (A-1)) & ~(A-1)` avec `A = max(ARENA_ALIGN, st.align)`) et garantir une base de chunk au moins aussi alignée (le chunk runtime est 16-aligné — insuffisant pour 32). Tracer dans `.claude/roadmap/remaining.md` avec un sample SIMD-en-classe-arène si la voie (a) est choisie.

---

### [S3-001] heap.rs — OOM heap : null deref non poléé + commentaire faux (« aborts the process »)
**Fichier :** `heap.rs:122-129` (commentaire), `heap.rs:155` (`AllocKind::Heap => cg.emit_struct_malloc(st)`), `transitions.rs:167` (`emit_try_unwrap` branche unique : `cg.emit_struct_malloc(st)`).

`emit_struct_malloc` passe par libc `malloc`, qui retourne `null` sur OOM **sans rien lever** (le commentaire heap.rs:126-128 le reconnaît à demi : « libc malloc returns null but raises nothing here »). Le codegen ne polle pas (heap n'est pas dans la branche Shared) ni ne teste la nullité → `emit_memset_zero(null)` / ctor `self=null` → **SIGSEGV**. Idem dans la branche unique de `emit_try_unwrap` (transitions.rs:167-168 : `malloc` puis `memcpy(own, …)` sans test de null).

Le commentaire affirme que le tier heap « abort the process » — **faux** : un store dans `null` est un SIGSEGV non contrôlé, pas un abort propre, et surtout pas le `IllegalStateException` catchable que `shared`/`arena` offrent désormais. Incohérence des garanties entre tiers (la doc memory/tiers/heap.md ne mentionne pas l'OOM).

Sévérité S3 et non S2 : c'est le comportement libc « historiquement accepté » (heap = libc malloc), et l'OOM heap n'est pas dans le périmètre « catchable » documenté. Mais le commentaire trompeur sur un chemin fatal mérite correction (CONV-029/031, CONV-035).

**FIX :** a minima corriger le commentaire (décrire l'état réel : « heap OOM → null deref ; not catchable, libc-backed »). Idéalement, router le heap vers un wrapper runtime qui lève `IllegalStateException` comme `axle_shared_alloc`, pour uniformiser la garantie OOM des 4 tiers.

---

### [S3-002] stack.rs — `emit_memset_zero` fait un **store agrégé**, pas un vrai `memset` (padding indéfini)
**Fichier :** `stack.rs:107-124`.

Le doc-comment annonce « Equivalent to `memset(ptr, 0, sizeof(*ptr))` » mais l'implémentation émet `build_store(ptr, st.const_zero())` (stack.rs:122) — un store de la valeur agrégée. Les **octets de padding** entre champs (ou de queue) ne sont pas garantis mis à zéro par un store agrégé LLVM (contrairement à un `@llvm.memset` qui couvre tous les octets). 

Conséquence : pour `Shared::wrap` (transitions.rs:101, `build_memcpy(shared, 1, src, 1, size)`), le `memcpy` copie `sizeof(T)` octets **padding inclus** depuis une source dont le padding peut être indéfini → octets indéterminés recopiés dans le bloc shared frais. Bénin tant que rien ne lit le padding (comparaison brute de structs, hash d'octets bruts, sérialisation byte-wise). Aucun usage de ce type repéré dans le périmètre — d'où S3.

**FIX :** soit aligner le commentaire sur la réalité (« field-wise zero store ; padding bytes are left undefined »), soit, si une égalité/hash byte-wise existe ailleurs, émettre un vrai `@llvm.memset` quand le type a du padding.

---

### [S3-003] arena_inline.rs — `emit_bump_check` : addition `aligned + size` non checkée (latent, borné par `sizeof(T)`)
**Fichier :** `arena_inline.rs:248-258`.

`new_cur = build_int_add(aligned, size_const)` (arena_inline.rs:250) puis `fits = new_cur ULE end` (arena_inline.rs:258). Si `aligned + size` débordait i64, `new_cur` wraperait vers une petite valeur ≤ `end` → `fits` vrai à tort → pointeur hors-chunk. En pratique **impossible** : `size_const = sizeof(T)` est une constante compile-time bornée et `aligned ≤ cursor ≤ CHUNK_SIZE`. Le runtime, lui, utilise `checked_add` (arena.rs:155, `legacy_try_alloc`) — l'asymétrie de prudence est notable mais sans impact car la voie inlinée ne voit que des tailles statiques. Latent ; à surveiller si un jour une taille dynamique (`malloc<T>(n)`) passait par le fast-path arène (ce n'est pas le cas aujourd'hui : dynamic-size = heap, cf. heap.md:29-30 / stack.md:45).

**FIX :** aucun requis tant que la taille reste statique. Si une taille runtime est introduite côté arène, basculer sur un `uadd.with.overflow` ou router > CHUNK_SIZE vers le slow-path avant l'add.

---

## Responsabilités mal placées

### [R-001] heap.rs — `invoke_ctor` re-dérive la résolution du ctor ancêtre en marchant la chaîne `base` (esprit CONV-001)
**Fichier :** `heap.rs:222-260`.

`invoke_ctor` boucle en remontant `cg.type_def(t)` / `HirTypeDef::Class { base, .. }` (heap.rs:233-245) pour trouver le `FunctionId` du ctor le plus proche dans la hiérarchie. C'est un **fait dérivé de la forme HIR** (la chaîne d'héritage) calculé dans le codegen. La signature prenant `ty: TypeId` (pas `&HirExpr`), elle échappe au watchdog `check_no_hir_walker_in_codegen`, mais l'esprit de CONV-001 (« sema decides, codegen reads ») suggère que le ctor effectif (le `FunctionId` résolu, éventuellement `None`) devrait être **stampé par sema** sur le site d'allocation (ou sur le `HirTypeDef`), le codegen se contentant de le lire. Le risque concret : si la résolution « ctor ancêtre » diverge un jour entre une passe sema (ex. vérif d'initialisation) et cette boucle codegen, on appelle le mauvais ctor sans diagnostic. Faible (la boucle est simple et locale), mais c'est la frontière exacte que la constitution protège.

**FIX (optionnel) :** stamper `resolved_ctor: Option<FunctionId>` côté sema (`hir_analyses`) sur le type/alloc, lire le champ ici. À arbitrer avec `@architect`.

### [R-002] transitions.rs — `emit_share_owned` `free(src)` inconditionnel : dépend d'une garantie sema de résidence heap
**Fichier :** `transitions.rs:104-106`.

`emit_share_owned` libère l'opérande source via `symbol::FREE` (libc `free`) **sans vérifier le tier d'origine du pointeur**. La correction repose entièrement sur la garantie sema documentée (transitions.rs:16-17 : « Escape analysis keeps the operand heap-resident so the `free` is valid »). Si l'analyse d'échappement laissait un jour un opérande **stack** (`alloca`) ou **arène** (bump) atteindre `ShareOwned`, le `free()` s'appliquerait à un pointeur non issu de `malloc` → **corruption du heap allocator** (free d'une adresse de pile/chunk). C'est un contrat cross-phase fragile et silencieux : aucun garde-fou codegen, aucune assertion. À confirmer que `hir_passes::escape` exclut bien `ShareOwned`/`wrap` de la promotion stack **et** arène (la doc arena.md liste `spawn`/return/throw comme positions d'échappement mais ne nomme pas explicitement `wrap`).

**FIX (optionnel/défensif) :** documenter le contrat côté sema dans `escape-analysis.md`, et/ou ajouter un invariant `crates/axle_sema/tests/invariants.rs` qui verrouille « un opérande de `ShareOwned` est toujours `HeapAlloc` ». Le codegen ne peut pas vérifier le tier à l'exécution sans coût ; la garantie doit rester côté sema, mais testée.

---

## Doublons

### [D-001] `st.size_of().ok_or_else(|| internal_err(msg::runtime_alloc_size_unknown(st)))` — 3 copies
- `heap.rs:343-345` (`struct_size_i64`, + le `build_int_z_extend_or_bit_cast` vers i64).
- `transitions.rs:73-75` (`emit_share_owned`).
- `transitions.rs:124-126` (`emit_try_unwrap`).

Trois sites recalculent la taille de struct avec le même `ok_or_else`/message. `heap.rs::struct_size_i64` est `fn` libre privée au module `heap` (non réutilisable depuis `transitions`). Faible (le message est centralisé via `msg::`, conforme CONV-008), mais la logique « size_of + erreur si taille inconnue » gagnerait à être un helper unique partagé (`alloc/mod.rs` ou un trait method sur `ProgramCodegen`), évitant qu'une future variante (ex. taille pour types non-sized) diverge entre les 3.

**FIX (optionnel) :** extraire `cg.struct_size_or_err(st) -> IntValue` partagé, consommé par les 3 sites (et par `emit_arena_alloc`/`emit_shared_alloc`).

### [D-002] Pattern OOM-poll dupliqué heap.rs vs transitions.rs (cohérent, pas un bug)
`exceptions::emit_post_call_unwind_check(cg, Some(node_id))` après `axle_shared_alloc` apparaît en heap.rs:131 (tier Shared) **et** transitions.rs:94 (`emit_share_owned`). Cohérent et correct dans les deux cas — mentionné ici seulement pour souligner le **contraste** avec l'arène qui ne le fait nulle part (cf. S2-001). Pas de correction : c'est l'arène qui manque le pattern, pas une vraie duplication à factoriser.

---

## Synthèse priorisée

| # | Sév. | Fichier:ligne | Une-ligne | Action |
|---|------|---------------|-----------|--------|
| S2-001 | 🟠 S2 | heap.rs:130-136 + arena_inline.rs:320-344 | OOM arène lève+null côté runtime, **non poléé** côté codegen → store dans `null` (SIGSEGV) au lieu d'une exception catchable | Étendre `emit_post_call_unwind_check` à `Shared \| Arena` (poll sur arête slow). **Bug net.** |
| S2-002 | 🟠 S2* | arena_inline.rs:246-249 ; heap.rs:155,174-190 | Plafond d'alignement 16 o (arène/heap/shared) → type sur-aligné (SIMD/`align`) sous-alloué ; seul stack honore l'alignement naturel | Router les types >16 o hors arène/heap-libc, ou propager `st.align` au masque + base de chunk alignée. *Conditionné à reachability (à confirmer).* |
| S3-001 | 🟡 S3 | heap.rs:122-129,155 ; transitions.rs:167 | OOM heap = null deref non poléé ; commentaire faux (« aborts the process ») | Corriger le commentaire ; idéalement wrapper runtime levant `IllegalStateException` comme shared. |
| S3-002 | 🟡 S3 | stack.rs:107-124 | `emit_memset_zero` = store agrégé, pas un vrai memset → padding indéfini (recopié par `Shared::wrap`) | Aligner le doc-comment ou émettre `@llvm.memset` si padding lu ailleurs. |
| S3-003 | 🟡 S3 | arena_inline.rs:248-258 | `aligned + size` non checké (latent — borné par `sizeof(T)` statique) | Aucun fix tant que la taille reste statique ; checked si taille dynamique un jour. |
| R-001 | ⚪ resp. | heap.rs:222-245 | `invoke_ctor` re-dérive le ctor ancêtre en marchant la chaîne `base` (esprit CONV-001) | Stamper `resolved_ctor` côté sema (arbitrer @architect). |
| R-002 | ⚪ resp. | transitions.rs:104-106 | `free(src)` inconditionnel : dépend d'une garantie sema (opérande de `wrap` toujours heap) non testée | Verrouiller l'invariant dans `invariants.rs` + doc escape. |
| D-001 | ⚪ dup. | heap.rs:343 ; transitions.rs:73,124 | `st.size_of() + runtime_alloc_size_unknown` ×3 | Extraire `cg.struct_size_or_err`. |

**Priorité d'action :**
1. **S2-001** — seul bug net et reproductible (n'importe quel `arena Foo()` sous pression mémoire segfault au lieu de lever). Fix minimal, faible surface : un `matches!(kind, Shared | Arena)`.
2. **S2-002** — vérifier d'abord la *reachability* (un type d'alignement > 16 peut-il être promu arène/alloué heap ?). Si oui, c'est un S1 latent (corruption silencieuse). Si non, dette documentée.
3. **S3-001 / S3-002** — corrections de cohérence (commentaires faux sur des chemins fatals, doc-sync CONV-035) + uniformisation OOM des tiers.

**Garanties mémoire — état observé sur le périmètre :**
- ✅ entry-block alloca (stack.rs:38-67) — invariant tenu, pas de croissance pile/itération.
- ✅ refcount last-drop : fence `Acquire` avant `dealloc` (refcount.rs:108-114) ; inc/dec saturate-or-abort (refcount.rs:194-196, 236-238).
- ✅ `axle_shared_alloc` : `checked_add(HEADER_SIZE, size)` via `layout_for` (refcount.rs:128-132) ; `size==0` → null (refcount.rs:125-126) ; `axle_shared_free` récupère la taille du header (refcount.rs:110).
- ✅ `try_unwrap` : `axle_refcount_decrement` ne libère **pas** sur `prev==1` (retourne 1, refcount.rs:239-244) — donc le `axle_shared_free` suivant (transitions.rs:169-171) **n'est pas** un double-free. Contrat honoré.
- ✅ OOM arène/shared/big-alloc côté **runtime** : `IllegalStateException` + null (arena.rs:131-135, 286-292 ; refcount.rs:135-144).
- ❌ OOM arène côté **codegen** : poll manquant (S2-001).
- ❌ OOM heap : non catchable, null deref (S3-001) — par design libc, mais commentaire trompeur.
- ⚠️ alignement > 16 : non honoré sur arène/heap/shared (S2-002, à confirmer reachability).

**Note adjacente (hors périmètre, à confirmer) :** `ArenaChunk::new()` appelle `marshal::raise(...)` **depuis l'intérieur** du closure `with_state` (arena.rs:354-356 → arena.rs:131). Si `marshal::raise` allouait via l'arène (construction d'un payload d'exception), il y aurait ré-entrance `with_state` → `&mut ArenaState` aliasé (debug : panic du `ArenaBorrowGuard` arena.rs:248-254 ; release : UB). Ici le message est un `&'static str`, donc probablement sûr, mais la frontière mérite vérification côté `axle_runtime::marshal`.
