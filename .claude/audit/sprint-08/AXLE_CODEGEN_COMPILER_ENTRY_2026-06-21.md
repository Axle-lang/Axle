# Audit sprint-08 — `axle_codegen` point d'entrée / orchestration codegen

**Périmètre.** `crates/axle_codegen/src/{lib.rs, config.rs, target.rs, bitcode_link.rs, post_link.rs}` + `crates/axle_codegen/src/compiler/{mod.rs, pipeline.rs, emit.rs}`, et leur surface d'appel (`error/`, `binary::verify_runtime_libs_available`, `hir_codegen::compile_hir_to_module_with_meta_and_opts`).

**Thématique.** Point d'entrée `compile_hir_to_module/_binary/_bitcode/_ir`, setup du contexte LLVM (init backends, triple, data-layout, CPU attrs), orchestration des passes et du folding de bitcode, nettoyage post-link.

**Sévérité dominante.** S2/S3 — aucun crash ni faille mémoire trouvé sur ce périmètre ; les findings sont des incohérences d'orchestration (un chemin de validation qui n'est appliqué que sur une des cinq sorties), de la dette de robustesse (erreurs de cache silencieusement avalées) et des lacunes de test.

**Risque de régression des corrections.** Faible. Les corrections proposées sont iso-sémantiques : ajout d'une validation déjà présente ailleurs, renforcement d'un message, factorisation. Aucune ne modifie le comportement d'un programme valide ; deux d'entre elles transforment un échec opaque/tardif en échec typé/précoce.

---

## 1. La validation `module.verify()` n'existe que sur le chemin bitcode — les quatre autres sorties l'esquivent

**Le fait.**
`compile_hir_to_bitcode` (emit.rs:83-96) vérifie le module avant d'émettre :

```rust
let module = self.compile_module(hir, &context)?;
if let Err(errors) = module.verify() {
    return Err(codegen_err_vec(crate::error::msg::bitcode_verify_failed(
        errors.to_string(),
    )));
}
```

Mais `compile_hir_to_binary` (emit.rs:42-77), `compile_hir_to_ir_str` (emit.rs:22-30), `compile_hir_to_target_file` (object/asm, emit.rs:130-160) et `link_with_stdlib` / `merge_bitcodes` (bitcode_link.rs) ne font **jamais** `module.verify()`. Confirmé par grep : la seule occurrence de `.verify()` hors `#[cfg(test)]` sur tout le périmètre est emit.rs:89 (+ hir_codegen/mod.rs:195 pour un autre chemin).

Le commentaire du factory de message le revendique pourtant comme une garantie générale (linker.rs:42-48) : *« a freshly-emitted module is malformed … Caught at its source module instead of as a downstream merge_bitcodes Invalid record »*.

**Pourquoi c'est un risque ou un bug.**
Le contrat fondateur est « sema décide, codegen transcrit » : si codegen produit de l'IR invalide-mais-linkable (mauvaise signature de `ret`, GEP mal typé, pointeur passé là où une valeur est attendue — cf. les commentaires types.rs:316, vector_builtins/cmp.rs:87), c'est une preuve d'un bug codegen ou d'un fait sema manquant. Le `--emit=bitcode` l'attrape avec un diagnostic clair ; le chemin **binaire de production** (`compile_hir_to_binary`) ne l'attrape pas et le laisse exploser bien plus loin : soit dans `run_passes` (`default<O…>`) avec un message LLVM opaque, soit, à `-O0` (passes désactivées, le cas par défaut), il atteint l'object-emit / lld où il devient un *miscompile silencieux* ou un linker error illisible. C'est exactement l'asymétrie que la mémoire projet et `MEMORY.md > fuzzing_verify_gate` décrivent : « module.verify() catches invalid-but-linkable IR the real build hides ». Le build réel le cache aujourd'hui.

**Correction / durcissement proposé (iso-sémantique).**
Centraliser la vérification dans `prepare_user_module` (pipeline.rs:54), après le lowering et le folding de bitcode, derrière un helper privé `verify_or_err(&module)` réutilisant `msg::bitcode_verify_failed` (renommer en `module_verify_failed` pour ne plus mentir sur le format). Tous les chemins user (`binary`, `ir_str`, `object`, `asm`) passent déjà par `prepare_user_module` ; ils héritent donc de la validation sans duplication. `compile_hir_to_bitcode` ne passe pas par `prepare_user_module` mais a déjà sa propre vérif — la garder. Iso-sémantique sur un programme valide (verify réussit) ; sur un programme invalide, on troque un crash/miscompile tardif contre un `CodegenError` typé identique à celui du chemin bitcode. Vérifier que le corpus `compile_pass` reste vert (il doit l'être : un sample valide produit de l'IR valide) — c'est précisément le test de non-régression.

**Sévérité.** S2 (un miscompile / échec opaque sur le chemin de prod ; pas de corruption mémoire dans le compilateur lui-même).

**Statut au 2026-07-04 — RÉSOLU.** La correction proposée est landée à
l'identique :
- Helper partagé `verify_module` (`compiler/pipeline.rs:225-229`),
  message renommé `module_verify_failed` (pipeline.rs:227) — le factory
  ne « ment » plus sur le format.
- Appelé en fin de `prepare_user_module` (pipeline.rs:84-88) : les
  quatre sorties user (binary / ir / object / asm) héritent de la
  vérification.
- Le chemin bitcode passe par le même helper (`compiler/emit.rs:94-98`)
  au lieu de son verify local d'origine.
- Verrouillé par tests ajoutés le 2026-07-04 (`pipeline.rs`, module
  `tests`) : `test_verify_module_valid_module_returns_ok` et
  `test_verify_module_block_without_terminator_returns_error`
  (IR invalide-mais-linkable ⇒ `CodegenError` typé).

---

## 2. `cached_layout_string` : empoisonnement du Mutex et échec de résolution avalés silencieusement

**Le fait.**
lib.rs:150-187. Le cache de data-layout lit et écrit derrière `if let Ok(guard) = cache.lock()` :

```rust
if let Ok(guard) = cache.lock() {
    if let Some(cached) = guard.get(triple) { return cached.clone(); }
}
...
if let Ok(mut guard) = cache.lock() {
    guard.insert(triple.to_string(), layout.clone());
}
```

Et `pin_module_layout` (lib.rs:133-145) consomme le résultat ainsi :

```rust
if let Some(layout) = cached_layout_string(triple) {
    let td = TargetData::create(&layout);
    module.set_data_layout(&td.get_data_layout());
}
// else: rien — le module reste SANS data layout
```

**Pourquoi c'est un risque ou un bug.**
Deux trous distincts :

1. **Lock empoisonné avalé** : si un thread panique en tenant ce Mutex (improbable ici, mais le harnais de test et la LSP enchaînent des milliers de compiles concurrents), `lock()` renverra `Err` *pour toujours*. Le `if let Ok` transforme alors le cache en no-op permanent : chaque `pin_module_layout` reconstruit une `TargetMachine` générique (~ms, lib.lib.rs:167 le dit « ~ms »). C'est une dégradation de perf silencieuse, pas un crash — mais elle est invisible et non testée.

2. **Échec de résolution du triple avalé** : si `Target::from_triple` ou `create_target_machine` échoue (triple inconnu malgré le filtre `from_triple_str`, ou backend non initialisé), `cached_layout_string` renvoie `None`, et `pin_module_layout` **ne pose aucun data layout**. Le `//!` de `pin_module_layout` (lib.rs:123-132) documente précisément la catastrophe que cela cause : *« Without a data layout LLVM falls back to a 32-bit-default where i64 has ABI alignment 4 … pessimises the SLP vectoriser »*. Donc l'absence de layout n'est pas neutre : c'est un downgrade ABI silencieux qui dégrade tout le codegen, sans le moindre diagnostic. La fonction est `pub fn` et renvoie `()`, elle ne peut pas signaler l'échec.

**Correction / durcissement proposé (iso-sémantique).**
- Pour (1) : remplacer `cache.lock()` par une lecture tolérante à l'empoisonnement — `cache.lock().unwrap_or_else(|e| e.into_inner())`. Le contenu (un `HashMap<String, Option<String>>`) reste cohérent après un panic d'un autre thread (aucune invariance inter-clés), donc récupérer l'inner guard est sûr et restaure le cache. Iso-sémantique sur le chemin nominal (lock non empoisonné → identique).
- Pour (2) : c'est un changement d'API, donc à traiter avec prudence pour rester iso-sémantique. A minima, à l'intérieur de `pin_module_layout`, journaliser une fois (via le même canal `eprintln!` déjà utilisé pour l'arch inconnue dans target.rs:66) quand `cached_layout_string` renvoie `None` pour un triple non vide — le silence actuel masque un downgrade ABI. Idéalement, faire remonter l'échec : les appelants `prepare_user_module` / `compile_module` renvoient déjà `Result<_, Vec<CodegenError>>`, donc une variante `pin_module_layout` faillible se propage proprement avec `?`. Comme tous les triples atteignant ce point ont déjà passé `from_triple_str`, le chemin nominal ne change pas.

**Sévérité.** S3 (dette de robustesse + downgrade ABI silencieux non diagnostiqué ; pas déclenché sur le chemin nominal host).

**Statut au 2026-07-04 — RÉSOLU pour (1), OUVERT pour (2).**
- (1) Lock empoisonné : RÉSOLU. Les deux prises de lock font
  `cache.lock().unwrap_or_else(|e| e.into_inner())` (`lib.rs:168`,
  `lib.rs:195`), avec le commentaire justifiant la récupération
  (aucun invariant inter-clés). Testé : `test_cached_layout_string_unknown_triple_returns_none`
  (`tests.rs:490`) et `test_pin_module_layout_sets_data_layout_for_host`
  (`tests.rs:473`).
- (2) Échec de résolution avalé : OUVERT. `pin_module_layout`
  (`lib.rs:146-149`) ne pose toujours aucun layout quand
  `cached_layout_string` renvoie `None`, sans journalisation ni erreur —
  le downgrade ABI reste silencieux. Non corrigé lors de cette passe :
  `lib.rs` est hors du périmètre de modification autorisé de ce sweep,
  et la variante faillible est un changement d'API (`pub fn`) à arbitrer.
  Reste la recommandation d'origine : a minima un `eprintln!` sur `None`
  pour un triple non vide, idéalement une variante `Result` propagée par
  `prepare_user_module` / `compile_module`.

---

## 3. `ensure_llvm_targets_initialized` ignore le `Result` de l'init backend — divergence avec le commentaire

**Le fait.**
lib.rs:77-87 :

```rust
INIT.call_once(|| {
    // Init failures on the host are non-recoverable; the
    // downstream `create_target_machine` will produce the diagnostic
    let _ = inkwell::targets::Target::initialize_native(
        &inkwell::targets::InitializationConfig::default(),
    );
});
```

`ensure_all_targets_initialized` (lib.rs:102-109), en revanche, appelle `initialize_all` qui retourne `()` — pas de `Result` ignoré là.

**Pourquoi c'est un risque ou un bug.**
Le `let _ = …` avale le `Result` de `initialize_native`. Le commentaire justifie : « non-recoverable, downstream create_target_machine will diagnose ». C'est défendable — sur un host sain l'init ne peut pas échouer, et `Target::from_triple` produira bien un `CodegenError::pass_manager_target_resolution_failed` plus loin. Mais c'est précisément le motif « erreur avalée » que l'audit traque, et la justification repose sur une hypothèse non testée (que `from_triple` échoue *toujours* si l'init a échoué). Si l'init échoue partiellement (backend natif absent mais triple résoluble en mode interprété), on perd la cause racine. C'est borderline mais cohérent avec CONV-020 (« no silent errors »).

**Correction / durcissement proposé (iso-sémantique).**
Garder le swallow (le rendre faillible casserait `pub fn ensure_llvm_targets_initialized() -> ()`, appelé par le CLI sans gestion d'erreur), mais durcir le commentaire pour qu'il documente *l'invariant vérifié* et non une promesse vague : préciser que `from_triple`/`create_target_machine` renvoient `Err` typé en aval (pointer les lignes pipeline.rs:95-97 et 156-158 où ce diagnostic naît réellement). C'est de la doc ; iso-sémantique. Si on veut aller plus loin sans casser l'API : conserver le `Result` dans un `OnceLock<bool>` consultable, mais c'est du sur-ingénierie ici — la doc suffit.

**Sévérité.** S4 (info / dette doc ; justification existante plausible).

**Statut au 2026-07-04 — RÉSOLU.** Le durcissement doc proposé est
landé : le commentaire (`lib.rs:80-87`) documente désormais l'invariant
précis — le `Result` est délibérément jeté car la première utilisation
réelle (`Target::from_triple` dans `pipeline::pass_target_machine` /
`strip_dead_globals`, ou `create_target_machine`) renvoie un
`pass_manager_target_resolution_failed` /
`pass_manager_target_machine_failed` typé. Le swallow lui-même est
conservé, conformément à la recommandation (API `pub fn -> ()`).

---

## 4. `prune_dead_externals` : `unsafe { f.delete() }` — sûreté correcte mais invariant « pas d'autre fonction frozen » non vérifié

**Le fait.**
post_link.rs:54-72. Collecte les fonctions `declare`-only (`count_basic_blocks() == 0`) sans usage (`get_first_use().is_none()`), puis :

```rust
for f in dead {
    // SAFETY: each `f` has no uses ... The collect() above
    // materialises the deletion list before any erasure
    unsafe { f.delete() };
}
```

**Pourquoi c'est un risque ou un bug.**
Le raisonnement de sûreté est **correct et bien documenté** (CONV-030 respecté) : la liste est matérialisée par `collect()` avant toute suppression (pas d'invalidation d'itérateur), et chaque `f` n'a aucun usage (pas d'opérande dangling). C'est le bon usage de `unsafe`. Le point d'attention : `prune_dead_externals` tourne dans `prepare_user_module` **avant** `internalize_post_link` (pipeline.rs:63-64), donc sur un module où les bitcodes extra ont déjà été foldés (pipeline.rs:62 `link_extra_bitcodes` précède pipeline.rs:63). Un `declare` sans usage *au moment de la passe* pourrait théoriquement gagner un usage si une passe ultérieure le matérialisait — mais ce n'est pas le cas ici (aucune passe entre prune et l'emit ne crée de nouvel appel vers un extern supprimé ; `run_passes` ne réintroduit pas de symbole supprimé). L'invariant tient, mais il n'est **garanti par aucun test** : si l'ordre des passes change un jour (par ex. déplacer un folding après le prune), un use-after-delete LLVM-side deviendrait possible.

**Correction / durcissement proposé (iso-sémantique).**
Aucun changement de code requis — le `unsafe` est sain. Ajouter un test de non-régression dans `post_link` : construire un module avec (a) un declare utilisé, (b) un declare non utilisé, (c) une define `External`, vérifier qu'après `prune_dead_externals` seul (b) disparaît et que `module.verify()` reste `Ok`. Ce test verrouille l'invariant « prune ne touche jamais un symbole vivant » que la SAFETY suppose. Cf. finding #6 (lacunes de test).

**Sévérité.** S4 (info / verrouillage d'invariant ; code actuel sain).

**Statut au 2026-07-04 — RÉSOLU.** Le test de non-régression demandé
existe : `test_prune_dead_externals_drops_only_unused_declares`
(`post_link.rs:85-120`) construit exactement le trio (a) declare utilisé
/ (b) declare non utilisé / (c) define, vérifie que seul (b) disparaît
et que `module.verify()` reste `Ok` après le prune — l'invariant supposé
par la `SAFETY` est verrouillé.

---

## 5. `link_with_stdlib` / `merge_bitcodes` divergent de `prepare_user_module` (pas de prune, pas de pin, pas de verify) — duplication d'orchestration

**Le fait.**
Le chemin de production (`compile_hir_to_binary` → `prepare_user_module`) enchaîne : `compile_module` → `pin_module_layout` → `link_extra_bitcodes` → `prune_dead_externals` → `internalize_post_link` (+ `strip_dead_globals` à -O0) (pipeline.rs:54-85).

Le chemin `link_with_stdlib` (bitcode_link.rs:34-61) fait : `compile_module` → `link_in_module(stdlib)` → `run_passes`. **Aucun** `pin_module_layout`, `prune_dead_externals`, `internalize_post_link`, ni `verify`. Idem `merge_bitcodes` (bitcode_link.rs:71-90). Le commentaire de `merge_bitcodes` revendique « Same opt-pipeline policy as link_with_stdlib » mais la *politique de nettoyage* (prune/internalize) diverge silencieusement des deux côtés par rapport au chemin binaire.

**Pourquoi c'est un risque ou un bug.**
`link_with_stdlib` est documenté (compiler/mod.rs:7-9) comme une vraie entrée publique « user HIR + stdlib bitcode → merged ». Or le module mergé qu'elle renvoie n'a pas de data layout pinné (cf. finding #2 : alignement i64=4 → SLP pessimisé) et porte tous les corps stdlib `External` morts (la raison d'être d'`internalize_post_link`, post_link.rs:25). Si un consommateur réémet ce blob en objet, il paie le « ~400 KB de stdlib » que pipeline.rs:73-77 décrit comme à éviter. Ce sont deux orchestrations parallèles qui doivent rester synchrones mais ne le sont pas — exactement le « workflow entre fonctions dispersé » que l'audit traque. La tests.rs:303 (`link_with_stdlib_merges_two_modules`) ne vérifie que le magic bitcode, donc la divergence passe inaperçue.

**Correction / durcissement proposé (iso-sémantique).**
Si `link_with_stdlib`/`merge_bitcodes` sont des chemins test-only / build-stdlib (le `//!` bitcode_link.rs:8-17 suggère le second), l'écart est *intentionnel* (le build stdlib doit garder les corps `External` et ne pas pinner — cf. compiler/mod.rs:36-38 sur `internal_linkage_default`). Dans ce cas, documenter explicitement *pourquoi* ces chemins sautent prune/pin/internalize, par symétrie avec le commentaire de `prepare_user_module` (pipeline.rs:50-53 dit déjà que `compile_hir_to_bitcode` bypasse délibérément). Sinon, factoriser la séquence de nettoyage commune dans un helper `fn post_lower_cleanup(&self, &module, stdlib_merged: bool)` appelé par les deux familles avec le bon drapeau. Le choix dépend de l'intention — à confirmer avant tout code. Iso-sémantique soit par doc (option 1), soit par factorisation pure (option 2).

**Sévérité.** S3 (incohérence d'orchestration / duplication ; pas de bug observable si ces chemins sont bien build-only — à confirmer).

**Statut au 2026-07-04 — RÉSOLU (option doc).** L'intention est
confirmée et documentée : le `//!` de `bitcode_link.rs:23-32` déclare
explicitement que la divergence avec `prepare_user_module` est
**intentionnelle** — helpers stdlib-build, corps gardés `External` (les
compiles user résolvent ces symboles plus tard), pas de layout pinné sur
un intermédiaire relocatable, et chaque blob est vérifié par
`compile_hir_to_bitcode` avant folding. C'est l'option 1 de la
correction proposée. Les cas d'erreur sont en outre testés
(`test_link_with_stdlib_corrupt_bitcode_returns_parse_error`,
`tests.rs:456` ; `test_merge_bitcodes_corrupt_blob_returns_parse_error`,
`tests.rs:442`).

---

## 6. Lacunes de tests sur le périmètre d'orchestration

**Le fait.**
`tests.rs` couvre bien les happy paths (`ir_str`, `bitcode`, `merge`, `link_with_stdlib`, opt-level, target triple, internal-linkage, target-attrs). Mais **aucun cas d'erreur** n'est testé sur le périmètre orchestration, alors que CONV-033 l'exige (happy path + ≥1 cas d'erreur par unité) :

- `compile_hir_to_bitcode` avec un HIR produisant de l'IR invalide → doit renvoyer `bitcode_verify_failed` (le seul chemin verify ; aucun test ne l'exerce).
- `link_with_stdlib` / `merge_bitcodes` avec un blob bitcode corrompu → `failed_to_parse_*` (testé nulle part ; `&[0,1,2,3]` suffit).
- `compile_hir_to_binary` sans staticlib runtime → `RuntimeLibNotFound` (verify_runtime_libs_available est testé en isolation lib_lookup.rs:131 mais pas via l'entrée `compile_hir_to_binary`).
- `pin_module_layout` / `cached_layout_string` : aucun test direct (ni cache hit, ni triple inconnu → None, ni la conséquence « pas de data layout »).
- `prune_dead_externals` / `internalize_post_link` : aucun test unitaire (cf. finding #4).
- `compile_hir_to_object` / `compile_hir_to_asm` / `compile_hir_to_bitcode_file` : aucun test (les trois écrivent un fichier ; `ensure_parent_dir` n'a aucun test, y compris le cas parent `.`/vide).

**Pourquoi c'est un risque ou un bug.**
Les chemins d'erreur sont précisément ceux qui ne sont jamais exercés par le corpus `compile_pass` (qui ne produit que du valide). Une régression dans le wrapping d'erreur (par ex. un `map_err` perdu) passerait silencieusement — l'objectif même de l'audit « un Result ignoré, une erreur avalée ».

**Correction / durcissement proposé (iso-sémantique).**
Ajouter des tests `#[cfg(test)]` (purement additifs, zéro impact runtime) nommés selon CONV-032 :
- `test_merge_bitcodes_corrupt_blob_returns_parse_error` → `merge_bitcodes(&[&[0,1,2,3]])` est `Err`.
- `test_link_with_stdlib_corrupt_bitcode_returns_parse_error`.
- `test_pin_module_layout_sets_data_layout_for_host` (vérifie `module.get_data_layout().as_str()` non vide après pin).
- `test_cached_layout_string_unknown_triple_returns_none`.
- `test_prune_dead_externals_drops_only_unused_declares` (cf. finding #4).
- `test_ensure_parent_dir_noop_for_bare_filename` / `_for_dot_parent`.

**Sévérité.** S3 (dette de test sur les chemins d'erreur de l'orchestration).

**Statut au 2026-07-04 — RÉSOLU en majorité ; deux items restent ouverts.**
Couvert sur HEAD :
- `test_merge_bitcodes_corrupt_blob_returns_parse_error` (`tests.rs:442`).
- `test_link_with_stdlib_corrupt_bitcode_returns_parse_error` (`tests.rs:456`).
- `test_pin_module_layout_sets_data_layout_for_host` (`tests.rs:473`).
- `test_cached_layout_string_unknown_triple_returns_none` (`tests.rs:490`).
- `test_prune_dead_externals_drops_only_unused_declares` (`post_link.rs:85`).
- Verify-fail : `test_verify_module_block_without_terminator_returns_error`
  + happy path (`compiler/pipeline.rs`, module `tests`, ajoutés le
  2026-07-04) — le gate est désormais partagé par tous les chemins
  (finding #1), donc tester le helper couvre chaque entrée.
- `ensure_parent_dir` : trois tests ajoutés le 2026-07-04
  (`compiler/emit.rs`, module `tests`) — no-op nom nu, no-op parent `.`,
  création d'une chaîne parente manquante.

Restent OUVERTS (signalés, non fixés) :
- `RuntimeLibNotFound` exercé via l'entrée `compile_hir_to_binary` : le
  court-circuit existe (`emit.rs:49-51`) mais son cas d'erreur dépend de
  l'état du disque / des staticlibs installées — un test unitaire serait
  flaky ; `verify_runtime_libs_available` reste testé en isolation dans
  `lib_lookup.rs` uniquement pour le suffixe de lib, pas pour le cas
  « introuvable ».
- Tests fichier e2e de `compile_hir_to_object` / `compile_hir_to_asm` /
  `compile_hir_to_bitcode_file` : toujours absents des tests unitaires
  du crate (le corpus CLI `--emit` les exerce end-to-end).

---

## 7. Points sains vérifiés (pour calibrer — ne PAS « corriger »)

Honnêtement, sur ce périmètre, la majorité du code est solide. À ne pas toucher :

- **Aucun `.unwrap()`/`panic!`/`unreachable!`/`todo!` en production** sur tout le périmètre (les seuls `.unwrap()` sont en `#[cfg(test)]`). CONV-021/023 respectés.
- **Propagation d'erreurs propre** : chaque `map_err` route vers un factory `error::msg::*` typé ; aucun `format!` multi-ligne inline au site (CONV-008). Le seul `eprintln!` (target.rs:66) est un warning host-arch légitime, pas une erreur avalée.
- **Le seul `unsafe`** (post_link.rs:70) est correctement justifié par une SAFETY concrète et vraie (finding #4 ne conteste que l'absence de test, pas la sûreté).
- **Pas de `Span::dummy()` en prod** (CONV-024) ; les `Span::dummy()` sont en tests.
- **`Default::default()` bien utilisé** dans les fixtures HIR (`..Default::default()`, CONV-026) au lieu d'énumérer les champs d'analyse.
- **Caches `OnceLock`/`Once`** (host_simd, host_triple, host_cpu_attrs, init backends) bien conçus, idempotents, justifiés par des mesures de perf documentées.
- **`from_u8` sature à O3** au lieu de rejeter (config.rs:31) — choix CLI documenté et **testé** (cas happy + saturation). Modèle.
- **Le gating CPU-host vs cross-target** (`host_tuned_cpu_attrs`, pipeline.rs:206-212 ; miroir emit.rs:140-151) est correct et bien commenté : il évite un `SIGILL` sur cible étrangère. Sûreté correctement raisonnée.
- **Pas de fichier > 450 lignes prod** : labels.rs (36 KB) est une table de constantes (allowlist organique CONV-017) ; les autres sont courts.
- **Pas de `match &kind` hors dispatcher**, pas de walker HIR, pas de fait dérivé du shape ici (ce périmètre est de l'orchestration pure, pas du lowering) — CONV-001/002 non applicables/respectés.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Risque régression du fix |
|---|---------|---------------|----------|--------------------------|
| 1 | `module.verify()` absent des 4 sorties non-bitcode (binary/ir/object/asm) → IR invalide-mais-linkable atteint lld silencieusement | emit.rs:42-160, bitcode_link.rs | **S2** | Faible (verify déjà OK ailleurs ; corpus pass = test) |
| 2 | `cached_layout_string` : Mutex empoisonné = cache no-op permanent ; échec triple = data layout absent (downgrade ABI i64 align 4) avalé | lib.rs:133-187 | **S3** | Faible (chemin nominal inchangé) |
| 5 | `link_with_stdlib`/`merge_bitcodes` divergent de `prepare_user_module` (ni pin, ni prune, ni internalize, ni verify) | bitcode_link.rs:34-90 vs pipeline.rs:54-85 | **S3** | Faible (doc ou factorisation pure) |
| 6 | Aucun test de cas d'erreur sur l'orchestration (verify-fail, blob corrompu, RuntimeLibNotFound via entrée, pin layout, prune, ensure_parent_dir) | tests.rs | **S3** | Nul (tests additifs) |
| 3 | `let _ =` sur `initialize_native` — erreur avalée, justification non testée | lib.rs:83-86 | **S4** | Nul (doc) |
| 4 | `unsafe f.delete()` sain mais invariant « prune ne touche aucun symbole vivant » non verrouillé par test | post_link.rs:54-72 | **S4** | Nul (test additif) |

**Conclusion.** Aucune merde mémoire, aucun double-free/UAF/leak sur ce périmètre (l'orchestration ne manipule pas de pointeurs Axle, et le seul `unsafe` est sain). Le finding qui compte est le #1 : la garantie de validité IR que le projet revendique (`module.verify()` comme garde anti-miscompile) n'est réellement appliquée que sur `--emit=bitcode`, pas sur le binaire de production. Le rendre uniforme via `prepare_user_module` est la correction la plus rentable et strictement iso-sémantique pour un programme valide.

---

## Re-vérification du 2026-07-04 (HEAD `ad2658d1`)

- **#1 RÉSOLU** (verify uniforme via `prepare_user_module`, message
  `module_verify_failed`, tests du helper ajoutés ce jour).
- **#2 RÉSOLU pour le lock empoisonné, OUVERT pour l'échec de
  résolution avalé** dans `pin_module_layout` (`lib.rs:146-149`) —
  hors périmètre de modification de ce sweep, recommandation d'origine
  maintenue.
- **#3 RÉSOLU** (doc de l'invariant landée, swallow conservé comme
  recommandé).
- **#4 RÉSOLU** (test `post_link.rs:85` verrouille l'invariant SAFETY).
- **#5 RÉSOLU** (divergence documentée comme intentionnelle,
  `bitcode_link.rs:23-32`).
- **#6 RÉSOLU en majorité** ; restent ouverts : cas `RuntimeLibNotFound`
  via l'entrée binaire (flaky en unitaire), tests fichier unitaires
  object/asm/bitcode_file (couverts e2e par le corpus CLI).
