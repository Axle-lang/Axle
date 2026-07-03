# Audit — `axle_sema::hir_builder` (orchestration de tête, tables d'ids, narrowing)

**Thématique** : orchestration du builder AST→HIR ; table des ids/types (écriture‑une‑fois + freeze) ; points d'entrée single‑crate / workspace ; passes de narrowing (null / type / scope) ; synthèse de destructeurs.
**Sévérité dominante** : S2 (cohérence d'orchestration et exhaustivité de collecte). Aucun S1 confirmé sur le périmètre.
**Risque de régression des corrections proposées** : faible — toutes iso‑sémantiques (un câblage manquant aligné sur le chemin frère, deux matches rendus exhaustifs, des helpers/tests). Une recommandation (synth_dtor + héritage) est explicitement signalée comme **non‑iso‑sémantique** et laissée hors application.

Périmètre lu intégralement : `mod.rs`, `tables.rs`, `declaration_visitor.rs`, `exports.rs`, `synthesis.rs`, `synth_dtor.rs`, `null_propagate.rs`, `null_scope.rs`, `type_propagate.rs`, `type_scope.rs`, `scope.rs`. Lectures de contexte (hors périmètre, pour tracer les invariants) : `pipeline/orchestrate.rs`, `ctx/lower_ctx.rs`, `passes/preregister_ids.rs`, `passes/field_layouts.rs`, `type_def/class.rs`, `axle_hir::program`, `axle_common::node_id`.

> **Re-vérification 2026-07-04 (HEAD ad2658d1)** : les 5 findings sont **RÉSOLUS** sur HEAD. F4 l'a été par le chaînage OO des destructeurs (commit `f10060dd`), F1–F3/F5 par les correctifs d'orchestration du sprint. Preuves fichier:ligne dans le bloc *Statut* de chaque finding. `synth_dtor.rs` est devenu le dossier `synth_dtor/{mod.rs, field_cleanup.rs}`.

---

## Finding 1 — `build_workspace_with_opts` ne propage pas `strict_error_model` au `ctx` (le chemin single‑crate, lui, le fait)

**Le fait.**
`build_hir_with_opts` recopie les six champs d'options sur le `ctx` :

```rust
// mod.rs:241-246
ctx.is_stdlib_module   = opts.is_stdlib_module;
ctx.inline_trivial     = opts.inline_trivial;
ctx.simd_capabilities  = opts.simd_capabilities;
ctx.require_main       = opts.require_main;
ctx.strict_error_model = opts.strict_error_model;   // ← présent ici
build_with_ctx(ast, ctx, opts.profiler)
```

Le chemin workspace en recopie **cinq sur six** — `strict_error_model` est oublié :

```rust
// mod.rs:277-280
ctx.is_stdlib_module  = opts.is_stdlib_module;
ctx.inline_trivial    = opts.inline_trivial;
ctx.simd_capabilities = opts.simd_capabilities;
ctx.require_main      = opts.require_main;
// (pas de ctx.strict_error_model = opts.strict_error_model)
```

`ctx.strict_error_model` reste donc à son défaut `false` (`lower_ctx.rs:139`).

**Pourquoi c'est un risque ou un bug.**
À l'aval, l'orchestrateur calcule `program.strict_error_model = self.ctx.strict_error_model || !self.ctx.is_stdlib_module` (`orchestrate.rs:162‑163`). Pour du code utilisateur (`is_stdlib_module == false`) le `||` force déjà le modèle strict, donc le bug est **masqué** sur le chemin nominal. Il ne devient observable que pour un build **workspace de stdlib** avec opt‑in explicite (`AnalyzeOptions::for_stdlib_with(meta).with_strict_error_model(true)`) — le `for_stdlib*` met `is_stdlib_module = true` et l'opt‑in serait silencieusement perdu : E0005 ne se déclencherait pas alors que l'appelant l'a demandé. C'est une divergence de comportement entre deux points d'entrée qui prétendent « configurer la passe exactement comme l'autre » (cf. la doc de `build_workspace_with_opts`, mod.rs:265). Le `profiler` est passé séparément, donc l'oubli est bien spécifiquement `strict_error_model`.

**Correction/durcissement proposé (iso‑sémantique).**
Ajouter la ligne manquante dans `build_workspace_with_opts` (alignement strict sur `build_hir_with_opts`) :

```rust
ctx.strict_error_model = opts.strict_error_model;
```

Mieux : extraire un seul constructeur `LowerCtx::from_opts(&opts)` que les **deux** entrées appellent, pour que ce genre d'oubli ne puisse plus se produire (les deux blocs sont identiques à ce champ près). C'est le remède durable contre la dérive « j'ajoute un champ d'options et j'oublie un des deux call sites ».

**Sévérité** : S2 (bug de configuration latent, masqué sur le chemin nominal mais réel pour la combinaison workspace+stdlib+opt‑in).

> **Statut 2026-07-04 — RÉSOLU** (le remède durable recommandé a été appliqué). `ctx_from_opts(&opts)` (`hir_builder/mod.rs:237-248`) est l'unique constructeur du `LowerCtx` : il recopie les six champs, dont `ctx.strict_error_model = opts.strict_error_model;` (mod.rs:246), et son doc-comment nomme explicitement l'ancien mode de défaillance. Les trois entrées l'appellent : `build_hir_with_opts` (mod.rs:255), `build_hir_recovering_with_opts` (mod.rs:277), `build_workspace_with_opts` (mod.rs:297). L'oubli par call-site n'est plus possible.

---

## Finding 2 — `collect_referenced_types` (synthèse pré‑réservation) a un bras `_ => {}` non exhaustif sur `DeclarationKind`

**Le fait.**
`synthesize_user_class_bases` existe pour matérialiser **avant** `preregister_ids` toute classe stdlib référencée, faute de quoi une synthèse paresseuse pendant le lowering pousse sur `program.types` après que des `TypeId` utilisateurs ont été réservés, **décalant les indices** et cassant l'invariant `name → id` (doc détaillée, synthesis.rs:42‑67, 103‑121). Sa correction repose entièrement sur l'**exhaustivité** de `collect_referenced_types`, qui n'examine pourtant que deux variantes :

```rust
// synthesis.rs:178-202
for decl in &ast.declarations {
    match &decl.kind {
        DeclarationKind::Class(c) => { /* base, interfaces, members */ }
        DeclarationKind::Function(f) => { /* params, return, throws */ }
        _ => {}                       // ← Enum / TypeAlias / Struct / Variable / Use ignorés
    }
}
```

**Pourquoi c'est un risque ou un bug.**
Aujourd'hui un `struct`/`enum`/`type alias`/global qui référence une classe stdlib générique dans un champ (p.ex. `struct S { items: ArrayList<i32>; }` au niveau type) ne déclenche pas la matérialisation eager : la classe est synthétisée paresseusement pendant le lowering, exactement le scénario que cette fonction est censée fermer → décalage d'indices `program.types` → `IdTable[name]` pointe sur le mauvais slot → tout `new …` / `catch e : …` résout via le **mauvais TypeId** (corruption silencieuse de GEP/vtable, classe de bug la plus coûteuse — CONV‑001). Le `_ => {}` transforme l'ajout d'une future variante porteuse de références de types (ou l'extension des champs porteurs sur `Struct`) en régression **silencieuse** au lieu d'une erreur de compilation. C'est précisément l'esprit de CONV‑003 (pas de `_` prématuré masquant un futur variant) appliqué à un collecteur dont la complétude *est* la garantie de correction.

**Correction/durcissement proposé (iso‑sémantique).**
Rendre le `match` exhaustif en énumérant chaque `DeclarationKind` (les variantes sans référence de type — `Use`, `Variable` si on confirme qu'un global ne porte pas de type nommé à synthétiser — restent des bras vides **explicites**, ce qui documente le choix et fait échouer la compilation à l'ajout d'une variante). Si `Struct`/`Enum`/`TypeAlias` peuvent porter des champs/variantes typés par une classe stdlib, les router vers `push_type` comme `Class`/`Function`. Comportement runtime inchangé sur le corpus actuel (aucun sample n'expose le trou), mais le filet anti‑décalage devient complet.

**Sévérité** : S2 (latent : corruption d'indices possible dès qu'un type stdlib est référencé hors `Class`/`Function` ; aujourd'hui non exercé par les samples).

> **Statut 2026-07-04 — RÉSOLU.** `collect_referenced_types` (`synthesis.rs:188-258`) est exhaustif sur les 8 `DeclarationKind` : `Class`, `Function`, **`Struct`** (champs + méthodes), **`Trait`** (supertraits + méthodes), **`Enum`** (champs de variantes), **`TypeAlias`** (cible), **`Variable`** (type déclaré) routent tous vers `push_type` ; `Use` est un bras vide **explicite** documenté (synthesis.rs:254-257). Le commentaire en tête du match (synthesis.rs:180-187) verrouille l'intention : ajouter une variante casse la compilation au lieu de rouvrir le trou anti-décalage. Les helpers partagés `collect_fn_signature_types` / `collect_member_types` factorisent la marche des signatures.

---

## Finding 3 — Divergence de filtrage `is_synthetic()` : `walk_declarations` saute les décl. synthétiques, les chemins de synthèse / d'export ne le font pas

**Le fait.**
`walk_declarations` (le walker partagé par `preregister_ids` et `lower_declarations`) saute toute déclaration dont l'`id` est synthétique :

```rust
// declaration_visitor.rs:76-79
for decl in &ast.declarations {
    if decl.id.is_synthetic() { continue; }   // (NodeId == u32::MAX)
    match &decl.kind { … }
}
```

En revanche `synthesize_user_class_bases` / `collect_referenced_types` (synthesis.rs:76, 178) et `record_exports` (orchestrate.rs:260) itèrent `ast.declarations` **sans** ce filtre. Vérification faite : aucun code du dépôt ne construit aujourd'hui de `Declaration` à `NodeId::synthetic()` (`grep NodeId::synthetic()` → zéro hit hors `node_id.rs`), donc la branche `continue` est, à ce jour, morte.

**Pourquoi c'est un risque ou un bug.**
Le filtre encode un contrat (« les décl. synthétiques de méthodes de classe doivent être sautées car HIR lower les méthodes directement depuis `ClassMember::Method` », declaration_visitor.rs:4‑8). Le jour où ce mécanisme de ré‑injection est (ré)introduit, les passes de réservation/lowering sauteront ces décl. tandis que la synthèse de bases, la collecte de types et `record_exports` les traiteront — ré‑exportant une méthode comme fonction top‑level, ou ré‑déclenchant une matérialisation. Désynchronisation classique entre passes qui prétendent voir le même AST. C'est une bombe à retardement de cohérence, pas un bug actif.

**Correction/durcissement proposé (iso‑sémantique).**
Centraliser l'itération filtrée : faire en sorte que `synthesize_user_class_bases`, `collect_referenced_types` et `record_exports` consomment la **même** vue que `walk_declarations` (p.ex. un itérateur partagé `non_synthetic_declarations(ast)` sur `ast.declarations`). Comportement actuel strictement inchangé (le filtre est un no‑op aujourd'hui), mais l'invariant « un seul critère de sélection des décl. » devient mécanique. Variante minimale : si la ré‑injection synthétique est définitivement abandonnée, supprimer la branche morte et sa doc plutôt que la laisser mentir — mais l'unification est préférable car elle protège la réintroduction future.

**Sévérité** : S3 (cohérence/maintenance ; latent, sans effet sur le corpus actuel).

> **Statut 2026-07-04 — RÉSOLU** (l'unification recommandée a été appliquée). L'itérateur filtré partagé existe : `non_synthetic_declarations(ast)` (`declaration_visitor.rs:66-70`, doc 59-65 qui cite exactement les passes concernées). Consommé par `walk_declarations` (declaration_visitor.rs:81), `synthesize_imports` (synthesis.rs:22), `synthesize_user_class_bases` (synthesis.rs:76), `collect_referenced_types` (synthesis.rs:188) **et** `record_exports` (`pipeline/front.rs:90`). Un seul critère de sélection des déclarations, mécaniquement partagé.

---

## Finding 4 — `synth_dtor` libère les champs hérités (couche aplatie) ; héritage multi‑niveaux explicitement « hors scope » mais sans garde

**Le fait.**
`synth_dtor::run` itère `HirTypeDef::Class.fields` pour décider quels champs libérer (synth_dtor.rs:138‑145, 212‑222). Or `Class.fields` est la **couche aplatie base‑d'abord** (`type_def/class.rs:34` `prepend_base_fields` → `flatten_inherited_layout`). Le destructeur synthétisé d'une sous‑classe libère donc aussi les champs heap **hérités** de la base. Le module documente la limite : « Multi‑level inheritance is out of scope here » (synth_dtor.rs:28).

**Pourquoi c'est un risque ou un bug.**
Vérifié côté codegen : aucun chaînage automatique des destructeurs de base (`grep base.*dtor` dans `axle_codegen` → zéro ; un seul site `Destructor` dans `functions/emit_body.rs`). Sur le chemin nominal, codegen n'invoque que **le** destructeur du type le plus dérivé — donc les champs hérités sont libérés **une seule fois** : pas de double‑free dans ce chemin. Deux risques subsistent néanmoins :
1. **Comportement silencieusement amputé** : si la base déclare un destructeur *explicite* avec de la logique propre (au‑delà du free de champs), cette logique n'est jamais exécutée pour une instance de sous‑classe (la sous‑classe a son propre dtor synthétisé, et `plan_for_class` ne le génère que si la sous‑classe n'a pas de dtor explicite — mais l'`explicit` set est par‑classe, donc le dtor explicite de la *base* n'empêche pas la synthèse côté sous‑classe).
2. **Fragilité face à un futur chaînage** : si codegen se met un jour à chaîner base→dérivé (comportement attendu d'un destructeur OO classique), la libération des champs hérités par les **deux** dtors devient un double‑free franc (S1).

**Correction/durcissement proposé.** *(Attention : non strictement iso‑sémantique — à ne PAS appliquer sans décision d'architecture, signalé tel quel.)*
Faire libérer à `synth_dtor` uniquement les **champs propres** de la classe (exclure le préfixe hérité, dont la longueur est connue via `field_layouts[base]`), et confier la libération des champs hérités au destructeur de la base via un chaînage explicite. Cela rend la passe correcte pour l'héritage multi‑niveaux et neutralise le double‑free latent. Tant que ce chaînage n'existe pas, l'alternative iso‑sémantique est purement défensive : ajouter un `debug_assert!`/commentaire de garde rappelant que la libération aplatie n'est sûre **que** parce que codegen n'invoque pas le dtor de base — pour que la corrélation des deux invariants soit visible au point de lecture (CONV‑029).

**Sévérité** : S2 (latent : amputation silencieuse de logique de dtor de base aujourd'hui ; bascule en S1 double‑free si codegen chaîne un jour les dtors).

> **Statut 2026-07-04 — RÉSOLU** (commit `f10060dd` : la recommandation non-iso-sémantique a été tranchée côté architecture et livrée intégralement). Le module est devenu `synth_dtor/{mod.rs, field_cleanup.rs}` :
> - **Champs propres seulement** : `plan_for_class` saute le préfixe hérité via `.skip(own_from)` (longueur aplatie de la base, `synth_dtor/mod.rs:283-299`), l'index de layout aplati étant conservé pour le GEP.
> - **Chaînage derived-before-base** : `base_dtor_chain_stmt` (mod.rs:351-371) émet un `StackDtor { class: base, ptr: this }` (dtor-only, pas de free) vers le plus proche ancêtre à dtor (`nearest_dtor_base`, borné par `MAX_INHERITANCE_DEPTH`, mod.rs:145-155).
> - **Le risque n°1 du finding (logique du dtor explicite de base jamais exécutée) est fermé** : les dtors explicites gagnent le chaînage en fin de corps, de façon idempotente (mod.rs:191-219) ; une sous-classe POD d'une base à dtor reçoit un dtor chain-only (fermeture transitive `all_dtors`, mod.rs:126-139).
> - **Verrouillé par tests** : `test_run_subclass_frees_own_fields_only_then_chains`, `test_run_pod_subclass_of_dtor_base_gets_chain_only_dtor`, `test_run_explicit_dtor_gains_base_chain_and_is_idempotent` (mod.rs:640-737) + samples `memory/base_dtor_runs_for_subclass.axle` et `memory/inherited_owned_field_freed_once.axle` (anti-double-free).

---

## Finding 5 — `eval_global_const` infère silencieusement `T::I32` pour un global mal formé, après diagnostic

**Le fait.**
Sur global sans initialiseur ou avec initialiseur non‑constant, `preregister_ids` émet le diagnostic puis retourne un placeholder typé `I32` :

```rust
// preregister_ids.rs:340-349 (et 403-410)
ctx.err(SemanticError::global_requires_const_initializer(&v.name, span));
(declared.unwrap_or(axle_hir::HirType::I32), HirConstValue::Int(0))
```

**Pourquoi c'est un risque ou un bug.**
Le diagnostic est bien émis (la compilation échouera), donc le placeholder n'atteint jamais codegen — le commentaire le dit (preregister_ids.rs:326‑328). Ce n'est **pas** une erreur masquée au sens CONV‑021/023 (rien n'est avalé). Le seul angle de critique : le placeholder est inscrit dans `IdTable`/`globals` avec un type fabriqué, et d'autres diagnostics du même passage (p.ex. un usage de ce global ailleurs) le verront comme `I32`, pouvant produire un **second** diagnostic trompeur (« attendu I32 ») en cascade. C'est une dégradation de qualité de diagnostic, pas une faille de sûreté.

**Correction/durcissement proposé (iso‑sémantique).**
Pour un global déjà erroné, utiliser `declared.unwrap_or(HirType::Error)` plutôt que `I32`, afin que les usages aval se taisent (la plupart des checks court‑circuitent sur `HirType::Error`) au lieu d'émettre des erreurs en cascade. À valider contre les samples `compile_fail` qui pourraient asserter le message exact ; si un sample dépend de la cascade `I32`, conserver tel quel. Strictement, c'est une amélioration de diagnostic — calibré ici comme info.

**Sévérité** : S4 (qualité de diagnostic ; aucun impact sûreté).

> **Statut 2026-07-04 — RÉSOLU.** Les deux sites de placeholder utilisent `HirType::Error` : `declared.unwrap_or(axle_hir::HirType::Error)` (`preregister_ids.rs:354`, initialiseur absent) et `declared.cloned().unwrap_or(T::Error)` (`preregister_ids.rs:417`, initialiseur non-constant), chacun avec le commentaire anti-cascade (« later uses … short-circuit on `HirType::Error` rather than emit a second, misleading "expected i32" cascade », preregister_ids.rs:350-352 et 414-415). Aucun sample `compile_fail` ne dépendait de la cascade `I32`.

---

## Axes audités jugés SAINS (pour éviter une « correction » destructrice)

- **Freeze / écriture‑une‑fois de `IdTable`** (`tables.rs`) : `assert!` (release+debug) sur chaque `insert_*` post‑freeze, couvert par 7 tests `#[should_panic]` (un par inserter). Le `freeze()` est appelé après `lower_all_crates`, avant toute passe lectrice (orchestrate.rs:129). `try_insert_*` consulte bien `local` **et** `base` pour le test de collision. **Ne pas toucher.**
- **Pas de `TypeId(0)` hors seeding (CONV‑025)** : aucune construction de `TypeId::new(0)` en chemin de production sur le périmètre ; `lookup_type_or_err` (lower_ctx.rs:293‑305) émet E0014 et retourne `None` au lieu de fabriquer le sentinelle, avec une doc explicite sur le danger. Les `TypeId::new(0)` présents sont tous en `#[cfg(test)]`. **Conforme.**
- **Ordonnancement node‑id de `synth_dtor`** : `freeze()` publie `next_node_id` (orchestrate.rs:316‑317), puis `synth_dtor` détache l'allocateur (`take_node_id_allocator`), mint les ids des corps de dtor, et **réécrit** le high‑water via `restore_node_id_allocator` (synth_dtor.rs:159, 186 ; queries.rs:131‑139). Les fonctions ajoutées prennent un `FunctionId = len` (push_function), aucun id existant ne se décale. **Correct.**
- **Discipline de pile des scopes** (`scope.rs`, `null_scope.rs`, `type_scope.rs`) : `pop` garde toujours la frame racine (`len() > 1`), `clear_*` balaie toutes les frames (soundness sur réassignation en frame imbriquée), `push`/`pop` équilibrés via les combinateurs `with_scope`/`with_*` de `LowerCtx`. Bonne couverture de tests (push/pop, shadowing, clear cross‑frame, reset). `scope.rs` n'utilise `last_mut()` qu'après `assert_invariant` + commentaire `// SAFETY:` justifiant l'absence de `None`. **Sain.**
- **Logique de narrowing null/type** (`null_propagate.rs`, `type_propagate.rs`) : la non‑propagation de `&&`‑négation (set disjonctif non représentable par un `NullScope` plat) est documentée et cohérente avec `bounds::propagate` ; le refus de narrower sur `obj.f != null` (pas d'identité stable sans preuve de pureté) est correct et testé. `negate_cmp` ne retourne `Eq/NotEq` croisés que pour ces deux ops (les autres no‑op, ce que le propagateur ignore de toute façon). **Sain.**
- **`ExportTable::resolve`** (`exports.rs`) : ordre fonctions→types→privé→manquant cohérent avec le commentaire ; distinction E0027/E0028 via `private_*`. **Sain.**
- **Dispatchers de visiteur** (`declaration_visitor.rs`) : `match &decl.kind` exhaustif sur les 8 `DeclarationKind`, aucun `_` — l'ajout d'une variante casse la compilation (CONV‑003 respecté). **Sain** (à opposer au Finding 2, qui est un collecteur libre, pas le dispatcher).

### Points mineurs non érigés en finding
- `preregister_ids::ty_name` (309‑322) est un petit mappeur type→`&'static str` local au site de diagnostic « global mismatch ». Il ne duplique pas `pretty::pretty_type` au sens CONV‑009 (pas de `{:?}`, pas de message multi‑ligne) — il sert à nommer une primitive dans un message factory‑isé. Acceptable ; à surveiller s'il se met à grossir.
- `LowerCtx` est volumineux mais c'est le carrier documenté (per‑program vs per‑function), pas un fichier > 450 lignes prod du périmètre. RAS CONV‑017 sur la tête (`mod.rs` ~328, `tables.rs` ~500 dont ~80 de tests, `synth_dtor.rs` ~500 dont ~180 de tests — sous le cap en lignes *de production*).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Iso‑sémantique | Action | Statut 2026-07-04 |
|---|---------|---------------|----------|----------------|--------|-------------------|
| 1 | `strict_error_model` non propagé au `ctx` (chemin workspace) | `mod.rs:277‑280` vs `mod.rs:245` | S2 | Oui | Ajouter la ligne ; factoriser `LowerCtx::from_opts` pour les 2 entrées | **RÉSOLU** — `ctx_from_opts` (mod.rs:237-248), 3 entrées câblées |
| 2 | `collect_referenced_types` non exhaustif (`_ => {}`) — trou anti‑décalage d'indices | `synthesis.rs:178‑202` | S2 | Oui | Énumérer chaque `DeclarationKind` ; bras vides explicites | **RÉSOLU** — match exhaustif 8 variantes (synthesis.rs:188-258) |
| 4 | `synth_dtor` libère les champs hérités ; héritage multi‑niveaux sans garde | `synth_dtor.rs:138‑145,212‑222,28` | S2 (→S1 si chaînage futur) | **Non** (recommandation) | Libérer les champs propres seulement + chaîner la base ; sinon `debug_assert!` de garde | **RÉSOLU** — `f10060dd` : champs propres + chaîne `StackDtor` (synth_dtor/mod.rs) |
| 3 | Divergence filtre `is_synthetic()` entre walker et chemins synthèse/export | `declaration_visitor.rs:77` vs `synthesis.rs:76,178` / `orchestrate.rs:260` | S3 | Oui | Itérateur filtré partagé `non_synthetic_declarations(ast)` | **RÉSOLU** — `non_synthetic_declarations` (declaration_visitor.rs:66) partagé partout |
| 5 | Global mal formé inféré `I32` → diagnostics en cascade | `preregister_ids.rs:345,406` | S4 | Oui | Placeholder `HirType::Error` (valider samples `compile_fail`) | **RÉSOLU** — `HirType::Error` (preregister_ids.rs:354,417) |

**Note de calibration** : aucun S1 actif détecté sur ce périmètre. Le freeze/écriture‑une‑fois, l'absence de `TypeId(0)` hors seeding, l'ordonnancement node‑id et la discipline de pile des scopes sont solides et testés — ne pas les « durcir » au risque de casser des invariants déjà corrects.
