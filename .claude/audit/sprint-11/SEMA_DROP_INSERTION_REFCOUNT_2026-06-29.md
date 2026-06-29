# Sema — Drop Insertion & Refcount Balance Audit

**Date:** 2026-06-29
**Auditeur:** maintenance / memory-safety (consolidation, lecture seule)
**Scope:**
- `crates/axle_sema/src/hir_passes/drop_insertion/` — `mod.rs`, `handle_stmt.rs`, `walker_ops.rs`, `collectors.rs`, `emit_dec.rs`, `returns_fresh.rs`, `terminates.rs`
- `crates/axle_sema/src/hir_passes/refcount_balance.rs`
- Contexte lu : `axle_hir/src/visitor/{mod,rewrite}.rs` (squelette de descente), `.claude/docs/memory/runtime/destructors.md`, `tiers/shared-refcount.md`, `ownership/transitions.md`

**Sous-système :** insertion de drops + équilibrage de refcount — le cœur memory-safety. Objectif de l'audit : chaque sortie de flot de contrôle libère exactement une fois (zéro double-free, zéro fuite), et le refcount est équilibré sur chaque chemin d'aliasing.

---

## Résumé

Le sous-système est globalement **solide et soigneusement raisonné** : les chemins de sortie (fall-through, `Return`, `Throw`, `Break`/`Continue`, unwind via call stampé, blocs en position-valeur) sont couverts ; le modèle « single-owner collapse » (array/weak/enum) et « refcount one-for-one » (Shared) est cohérent ; l'exhaustivité des walks est garantie par le squelette `walk_stmt_rewrite` (aucun wildcard). Aucun `.unwrap()` / `panic!` / `Span::dummy()` en production. Le double-walk redouté (value-blocks vs sous-blocs en position-statement) est **évité** par construction : `rewrite_value_blocks_in_stmt` et `walk_stmt_rewrite` ont des ensembles de descente disjoints.

Restent **un point chaud potentiellement S1** (init par projection de champ sur un backing single-owner, non reconnu comme alias) et **deux dérives SSOT/doc** (prédicat inc/dec dupliqué textuellement ; doc qui ment sur l'inc d'argument d'appel).

| Sévérité | Compte | Nature |
|---|---|---|
| **S1** (double-free / fuite / corruption) | **1** | F1 (potentiel, à confirmer) |
| **S2** (logique / archi / drift) | **3** | F2, F3, F4 |
| **S3** (convention / dette / taille) | **5** | F5, F6, F7, F8, F9 |
| **S4** (nommage / idiome) | **4** | F10, F11, F12, F13 |

Verdict consolidation : **NEEDS WORK** — pas de double-free *prouvé*, mais F1 doit être tranché par un test (compile_pass/fail) avant de fermer, et F2/F3 sont des canaux de drift qui touchent directement la sûreté.

---

## Findings

### 🔴 [F1] (S1, à confirmer) — Init d'un backing single-owner par **projection de champ/index** non reconnue comme alias → double-free potentiel

**Fichiers :** `handle_stmt.rs:171-182` (chemin `is_heap_array`), `:205-213` (chemin `is_weak`), `:131-142` (chemin owning-enum) ; `register_owned_object_cleanup` `handle_stmt.rs:266-278`.

La détection d'alias pour les trois backings single-owner (`T[]`, `Weak<T>`, enum à payload `string`) passe **uniquement** par `peel_to_local` (`collectors.rs:253-259`), qui ne pèle que `Local` / `Cast` :

```rust
let is_alias = decl.init.as_ref()
    .and_then(peel_to_local)            // Local/Cast SEULEMENT
    .is_some_and(|src| self.owned_array_locals.contains(&src));
```

Or la passe **dual** `refcount_balance` (`resolve_pure_shared_source`, `refcount_balance.rs:282-296`) reconnaît explicitement les projections `Field` / `SafeField` / `Index` / `Deref` comme des **sources d'aliasing créant une nouvelle référence** — c'est précisément le cas testé `test_balance_shared_field_alias_emits_inc` (`let q = obj.shared`). Pour `Shared`, cette nouvelle référence est équilibrée par un `RefcountInc`.

Le problème : par symétrie, `let b = obj.buf` (où `obj.buf : T[]` est un champ tableau possédé) produit une liaison de type `Array{Dynamic}`. Dans `handle_variable_decl`, `is_heap_array(&decl.ty)` est vrai, `peel_to_local(obj.buf)` renvoie `None` (c'est un `Field`, pas un `Local`), donc `is_alias = false`, `moved_out` ne contient pas `b` (une **lecture** de champ n'est pas un move), `explicit_freed` non plus. **`b` est donc enregistré pour un `FreeArray`.** Mais le buffer `obj.buf` est *aussi* libéré par le destructeur synthétisé du conteneur (`destructors.md:11-19` : une classe possédant un champ `T[]` reçoit un `synth_dtor` qui le free). → **deux libérations du même buffer = double-free.**

Le même schéma s'applique à `let w = obj.weakField` (`HeapWeak`, double `WeakDec` → underflow du weak-count) et à `let e = obj.enumField` (double `DropEnumPayload`).

Pour `Shared`/`Nullable<Shared>` il n'y a **pas** de risque (refcount : la projection reçoit son `RefcountInc`, chaque alias garde sa dec). Le danger est confiné aux trois backings single-owner sans compteur.

**Reachability à trancher :** dépend de si sema autorise de lier un champ `T[]`/`Weak`/enum-possédé à un local *sans move* et en conservant le type possédant (et non un type emprunté). Le fait que le côté inc supporte délibérément `obj.shared` rend ce chemin **plausiblement atteignable**. Le commentaire `handle_stmt.rs:261-264` reconnaît d'ailleurs explicitement le danger « its `Field`/`Index` peeling would over-collapse a `let a = obj.buf` onto `obj`'s allocation » — mais ce raisonnement protège contre un *sur-collapse* via `OriginMap`, pas contre le *sous-collapse* (= non-reconnaissance comme alias) décrit ici.

**FIX :**
1. Ajouter un test `compile_pass` (anti-double-free, corpus `tests/samples`) : `let b = obj.buf` sur un champ `T[]` possédé, conteneur avec dtor synthétisé, exécution sous le harness d'intégration (un double-free y apparaît en `exit None`/SIGSEGV).
2. Si atteignable : soit sema rejette/emprunte cette liaison en amont (E05xx, le local est un *borrow* d'un `T[]` possédé), soit `handle_variable_decl` doit reconnaître une init en projection (`Field`/`Index`/`Deref`) d'un backing single-owner comme **non-possédante** (ne pas enregistrer de `FreeArray`/`WeakDec`/`DropEnumPayload`) — le conteneur en reste l'unique propriétaire.

---

### 🟠 [F2] (S2) — Prédicat inc-set / dec-set **dupliqué textuellement** entre deux modules → canal de drift double-free/fuite

**Fichiers :** `refcount_balance.rs:75-78` (`is_inc_balanced_shared`) et `handle_stmt.rs:156-157` (`is_strong_shared`, inline).

Les deux passes répètent, en prose, l'invariant capital : « The set of binding types this pass increments is kept exactly equal to the set of strong-refcount bindings `drop_insertion` decrements » (`refcount_balance.rs:35-46`) et « its `is_inc_balanced_shared` is the exact dual of `is_strong_shared` here » (`handle_stmt.rs:188-190`). Mais le prédicat lui-même est **copié à la main** dans deux fichiers de modules différents :

```rust
// refcount_balance.rs:75
fn is_inc_balanced_shared(ty) -> bool {
    matches!(ty, HirType::HeapShared(_))
        || matches!(ty, HirType::Nullable(i) if matches!(i.as_ref(), HirType::HeapShared(_)))
}
// handle_stmt.rs:156 (inline, non nommé)
let is_strong_shared = matches!(decl.ty, HirType::HeapShared(_))
    || matches!(&decl.ty, HirType::Nullable(i) if matches!(i.as_ref(), HirType::HeapShared(_)));
```

C'est exactement le pattern anti-drift que CONV-007/CONV-005 proscrivent (une vérité partagée existe **une fois**). Si quelqu'un ajoute une forme « shared-like » (p. ex. un nouveau wrapper `Atomic<T>`) d'un seul côté, l'inc et la dec divergent silencieusement → **soit double-free (dec sans inc), soit fuite (inc sans dec)**. Aucun watchdog ne couple les deux ; seule la prose les relie.

**FIX :** extraire un unique prédicat partagé — idéalement une méthode sur `HirType` dans `axle_hir` (p. ex. `HirType::is_strong_refcounted()`), consommée par les deux passes. Le côté dec (`emit_dec.rs:107-135`) re-dérive aussi la même taxonomie (Nullable<HeapOwned>, HeapShared, HeapWeak) ; centraliser tarit le canal.

---

### 🟠 [F3] (S2) — Dérive doc : `shared-refcount.md` affirme que `refcount_balance` incrémente les **arguments d'appel** vers un paramètre `Shared` — le code ne le fait pas (CONV-035/036)

**Fichiers :** `.claude/docs/memory/tiers/shared-refcount.md:88` vs `refcount_balance.rs:228-271`.

La doc :

> `hir_passes::refcount_balance` inserts a matching `RefcountInc(Local(src))` at every alias site : `let q = p`, `q = p` lvalue assignment, **and call argument passed to a `HeapShared` parameter**.

Or `rewrite_stmt` (refcount_balance) ne gère que **deux** sites : `VariableDecl` (alias d'init) et `Expression(Assign)` à cible `HirLValue::Local`. **Aucun** chemin n'ajoute de `RefcountInc` pour un `Shared` passé en argument d'appel. Le commentaire `handle_stmt.rs:189-192` perpétue la même affirmation (« a `Shared` passed `own` receives a balancing inc at the boundary »).

**Analyse de soundness :** en pratique le système **reste correct sans cet inc**, parce que (a) les paramètres ne sont *jamais* dec'd par le callee (`mod.rs:44-46` : « Bindings inherited from the function's parameters are not cleaned up ») — un param `Shared` est un emprunt ; et (b) si le callee *retient* l'argument (store dans un champ), c'est le store-de-champ qui incrémente, via `assignment/assign.rs::lower_assign` côté codegen (`shared-refcount.md:94`, **à confirmer** côté codegen, hors scope). Donc l'absence d'inc à l'argument est *voulue et correcte*, et la doc **ment**.

**FIX :** corriger `shared-refcount.md:88` et le commentaire `handle_stmt.rs:189-192` pour décrire l'état réel (param = emprunt non-dec'd ; rétention équilibrée par le store-de-champ côté codegen). Une doc qui ment sur l'équilibrage refcount est plus dangereuse qu'une absente (CONV-035).

---

### 🟠 [F4] (S2) — Calls qui throwent dans une **condition de boucle** non stampés pour l'unwind → fuite sur exception (asymétrie avec `If`)

**Fichier :** `handle_stmt.rs:373-400`.

Le `Throw`-stamping (`stamp_throwing_calls`, qui snapshot les cleanups owned-locals actifs pour l'edge d'unwind post-call, cf. `destructors.md:99-127`) est appliqué :
- sur la valeur de `Return` (`:316`), de `Throw` (`:368`), d'une init de `VariableDecl` (`:101`), d'un `Expression` (`:424`),
- et sur la **condition d'un `If`** (`:430`).

Mais **pas** sur la condition d'un `While` (`:373-376`), `DoWhile` (`:377-380`), `ForLoop` (`:381-396`, ni init-condition ni update), ni `ForOf` (`:397-400`). Si `while (g())` et que `g()` throw avec des owned-locals vivants et aucun `try` englobant, l'edge d'unwind n'a pas de stamp → codegen ne re-émet pas les cleanups → **fuite** (memory-safe, mais incohérent avec `If`, et viole l'intention « chaque site qui peut throw snapshot ses cleanups »).

**FIX :** ajouter `self.stamp_throwing_calls(&condition, span)` dans les arms `While`/`DoWhile`/`ForLoop`(condition + update)/`ForOf`(iterable), en miroir de l'arm `If`. (Ce n'est pas un double-free : l'edge unwind est disjoint du chemin normal — c'est purement une fuite à combler.)

---

### 🟡 [F5] (S3) — `Throw` ne hoiste pas un scratch *freeable* (contrairement à `Return`) → fuite sur le chemin `throw`

**Fichier :** `handle_stmt.rs:367-372`.

`handle_return` distingue trois cas (POD-hoist / scratch-freeable-hoist / skip-conservateur) et libère le maximum prouvablement sûr. Le `Throw`, lui, utilise uniquement `collect_locals(&throw.value)` comme skip-set (tous les reads) puis `emit_exit_decs` — il **saute toute liaison lue par la valeur throwée**, sans le chemin `reads_freeable_owning_binding` qui hoisterait un scratch passé en argument *emprunté*. Conséquence : `throw makeError(scratch)` (scratch = arg emprunté, qui ne peut aliaser l'objet exception) fuit `scratch` à chaque throw. Conservateur (memory-safe), mais asymétrique avec `Return` et documenté nulle part comme intentionnel.

**FIX :** soit appliquer le même `collect_exit_escaping_locals` + hoist au `Throw`, soit documenter explicitement que le `Throw` est volontairement plus conservateur (et pourquoi). (Note : le doc `mod.rs:41-42` dit « never the POD hoist » pour Throw — il ne mentionne pas l'absence du hoist scratch-freeable.)

---

### 🟡 [F6] (S3) — Recherche linéaire `local_tys` → O(n²) par fonction (les deux passes)

**Fichiers :** `emit_dec.rs:21-26` (`mk_dec_stmt`), `refcount_balance.rs:139-144` (`lookup_type`), et `mod.rs:207` / `walker_ops.rs:277` (constructions/extensions du `Vec`).

`local_tys` est un `Vec<(LocalId, HirType)>` parcouru par `.iter().find(...)` à chaque émission de dec (drop_insertion) et à chaque `VariableDecl`/`Assign` (refcount_balance). Pour une fonction à `n` locals avec `n` decs, c'est O(n²). Sur du code généré (stdlib monomorphisée, gros corps), c'est un coût caché.

**FIX :** indexer par `HashMap<LocalId, HirType>` (ou `Vec` indexé par `LocalId.0` puisque les ids sont denses et write-once). Conserver le `Vec` seulement si l'ordre d'append (`new_locals`) est requis — auquel cas garder un index parallèle.

---

### 🟡 [F7] (S3) — `mod.rs` porte de la **logique lourde** (CONV-019 : un `mod.rs` = câblage + re-exports)

**Fichier :** `drop_insertion/mod.rs`.

Décompte réel (frontière test = `#[cfg(test)] mod tests` à la ligne 408) : **~407 lignes de production**, donc **sous** le plafond CONV-017 (450, hors tests). Le « 900 → MUST split » du brief est mesuré sur le total *incluant* les ~493 lignes de tests ; au sens de CONV-017 le fichier **passe**.

En revanche `mod.rs` contredit CONV-019 : il héberge `run` (`:135`), `rewrite_function` (`:200`), la **définition complète du struct `Walker`** (`:263-369`, ~107 lignes avec doc) et les prédicats (`is_heap_array`, `is_drop_owned_object`, `is_returnable_pod`). C'est de la logique de pilotage, pas du câblage.

**FIX (organique, pas urgent) :** extraire `run` + `rewrite_function` + `Walker` (+ `ProgramTables`) dans un `driver.rs` (ou `walker.rs`), laisser `mod.rs` aux `mod`/`pub use` et aux prédicats partagés ; déplacer le gros bloc de tests dans un `tests.rs` frère pour la lisibilité (le total 900 nuit à la navigation même s'il est conforme).

---

### 🟡 [F8] (S3) — Les value-blocks dans l'**initialiseur d'un for-init** ne sont pas atteints → fuite rare

**Fichiers :** `rewrite.rs:243-244` (`ForLoop` est dans la liste no-op de `rewrite_value_blocks_in_stmt`), `handle_stmt.rs:389-393` (le for-init est routé via `handle_stmt`, qui n'appelle pas `rewrite_value_blocks`).

Pour `for (let n = match k { … }; …; …)`, le bloc d'arm `match` dans l'init du for n'est jamais passé à `rewrite_block` : `rewrite_value_blocks_in_stmt(ForLoop)` est un no-op, et le routage manuel de l'init (`handle_stmt.rs:389-393`) appelle `handle_stmt` → `handle_variable_decl`, qui ne descend pas dans les value-blocks de l'init. Une liaison possédante déclarée dans cet arm n'obtient pas son cleanup → fuite (rare, memory-safe ; symétrique avec l'omission `Synchronized.lock`/`ForOf.iterable` déjà documentée en `rewrite.rs:236-242`).

**FIX :** dans l'arm `ForLoop` de `handle_stmt`, après `s.init.take()`, appeler `rewrite_value_blocks_in_stmt`/`rewrite_value_blocks` sur l'init avant `handle_stmt`, ou aligner sur la stratégie d'omission documentée et l'inscrire dans le commentaire.

---

### 🟡 [F9] (S3) — Deux `mk_dec_stmt` homonymes à sémantiques différentes → confusion

**Fichiers :** `refcount_balance.rs:167-180` (forge un `RefcountDec` *uniquement*, pour la dec du vieux référent d'un `q = p`) vs `emit_dec.rs:14-147` (sélectionne la **forme** de cleanup : `DropEnumPayload`/`DropArray`/`StackDtor`/`FreeArray`/`DropOwnedObject`/`WeakDec`/`RefcountDec`).

Même nom, deux responsabilités très différentes, dans deux passes voisines manipulant les mêmes concepts. Risque de méprise lors d'une maintenance future.

**FIX :** renommer celui de `refcount_balance` en `mk_refcount_dec_stmt` (il ne forge que des `RefcountDec`).

---

### 🟢 [F10] (S4) — `is_drop_owned_object` re-dérivé dans `emit_dec`

`mod.rs:127-133` définit `is_drop_owned_object` (`HeapOwned` | `Nullable<HeapOwned>`). `emit_dec.rs:107-111` recalcule la même condition `Nullable<HeapOwned>` inline pour décider `nullable`. Centraliser (réutiliser le prédicat ou exposer un helper qui renvoie aussi le flag `nullable`).

### 🟢 [F11] (S4) — Un futur `HirStmtKind` introducteur-de-liaison passerait silencieusement sans cleanup

`handle_stmt.rs:421` route l'arm `other =>` vers `walk_stmt_rewrite` (exhaustif, sans wildcard) — ce qui garantit la **descente** mais pas l'**enregistrement de cleanup**. Si un nouveau `HirStmtKind` introduisait une liaison possédante (aujourd'hui seul `VariableDecl` le fait), le build ne casserait pas et la liaison fuirait/ne serait pas drop. Inhérent au design ; à documenter comme invariant (« seul `VariableDecl` introduit une liaison nettoyable ») pour qu'un ajout futur soit conscient.

### 🟢 [F12] (S4) — `defuse_realiased_assigns` walk l'expression entière, y compris des value-blocks déjà traités

`handle_stmt.rs:60-85` lance `AssignPairs` sur toute l'expression du statement, incluant les assigns nichés dans des value-blocks déjà rewrités par `rewrite_value_blocks_in_stmt`. `deregister_cleanup` touche des sets *globaux* (`owned_array_locals`, …) non scopés ; pour une liaison de bloc interne déjà sortie de scope c'est inoffensif (la dec est déjà émise), mais le retrait du set global pourrait dé-collapser un alias ultérieur du même id. Edge improbable ; à surveiller si la portée des value-blocks évolue.

### 🟢 [F13] (S4) — `peel_to_local` vs `resolve_pure_shared_source` : deux pèleurs proches non factorisés

`collectors.rs:253-259` (Local/Cast) et `refcount_balance.rs:282-296` (Local/Cast/Field/SafeField/Index/Deref). Volontairement différents (le second accepte les projections), mais la divergence est précisément ce qui fonde F1 ; documenter le contraste au même endroit aiderait (« le côté single-owner ne pèle PAS les projections — c'est intentionnel SSI sema interdit la liaison de champ possédé »).

---

## Doublons

| # | Duplication | Emplacements | Reco |
|---|---|---|---|
| D1 | Prédicat strong-refcounted (HeapShared \| Nullable<HeapShared>) | `refcount_balance.rs:75-78`, `handle_stmt.rs:156-157`, re-dérivé `emit_dec.rs:136` | **F2** — un seul `HirType::is_strong_refcounted()` partagé |
| D2 | `is_drop_owned_object` (HeapOwned \| Nullable<HeapOwned>) | `mod.rs:127-133` vs inline `emit_dec.rs:107-111` | **F10** — réutiliser le prédicat |
| D3 | `mk_dec_stmt` homonyme | `refcount_balance.rs:167` vs `emit_dec.rs:14` | **F9** — renommer le premier |
| D4 | Pèleurs d'alias | `peel_to_local` (collectors) vs `resolve_pure_shared_source` (refcount_balance) | **F13** — divergence intentionnelle, à documenter conjointement |
| D5 | Collecteurs `HirVisit` quasi-identiques (un champ + un walk) | `LocalCollector`, `TransitionConsumedCollector`, `ExplicitFreeCollector`, `MovedOutCollector`, `AssignPairs` (collectors.rs) ; `CallIdCollector` (walker_ops.rs) | acceptable (chacun a sa logique de filtre) ; pas de factorisation forcée |

Aucune duplication ne justifie à elle seule un refactor lourd, **sauf D1** qui est un risque memory-safety direct (F2).

---

## Fichiers trop longs / découpage

Décompte **production** (frontière `#[cfg(test)] mod tests`), vs plafond CONV-017 = 450 lignes hors tests :

| Fichier | Total | Tests (≈) | **Production (≈)** | CONV-017 |
|---|---|---|---|---|
| `mod.rs` | 900 | 493 (408→900) | **407** | ✅ (mais CONV-019, cf. F7) |
| `refcount_balance.rs` | 604 | 307 (298→604) | **297** | ✅ |
| `handle_stmt.rs` | 493 | 55 (439→493) | **438** | ✅ (proche du plafond — à surveiller) |
| `walker_ops.rs` | 385 | 0 | **385** | ✅ |
| `collectors.rs` | 339 | 55 (285→339) | **284** | ✅ |
| `returns_fresh.rs` | 199 | 106 | **93** | ✅ |
| `emit_dec.rs` | 148 | 0 | **148** | ✅ |
| `terminates.rs` | 80 | 52 | **28** | ✅ |

**Constat important :** la prémisse du brief (« mod 900 → MUST split, refcount 604, handle_stmt 493 → split ») est mesurée sur le **total incluant les tests**. Au sens de CONV-017 (production hors `#[cfg(test)]`), **aucun fichier ne dépasse 450**. Pas de découpage *obligatoire*.

Recommandations *organiques* (lisibilité/navigation, non bloquantes) :
1. **`mod.rs`** : extraire `Walker` + `run` + `rewrite_function` + `ProgramTables` dans `driver.rs`/`walker.rs` (CONV-019, **F7**) ; déplacer le bloc de tests (493 l.) vers `mod_tests.rs` frère. Le total 900 nuit à la navigation même conforme.
2. **`handle_stmt.rs`** : production à **438** lignes, à ~12 du plafond. Le prochain ajout de chemin de cleanup le fera basculer. Pré-découper `handle_variable_decl`/`register_owned_object_cleanup` (la partie « ownership reasoning ») vers un `variable_decl.rs` anticiperait le dépassement.
3. **`refcount_balance.rs`** : test-bulk (307 l.) extractible en frère ; production saine.

---

## Centralisation / SSOT

1. **Prédicat strong-refcounted (D1/F2)** — le plus critique. La taxonomie « ce qui reçoit un `RefcountInc` » DOIT être l'unique dual de « ce qui reçoit un `RefcountDec` ». Aujourd'hui : trois copies (`refcount_balance.rs:75`, `handle_stmt.rs:156`, `emit_dec.rs:136`). Cible : une méthode sur `HirType` dans `axle_hir`, consommée partout. C'est un **canal de double-free/fuite** dès qu'un nouveau type shared-like apparaît, sans aucun watchdog pour coupler les côtés.

2. **Taxonomie de cleanup** — `is_heap_array`, `is_drop_owned_object`, le test `HeapWeak`, le test owning-enum, et la sélection de forme dans `emit_dec` constituent une seule classification de « comment un local possédant se libère ». Elle est aujourd'hui éparpillée entre `mod.rs` (prédicats), `handle_stmt.rs` (enregistrement) et `emit_dec.rs` (émission), avec des re-dérivations. Un enum unique `OwnedCleanupKind` calculé une fois (à l'enregistrement) et lu à l'émission supprimerait la double-classification register/emit et l'écart possible entre les deux phases.

3. **Doc (F3)** — `shared-refcount.md:88` et le commentaire `handle_stmt.rs:189-192` affirment un inc d'argument d'appel qui n'existe pas. À aligner sur le code (CONV-035/036). Pas de littéral/constante hardcodé problématique repéré par ailleurs (les spans, ids, types passent par les newtypes ; aucun `Span::dummy()`/`TypeId::new(0)` en prod).

---

## Synthèse priorisée

**À traiter avant de fermer le sprint :**

1. **F1 (S1, à confirmer) — DOUBLE-FREE potentiel** sur `let b = obj.buf` / `obj.weakField` / `obj.enumField` (init par projection d'un backing single-owner, non reconnue comme alias par `peel_to_local`). Action : **écrire le test compile_pass/intégration** (un double-free y sort en `exit None`/SIGSEGV) pour trancher la reachability ; si atteignable, ne pas enregistrer de cleanup pour une init en projection de champ possédé.

2. **F2 (S2) — SSOT du prédicat inc/dec.** Extraire `HirType::is_strong_refcounted()` unique. Canal de drift memory-safety direct, sans watchdog. Faible coût, fort gain.

3. **F3 (S2) — Doc qui ment** sur l'inc d'argument d'appel. Corriger `shared-refcount.md:88` + commentaire `handle_stmt.rs:189-192` (le système est correct *parce que* les params ne sont pas dec'd, pas grâce à un inc d'argument).

4. **F4 (S2) — Fuite sur unwind** depuis une condition de boucle. Ajouter `stamp_throwing_calls` aux arms `While`/`DoWhile`/`ForLoop`/`ForOf`, en miroir de `If`.

**Dette à planifier (non bloquant) :**

5. **F6 (S3)** — O(n²) `local_tys` → `HashMap`/`Vec` indexé.
6. **F7 (S3)** — `mod.rs` logique → `driver.rs` (CONV-019) ; **F8** — value-blocks de for-init ; **F5** — hoist scratch sur `Throw`.
7. **F9–F13 (S4)** — nommage `mk_dec_stmt`, re-dérivations de prédicats, doc des pèleurs.

**Points vérifiés sains (à conserver tels quels) :**
- Couverture des sorties de flot : fall-through, `Return` (3 cas + hoist), `Throw`, `Break`/`Continue` (plancher de boucle correct), unwind via call/alloc stampé, blocs en position-valeur (`match`-arm). ✓
- **Pas de double-walk** : `rewrite_value_blocks_in_stmt` (positions-valeur) et `walk_stmt_rewrite` (sous-blocs statement) sont disjoints ; vérifié sur le squelette `visitor/rewrite.rs`. ✓
- Équilibrage refcount `q = p` (inc-avant-dec, self-assign net-neutre, alias-de-champ inc'd, fresh-alloc non inc'd) : raisonné sain. ✓
- Collapse single-owner (array/weak/enum) vs slot-par-alias (Shared) : cohérent avec `shared-refcount.md`. ✓
- For-init enregistré dans le scope englobant (libéré une fois après la boucle, survit à `break`). ✓
- Transfert d'ownership en sortie (tail/`return` d'un local possédé) : pas de dec → caller hérite du compte. ✓ (tests `test_block_yielding_owned_local_emits_no_dec`).
- Exhaustivité des walks : `walk_stmt_rewrite` sans wildcard ⇒ un nouveau `HirStmtKind` casse le build (descente). ✓
- Hygiène : zéro `.unwrap()`/`panic!`/`unreachable!`/`Span::dummy()`/`TypeId::new(0)` en production ; `debug_assert!` (emit_dec.rs:76) toléré par CONV-023. ✓
