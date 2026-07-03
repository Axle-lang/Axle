# Audit — `axle_codegen::hir_codegen::functions` (émission du corps, signatures, freeze write-once)

**Périmètre.** `crates/axle_codegen/src/hir_codegen/functions/` : `mod.rs`,
`emit_body.rs`, `declare.rs`, `bind_params.rs`, `arena_reset.rs`,
`main_prologue.rs`, `return_policy.rs`. Examiné en complément pour comprendre le
contrat de table write-once, l'anchor de fonction courante et la lecture des
champs `HirLocal` stampés :
`ctx/program_codegen.rs` (table `functions` + `freeze` + `declare_function`),
`ctx/emit_state.rs` (`BindingState` / `ScopeStacks` / `assert_clean`),
`ctx/local_index.rs` (`current_local` / `build_local_index`),
`ctx/emit_fn_ctx.rs` (garde de durée de vie `EmitFnCtx`),
`exit.rs` (chaîne de sortie canonique), `termination.rs`,
`axle_hir/src/program/mod.rs` (`push_function` → invariant `f.id.0 == position`).

**Thématique.** Émission du corps (pass 3), signature LLVM (pass 2), lecture des
champs `HirLocal` stampés (`owns_ffi_string` / `static_buf_count` / `slot_class`)
via `current_local` SANS mirror `EmitState` (CONV-004), freeze write-once des
tables `functions` (CONV-027), recherche d'un mirror d'état dispersé et d'un push
post-freeze.

**Sévérité dominante.** S3/S4. **Aucun bug de sûreté mémoire ni de miscompile**
trouvé sur ce périmètre. Le contrat CONV-004 (pas de mirror de fait HIR) est
respecté sur le chemin chaud (`current_local`) ; le contrat write-once (CONV-027)
est gardé par `assert!`. Les findings sont de la dette de convention, une
asymétrie de robustesse défensive, une re-dérivation scalaire évitable et des
lacunes de tests.

**Risque de régression des corrections proposées.** Très faible. Tous les
durcissements proposés sont des refactors de type / remplacements d'indexation
brute par un `.get().ok_or_else(internal_err)` symétrique aux sites voisins, ou
des ajouts de tests ; aucun ne change l'IR émise d'un programme valide.

> **Re-vérification 2026-07-04 (HEAD).** Les 5 findings sont clos : F2/F4/F5
> résolus dans le code, F1 résolu par l'option 1 (snapshot documenté), F3 était
> « aucune action requise » et l'état est inchangé. Statut détaillé daté sous
> chaque finding ; texte d'origine conservé.

---

## Ce qui est SAIN (calibrage — ne pas « réparer »)

- **Pas de mirror de fait HIR sur le chemin chaud (CONV-004).** Le point central
  du périmètre est respecté : `emit_body.rs:60` pose `current_fn_id = Some(f.id)`
  comme *anchor*, puis `current_local(id)` (`ctx/local_index.rs:35-46`) résout le
  `HirLocal` via `hir.functions[fid.0].locals[pos]` et **lit directement**
  `owns_ffi_string` / `static_buf_count` / `slot_class` dessus. Aucune `HashMap`
  `EmitState` ne duplique ces champs. `build_local_index` (`:55-69`) ne stocke que
  des *offsets* (`LocalId.0 → position`), pas une copie de champ stampé — le
  commentaire de module (`:11-14`) le dit explicitement et c'est exact. **Ne pas
  toucher.**

- **Invariant `f.id.0 == position dans hir.functions` cohérent de bout en bout.**
  `push_function` (`axle_hir/src/program/mod.rs:293-298`) écrit
  `f.id = FunctionId::new(self.functions.len())` avant le push, donc l'index de
  position **est** `f.id.0`. `compile` pass 3 (`program_codegen.rs:381`) itère via
  `enumerate()` (l'`index` passé à `emit_body` = position), et `current_local`
  reconstruit via `hir.functions[fid.0]` (`local_index.rs:40`). Les deux voies
  pointent le même `HirFunction` — pas de désalignement possible. Vérifié.

- **Freeze write-once gardé (CONV-027).** `declare_function`
  (`program_codegen.rs:134-144`) fait un `assert!(!self.frozen, …)` (assert *de
  release*, pas `debug_assert!` — c'est le bon choix pour un invariant de
  corruption d'index). `freeze()` est appelé exactement entre pass 2 et pass 3
  (`program_codegen.rs:378`). Les deux catégories de fonctions LLVM qui
  *contournent* la table (externs runtime via `declare_runtime_fn`, thunks spawn)
  sont documentées (`:64-83`, `:305-310`) et n'utilisent jamais l'indexation par
  `FunctionId.0` — donc ne perturbent pas l'invariant. **Aucun push post-freeze
  trouvé dans le périmètre.**

- **`EmitFnCtx` : Drop ne panique jamais, asserts seulement sur le chemin de
  succès.** `emit_fn_ctx.rs:50-66` reset sans assert dans `Drop` (sûr pendant un
  unwind) ; `assert_per_function_state_clean` n'est appelé que par
  `EmitFnCtx::new` (pré-check, pas d'unwind en vol) et par le tail de succès de
  `emit_body` (`:140-142`). Le raisonnement panic-in-panic est correct et
  explicitement documenté. Sain.

- **`assert_clean` calibré sur les bonnes piles.** `emit_state.rs:299-337` asserte
  `loop_stack` / `defer_stack` / `try_catch_stack` / `finally_stack` /
  `cleanup_stack` vides entre fonctions, et **exclut sciemment**
  `owned_ffi_strings` et `lifetime_slots` (chemins multi-return / throw qui les
  laissent légitimement peuplés, vidés par le swap `EmitState::default()`). Le
  raisonnement est juste et documenté au point d'exclusion.

- **`abi_param_slice` (strip du `self` synthétique des ctors handle natifs).**
  `declare.rs:83-99` : le `&f.params[1..]` n'est pris que sous triple garde
  (`is_native` + suffixe `CTOR_METHOD_SUFFIX` + premier param `User(tid)` ∈
  `stdlib_handle_classes`), sinon `&f.params` inchangé. Le slicing `[1..]` ne peut
  pas paniquer (la garde `params.first()` est `Some`). Correct.

- **Promotion `void main → i32 main` à une seule source de vérité.**
  `return_policy.rs:23-35` lit le champ stampé `effective_return_type` et ne
  retombe sur `promote_main_signature()` (le promoteur canonique sur
  `HirFunction`) que pour les fixtures de test qui court-circuitent la passe sema —
  documenté, et le `f.clone()` n'est payé que sur ce chemin de fallback. La règle
  vit en un seul endroit (« codegen lit, sema décide »). Sain.

- **`emit_default_return` : `unreachable` pour les formes hors-Unit/main.**
  `return_policy.rs:53-72` route Unit et main-promu par la chaîne de sortie
  canonique (`emit_function_exit`) et émet `unreachable` direct pour toute autre
  forme — chemin que sema (`type_check` « missing return ») rend inatteignable sur
  un programme propre, et `unreachable` fait crier le verifier si une forme
  s'échappe. Bonne défense en profondeur.

- **`bind_params` lit `slot_class` stampé (CONV-001).** `bind_params.rs:22-31` :
  le dispatch `Direct` / `Alloca` lit `p.slot_class` (stampé par
  `slot_class_annotate`) au lieu de re-walker le corps pour retrouver la
  mutabilité. Le `get_nth_param(i)` est gardé par `.ok_or_else(internal_err(…))`.
  Conforme.

- **Prologue `main` correctement gardé par les flags sema.** `emit_body.rs:82-111`
  n'émet `emit_simd_init` / `emit_class_registry` / `emit_hash_seed_init` que sous
  `hir.uses_simd` / `uses_exceptions` / `uses_hash_key` respectivement, et
  uniquement pour `f.name == MAIN`. L'ordre `simd_init` puis registry puis
  hash_seed respecte le watchdog `check_hash_seed_before_use.sh` (le seed est
  initialisé dans le prologue de `main`, avant toute exécution utilisateur).
  Conforme.

- **`emit_class_registry` : snapshot avant ré-emprunt mutable.**
  `main_prologue.rs:56-66` matérialise les `(id, name)` dans un `Vec` pour lâcher
  l'emprunt immuable de `cg.hir` avant les ré-emprunts mutables de la boucle
  d'émission. Filtre sur `class_is_throwable` (skip des façades non-throwables).
  Correct et justifié.

---

## Findings

### Finding 1 — `current_fn_uses_arena` re-dérive un fait HIR déjà adressable via l'anchor `current_fn_id` (esprit CONV-004)

**Sévérité : S4** (info / cohérence de contrat ; pas un bug, et le watchdog
`check_no_state_mirror_in_emit_state.sh` ne le couvre pas — il vise les *maps*
nommées, pas les scalaires).

> **RÉSOLU — option 1 (constaté 2026-07-04).** Le snapshot est conservé et
> documenté comme anchor de perf écrit-une-fois : `emit_body.rs:75-81` explicite
> que le flag est « precomputed by sema's `analysis::arena_usage` … mirror the
> flag onto the per-fn EmitState slot so `emit_arena_reset_if_used` reads a
> single bool », et les docs de champ (`ctx/emit_state.rs:246-253`) nomment la
> source HIR (`HirFunction::uses_arena`, `name == fn_name::MAIN`) et le point
> d'écriture unique (`emit_body` entry). `arena_reset.rs:1-8` renvoie au champ
> stampé. `emit_body` reste l'unique écrivain — l'arbitrage « anchor scalaire
> toléré » est acté et tracé.

**Le fait.**
`emit_body.rs:71` copie le champ HIR `f.uses_arena` sur l'état per-fonction :

```rust
emit.state.bindings.current_fn_uses_arena = f.uses_arena;
```

et `arena_reset.rs:44` le relit :

```rust
if !cg.state.bindings.current_fn_uses_arena { return Ok(()); }
```

Or l'anchor `current_fn_id` est déjà posé (`emit_body.rs:60`) et donne accès au
`HirFunction` courant via exactement le même mécanisme que `current_local` :
`cg.hir.functions[fid.0].uses_arena`. Le commentaire `:67-71` justifie le
snapshot par la perf (« lire un seul `bool` au lieu de déréférencer
`cg.hir.functions[i]` à chaque chemin de sortie »), ce qui est honnête — mais
c'est précisément le motif que CONV-004 décourage : un champ stampé sur le HIR
re-stocké sur `EmitState`. La différence avec les mirrors interdits
(`nonneg_locals`, `heap_buf_sizes`) est que c'est un scalaire et non une map
indexée, donc le risque de dérive est minime (un seul `bool`, écrit une fois par
corps). C'est de la cohérence de doctrine, pas un bug.

**Pourquoi c'est un risque (faible).**
Deux sources de vérité pour « cette fonction touche l'arène » : `f.uses_arena`
(HIR) et `current_fn_uses_arena` (EmitState). Tant que `emit_body` est le seul
écrivain et qu'il copie inconditionnellement, elles ne peuvent pas diverger. Le
risque latent : si un futur chemin modifiait l'un sans l'autre (p. ex. une passe
qui annule l'usage arène en cours d'émission), le `reset` d'arène lirait une
valeur périmée → soit un `axle_arena_reset` superflu (inoffensif), soit son
absence (fuite des chunks bump). Aucun chemin actuel ne fait ça.

**Correction / durcissement proposé (iso-sémantique).**
Deux options, toutes deux iso-sémantiques :
1. **Conserver** le snapshot mais ajouter au commentaire le fait qu'il est dérivé
   de `f.uses_arena` et écrit une seule fois (anchor de perf, pas un cache
   mutable) — c'est défendable et déjà mi-documenté.
2. **Supprimer** le champ et faire lire `arena_reset.rs` via un helper
   `cg.current_fn_uses_arena()` symétrique à `current_local` :
   `self.state.bindings.current_fn_id.and_then(|fid| self.hir.functions.get(fid.0 as usize)).is_some_and(|f| f.uses_arena)`.
   Pur déplacement de la lecture vers la source HIR, aucun changement d'IR.

Idem pour `current_fn_is_program_entry` (`emit_body.rs:72`, lu dans
`exceptions/unwind.rs:40`) qui re-dérive `f.name == MAIN`. Même remarque : le
commentaire `:243-246` justifie le snapshot par « ne pas dépendre du mangling
LLVM » — argument valable, donc S4 informatif uniquement. À arbitrer : la
constitution tolère ces anchors scalaires (`current_class` / `current_this` /
`current_fp_mode` suivent le même pattern et sont indiscutablement légitimes), le
finding sert surtout à tracer que `uses_arena` et `is_program_entry` sont les deux
seuls de la famille qui sont *aussi* re-dérivables sans coût notable.

---

### Finding 2 — `let llvm_fn = cg.mcg.functions[index]` : indexation brute là où les sites voisins propagent un `internal_err`

**Sévérité : S4** (robustesse défensive ; aujourd'hui l'index est prouvé aligné,
donc pas de panic réel — mais l'asymétrie avec les sites voisins est une dette).

> **RÉSOLU (constaté 2026-07-04).** Exactement le fix proposé :
> `let llvm_fn = *cg.mcg.functions.get(index).ok_or_else(|| internal_err(msg::EMIT_BODY_FN_INDEX_OUT_OF_RANGE))?`
> (`emit_body.rs:33-37`), avec le commentaire justificatif (`:27-32`) citant la
> symétrie avec `bind_params` / `local_index`.

**Le fait.**
`emit_body.rs:27` indexe la table de fonctions sans garde :

```rust
let llvm_fn = cg.mcg.functions[index];
```

Un dépassement panique (`index out of bounds`) au lieu de remonter un
`CodegenError::Internal`. L'index est aujourd'hui prouvé valide : pass 2
(`program_codegen.rs:356-360`) déclare **toutes** les `hir.functions` (y compris
natives) dans `mcg.functions`, et pass 3 (`:381`) ré-itère la même collection via
`enumerate()` — donc `index < mcg.functions.len()` toujours. Mais c'est le seul
accès du périmètre qui panique sur violation d'invariant, alors que tous ses
voisins immédiats propagent une erreur typée :
`bind_params.rs:19-21` (`get_nth_param(i).ok_or_else(internal_err(param_index_missing(i)))`),
`local_index.rs:40-45` (`hir.functions.get(fid.0).?`),
`exit.rs`/`termination.rs` (`get_insert_block().ok_or_else(internal_err(NO_ENCLOSING_FUNCTION))`).
La constitution (CONV-021/023) bannit `panic!`/`unwrap` masquant une erreur ;
une indexation brute `[index]` est un panic implicite de même nature qu'un
`unwrap`.

**Pourquoi c'est un risque.**
Si une mutation future désalignait les deux passes (p. ex. un `continue` dans
pass 2 sautant la déclaration d'une fonction tout en la laissant dans
`hir.functions`), le symptôme serait un panic brut sans diagnostic — exactement ce
que la politique d'erreur du compilateur veut éviter. Le coût de la garde est
nul sur le chemin valide.

**Correction / durcissement proposé (iso-sémantique).**
Remplacer l'indexation brute par un `.get(index).copied().ok_or_else(...)`
symétrique au reste du périmètre :

```rust
let llvm_fn = *cg
    .mcg
    .functions
    .get(index)
    .ok_or_else(|| internal_err(msg::function_index_missing(index)))?;
```

(`msg::function_index_missing` à ajouter dans `error::msg::invariants`, à côté de
`param_index_missing` déjà présent — `error/msg/invariants.rs:67`.) Iso-sémantique
sur tout programme valide : l'index étant toujours valide, le chemin `Some` est
pris à l'identique ; seul le mode d'échec change (erreur typée au lieu de panic).

---

### Finding 3 — `effective_return_type(f)` recalculé en pass 2 (declare) et en pass 3 (emit_body) — re-dérivation évitable

**Sévérité : S4** (info ; coût négligeable sur le chemin chaud — c'est surtout un
`match` + comparaison, le `clone()` n'étant payé que par les fixtures de test).

> **SANS ACTION — conforme (constaté 2026-07-04).** Le rapport concluait
> « laisser tel quel » ; l'état est inchangé et toujours correct : double lecture
> via le helper centralisé (`declare.rs:21` en pass 2, `emit_body.rs:140` en
> pass 3), branche fixture-only du fallback (`return_policy.rs:23-34`,
> `Cow::Borrowed` sur le chemin de production). Clos.

**Le fait.**
`effective_return_type` est appelé deux fois par fonction non-Unit qui retombe à
travers (fall-off-the-end) :
- `declare.rs:20` : `let effective_return = effective_return_type(f);` (pass 2,
  pour la signature LLVM).
- `emit_body.rs:130` : `let effective_return = effective_return_type(f);` (pass 3,
  pour le terminator de fallback).

Sur le chemin de production (`effective_return_type` déjà stampé, non-Unit), les
deux appels prennent la branche `Cow::Borrowed` (`return_policy.rs:34`) — pas de
`clone`, juste un emprunt + un `match` de garde. C'est bon marché. La
re-dérivation n'est donc pas un problème de perf réel ; elle est notée pour
complétude au titre de « un fait calculé deux fois ». Le fait *est* déjà stampé
sur `f.effective_return_type` — `effective_return_type()` est essentiellement un
lecteur du champ avec un fallback de test ; le double appel ne re-dérive pas
vraiment, il relit.

**Pourquoi c'est un risque (très faible).**
Aucun en production. Le seul cas où `effective_return_type` *calcule* (clone +
`promote_main_signature`) est la branche fixture-de-test
(`return_policy.rs:26-33`), jamais sur le chemin réel. Donc strictement
informatif.

**Correction / durcissement proposé (iso-sémantique).**
Aucune action requise. Si on voulait éliminer le second `match`, on pourrait lire
directement `&f.effective_return_type` dans `emit_body.rs:130` sachant que pass 2
a déjà validé la promotion — mais cela dupliquerait la logique de fallback de
fixture et casserait les tests `mod.rs::tests` qui construisent des `HirFunction`
bruts (`bare_fn`/`fn_with_body` mettent `effective_return_type: ret`, donc déjà
correct, mais le `main`-promotion repose sur le fallback). **Laisser tel quel** —
le helper centralisé est le bon design ; le double appel est inoffensif.

---

### Finding 4 — `mod.rs::tests` : fixtures `bare_fn` / `fn_with_body` utilisent `Span::dummy()` (toléré en test) mais aucune couverture des chemins d'erreur du périmètre (CONV-033)

**Sévérité : S3** (lacune de tests sur des garde-fous du périmètre).

> **RÉSOLU (constaté 2026-07-04).** Les 4 tests recommandés existent, plus un
> bonus :
> 1. `test_freeze_then_declare_function_panics` — `ctx/program_codegen.rs:463`
>    (verrouille CONV-027 : `freeze()` puis `declare_function` panique).
> 2. `test_non_unit_fall_off_emits_unreachable` — `functions/mod.rs:241`.
> 3. `test_tail_returns_without_result_is_internal_err` — `functions/mod.rs:260`.
> 4. `test_handle_ctor_strips_synthetic_self_param` — `functions/mod.rs:300`,
>    doublé de `test_non_handle_ctor_keeps_all_params` (`:337`, le contre-cas).

**Le fait.**
Le module de tests (`mod.rs:40-268`) couvre de bons cas nominaux : `main` vide
promu i32, fonction i32, arène présente/absente, void→void, return 42, let+load,
passthrough de param. **Mais aucun test n'exerce les chemins d'erreur / garde-fous
propres au périmètre** que CONV-033 exige (happy path **et** au moins un cas
d'erreur par unité) :

- **`internal_err(msg::TAIL_RETURNS_NO_RESULT)`** (`emit_body.rs:188`) : le cas
  « `tail_expr_returns` stampé à `true` mais `body.result` est `None` » (une
  dérive sema↔codegen) n'a aucun test. C'est exactement le genre de bras
  `internal_err` qu'une refactorisation pourrait transformer en `Ok` silencieux
  sans rougir.
- **`internal_err(msg::param_index_missing(i))`** (`bind_params.rs:21`) : le
  désalignement signature LLVM ↔ `f.params` n'est pas exercé.
- **`emit_default_return` branche `unreachable`** (`return_policy.rs:70`) : une
  fonction non-Unit qui tombe à travers (sans return) devrait émettre
  `unreachable` ; aucun test ne le vérifie. C'est le filet de sécurité contre une
  fonction qui échapperait au « missing return » de sema.
- **Le freeze write-once** (`declare_function` panic après `freeze`,
  `program_codegen.rs:138`) n'a pas de test `#[should_panic]` verrouillant
  l'invariant CONV-027.
- **`abi_param_slice` (strip du self handle-ctor)** (`declare.rs:83`) : la
  branche `is_handle_ctor` (la plus subtile du fichier) n'a pas de test ciblé
  vérifiant que la signature LLVM expose `args` sans le `self` synthétique.

**Pourquoi c'est un risque.**
Les bras `internal_err` et l'`unreachable` de fallback sont les garde-fous
anti-dérive du périmètre ; non testés, ils peuvent être affaiblis sans
détection. Le freeze write-once est l'invariant central annoncé du périmètre et
n'a pas de test qui prouve que la garde se déclenche.

**Correction / durcissement proposé (iso-sémantique — ajout de tests).**
Ajouter dans `mod.rs::tests` :
1. `test_freeze_then_declare_function_panics` — `#[should_panic(expected = "write-once")]` :
   `mcg.freeze()` puis `declare_function(...)` doit paniquer (verrouille
   CONV-027).
2. `test_non_unit_fall_off_emits_unreachable` — fonction `i32` à corps vide (sans
   return), vérifier que l'IR contient `unreachable` et `verify()` est vert.
3. `test_tail_returns_without_result_is_internal_err` — `HirFunction` avec
   `tail_expr_returns = true` et `body.result = None`, asseoir
   `expect_err(... CodegenError::Internal ...)`.
4. `test_handle_ctor_strips_synthetic_self_param` — un ctor natif handle-class avec
   un `self : User(handle)` en tête, vérifier que la fonction LLVM déclarée a
   `params.len() - 1` paramètres (couvre `abi_param_slice`).

---

### Finding 5 — `arena_reset.rs` : le commentaire de doc parle de « three thread-local globals » alors que `chunk_end` est un `i64` (cohérence doc, pas un bug)

**Sévérité : S4** (info ; divergence mineure de description, CONV-029/030).

> **RÉSOLU (constaté 2026-07-04).** Le commentaire précise désormais les types
> respectifs : « `@axle_arena_cursor : i64` / `@axle_arena_chunk_base : ptr` /
> `@axle_arena_chunk_end : i64`, matching `ArenaGlobals` »
> (`arena_reset.rs:28-31`).

**Le fait.**
`arena_reset.rs:30-36` décrit l'atomicité FFI en disant que codegen passe « the
addresses of the three thread-local globals (`@axle_arena_cursor` /
`@axle_arena_chunk_base` / `@axle_arena_chunk_end`) ». La déclaration de
`ArenaGlobals` (`program_codegen.rs:39-46`) précise que `cursor : i64`,
`chunk_base : ptr`, `chunk_end : i64`. Le code passe bien leurs *adresses* via
`.as_pointer_value()` (`arena_reset.rs:50-54`), donc le comportement est correct ;
le commentaire est juste légèrement imprécis sur la nature des trois globals (deux
`i64` + un `ptr`, et non « trois globals » indifférenciés). Aucune conséquence
fonctionnelle.

**Pourquoi c'est un risque (négligeable).**
Le commentaire reste vrai au sens « on passe trois adresses » ; un lecteur
pourrait croire les trois de même type. Pas de dérive comportementale.

**Correction / durcissement proposé (iso-sémantique).**
Optionnel : préciser dans le commentaire les types respectifs (`cursor:i64`,
`chunk_base:ptr`, `chunk_end:i64`) en cohérence avec `ArenaGlobals`. Purement
cosmétique.

---

## Tableau de synthèse priorisé

| # | Sévérité | Fichier:ligne | Problème | Correctif iso-sémantique |
|---|----------|---------------|----------|--------------------------|
| 1 | S4 | `emit_body.rs:71` (+ `:72`) ; lu `arena_reset.rs:44`, `exceptions/unwind.rs:40` | `current_fn_uses_arena` / `current_fn_is_program_entry` re-dérivent un fait HIR adressable via l'anchor `current_fn_id` (esprit CONV-004) | Lire via un helper `cg.current_fn_uses_arena()` sur `hir.functions[fid.0]`, ou documenter le snapshot comme anchor de perf écrit-une-fois |
| 2 | S4 | `emit_body.rs:27` | indexation brute `cg.mcg.functions[index]` panique sur désalignement au lieu de propager un `internal_err` (asymétrie avec les sites voisins) | `.get(index).copied().ok_or_else(|| internal_err(msg::function_index_missing(index)))?` |
| 3 | S4 | `declare.rs:20` + `emit_body.rs:130` | `effective_return_type(f)` appelé deux fois (relecture, pas vraie re-dérivation ; `clone` seulement en fixture-test) | Aucune action — helper centralisé correct ; double appel inoffensif |
| 4 | S3 | `mod.rs:40-268` | pas de test des garde-fous du périmètre : freeze write-once, `unreachable` de fallback, `TAIL_RETURNS_NO_RESULT`, strip self handle-ctor (CONV-033) | Ajouter 4 tests (`#[should_panic]` freeze, fall-off→unreachable, tail-sans-result→Internal, ctor-handle strip self) |
| 5 | S4 | `arena_reset.rs:30-36` | doc « three thread-local globals » imprécise sur les types (2× i64 + 1× ptr) | Préciser les types respectifs en cohérence avec `ArenaGlobals` |

## Statut au 2026-07-04

| # | Verdict | Preuve |
|---|---------|--------|
| 1 | **RÉSOLU (option 1)** | snapshot documenté écrit-une-fois (`emit_body.rs:75-82`, `emit_state.rs:246-253`) |
| 2 | **RÉSOLU** | `.get(index).ok_or_else(internal_err(msg::EMIT_BODY_FN_INDEX_OUT_OF_RANGE))` (`emit_body.rs:33-37`) |
| 3 | **SANS ACTION (conforme)** | design conservé (`declare.rs:21` + `emit_body.rs:140`, `return_policy.rs:23-34`) |
| 4 | **RÉSOLU** | 4 tests + 1 bonus (`ctx/program_codegen.rs:463` ; `functions/mod.rs:241,260,300,337`) |
| 5 | **RÉSOLU** | doc typée des trois globals (`arena_reset.rs:28-31`) |

**Conclusion.** Le périmètre est **sain sur ses deux axes critiques** : aucun
mirror `EmitState` d'un fait HIR sur le chemin chaud (`current_local` lit
directement `HirLocal` ; `build_local_index` ne stocke que des offsets — CONV-004
respecté), et aucun push post-freeze (la table `functions` est verrouillée par
`assert!` entre pass 2 et pass 3 — CONV-027 respecté, invariant
`f.id.0 == position` cohérent de bout en bout). Aucun risque de double-free /
use-after-free / leak introduit par ce code : la chaîne de sortie unique
(`emit_function_exit`) garantit l'ordre defers → cleanups → ffi-frees →
arena_reset → terminator, et `EmitFnCtx::drop` ne panique jamais pendant un
unwind. Les findings restants sont de la dette : deux scalaires re-dérivables
(F1), une indexation brute à aligner sur la politique d'erreur du compilateur
(F2), une lacune de tests sur les garde-fous (F4), et deux points cosmétiques
(F3, F5). À traiter en priorité : **Finding 4** (verrouiller le freeze write-once
et l'`unreachable` de fallback par des tests), puis **Finding 2** (robustesse
défensive de l'accès table).
