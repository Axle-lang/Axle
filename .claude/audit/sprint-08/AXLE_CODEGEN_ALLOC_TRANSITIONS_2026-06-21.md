# Audit — `axle_codegen::hir_codegen::alloc` (transitions & tiers mémoire)

**Thématique** : lowering des allocations 4 tiers (heap / stack / arena / shared),
transitions `own ↔ Shared<T>` (`emit_share_owned` / `emit_try_unwrap`),
diamant refcount (`refcount_inc` / `refcount_dec`), drops d'objets et de
tableaux, gardes payload de classe, taille `count*size`, `memcpy` du payload.

**Périmètre lu intégralement** :
`crates/axle_codegen/src/hir_codegen/alloc/{transitions,heap,refcount,free,array_free,stack,arena_inline,mod}.rs`,
plus le contrat runtime miroir `crates/axle_runtime/src/refcount.rs`, la résolution
de type `axle_hir/src/ty/peel.rs`, le builder `runtime/call_builder.rs`, le
dispatcher `expr/dispatcher.rs`, le RTTI `rtti_tag.rs` / `decl_types.rs`, la
dispatch sema `hir_builder/expr/dispatch/calls/shared_call.rs`, et les samples
e2e `tests/samples/{compile_pass,compile_fail}/memory|ownership/*`.

**Sévérité dominante** : S2 (un bug latent OOM réel, et une troncature
d'upcast latente). **Risque de régression d'une correction** : FAIBLE — les
corrections proposées sont soit purement documentaires (S3/S4), soit l'ajout
d'une garde sur un chemin d'erreur aujourd'hui non couvert (OOM), sans changer
le chemin nominal observable. Les samples `shared_wrap_try_unwrap.axle` (exit 42)
et `try_unwrap_loop_no_double_free.axle` (exit 0, 50 itérations) restent verts.

---

## Ce qui est SAIN (calibrage anti-correction-destructrice)

Pour éviter toute « correction » qui casserait un invariant déjà correct, voici
ce qui a été vérifié et qui est **juste** — à ne pas toucher :

- **Pas de double-free dans `emit_try_unwrap`.** Le `axle_refcount_decrement`
  EST le drop de la référence de ce handle (transitions.rs:104-111). Sur la
  branche unique (`rc == 1`), le payload est `memcpy`é dans un buffer `own` frais
  puis `axle_shared_free` libère l'en-tête refcount — le destructeur de la classe
  n'est **volontairement pas** appelé ici car les ressources *se déplacent* dans
  la copie `own` (qui se fera `dtor`+`free` à la sortie de scope, cf. sample
  `try_unwrap_loop_no_double_free.axle:6-7`). Appeler le dtor ici DOUBLE-libérerait
  les sous-ressources. Le comportement actuel est correct ; ne pas « ajouter le
  dtor manquant » par analogie naïve avec `refcount_dec`.
- **Branche contendue (`rc != 1`) sans restore-increment** (transitions.rs:146-150) :
  la référence est génuinement relâchée par le `decrement`, les détenteurs
  survivants libèrent l'objet à leur propre sortie de scope. Pas de fuite, pas de
  ré-incrément à rajouter. Vérifié contre le modèle Arc-like de `refcount.rs:25-45`.
- **Race weak/strong impossible.** Le `decrement` met atomiquement strong à 0 ;
  `axle_weak_upgrade` (refcount.rs:319-340) ne CAS-bumpe que tant que `strong != 0`.
  Aucun upgrade ne peut ressusciter le payload après le `decrement → 1`. Le
  `memcpy` du payload est donc sûr (pas d'aliasing concurrent vivant).
- **Tailles `memcpy` cohérentes.** `emit_share_owned`/`emit_try_unwrap` et
  `emit_struct_malloc` lisent tous `st.size_of()` (transitions.rs:57-59, 96-98 ;
  alloc.rs:326-328) — même source de vérité, valeur `IntValue` symbolique (pas un
  littéral `count*size`), donc **aucun overflow de taille** sur ce chemin (objet
  unique, `count = 1`). Le tier shared n'a pas de chemin `malloc<T>(n)` dynamique.
- **`size == 0` impossible pour une classe.** Toute classe porte au minimum le
  slot RTTI `__type_id : i32` (rtti_tag.rs:1, decl_types.rs:74-77), donc
  `size >= 4` ; `axle_shared_alloc(0)` (qui renverrait null) n'est jamais atteint
  par les transitions de classe.
- **`emit_dec_with_drop` (refcount.rs:67-124) et `emit_refcount_dec_slot`
  (array_free.rs:80-145)** : le dtor est appelé AVANT `axle_shared_free` sur la
  branche `rc == 1`, exactement le contrat runtime (refcount.rs:30-36). Le walk
  par-élément est borné par la longueur lue dans l'en-tête (array_free.rs:242-250),
  GEP gardé par `SLT iv, len` avec `// SAFETY` exact (array_free.rs:253-262).
- **Arena fast-path** (arena_inline.rs) : `in_bounds_gep` justifié par le test
  `ULE new_cur, end` (arena_inline.rs:299-305), `@llvm.assume(base != null)`
  documenté, phi correct. Sain.
- **`build_entry_alloca`** (stack.rs) : tout `alloca` est replacé dans le bloc
  d'entrée (mem2reg), avec `llvm.lifetime.start`/`.end` appariés. Sain.

---

## Findings

### Finding 1 — Doc de module FAUSSE sur l'emplacement du tag RTTI (« trailing » vs « leading »)

**Le fait.** L'en-tête de `transitions.rs` décrit le `memcpy` de `ShareOwned`
comme copiant *« the trailing RTTI tag »* :

```
9  //!   - `ShareOwned(inner)`: allocate a fresh refcounted slot, memcpy the
10 //!     payload (including the trailing RTTI tag, so the copy dispatches
11 //!     as the same concrete class) ...
```
(`crates/axle_codegen/src/hir_codegen/alloc/transitions.rs:9-11`)

et le commentaire interne le répète :

```
69 // The whole struct is copied, including the trailing `__type_id`
70 // slot.
```
(`transitions.rs:69-70`)

Or le tag d'une classe **normale** est **leading** (index 0), pas trailing. La
source de vérité est sans ambiguïté :

```
7  //!   ... The tag is the **leading** header field
```
(`crates/axle_codegen/src/hir_codegen/rtti_tag.rs:7`)

```
74 // Normal class: leading `__type_id` header at index 0.
...
77 // Throwable class: trailing tag, preserving `message@0`.
```
(`crates/axle_codegen/src/hir_codegen/decl_types.rs:74-77`)

Seules les classes *throwable* portent un tag trailing.

**Pourquoi c'est un risque.** Le `memcpy` copie le *struct entier*, donc le
comportement runtime est correct quel que soit l'emplacement du tag. Mais la
doc ment sur la disposition mémoire : un lecteur (humain ou agent) qui
chercherait à optimiser ce chemin (p.ex. ne copier que les champs utilisateur et
re-stamper le tag) déduirait du commentaire que le tag est *après* les champs et
écrirait un GEP faux pour une classe normale → corruption RTTI silencieuse. La
constitution interdit une doc qui ment (CONV-035/036) et exige une prose
intemporelle exacte.

**Correction proposée (iso-sémantique, doc seule).** Remplacer « trailing » par
une formulation exacte et neutre quant à l'emplacement, p.ex. : *« including the
`__type_id` RTTI slot (leading for a normal class, trailing for a throwable one —
see `rtti_tag`), so the copy dispatches as the same concrete class »*. Idem pour
le commentaire ligne 69-70 : *« The whole struct is copied, including the
`__type_id` slot, wherever `decl_types` placed it. »* Aucun changement de code.

**Sévérité : S3** (dette doc / piège pour une optimisation future ; pas de bug
runtime aujourd'hui).

---

### Finding 2 — Chemin OOM de `axle_shared_alloc` : `memcpy`/`memset` dans un pointeur null au lieu d'une exception attrapable

**Le fait.** `axle_shared_alloc` renvoie **null** en cas d'OOM, *après* avoir
levé une exception Axle attrapable :

```rust
139 crate::marshal::raise(
140     axle_common::lang::exception_name::ILLEGAL_STATE,
141     "shared_alloc: out of memory",
142 );
143 return std::ptr::null_mut();
```
(`crates/axle_runtime/src/refcount.rs:135-144`)

Côté codegen, `emit_share_owned` récupère le pointeur via `build_basic`
(qui n'échoue que sur un retour *void*, pas sur null) puis `memcpy` dedans
sans aucune garde ni polling d'exception :

```rust
65 let shared = RuntimeCall::new(cg, symbol::SHARED_ALLOC, RuntimeReturn::Basic(ptr_ret))
66     .arg_int(size)
67     .build_basic(labels::LL_SHARED_ALLOC)?
68     .into_pointer_value();
...
73 cg.mcg.builder.build_memcpy(shared, 1, src, 1, size)?;   // shared peut être null
```
(`crates/axle_codegen/src/hir_codegen/alloc/transitions.rs:65-73`)

Le même schéma existe sur le chemin nominal `new shared T()` :
`emit_shared_alloc` (heap.rs:162-178) ne null-check pas non plus, et `lower_alloc`
enchaîne ensuite `emit_memset_zero(ptr, st)` puis le ctor sur `ptr` potentiellement
null (heap.rs:118-128).

**Pourquoi c'est un bug (latent, chemin OOM uniquement).** Le runtime a
explicitement choisi de transformer l'OOM en exception *attrapable* (commentaire
refcount.rs:136-138 : « rather than aborting the process »). Mais codegen ne
*polle jamais* l'exception en attente après l'allocation et déréférence
immédiatement le null retourné → écriture en `0x0` (le `memcpy`/`memset`), soit un
SIGSEGV au lieu de l'exception attrapable que le runtime a voulu offrir. Le
contrat « OOM = exception attrapable » est donc rompu au point d'usage. À comparer
avec `invoke_ctor` qui, lui, émet bien un post-call unwind check pour un ctor
throwant (heap.rs:239-246) — la cohérence voudrait la même garde sur l'allocateur
qui peut lever.

**Correction proposée (iso-sémantique sur le chemin nominal, durcit l'OOM).**
Deux options, par ordre de préférence :

1. **Polling après l'allocateur throwant** : après chaque `axle_shared_alloc`
   (les deux sites : transitions.rs:65 et heap.rs:171), émettre le même
   `exceptions::emit_post_call_unwind_check` que pour un appelé throwant, puisque
   `axle_shared_alloc` *peut* avoir levé. Sur le chemin sans OOM aucun
   comportement observable ne change (pas d'exception en vol → check no-op) ; sur
   OOM, l'exception `IllegalState` se propage/s'attrape correctement au lieu de
   crasher. C'est la correction conforme au contrat runtime existant.
2. À défaut, **garde null explicite** `if shared == null { <propager
   l'exception en vol> }` factorisée dans un helper `alloc::guard_alloc_result`,
   réutilisée par les quatre tiers — mais l'option 1 est plus simple et réutilise
   la machinerie d'exception déjà en place.

Quoi qu'il en soit, centraliser le message runtime `"shared_alloc: out of memory"`
n'est pas du ressort de codegen (il vit côté runtime), donc rien à déplacer ici.

**Sévérité : S2** (bug logique sur un chemin d'erreur : promet une exception
attrapable, livre un crash null-deref ; non déclenché sur les entrées nominales,
d'où S2 et non S1).

---

### Finding 3 — `Shared::wrap` d'un `own` statiquement upcasté `memcpy` seulement `sizeof(type statique)` (troncature latente)

**Le fait.** La taille du `memcpy` et de l'allocation shared vient de
`result_ty.peel_class_id()` → `st.size_of()` (transitions.rs:53-59), où
`result_ty` est le `Shared<T>` dont le `T` est l'élément choisi par sema **à
partir du type statique de l'opérande** :

```rust
40 let elem_ty = match &inner.ty {
41     HirType::HeapOwned(inner_ty) => (**inner_ty).clone(),
42     other => other.clone(),
43 };
44 let result_ty = HirType::HeapShared(Box::new(elem_ty));
```
(`crates/axle_sema/src/hir_builder/expr/dispatch/calls/shared_call.rs:40-44`)

Si une valeur `own Derived` a été affectée à une variable `own Base` (upcast),
son type statique est `Base`. `Shared::wrap` allouera alors `sizeof(Base)` et
ne copiera que `sizeof(Base)` octets, **tronquant les champs propres à Derived**.

**Pourquoi c'est un risque (latent).** Le tag RTTI leading (index 0) reste
dans `sizeof(Base)`, donc la *dispatch* dynamique post-wrap pointerait toujours
sur `Derived` alors que les champs de `Derived` ont été perdus → un appel de
méthode `Derived` lirait des octets non initialisés du slot shared (le `memset 0`
n'est pas fait par `wrap`, c'est un `memcpy` brut). C'est une corruption de
payload silencieuse. C'est un *invariant du modèle valeur d'Axle* (un `own Base`
ne « contient » sémantiquement que `Base`), donc ce n'est pas spécifique aux
transitions ; mais `wrap` est l'un des rares endroits qui `memcpy`-clone un objet
de classe par sa taille statique, ce qui matérialise le piège.

**Correction proposée (iso-sémantique côté codegen ; garde côté sema).** Ne rien
changer au `memcpy` (il transcrit fidèlement le type stampé — contrat CONV-001).
La bonne place pour la garde est **sema** : le walker d'ownership de `wrap`
(shared_call.rs) devrait soit (a) rejeter par un diagnostic E0xxx un `wrap` dont
l'opérande a un type statique strictement plus base que son type dynamique
prouvable, soit (b) confirmer par une note que l'upcast-puis-wrap est interdit
en amont. À défaut d'un système de types qui prouve l'égalité statique/dynamique,
documenter explicitement dans l'en-tête de `transitions.rs` que `emit_share_owned`
suppose `sizeof(static) == sizeof(dynamic)` (invariant garanti par sema) — pour
qu'un futur lecteur sache que la copie est volontairement bornée au type statique.

**Sévérité : S2** (corruption potentielle de payload, mais bornée à un motif
d'upcast que le reste du modèle valeur partage déjà ; latent).

---

### Finding 4 — `class_id` non utilisé sur `RefcountInc` : état illégal représentable mineur

**Le fait.** `refcount_inc` reçoit `_class_id: Option<TypeId>` qu'il ignore
totalement ; le commentaire le justifie (« unused at the inc site … kept on the
variant for uniformity ») :

```rust
38 pub(in crate::hir_codegen) fn refcount_inc<'ctx, 'hir>(
39     cg: &mut ProgramCodegen<'ctx, 'hir>,
40     _class_id: Option<TypeId>,
41     inner: &HirExpr,
42 ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
```
(`crates/axle_codegen/src/hir_codegen/alloc/refcount.rs:38-42`)

**Pourquoi c'est (à peine) un risque.** Porter un `class_id` sur la variante
`RefcountInc` alors qu'il n'a de sens que sur `RefcountDec` (où il sélectionne le
dtor) rend représentable un état qui n'est jamais lu côté inc. Ce n'est pas un bug
— c'est une légère imprécision de modèle de données (CONV : rendre les états
illégaux non-représentables). La justification « uniformity » est faible : un dtor
ne peut jamais s'exécuter sur un increment.

**Correction proposée (iso-sémantique, optionnelle, touche le HIR — à peser).**
Soit garder tel quel (le coût est nul à l'exécution et la symétrie de variante a
une valeur de lisibilité), soit, si le HIR est retravaillé par ailleurs, retirer
le champ de `RefcountInc`. Comme cela touche `axle_hir` et sema, **ne pas le
faire dans une passe de consolidation pure codegen** — je le liste pour
traçabilité, pas comme action immédiate. Au minimum, le commentaire est correct
et intemporel ; rien à corriger côté prose.

**Sévérité : S4** (info / dette de modèle mineure).

---

### Finding 5 — Lacune de tests unitaires ciblés sur le diamant refcount

**Le fait.** Le module `alloc/` n'a aucun `#[cfg(test)] mod tests` (vérifié par
grep). La couverture vient exclusivement des samples e2e
(`shared_wrap_try_unwrap.axle`, `try_unwrap_loop_no_double_free.axle`,
`weak_upgrade_*.axle`, `use_after_shared_*.axle`). Le contrat **runtime** est lui
bien testé unitairement (refcount.rs:344-470, dont `test_weak_underflow_aborts_in_every_build`).

**Pourquoi c'est un risque.** Conforme à la pratique du dépôt (codegen testé par
les samples — CONV-034), donc ce n'est pas une violation. Mais la *propriété
structurelle* que `emit_try_unwrap` émet exactement trois blocs + un phi à deux
incomings (et non, par régression, un free sur la branche contendue) n'est
vérifiée que par l'exécution, pas par une assertion sur l'IR. Un sample qui
exit 0 ne distinguerait pas certaines régressions d'IR encore valides (p.ex. un
`free` ajouté par erreur sur la branche shared serait attrapé par le smoke
runtime, mais un dtor manquant sur un chemin rare ne le serait pas forcément).

**Correction proposée (iso-sémantique : ajout de tests, pas de code prod).**
Ajouter au moins un sample `compile_pass` couvrant explicitement le cas
**contendu** de `try_unwrap` (deux `Shared` vivants → `try_unwrap` renvoie `null`,
les survivants libèrent à leur scope, exit 0) — le sample actuel ne couvre que le
chemin *unique*. Et un sample `try_unwrap` sur une classe **avec destructeur**
prouvant que le dtor s'exécute exactement une fois (via un compteur global), pour
verrouiller le « le dtor se déplace dans l'owned, ne tourne pas côté shared ».

**Sévérité : S3** (dette de test ; le cœur est couvert, les branches rares non).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Action |
|---|---------|---------------|----------|--------|
| 2 | OOM `axle_shared_alloc` → `memcpy`/`memset` sur null au lieu d'exception attrapable | transitions.rs:65-73 ; heap.rs:162-178, 118-128 | **S2** | Émettre `emit_post_call_unwind_check` après l'allocateur throwant (chemin nominal inchangé) |
| 3 | `Shared::wrap` d'un `own` upcasté `memcpy` `sizeof(statique)` → troncature Derived | transitions.rs:53-73 ; shared_call.rs:40-44 | **S2** | Garde/diagnostic côté sema ; documenter l'invariant `sizeof(static)==sizeof(dyn)` dans transitions.rs |
| 1 | Doc « trailing RTTI tag » fausse (le tag d'une classe normale est leading) | transitions.rs:9-11, 69-70 | **S3** | Corriger la prose (leading/trailing selon throwable), no-op code |
| 5 | Pas de sample pour la branche contendue de `try_unwrap` ni pour un dtor sur try_unwrap | alloc/ (aucun mod tests) | **S3** | Ajouter 2 samples (contendu + dtor-une-fois) |
| 4 | `class_id` inutilisé représentable sur `RefcountInc` | refcount.rs:38-42 | **S4** | Laisser tel quel en consolidation codegen ; noter pour un futur retravail HIR |

**Conclusion.** Le cœur sûreté-mémoire des transitions est **solide** : pas de
double-free, pas d'UAF, pas de fuite sur les chemins nominaux et contendus, tailles
de `memcpy` cohérentes, GEP gardés. Les deux S2 sont des bugs *latents* sur des
chemins non-nominaux (OOM ; upcast-puis-wrap), à durcir sans toucher le chemin
chaud. Les S3/S4 sont de la doc et de la dette de test. Aucune correction
proposée ne modifie un comportement observable sur les entrées valides.
