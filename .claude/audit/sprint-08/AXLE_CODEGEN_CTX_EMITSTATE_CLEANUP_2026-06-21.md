# Audit — `axle_codegen` ctx / EmitState / cleanup backbone

**Thématique** : sûreté mémoire des piles LIFO de cleanup (`cleanup_stack`,
`finally_stack`, `loop_stack`, `defer_stack`, `owned_ffi_strings`,
`lifetime_slots`) portées par `EmitState`, garde des `pop`/`split_off`,
absence de mirror de fait HIR (CONV-004), couverture de tests du squelette
de drainage.

**Périmètre exact** :
`crates/axle_codegen/src/hir_codegen/ctx/` + `ctx/attr/` + `ctx/cleanup/`
(18 fichiers, 2683 lignes), avec relecture croisée des sites
pousseurs/popeurs hors périmètre (`runtime/synchronized.rs`,
`exceptions/{throw,unwind,dispatch,try_catch,post_call_check}.rs`,
`stmt/{break_continue,var_decl}.rs`, `loops/{mod,range}.rs`,
`functions/emit_body.rs`, `exit.rs`).

**Sévérité dominante** : S3 (dette / convention / couverture). Aucune
faille de sûreté mémoire S1 confirmée dans ces fichiers ; les invariants
de double-unlock / double-free sont correctement gardés. Deux S2 (un
risque latent de drift sur le nullage des slots, une représentation
d'état perfectible) et plusieurs S3/S4.

**Risque de régression** des corrections proposées : très faible. Tout est
iso-sémantique (ajout de tests, durcissement d'assert, renommage, doc).

> **Re-vérification 2026-07-04 (HEAD).** Les 9 findings sont clos (F2 l'était déjà
> au 2026-07-03). Statut détaillé daté sous chaque finding ; texte d'origine
> conservé.

---

## Ce qui est SAIN (calibrage — ne pas « corriger »)

Avant les findings, l'essentiel de la machinerie est correct et il serait
destructeur de la « simplifier » :

- **Double-unlock du mutex `synchronized` : correctement évité.**
  `runtime/synchronized.rs:40-51` pousse un frame
  `vec![Cleanup::MutexUnlock(lock_ptr)]`, lower le corps, **pop
  inconditionnel** (`pop().unwrap_or_default()` ligne 41) AVANT de
  propager l'erreur du corps, puis n'émet l'unlock de fall-through que si
  `!current_block_is_terminated()`. Sur un `return`/`throw` interne, c'est
  `emit_pending_cleanups` (via `exit.rs:88` / `unwind_chain::run`) qui a
  déjà émis l'unlock en parcourant la pile ; le frame poppé est jeté.
  Aucune émission double. Le `pop` est gardé.

- **Routage par profondeur (`*_above_depth`) : cohérent.** Le quadruplet
  `cleanup_depth` / `defer_depth` / `ffi_string_depth` / `finally_depth`
  snapshoté dans `LoopContext` (`emit_state.rs:43-58`) et `TryScope`
  (`emit_state.rs:120-128`) borne précisément les ressources émises sur un
  chemin d'unwind aux seules registrées *à l'intérieur* du scope quitté,
  évitant le double-unlock des scopes englobants. `current_cleanup_depth`
  somme les longueurs de frame (`cleanup_chain.rs:28-35`), et
  `emit_cleanups_above_depth` re-lit chaque `Cleanup` par index
  (`Copy`, pas de clone de la pile) — propre.

- **Re-entrance d'un `finally` qui sort abruptement : gardée.**
  `emit_finallies_above_depth` (`cleanup_chain.rs:235-255`) détache les
  frames (`split_off`) le temps de l'émission puis les ré-attache
  (`extend`), ce qui empêche `try { return } finally { return }` de
  réentrer le même frame (récursion non bornée). Le garde
  `current_block_is_terminated()` à chaque tour donne la sémantique
  « un finally qui termine supersède le transfert en vol ».

- **CONV-004 respecté.** `BindingState::local_index` (`emit_state.rs:238`)
  ne stocke QUE l'offset positionnel dans `f.locals`, jamais un champ
  stampé ; `current_local` (`local_index.rs:35-46`) rend un emprunt direct
  sur `hir.functions[..].locals`. `current_fn_uses_arena` /
  `current_fn_is_program_entry` (`emit_state.rs:241-246`) sont des copies
  de valeur scalaire à durée de vie « fonction », pas des maps mirror par
  id — hors du champ de la règle (qui interdit les *maps* dupliquant un
  `HirLocal`/`HirParameter`). Le watchdog
  `check_no_state_mirror_in_emit_state.sh` passe.

- **RAII `EmitFnCtx` panic-safe.** `drop` (`emit_fn_ctx.rs:50-67`) ne fait
  qu'un `EmitState::default()` (pas d'assert), les asserts de fuite vivent
  dans `assert_per_function_state_clean` appelée seulement hors-unwind
  (`new` pré-check + queue succès d'`emit_body`). Le commentaire
  panic-in-panic est juste et load-bearing.

- **Caches de bloc : invalidation centralisée.** `BlockCacheRegistry`
  (`block_caches.rs`) + le test `rotate_clears_all_per_block_caches`
  pinnent l'énumération exhaustive ; `heap_ptr_cache_fn` (dominator-stable)
  est délibérément préservé.

---

## Findings

### Finding 1 — Asymétrie de nullage entre le chemin `*_above_depth` et le chemin de sortie : drift latent si un `Cleanup`/free devient ré-entrant

> **RÉSOLU (constaté 2026-07-04).** La factorisation demandée est en place — et va
> plus loin que la proposition : le helper unique `free_owned_ffi_slot`
> (`ctx/cleanup_chain.rs:82-101`) fait `load + expect_pointer + STRING_FREE +
> null-store` et est appelé par les DEUX chemins (`emit_owned_ffi_string_frees`
> `:110-114` délègue à `_above_depth(0)` ; `_above_depth` `:208-221`). L'asymétrie
> a été éliminée plutôt que paramétrée (`NullSlot` inutile : les deux chemins
> nullent), donc le double-free ne repose plus sur l'idempotence-null du runtime.
> Verrouillé par le test de régression
> `test_emit_owned_ffi_string_frees_exit_path_nulls_slot_after_free`
> (`cleanup_chain.rs:328-346`, compte les `store ptr null`) +
> `test_emit_owned_ffi_string_frees_empty_emits_nothing` (`:353`).

**Le fait.**
`emit_owned_ffi_string_frees_above_depth` (break/continue, intra-boucle)
**annule** chaque slot après libération :

```rust
// ctx/cleanup_chain.rs:199-207
self.mcg
    .builder
    .build_store(alloca, opaque_ptr_ty.const_null())?;
```

tandis que le chemin de sortie de fonction `emit_owned_ffi_string_frees`
(`cleanup_chain.rs:77-103`) ne nulle **pas** — il s'appuie sur
« le runtime tolère null » et sur le fait que les slots intra-boucle ont
déjà été nullés.

La correction au double-free repose donc sur **deux invariants implicites
non vérifiés** : (a) tout slot libéré par le chemin intra-boucle a bien été
nullé ; (b) `STRING_FREE` est idempotent sur null. Le second est documenté
mais jamais asserté côté codegen, et le premier dépend de l'ordre exact des
deux helpers.

**Pourquoi c'est un risque.**
Tant que le seul `Cleanup` est `MutexUnlock` et le seul free de slot est
`STRING_FREE(null)`-safe, l'asymétrie est correcte. Mais le commentaire de
`Cleanup` (`emit_state.rs:69-72`) annonce explicitement des variantes
futures (« refcount drops or arena pin/unpin ») et celui de
`cleanup/dispatch.rs:5-8` annonce `DeferredFree` / `ArenaUnpin`. Un
`refcount drop` ou un `free` réel **n'est pas idempotent** : si une future
variante de free de slot oublie le nullage du chemin de sortie (qui ne
nulle pas aujourd'hui), un `break` intra-boucle suivi de la sortie de
fonction libérera deux fois le même buffer → double-free. L'invariant
« le chemin de sortie ne nulle pas car c'est forcément déjà nullé ou
null-safe » n'est garanti par aucun assert ni type.

**Correction/durcissement proposé (iso-sémantique).**
Factoriser la libération d'un slot owned-string dans un seul helper privé
`free_owned_ffi_slot(&mut self, alloca, null_after: NullSlot)` (newtype
deux-états plutôt qu'un `bool`, CONV-015) appelé par les deux chemins, de
sorte que le contrat de nullage soit lisible au même endroit. Aucun
changement d'IR : `null_after = NullSlot::No` pour le chemin de sortie,
`NullSlot::Yes` pour le chemin intra-boucle. Cela centralise le
`build_load + expect_pointer + RuntimeCall(STRING_FREE)` aujourd'hui
dupliqué mot pour mot entre `cleanup_chain.rs:84-101` et
`cleanup_chain.rs:183-207`, et documente l'asymétrie comme une décision
unique au lieu d'un invariant tacite réparti sur deux fonctions.

**Sévérité** : S2 (drift latent / duplication à fort potentiel de
miscompile mémoire sur extension future).

---

### Finding 2 — `owned_ffi_strings` n'est jamais tronqué en sortie de boucle : libération unique au lieu de par-itération (fuite latente par-itération) — **RÉSOLU (2026-07-03)**

> **Résolution.** Les frees de fin d'itération sont émis avant la back-edge sur
> les deux formes de boucle : `hir_codegen/loops/mod.rs:176` et
> `hir_codegen/loops/range.rs:321`
> (`emit_owned_ffi_string_frees_above_depth(ffi_string_depth)`), avec le plancher
> `ffi_string_depth` snapshoté sur `LoopContext` (`ctx/emit_state.rs:53`). Le slot
> libéré est nullé, donc le sweep de sortie de fonction ne re-libère jamais. La
> décision de propriété reste côté sema : la garde
> `crates/axle_sema/src/hir_analyses/ffi_string_ownership.rs` retire le flag
> owned d'une string tendue à une méthode retenante, si bien que seules les
> strings non-échappantes sont enregistrées pour le free par-itération. Le texte
> d'origine est conservé ci-dessous pour l'historique.

**Le fait.**
`owned_ffi_strings` est strictement croissant dans une fonction. Les push
(`stmt/var_decl.rs:95`) ne sont jamais accompagnés d'un `truncate` à la fin
de la boucle. Le chemin normal de fin d'itération (fall-through, ni `break`
ni `continue`) ne libère rien : seuls break/continue
(`break_continue.rs:37,64`) et la sortie de fonction (`exit.rs:89`)
libèrent.

Conséquence sémantique : pour `for (..) { let s = native_returns_string(); }`
sans break, le buffer alloué à chaque itération **n'est libéré qu'une fois**,
à la sortie de fonction, contre la **dernière** valeur stockée dans
l'alloca — les N−1 buffers des itérations précédentes fuient.

**Pourquoi c'est un risque.**
C'est une fuite mémoire par-itération réelle, mais elle relève du **modèle
de propriété 4-tiers** (sema décide où vit un owned-string et quand il est
libéré), pas du squelette de cleanup ctx. Le champ est documenté
« function-scoped, not block-scoped » (`emit_state.rs:277-283`). Le corriger
côté codegen violerait « sema décide, codegen transcrit » et le mandat
iso-sémantique. Je le consigne comme **observation latente** à router vers
`@architect` / `.claude/roadmap/remaining.md`, pas comme correction à
appliquer dans ce périmètre.

**Correction/durcissement proposé (iso-sémantique).**
Aucune dans ce périmètre. Action recommandée : ouvrir une entrée roadmap
« owned-ffi-string per-iteration free » pour que sema stampe un point de
libération de fin d'itération (mark intra-boucle, comme `arena_mark`), et
que codegen lise le champ. Aucune modification de comportement ici.

**Sévérité** : S2 (bug mémoire latent réel, mais hors périmètre de
correction — décision sema requise).

---

### Finding 3 — `lifetime_slots` et `owned_ffi_strings` exemptés d'`assert_clean` sans test prouvant la non-fuite cross-fonction

> **RÉSOLU (constaté 2026-07-04).** Le test demandé existe, au nom près proposé :
> `test_reset_clears_function_scoped_stacks`
> (`ctx/program_codegen.rs:682`), dont la doc (`:677-681`) cite explicitement les
> deux exemptions d'`assert_clean` (`owned_ffi_strings`, `lifetime_slots`) et
> vérifie qu'elles sont vidées par le swap `reset_per_function_state`.

**Le fait.**
`ScopeStacks::assert_clean` (`emit_state.rs:299-337`) asserte 5 piles vides
mais exempte explicitement `owned_ffi_strings` ET `lifetime_slots` (commentaires
`emit_state.rs:325-336`). Le filet de sécurité réel est le swap
`EmitState::default()` du `Drop` / `reset_per_function_state`. Or il
n'existe **aucun test unitaire** vérifiant que ce reset vide effectivement
ces deux vecs (ni d'ailleurs aucun test sur `assert_clean` lui-même).

`exit.rs:97` draine `lifetime_slots` via `mem::take` sur le chemin propre,
mais un corps qui termine par `throw` (chemin `unwind_chain::run`,
`cleanup/unwind_chain.rs:32-38`) **ne draine pas** `lifetime_slots` — c'est
documenté comme intentionnel (`emit_state.rs:330-336`), donc le seul rempart
contre la fuite cross-fonction reste le reset.

**Pourquoi c'est un risque.**
La sûreté cross-fonction de ces deux vecs repose entièrement sur un seul
`EmitState::default()` non testé. Une régression future qui transformerait
le reset en reset partiel (p.ex. pour préserver un cache) réintroduirait
silencieusement une fuite d'état entre fonction N et N+1 — exactement le
type de bug que `assert_clean` est censé attraper, mais que ces deux champs
ne couvrent pas. Aucun garde-fou mécanique.

**Correction/durcissement proposé (iso-sémantique).**
Ajouter un test unitaire `reset_clears_function_scoped_stacks` qui peuple
`owned_ffi_strings` / `lifetime_slots` (via une `EmitState::default()` puis
push de valeurs factices comme `block_caches.rs` le fait par réservation)
et vérifie `is_empty()` après le swap reset. Strictement additif. Optionnel :
documenter dans `assert_clean` que ces deux exemptions sont couvertes par ce
test (pin de l'invariant côté test plutôt que côté commentaire).

**Sévérité** : S3 (lacune de couverture sur un invariant de sûreté).

---

### Finding 4 — Le squelette de drainage LIFO (`cleanup_chain.rs`) n'a aucun test unitaire

> **RÉSOLU (constaté 2026-07-04).** Les trois sous-cas ciblés sont couverts :
> - `DenseMap` : `emit_state.rs:434-481` — round-trip insert/get/remove, insert
>   retourne l'ancien occupant, remove hors borne, pin du sentinelle
>   `LOCAL_INDEX_NONE`.
> - `current_*_depth` : test des trois compteurs de profondeur sur piles
>   construites à la main (`ctx/program_codegen.rs:633-673`).
> - `cleanup_chain.rs` : module `#[cfg(test)]` propre (`:270-373`, sweeps
>   owned-FFI-string exit/empty).
> - `build_local_index` / `current_local` : couvert par
>   `stmt/tests.rs:123-150` (résolution d'un binding via l'index positionnel).

**Le fait.**
`cleanup_chain.rs` (256 lignes : `emit_pending_cleanups`,
`current_cleanup_depth`, `emit_cleanups_above_depth`,
`emit_owned_ffi_string_frees{,_above_depth}`, `flush_pending_defers{,_above_depth}`,
`current_finally_depth`, `emit_finallies_above_depth`) est l'épine dorsale
de toute la libération de ressources, et ne contient **aucun** `#[test]`.
Idem `emit_state.rs` (`DenseMap`, `assert_clean`), `local_index.rs`,
`resolve.rs`, `llvm_helpers.rs`. Seuls `attr/api.rs` et `block_caches.rs`
sont testés dans tout le périmètre.

**Pourquoi c'est un risque.**
Les helpers les plus arithmétiquement subtils (calcul de profondeur,
ordre top-to-bottom, `saturating_sub`, restauration du `defer_stack` sur
erreur) ne sont validés qu'indirectement par les samples e2e. Une
régression dans `current_cleanup_depth` (somme des longueurs) ou dans la
borne `to_emit` d'`emit_cleanups_above_depth` (`cleanup_chain.rs:48-66`)
passerait inaperçue jusqu'à un miscompile mémoire sur un programme branchu.
CONV-032/033 exige happy-path + cas d'erreur par unité.

Sous-cas testables sans contexte LLVM lourd :
- `DenseMap` (`emit_state.rs:159-194`) : insert/get/remove, croissance avec
  padding `None`, `remove` d'un id hors borne, `insert` retournant l'ancien.
  Purement logique, zéro dépendance inkwell — un test trivial manque.
- `current_cleanup_depth` / `current_defer_depth` / `current_finally_depth`
  sur des piles construites à la main.
- `build_local_index` (`local_index.rs:55-69`) : gaps d'id → `LOCAL_INDEX_NONE`,
  `current_local` hors `emit_body` → `None`. Logique pure sur `HirFunction`.

**Correction/durcissement proposé (iso-sémantique).**
Ajouter un module `#[cfg(test)]` au moins pour `DenseMap` et pour les trois
`current_*_depth` (constructibles sans `Context` LLVM puisqu'ils n'opèrent
que sur des `Vec`). Pour `local_index`, un test sur un `HirFunction`
factice. Strictement additif, aucun impact sur l'IR.

**Sévérité** : S3 (lacune de tests sur le code le plus sensible du
périmètre).

---

### Finding 5 — `DenseMap::insert` : `idx + 1` peut déborder `usize` sur cible 32-bit avec un id sentinelle

> **RÉSOLU (constaté 2026-07-04).** Exactement le fix proposé :
> `self.entries.resize(idx.saturating_add(1), None)` avec commentaire justificatif
> (`ctx/emit_state.rs:184-191`), plus le test
> `test_local_index_none_is_unreachable_position` (`:473-480`) qui référence la
> garde.

**Le fait.**

```rust
// ctx/emit_state.rs:181-187
pub(crate) fn insert(&mut self, id: u32, value: T) -> Option<T> {
    let idx = id as usize;
    if idx >= self.entries.len() {
        self.entries.resize(idx + 1, None);
    }
    self.entries[idx].replace(value)
}
```

Si `id == u32::MAX` (== `LOCAL_INDEX_NONE`) sur un host 32-bit, `idx + 1`
déborde `usize` (panique en debug, wrap en release → `resize(0, …)` puis
index OOB panique à `self.entries[idx]`).

**Pourquoi c'est un risque.**
En pratique inatteignable : les `LocalId`/`ParamId` réels sont bornés très
en-dessous par `MAX_FUNCTION_PARAMS` et les limites de taille (cf. la doc
de `LOCAL_INDEX_NONE`, `emit_state.rs:25-30`), et `DenseMap` indexe
`locals`/`params` (jamais le sentinelle). C'est un bug latent purement
défensif, pas un chemin atteignable. Mais le compilateur se veut
« production-grade defensive » et l'arithmétique non gardée sur un id
externe est précisément ce que l'audit traque.

**Correction/durcissement proposé (iso-sémantique).**
`self.entries.resize(idx.saturating_add(1), None);` — iso-sémantique sur
toute entrée légale (où `idx + 1` ne déborde jamais), supprime le seul
chemin de panique arithmétique non documenté. Coût nul.

**Sévérité** : S4 (défensif ; inatteignable en pratique).

---

### Finding 6 — `CastCacheKey::ZEXT` / `cast_cache` : surface morte non câblée (généralité spéculative)

> **RÉSOLU (constaté 2026-07-04).** Par la branche « câbler le site zext » : le
> widening d'index GEP produit désormais `CastCacheKey::ZEXT` quand l'index est
> prouvé non-négatif (`mem/index/gep.rs:77`). Le `#[allow(dead_code)] // reserved`
> a disparu de `cache_keys.rs` (`:20-26`, doc intemporelle citant le site réel).

**Le fait.**
`CastCacheKey::ZEXT` porte `#[allow(dead_code)] // reserved for zext site
cache wiring` (`cache_keys.rs:21-22`). Le seul producteur de `CastCacheKey`
est le widening d'index GEP (`SEXT`). La constante `ZEXT` et donc une partie
du `cast_cache` sont une surface réservée non utilisée.

**Pourquoi c'est un risque.**
CONV-031 bannit les marqueurs « reserved for … future » et la dette de
généralité spéculative (cf. sprint-06 `AXLE_DEAD_CODE_SPECULATIVE_GENERALITY`).
Une constante `#[allow(dead_code)]` « réservée » est précisément le motif
visé : soit le site `zext` la câble, soit elle disparaît.

**Correction/durcissement proposé (iso-sémantique).**
Soit retirer `ZEXT` et le `#[allow(dead_code)]` jusqu'à ce qu'un vrai site
`zext` l'utilise (le `op_tag: u8` reste extensible), soit, si le câblage
`zext` est imminent, le router dans le même commit. Recommandation :
retrait (le cache reste fonctionnel pour `sext`, le seul cas réel). Aucun
changement d'IR (la valeur 1 n'est jamais produite).

**Sévérité** : S3 (dette / convention CONV-031).

---

### Finding 7 — `attr/api.rs` : trois entrées publiques mortes maintenues par un `#![allow(dead_code)]` de fichier

> **RÉSOLU (constaté 2026-07-04).** Le `#![allow(dead_code)]` de fichier a été
> remplacé par des `#[allow(dead_code)]` ciblés item par item
> (`attr/api.rs:149,188,207`), le `//!` documente le choix (`:4-8` : « each
> carries its *own* allow … so any other item that falls out of use still
> surfaces ») et `add_fn_string` a été retiré de la liste des inutilisées.

**Le fait.**
`attr/api.rs:4-8` documente que `add_call_enum`, `add_param_dereferenceable`,
`add_fn_string` « stay deliberately unused — forward-compat surface ».
Le `#![allow(dead_code)]` est à portée fichier.

**Pourquoi c'est un risque.**
Même grief CONV-031 que le finding 6 : surface forward-compat non utilisée.
Le `#![allow(dead_code)]` de fichier masque aussi toute future mort réelle
dans `api.rs` (le commentaire prétend le contraire — « local to this module
so unrelated dead code elsewhere still surfaces » — mais il couvre tout le
fichier `api.rs`, pas seulement les trois fns). `add_fn_string` est en fait
testé (`add_fn_string_round_trips`, ligne 244) donc pas réellement mort
côté usage — la liste du commentaire est partiellement périmée.

**Correction/durcissement proposé (iso-sémantique).**
Remplacer le `#![allow(dead_code)]` de fichier par des `#[allow(dead_code)]`
ciblés sur les deux fns réellement inutilisées (`add_call_enum`,
`add_param_dereferenceable`), et retirer `add_fn_string` de la liste du
commentaire (il a un appelant : son test). Ré-évaluer si les deux mortes
doivent rester. Aucun impact runtime.

**Sévérité** : S4 (convention / commentaire périmé).

---

### Finding 8 — `Cleanup` à variante unique : un `enum` là où l'extensibilité annoncée n'existe pas encore (modèle de données)

> **RÉSOLU (constaté 2026-07-04).** Exactement la correction proposée : l'enum et
> le dispatcher exhaustif sont conservés ; les deux commentaires prédictifs ont été
> réécrits en intemporel — `emit_state.rs:68-79` décrit ce que `Cleanup` *est*
> (« a release operation that must run on every exit path », exhaustivité
> CONV-003) sans annoncer de variantes futures ; idem `cleanup/dispatch.rs:1-8`.

**Le fait.**
`Cleanup` (`emit_state.rs:73-76`) est un enum à une seule variante
`MutexUnlock(PointerValue)`. Tout le câblage (`dispatch.rs` match à un bras,
`cleanup_stack: Vec<Vec<Cleanup>>`) est dimensionné pour la multi-variante,
justifié par des variantes futures annoncées en commentaire.

**Pourquoi c'est un risque.**
Tension entre deux exigences : CONV-003 veut un dispatcher exhaustif sans
bras `_` (ici respecté : le match `dispatch.rs:27-34` est exhaustif et
casse à l'ajout d'une variante — c'est **bon**), mais CONV-031 / la dette de
généralité spéculative pointent vers « pas de structure dimensionnée pour
un futur hypothétique ». Le `Vec<Vec<Cleanup>>` (pile de frames de pile de
cleanups) est notablement complexe pour une unique action mutex. Ce n'est
pas un bug — le dispatcher exhaustif est précisément la bonne assurance
contre l'ajout silencieux d'une variante — mais le commentaire prédictif
(« future variants might cover refcount drops or arena pin/unpin »)
contrevient à CONV-031 (narration prédictive).

**Correction/durcissement proposé (iso-sémantique).**
Conserver l'enum et le dispatcher exhaustif (c'est la bonne forme, défendue
par CONV-003). Réécrire seulement le commentaire d'`emit_state.rs:69-72` et
de `cleanup/dispatch.rs:5-8` en intemporel : décrire ce que `Cleanup`
*est* (« une action de libération émise avant tout terminateur de sortie ;
aujourd'hui l'unlock mutex ») sans promettre de variantes. Le dispatcher
exhaustif rend l'extension future sûre sans qu'on ait à l'annoncer.

**Sévérité** : S4 (commentaire prédictif CONV-031 ; structure laissée
telle quelle).

---

### Finding 9 — `program_codegen.rs` à 430 lignes : sous le plafond mais le driver `compile` mélange orchestration et politique de skip

> **RÉSOLU (constaté 2026-07-04).** Le prédicat nommé existe :
> `fn should_skip_body_emission(f) -> bool` (`ctx/program_codegen.rs:430-431`,
> `f.is_native || f.is_template_body`), consommé par pass 3 (`:399`). Le fichier
> reste sous le cap CONV-017 (`check_file_lengths.sh` vert sur HEAD ; les ~720
> lignes brutes incluent le module de tests inline, exclu du décompte).

**Le fait.**
`program_codegen.rs` = 430 lignes (sous le cap de 450, CONV-017 OK). La
méthode `compile` (`program_codegen.rs:340-407`) porte l'orchestration
trois-passes *et* la politique de skip de pass 3 (`is_native`,
`is_generic_template_method`) plus la fonction libre
`is_generic_template_method` (`415-430`).

**Pourquoi c'est un risque.**
Pas un bug ; signal de cohésion. `compile` est le seul driver et il est
proche du plafond ; toute évolution (une 4e raison de skip) le pousse
au-dessus. La politique de skip est une responsabilité distincte de
l'orchestration des passes.

**Correction/durcissement proposé (iso-sémantique).**
Si une marge est souhaitée avant CONV-017, extraire le filtre de pass 3
(`is_native || is_generic_template_method`) dans un petit prédicat nommé
`fn should_skip_body_emission(hir, f) -> bool` à côté de
`is_generic_template_method`. Pur refactor lisibilité, zéro impact IR.
Non urgent tant que la marge tient.

**Sévérité** : S4 (info / hygiène de taille préventive).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 1 | Asymétrie nullage slot (chemin above_depth nulle, sortie non) → drift double-free sur future variante de free | `ctx/cleanup_chain.rs:84-101,183-207` | **S2** | Factoriser `free_owned_ffi_slot(.., NullSlot)` partagé par les 2 chemins |
| 2 | `owned_ffi_strings` jamais tronqué en sortie de boucle → fuite par-itération — **RÉSOLU 2026-07-03** (frees fin d'itération `loops/mod.rs:176` + `loops/range.rs:321`, plancher `ffi_string_depth` `emit_state.rs:53`, garde sema `ffi_string_ownership.rs`) | `hir_codegen/loops/{mod,range}.rs` ; `ctx/emit_state.rs:53` | **S2** | — |
| 3 | `lifetime_slots`/`owned_ffi_strings` exemptés d'`assert_clean`, reset non testé | `ctx/emit_state.rs:299-337` ; `exit.rs:97` | S3 | Test `reset_clears_function_scoped_stacks` |
| 4 | Squelette LIFO `cleanup_chain` + `DenseMap` + `local_index` sans tests | `ctx/cleanup_chain.rs` (tout), `ctx/emit_state.rs:159-194`, `ctx/local_index.rs` | S3 | Tests unitaires `DenseMap` + `current_*_depth` + `build_local_index` |
| 5 | `DenseMap::insert` : `idx + 1` débordement usize 32-bit | `ctx/emit_state.rs:184` | S4 | `idx.saturating_add(1)` |
| 6 | `CastCacheKey::ZEXT` réservé non câblé (généralité spéculative) | `ctx/cache_keys.rs:21-22` | S3 | Retirer `ZEXT` + `#[allow]` jusqu'au vrai site |
| 7 | `attr/api.rs` `#![allow(dead_code)]` fichier + liste de commentaire périmée | `ctx/attr/api.rs:4-8` | S4 | `#[allow]` ciblés ; retirer `add_fn_string` de la liste |
| 8 | Commentaire prédictif sur `Cleanup`/dispatch (CONV-031) | `ctx/emit_state.rs:69-72` ; `ctx/cleanup/dispatch.rs:5-8` | S4 | Réécrire en intemporel ; garder enum + dispatcher exhaustif |
| 9 | `program_codegen::compile` mélange orchestration + politique de skip, fichier à 430/450 | `ctx/program_codegen.rs:340-430` | S4 | Extraire `should_skip_body_emission` (préventif) |

## Statut au 2026-07-04

| # | Verdict | Preuve |
|---|---------|--------|
| 1 | **RÉSOLU** | `free_owned_ffi_slot` unique (`cleanup_chain.rs:82-101`), les 2 chemins nullent ; test `:328` |
| 2 | **RÉSOLU** (2026-07-03) | `loops/{mod,range}.rs` frees fin d'itération + `ffi_string_depth` |
| 3 | **RÉSOLU** | `test_reset_clears_function_scoped_stacks` (`program_codegen.rs:682`) |
| 4 | **RÉSOLU** | tests `DenseMap` (`emit_state.rs:434-481`), depths (`program_codegen.rs:633-673`), sweeps (`cleanup_chain.rs:270-373`), index (`stmt/tests.rs:123-150`) |
| 5 | **RÉSOLU** | `saturating_add` (`emit_state.rs:191`) |
| 6 | **RÉSOLU** | `CastCacheKey::ZEXT` câblé (`mem/index/gep.rs:77`), `#[allow]` retiré |
| 7 | **RÉSOLU** | `#[allow]` ciblés (`attr/api.rs:149,188,207`), liste de doc corrigée |
| 8 | **RÉSOLU** | commentaires intemporels (`emit_state.rs:68-79`, `cleanup/dispatch.rs:1-8`) |
| 9 | **RÉSOLU** | `should_skip_body_emission` (`program_codegen.rs:399,430-431`) |

**Bilan sûreté mémoire** : aucune S1. Les invariants de double-unlock
(synchronized), de routage par profondeur (try/loop), de re-entrance des
`finally`, et de panic-safety du RAII `EmitFnCtx` sont corrects et gardés.
Les deux risques mémoire réels (findings 1 et 2) sont **latents** : le #1
est un drift qui ne mord qu'à l'ajout d'un free non-null-safe (à durcir par
factorisation), le #2 est une décision de modèle de propriété qui appartient
à sema (hors périmètre de correction iso-sémantique). Le reste est dette /
couverture / convention.
