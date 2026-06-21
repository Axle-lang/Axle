# Audit — `axle_sema::hir_checks` (fichiers de tête) — orchestration des checks sémantiques

**Thématique** : orchestration des late-pass checks HIR, codes E0xxx, ordre des passes, recherche d'un check court-circuité ou d'un code d'erreur fantôme.
**Périmètre exact** : les fichiers de tête de `crates/axle_sema/src/hir_checks/` —
`mod.rs`, `main_present.rs`, `range_check.rs`, `return_type.rs`, `abstract_methods.rs`,
`closeable_check.rs`, `exception_check.rs`, `interface_conformance.rs`,
`unsupported_features.rs`, `async_check.rs`, `double_await.rs`, plus l'orchestrateur
`hir_builder/pipeline/checks_run.rs` (la séquence ordonnée qui exécute ces checks).
Les sous-dossiers `flow/` et `ownership/` ne sont lus que pour vérifier la cohérence
documentaire de `mod.rs` (hors périmètre d'analyse approfondie).
**Sévérité dominante** : S2 (deux trous de correction réels — un double-await en boucle non détecté, une couverture d'exceptions par nom susceptible d'alias inter-crate) ; le reste est S3/S4.
**Risque de régression des corrections proposées** : FAIBLE. Toutes les corrections sont iso-sémantiques (resserrement d'un fallback trop large, ajout d'un cas de boucle manquant qui n'élargit la détection que vers le comportement déjà documenté, corrections de commentaires). Aucune ne touche le contrat « sema décide, codegen transcrit » ni l'ordre des passes.

---

## Constat global de calibration (ce qui est SAIN)

Avant les findings, pour éviter une « correction » destructrice : l'essentiel de ce périmètre est solide.

- **Aucun `unwrap()`/`panic!`/`todo!` en code de production** dans les fichiers de tête. Les accès tabulaires utilisent systématiquement `.get(...)` + `else { return; }` (ex. `exception_check::callee_fid`, `closeable_check::observe_call`, `unsupported_features::check_spawn_target`). Conforme CONV-021/023.
- **Pas de `Span::dummy()` en production** (uniquement dans les `#[cfg(test)]`). Conforme CONV-024. `main_present` documente explicitement le choix d'un span réel `Span::new(0,0)` plutôt qu'un span synthétique.
- **Pas de matching `&kind` parasite** : les checks utilisent `HirVisit`/`walk_hir_*` (recursion exhaustive déléguée), ce qui est exactement le bon outil ici (ce sont des walkers de sema, pas du codegen — CONV-002/028 ne s'appliquent qu'au codegen).
- **L'orchestrateur `checks_run.rs` est exemplaire** : ordre déclaré = ordre d'exécution, `requires()` ne sert qu'à un `assert_topological` en debug (et NON à un re-tri qui pourrait choisir une autre linéarisation et perturber le HIR intermédiaire — le commentaire l'explique bien). Les dépendances d'ordre réelles (refcount après ownership, drop-insertion avant exception, return-widening après return-type) sont encodées et vérifiées.
- **Les bornes de récursion sont posées** (`MAX_INHERITANCE_DEPTH`) dans `exception_check::thrown_name_chain` et `interface_conformance::collect_interface_closure` — protège d'un HIR cyclique malformé (pas de boucle infinie).
- **`double_await` a une analyse branch-aware correcte** pour `if`/`match`/ternaire (intersection au join, snapshot par branche) — la logique de jointure est juste et bien testée. Le trou est ailleurs (les boucles, finding #1).
- Tests unitaires présents avec happy path + cas d'erreur dans chaque fichier (CONV-032/033 respecté), sauf lacunes ciblées listées au finding #7.

---

## Findings

### Finding #1 — `double_await` ne détecte PAS un double-`await` à l'intérieur d'une boucle (use-after-free runtime non diagnostiqué) — **S2 (frôle S1)**

**Le fait.** Le module se décrit (doc `//!`) ainsi :

> « Loops descend through the main set, conservatively catching `await x` repeated across iterations. »

Or l'implémentation ne traite jamais les boucles. `visit_stmt` n'a un cas spécial que pour `If` ; tout le reste passe par `walk_hir_stmt`, qui parcourt le corps de la boucle **exactement une fois** :

`crates/axle_sema/src/hir_checks/double_await.rs:128-148`
```rust
fn visit_stmt(&mut self, stmt: &HirStmt) {
    if let HirStmtKind::If(i) = &stmt.kind {
        ...
        return;
    }
    walk_hir_stmt(self, stmt);   // While/ForLoop/DoWhile/ForOf : corps visité 1 fois
}
```

`walk_hir_stmt` (dans `axle_hir/src/visitor/visit.rs:129+`) descend dans `While`/`DoWhile`/`ForLoop`/`ForOf` une seule fois. Donc pour :

```axle
while (cond) { await x; }   // x : Task<T> / Future<T>
```

le walker observe `await x` une fois, insère la clé dans `awaited`, et **ne repasse jamais** sur le corps. Aucun E0510 n'est émis.

**Pourquoi c'est un risque/bug.** D'après la doc d'en-tête du module : *« the runtime drains the slot on the first await. A second await reads through a freed promise and produces undefined behaviour. »* Un `await x` dans une boucle qui s'exécute ≥2 fois est exactement ce cas : la 2ᵉ itération lit un slot déjà vidé → **use-after-free / UB du binaire produit**. C'est précisément la classe de bug que le check existe pour empêcher, et le module prétend la couvrir alors qu'il ne le fait pas. Le trou est silencieux (aucun diagnostic), ce qui est le pire scénario.

**Correction iso-sémantique proposée.** Ajouter le cas boucle dans `visit_stmt` : une clé déjà présente dans `awaited` à l'entrée du corps, OU consommée dans le corps puis ré-observée par une 2ᵉ passe du même corps, doit déclencher E0510. La forme conservatrice minimale (et alignée sur la doc « descend through the main set ») : exécuter le corps de boucle **deux fois** sur le même `awaited` (premier passage enregistre, second passage détecte la ré-consommation), sans modifier la sémantique des autres constructions :

```rust
HirStmtKind::While(w)    => self.visit_loop_body(&w.body),
HirStmtKind::DoWhile(dw) => self.visit_loop_body(&dw.body),
HirStmtKind::ForLoop(fl) => self.visit_loop_body(&fl.body),
HirStmtKind::ForOf(s)    => self.visit_loop_body(&s.body),
```
avec
```rust
/// Une boucle peut ré-exécuter son corps : un `await x` dedans est un
/// double-await dès la 2ᵉ itération. On rejoue le corps une fois de plus
/// sur le même état `awaited` pour faire émerger la ré-consommation, sans
/// élargir la détection au-delà du contrat documenté.
fn visit_loop_body(&mut self, body: &HirBlock) {
    self.visit_block(body); // 1ʳᵉ itération : enregistre les consommations
    self.visit_block(body); // ≥2ᵉ itération : une clé déjà présente fire E0510
}
```

Ceci est conservateur (peut sur-signaler un `await x` derrière une condition de sortie qui garantit une seule itération — mais c'est le sens « conservative » déjà annoncé par la doc, et un await unique réel dans une boucle non bornée EST suspect). Si l'on veut zéro faux positif, l'alternative propre est un vrai point fixe sur l'état d'entrée de boucle ; mais la double-passe est l'option iso-doc la moins risquée. **À accompagner d'un sample/ test** (cf. finding #7).

**Sévérité : S2** (bug logique de sûreté : un UA-F runtime documenté comme couvert ne l'est pas ; frôle S1 car la conséquence est une corruption mémoire du binaire, mais l'outil lui-même ne crashe pas).

---

### Finding #2 — `closeable_check::method_name_is` : le fallback `'_'` blanchit n'importe quelle méthode `*_close` → fuite de ressource (E0511) non diagnostiquée — **S2**

**Le fait.** Pour décider si un appel `recv.close()` referme une ressource `Closeable`, le check compare le dernier segment du nom :

`crates/axle_sema/src/hir_checks/closeable_check.rs:179-183`
```rust
fn method_name_is(qualified: &str, member: &str) -> bool {
    let sep = axle_hir::naming::LLVM_SEP;          // "."
    qualified.rsplit_once(sep).is_some_and(|(_, m)| m == member)
        || qualified.rsplit_once('_').is_some_and(|(_, m)| m == member)
}
```

Le fallback `'_'` est destiné aux symboles FFI-manglés stdlib (`__axle_stdlib_..._close`, sans `LLVM_SEP`). Mais il s'applique aussi aux **noms utilisateur dotés**. Un nom de méthode utilisateur `Mem.pre_close` (manglé `Mem.pre_close`, `LLVM_SEP = "."`) :
- `rsplit_once('.')` → `("Mem", "pre_close")` → `"pre_close" == "close"` ? **non**
- `rsplit_once('_')` → `("Mem.pre", "close")` → `"close" == "close"` ? **OUI**

Donc un appel à une méthode utilisateur nommée `pre_close`, `auto_close`, `force_close`, … sur une ressource `Closeable` **marque le local comme fermé** alors qu'aucune des deux n'est le `close()` du contrat `Closeable`.

**Pourquoi c'est un risque/bug.** Le check E0511 existe pour signaler une ressource (`File`, `Socket`, mutex guard…) jamais refermée → fuite. Ce fallback trop large efface le suivi sur un faux positif de nom, donc une **vraie fuite passe inaperçue** (faux négatif). De plus, `observe_call` a déjà résolu le `fid` réel de la méthode appelée et son `class` — il dispose de tout pour décider correctement, mais retombe sur une heuristique de chaîne.

**Correction iso-sémantique proposée.** Restreindre le fallback `'_'` au seul cas où le nom n'a PAS de `LLVM_SEP` (la forme FFI-stdlib qu'il visait) :

```rust
fn method_name_is(qualified: &str, member: &str) -> bool {
    let sep = axle_hir::naming::LLVM_SEP;
    match qualified.rsplit_once(sep) {
        // Forme utilisateur dotée `Class.method` : le segment APRÈS le
        // séparateur est le nom exact ; pas de re-split sur '_'.
        Some((_, m)) => m == member,
        // Forme FFI-manglée stdlib (`__axle_..._close`) : pas de séparateur
        // de classe, le dernier `_`-segment porte le nom de membre.
        None => qualified.rsplit_once('_').is_some_and(|(_, m)| m == member),
    }
}
```

Sémantique préservée pour les deux formes légitimes (`Class.close` et `__axle_..._close`), faux positif supprimé pour `Class.*_close`. (Une alternative plus robuste serait de vérifier que `fid` appartient bien à un override du `close()` de l'interface `Closeable`, mais elle dépasse le strict iso-sémantique ; le resserrement ci-dessus suffit.)

**Sévérité : S2** (faux négatif d'un check de fuite mémoire ; pas un crash, mais une garantie annoncée qui saute sur une classe de noms réaliste).

---

### Finding #3 — `exception_check` : la couverture catch/throws est décidée par **nom de classe** (`HashSet<String>`), aliasable entre modules/crates — **S2**

**Le fait.** La couverture d'exception est décidée par appartenance de nom :

`crates/axle_sema/src/hir_checks/exception_check.rs:308-316`
```rust
fn is_covered_chain(chain: &[String], own: &HashSet<String>, catch_stack: &[HashSet<String>]) -> bool {
    chain.iter().any(|n| own.contains(n) || catch_stack.iter().any(|frame| frame.contains(n)))
}
```
Les ensembles `own` (throws déclarés) et `catch_stack` (cadres `catch`) sont des `HashSet<String>` de **noms simples de classe** (`type_name` → `class_name` → `name.clone()`). Le module lui-même érige cette équivalence nom↔id en invariant (doc `//!` §« Invariant — name-based coverage must stay equivalent to id-based catch »), tout en admettant que codegen décide, lui, par fermeture de sous-typage sur `TypeId`.

**Pourquoi c'est un risque/bug.** Dans un build multi-crate (la feature « multi_crate landed » est active sur `dev`), deux classes distinctes peuvent porter le **même nom simple** dans deux crates/modules. Un `catch e : Foo` (où `Foo` = crate A) « couvre » alors par nom un `throw Foo` (où `Foo` = crate B, type distinct). Conséquence : sema considère l'exception gérée alors que codegen (qui dispatche par `TypeId`) ne la rattrapera pas → exception non rattrapée au runtime malgré un sema vert. C'est exactement la divergence sema↔codegen que le contrat fondateur interdit, déplacée sur l'identité des types d'exception.

**Correction proposée (NON strictement iso-sémantique — à arbitrer).** La correction propre consiste à indexer la couverture par `TypeId` (chaîne de `base` en ids, comme `thrown_name_chain` mais en `TypeId`) plutôt que par nom, alignée sur la `catch_closure` de codegen. C'est un changement de modèle de données, donc à traiter hors d'une passe de pure consolidation : je le **signale** comme dette de correction prioritaire plutôt que comme patch immédiat. À court terme, une garde iso-sémantique utile : documenter le risque d'alias inter-crate à l'endroit de `is_covered_chain` (le `//!` parle d'« cross-module id divergence reconciled at the runtime throw boundary » — vérifier que cette réconciliation runtime existe réellement ; sinon le faux positif de couverture est un vrai trou). 

**Sévérité : S2** (divergence d'identité sema↔codegen latente, conditionnée au multi-crate avec collision de noms ; pas systématique, mais c'est une corruption sémantique silencieuse quand elle se produit).

---

### Finding #4 — Code d'erreur **fantôme E0702** dans la doc de `unsupported_features.rs` — **S3**

**Le fait.** L'en-tête `//!` annonce un code émis par ce check :

`crates/axle_sema/src/hir_checks/unsupported_features.rs:19`
```
//! * E0702 — Unresolved `Import` call target
```

Or :
1. `code.rs:14` déclare explicitement *« E0702 — reserved (not yet assigned) »*.
2. Le corps de `unsupported_features.rs` (lignes 84-103) **refuse délibérément** de rejeter les `HirCallTarget::Import`, avec un commentaire détaillé expliquant qu'ils sont différés à codegen (`IMPORT_CALL_LEAKED_PAST_SEMA`). Aucune occurrence de `E0702` ni de factory `import_*` n'existe.

Le code documenté n'est donc jamais émis, et il est par ailleurs réservé. C'est un code fantôme dans la doc.

**Pourquoi c'est un risque.** CONV-036 : « la recherche par zone doit donner la vérité ». Un agent (humain ou LLM) lisant le `//!` croit qu'un `use` non résolu est rejeté ici avec un span ; il ne l'est pas. Cela contredit aussi la liste des codes du fichier et `code.rs`.

**Correction iso-sémantique proposée.** Supprimer la ligne 19 (E0702) de la liste des codes, et compléter la liste avec les codes réellement émis par ce fichier — voir finding #5.

**Sévérité : S3** (doc trompeuse, CONV-035/036 ; aucun impact runtime).

---

### Finding #5 — Doc `//!` de `unsupported_features.rs` incomplète/obsolète : codes spawn E0710-E0713 omis, mention d'un `unset` inexistant — **S3**

**Le fait.**
1. La liste « Codes » du `//!` (lignes 16-21) ne mentionne **pas** E0710/E0711/E0712/E0713, alors que `check_spawn_target` (lignes 115-157) émet ces quatre codes via `spawn_native_fn`/`spawn_handle_class_method`/`spawn_handle_class_ctor`/`spawn_builtin`/`spawn_target_not_direct`. Ils ne sont documentés que dans la rustdoc privée de `check_spawn_target`, pas dans l'en-tête de module.
2. Le paragraphe d'intro (ligne 6) liste les shapes refusées : *« lambdas, async blocks, try-with-resources, `unset`, nested type declarations, top-level globals, … »*. Or il **n'existe aucun** variant HIR `unset` (`grep` sur `Unset`/`unset` dans `axle_hir` et `axle_sema` : zéro résultat) ni de code E0704. C'est une référence à une feature qui n'existe pas (ou qui a disparu).

**Pourquoi c'est un risque.** Idem CONV-035/036 : la doc d'en-tête est la première chose lue ; elle sous-documente la moitié des codes réellement émis (toute la famille spawn) et sur-documente une construction fantôme.

**Correction iso-sémantique proposée.** Ajouter à la liste « Codes » :
```
//! * E0710 — `spawn` of a native fn
//! * E0711 — `spawn` of a handle-class method
//! * E0712 — `spawn` of a handle-class constructor
//! * E0713 — `spawn` target that is not a direct call / ctor (builtin, interface, lambda, import, ...)
```
et retirer `unset` du paragraphe d'intro (et la mention E0702, finding #4).

**Sévérité : S3** (doc, CONV-035/036).

---

### Finding #6 — Doc d'en-tête `mod.rs` incomplète : la famille ownership ne mentionne pas E0513 (borrow-escape) — **S4**

**Le fait.** L'index `mod.rs` décrit la zone `ownership` (lignes 13-17) comme « E0281 mut-never-mutated plus l'unconditional flow-sensitive E0501..E0508 family … E0280 is retired ». Or `ownership/mod.rs` exécute aussi `borrow_escape::check_function`, qui émet **E0513** (référence `borrowed`/`mut` qui s'échappe). Le sous-module le documente correctement ; l'index de tête l'omet.

**Pourquoi c'est un risque.** Recherche par zone (CONV-036) : l'index de tête est le point d'entrée ; il sous-représente la couverture de la zone ownership. Faible impact (le sous-module est correct), d'où S4.

**Correction iso-sémantique proposée.** Ajouter à la puce `ownership` de `mod.rs` une mention « plus E0513 (borrow-escape) ». Aligner sur le `//!` de `ownership/mod.rs`.

**Sévérité : S4** (info/doc).

---

### Finding #7 — Lacunes de tests unitaires ciblées (CONV-033) — **S3**

**Le fait.** La plupart des fichiers ont happy path + cas d'erreur. Manques concrets :

1. **`double_await.rs` — aucun test de boucle.** Tous les tests couvrent `if`/séquence ; aucun ne couvre `while`/`for` autour d'un `await`. C'est précisément le trou du finding #1 : l'absence de test a laissé passer le bug. Un test `await_in_while_loop_emits_e0510` (et son pendant clean `await_outside_loop_single_is_clean`, déjà couvert) est indispensable **et fera échouer le code actuel**, ce qui valide la correction du finding #1.
2. **`range_check.rs` — pas de test du parcours imbriqué.** Le `visit_stmt` traite `ForOf` puis `self.visit_block(&s.body)`. Aucun test ne vérifie qu'un `for-of` **imbriqué dans** un autre `for-of` (ou dans un `if`/`while`) est bien atteint. Ajouter `for_of_nested_inside_loop_is_checked`.
3. **`closeable_check.rs` — pas de test du faux positif `*_close`.** Aucun test ne couvre une méthode `pre_close`/`auto_close` sur une ressource (finding #2). Ajouter `closeable_local_with_unrelated_close_suffix_method_still_leaks` (échouera avant le patch #2, passera après).
4. **`exception_check.rs` — les tests ne couvrent que les helpers libres `is_checked`/`is_covered_chain`.** Aucun test bout-en-bout de `check()`/`ExceptionVisitor` (try/catch nesting, propagation depuis un appel, `catch_non_throwable`). Le cœur de la passe (push/pop du `catch_stack`, `callee_fid`, `check_catch_targets`) n'est pas testé directement.
5. **`async_check.rs` — pas de cas d'erreur pour E0724 (`spawn` d'un async fn) ni E0725 (arena alloc en async) ni E0726 (async sans suspension).** Seuls E0721/E0722/E0723 sont testés.

**Pourquoi c'est un risque.** CONV-033 (happy path + ≥1 cas d'erreur par unité). Les manques #1 et #3 ont directement masqué des bugs réels.

**Correction proposée.** Ajouter les tests listés ci-dessus, en priorité #1 et #3 (ils encodent les corrections des findings #1 et #2).

**Sévérité : S3** (dette de tests ; deux items ont une valeur de non-régression immédiate).

---

### Finding #8 — `interface_conformance::collect_interface_closure` : la borne de profondeur compte les *pops*, pas la *profondeur* → fermeture d'interfaces potentiellement tronquée — **S4**

**Le fait.**
`crates/axle_sema/src/hir_checks/interface_conformance.rs:82-97`
```rust
fn collect_interface_closure(program, start, out) {
    let mut stack = vec![start];
    let mut depth = 0;
    while let Some(i) = stack.pop() {
        if depth > axle_common::limits::MAX_INHERITANCE_DEPTH { return; }
        depth += 1;                       // incrémenté par POP, pas par niveau
        ...
        stack.extend_from_slice(extends);
    }
}
```
`depth` est un compteur de pops (nombre total d'interfaces visitées), pas la profondeur de la chaîne `extends`. Une interface **large mais peu profonde** (p. ex. `interface I extends A, B, C, …` avec plus de `MAX_INHERITANCE_DEPTH` parents directs) ferait sortir prématurément avec `return`, abandonnant silencieusement le reste de la fermeture.

**Pourquoi c'est un risque.** La fermeture incomplète → des méthodes de contrat non vérifiées → un E0026 (méthode manquante) qui aurait dû être émis ne l'est pas (faux négatif). Latent : nécessite une interface très large (> borne), peu probable en pratique mais représentable. Le même schéma dans `exception_check::thrown_name_chain` est correct (chaîne `base` linéaire, donc pops == profondeur).

**Correction iso-sémantique proposée.** La garde anti-cycle voulue est « ne pas revisiter », déjà assurée par `if !out.contains(&i)`. Pour borner sans tronquer une fermeture large légitime, soit borner la **taille de `out`** (toutes les interfaces du programme, fini par construction), soit garder un compteur de pops mais le caler sur `program.types.len()` (borne sûre = il n'y a pas plus d'interfaces que de types) plutôt que `MAX_INHERITANCE_DEPTH` :
```rust
// La fermeture ne peut visiter plus d'interfaces qu'il n'existe de types.
if out.len() > program.types.len() { return; }
```
Ceci conserve la protection anti-cycle (un graphe cyclique est déjà arrêté par le dédup `!out.contains`) sans plafonner faussement une fermeture large bien formée.

**Sévérité : S4** (latent, conditions extrêmes ; mais c'est un faux négatif de conformité, donc à corriger proprement).

---

### Finding #9 — Multiplexage massif de **E0001** : un seul code pour ~15 conditions sémantiques distinctes — **S4 (par conception, signalé pour calibrage)**

**Le fait.** E0001 est utilisé par `main_present` (no-main), `return_type` (return mismatch), `flow::reachable_return` (missing return), `flow::bool_condition` (condition non-bool), et une douzaine de diagnostics enum/type/assignment (`error/msg/flow.rs`, `types.rs`, `name.rs`, `arith.rs`, `access.rs`). Le même code couvre des fautes très différentes.

**Pourquoi c'est un risque (mesuré).** Ce n'est pas un bug : le message porte la spécificité, et `code.rs` assume E0001 comme code « général ». Mais cela affaiblit le diagnostic (un utilisateur ne peut pas chercher/filtrer par cause) et rend impossible un test de non-régression discriminant par code (plusieurs tests asserent `code == E0001` pour des causes distinctes — ex. `return_type` et `main_present` partagent E0001, donc un test ne distingue pas la cause). Je le signale pour calibrage : **ne pas** « corriger » par une réattribution massive de codes (ce serait un changement de comportement observable des diagnostics, interdit en consolidation). À traiter, si désiré, comme un workstream diagnostics dédié, pas ici.

**Correction.** AUCUNE en mode consolidation. Documenté pour information ; à router vers `@diagnostics` si une granularité de codes est souhaitée plus tard.

**Sévérité : S4** (info ; design assumé).

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Type | Correction iso-sémantique ? |
|---|---------|---------------|----------|------|------------------------------|
| 1 | Double-`await` en boucle non détecté (UA-F runtime non diagnostiqué, contredit la doc du module) | `double_await.rs:128-148` | **S2** (frôle S1) | Trou de détection / sûreté mémoire | Oui — ajouter le cas boucle (double-passe du corps) |
| 2 | Fallback `'_'` de `method_name_is` blanchit `*_close` → fuite E0511 non vue | `closeable_check.rs:179-183` | **S2** | Faux négatif check fuite | Oui — gater le split `'_'` au cas sans `LLVM_SEP` |
| 3 | Couverture exception par **nom** aliasable inter-crate (divergence sema↔codegen latente) | `exception_check.rs:308-316` | **S2** | Identité de type / drift | Non strict — signalé comme dette prioritaire (passer en `TypeId`) |
| 4 | Code fantôme **E0702** documenté mais réservé/non émis | `unsupported_features.rs:19` vs `code.rs:14` | S3 | Doc trompeuse (CONV-036) | Oui — retirer la ligne |
| 5 | Doc `//!` : codes spawn E0710-E0713 omis + `unset` inexistant | `unsupported_features.rs:6,16-21` | S3 | Doc incomplète/obsolète (CONV-035/036) | Oui — compléter/retirer |
| 6 | Index `mod.rs` omet E0513 dans la zone ownership | `hir_checks/mod.rs:13-17` | S4 | Doc incomplète (CONV-036) | Oui — compléter la puce |
| 7 | Lacunes de tests (boucle double-await, `*_close`, e2e exception, E0724/25/26) | tous (cf. liste) | S3 | Dette de tests (CONV-033) | Oui — ajouter les tests (dont 2 valident #1/#2) |
| 8 | `collect_interface_closure` borne par pops, tronque une fermeture large | `interface_conformance.rs:82-97` | S4 | Faux négatif latent E0026 | Oui — borner sur `program.types.len()` |
| 9 | Multiplexage E0001 (~15 causes, 1 code) | multi (`error/msg/*`) | S4 | Granularité diagnostics (assumé) | Non — calibrage, hors consolidation |

**Recommandation d'ordre de traitement** : #1 puis #2 (corrections de sûreté, chacune accompagnée de son test du #7), puis #4/#5/#6 (corrections de doc à coût nul, immédiates), puis #8. #3 et #9 sont à router hors de cette passe de consolidation (changements de modèle de données / de comportement diagnostic).
