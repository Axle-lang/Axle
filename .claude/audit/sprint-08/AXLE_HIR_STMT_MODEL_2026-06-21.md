# Audit consolidation — `axle_hir::stmt` (modèle `HirStmt` / `HirStmtKind`)

> **RE-VÉRIFICATION 2026-07-04 (HEAD ad2658d1)** — statut par finding après ~140 commits (`HirLoopMeta` livré, schéma v9, `HirElse`, `ReclaimSlot`) :
>
> | # | Finding | Statut 2026-07-04 | Preuve |
> |---|---------|-------------------|--------|
> | 1 | `HirSuperCall.base_class` champ mort + état illégal représentable | **RÉSOLU** (suppression, l'option recommandée) | `payloads.rs:215-222` : `HirSuperCall { args, base_ctor }` — `base_class` n'existe plus ; grep `base_class` sur `crates/axle_hir/src` : zéro hit. La doc du payload explique le `Option` restant (chemin diagnostic-only E0001) |
> | 2 | Chevauchement `FreeArray` / `DropArray` | **RÉSOLU** (option 1, doc de frontière) | `mod.rs:263-269` sur `FreeArray` : « Boundary vs [`Self::DropArray`]: the distinction is the presence of a per-element cleanup … Routing a POD array here (or a class array there) is the latent miscompile to avoid » ; `DropArray` (`mod.rs:339-358`) renvoie la responsabilité inverse (« class-element arrays go through FreeArray ») |
> | 3 | Duplication 4× du groupe loop-meta (CONV-014) | **RÉSOLU** (le refactor structurel complet, en commit dédié comme recommandé) | `payloads.rs:102-129` : `HirLoopMeta { vectorize_hint, arena_per_iteration, unroll_directive }` + constructeur `from_source_hint` ; embarqué comme `meta: HirLoopMeta` dans les 4 payloads (`payloads.rs:137,146,157,180`) ; `has_outer_continue` resté spécifique à `ForOf` comme prévu. Champ HIR sérialisable → le bump de schéma a bien accompagné le changement (`CURRENT_SCHEMA_VERSION = 9`, `types.rs:11-15`, dont la doc cite explicitement `HirLoopMeta`) |
> | 4 | `ArrayElementCleanup` sans `PartialEq`/`Eq` | **RÉSOLU** | `mod.rs:41` : `#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]` |
> | 5 | `ArrayElementCleanup::classify` non testé | **RÉSOLU** (au-delà des 4 cas demandés) | `mod.rs:429-493` : 7 tests `test_classify_*` — Shared+dtor→`RefcountDec(Some)`, Shared POD→`RefcountDec(None)`, classe+dtor→`DtorThenFree`, POD→`None`, classe sans dtor→`None`, string owned→`FreeString`, string borrowed→`None` (les deux derniers couvrent le paramètre `StringElemOwnership` ajouté depuis, avec l'enum deux-variants CONV-015 au lieu d'un `bool`) |
> | 6 | `//!` de `mod.rs` sans mention des variants compiler-inserted | **RÉSOLU** | `mod.rs:1-10` : « Beyond those source-mirror variants, `HirStmtKind` carries a family of *compiler-inserted* scope-exit releases — `Free`, `FreeArray`, `DropArray`, `StringFree`, `MutexDestroy`, `StackDtor`, `DropOwnedObject`, `DropEnumPayload` — synthesised by the drop-insertion passes; these have no source equivalent » |
> | 7 | `HirBlock::empty`/`new`, `HirStmt::new` sans rustdoc | **RÉSOLU** | `mod.rs:156-157` (`empty`), `mod.rs:166-167` (`new`), `mod.rs:194` (`HirStmt::new`) — rustdoc présente sur les trois |
>
> Tous les findings sont fermés sur HEAD ; aucun fix requis dans ce périmètre ce jour. Le texte d'origine ci-dessous est conservé tel quel.

---

**Thématique** : modèle de données des statements HIR, exhaustivité des consommateurs, variants ambigus / champs redondants, états illégaux représentables.
**Périmètre** : `crates/axle_hir/src/stmt/{mod.rs, payloads.rs, loop_unroll.rs}` + vérification croisée des consommateurs (`visitor/{visit,visit_mut,rewrite}.rs`, `axle_codegen::hir_codegen::stmt::dispatcher`, walkers sema).
**Sévérité dominante** : S3 (dette de modèle / convention). Aucun S1 trouvé dans ce périmètre.
**Risque de régression** : FAIBLE. Les corrections proposées sont iso-sémantiques (suppression d'un champ mort, durcissement de type, doc). Aucune ne touche le flux de génération de code ni l'ordre des passes.

---

## Constat d'ensemble (ce qui est SAIN — à ne pas « corriger »)

Avant les findings, je calibre : ce module est de très bonne facture et plusieurs axes de la traque ne donnent **rien** à signaler.

- **Exhaustivité des consommateurs : EXCELLENTE.** Les quatre walkers structurels (`walk_hir_stmt` `visit.rs:106`, `walk_hir_stmt_mut` `visit_mut.rs:93`, `walk_stmt_rewrite` `rewrite.rs:70`, `rewrite_value_blocks_in_stmt` `rewrite.rs:194`) **et** le dispatcher codegen (`stmt/dispatcher.rs:49`) matchent tous chaque `HirStmtKind` sans bras `_`. Tout nouveau variant casse la compilation aux 5 points — exactement l'invariant CONV-003/CONV-028. Les watchdogs `check_no_hir_stmt_walk_wildcard.sh` / `check_no_manual_full_hir_walk.sh` couvrent même les walks sema hand-rolled (`index_signedness/nonneg.rs`, `control_flow.rs`, `tail_call.rs`), tous vérifiés exhaustifs.
- **Sûreté mémoire du modèle : SAINE.** Aucun `unsafe`, aucun cast de pointeur, aucun deref dans `stmt/`. C'est de la donnée pure (L1). La taxonomie des 8 variants de cleanup (`Free`, `FreeArray`, `StringFree`, `MutexDestroy`, `StackDtor`, `DropOwnedObject`, `DropEnumPayload`, `DropArray`) est documentée variant par variant avec, à chaque fois, la garantie « ce free est l'unique release » qui exclut le double-free. La doc de `ArrayElementCleanup::classify` (`mod.rs:73`) explicite l'exclusivité mutuelle des chemins refcount vs dtor — point de double-drop correctement raisonné.
- **`panic!`/`unwrap` en prod : AUCUN** dans le périmètre (les seuls `Span::dummy()` / `.expect()` sont sous `#[cfg(test)]`, conforme CONV-024/033).
- **Tailles de fichier : conformes** (`mod.rs` 340 l., `payloads.rs` 264 l., `loop_unroll.rs` 40 l. — tous < 450).
- **`Default` : bien utilisé** (`HirBlock` dérive `Default`, `LoopUnrollDirective` a un `#[default] Inherit`).

Les findings ci-dessous sont donc de la consolidation fine, pas du sauvetage.

---

## Finding 1 — `HirSuperCall.base_class` est un champ MORT : aucun consommateur ne le lit (état illégal représentable)

**Sévérité : S3** (dette de modèle + état illégal représentable).

### Le fait

`HirSuperCall` porte deux `Option` (`payloads.rs:151-161`) :

```rust
pub struct HirSuperCall {
    pub args: Vec<HirExpr>,
    /// Resolved base class. `None` when ...
    pub base_class: Option<crate::ids::TypeId>,
    /// Resolved base-class constructor. `None` when `base_class` is `None` or ...
    pub base_ctor: Option<crate::ids::FunctionId>,
}
```

Le seul consommateur réel, `lower_super_call` (`axle_codegen/.../expr/super_call.rs:24`), ne lit **que** `sc.base_ctor` ; sur le chemin `None` il refait la résolution via `cg.indices.class_bases` / `cg.indices.constructors` — il ne touche jamais `sc.base_class`. Le grep `\.base_class` sur tout `crates/` ne renvoie **aucune** lecture de `HirSuperCall.base_class` (tous les hits portent sur `AstClassDecl.base_class`, un champ homonyme distinct). Les walkers ne le visitent pas non plus (correct, c'est un id), donc personne, nulle part, ne consomme ce champ.

### Pourquoi c'est un risque / un bug

1. **Champ mort** : il est peuplé par sema (`stmt::misc`) à chaque `super(...)` puis jamais relu. C'est du travail et de la mémoire HIR gaspillés sur chaque nœud `super`.
2. **État illégal représentable** : la doc dit « `base_ctor` is `None` when `base_class` is `None` ». Le type autorise pourtant `base_class: None, base_ctor: Some(fid)` et `base_class: Some(c), base_ctor: None` — deux états que l'invariant interdit mais que rien ne garde. Comme `base_class` n'est jamais relu, une incohérence sema↔champ passerait totalement inaperçue.

### Correction / durcissement proposé (iso-sémantique)

Supprimer purement et simplement `base_class` de `HirSuperCall` (et son écriture dans `hir_builder::stmt::misc`). Aucun consommateur ne le lit → suppression strictement iso-sémantique. Le couple ambigu disparaît, l'unique source de vérité devient `base_ctor`, et l'état illégal n'est plus représentable.

Si une utilisation future de `base_class` est anticipée, l'alternative non-destructrice est de rendre l'invariant non-représentable : remplacer les deux `Option` par un seul `Option<ResolvedBase { class: TypeId, ctor: FunctionId }>` — un nœud résolu porte alors *toujours* les deux, le chemin diagnostic-only porte `None`. Mais tant que rien ne lit `base_class`, la suppression est préférable.

---

## Finding 2 — Chevauchement `FreeArray` vs `DropArray` : deux variants pour des libérations de buffer-tableau qui se recouvrent dans un coin

**Sévérité : S3** (variant ambigu / taxonomie chevauchante).

### Le fait

Deux variants libèrent un buffer de tableau au scope-exit, avec des responsabilités qui se recouvrent :

- `FreeArray { ptr, element_cleanup }` (`mod.rs:208`) — header **toujours** présent (la doc de `lower_free_array` suppose le préfixe `[capacity|length]`), libération libc, **avec** marche de cleanup par élément.
- `DropArray { ptr, has_header, free_size }` (`mod.rs:272`) — header **optionnel**, libération libc **ou** `huge_free` selon `free_size`, **sans** cleanup par élément (« these are POD / value buffers »).

Le coin de recouvrement : `DropArray { has_header: true, free_size: None }` avec `FreeArray { element_cleanup: None }` produisent exactement le même IR (base = `ptr - ARRAY_HEADER_SIZE`, puis `libc::free(base)`). La distinction « qui émet quoi » repose entièrement sur l'origine (le pass qui synthétise), pas sur une différence intrinsèque de forme.

### Pourquoi c'est un risque / un bug

Deux variants dont les domaines se chevauchent obligent **chaque** consommateur exhaustif (5 walkers + dispatcher + ~10 walks sema : `loop_shape`, `loop_arena_scope`, `tail_call`, `control_flow`, `random_access`, `nested`, `nonneg`, `ownership/flow/stmt`, `hir_dump`) à dupliquer un bras `FreeArray { .. } | DropArray { .. }`. Le risque latent : un futur contributeur route un tableau POD-avec-header vers le mauvais variant, et comme les deux donnent presque le même IR dans le cas nominal, le bug ne se révèle que sur le tier huge (`free_size = Some`) ou sur un élément non-POD — un miscompile silencieux (leak ou free de la mauvaise base).

### Correction / durcissement proposé (iso-sémantique)

Ne PAS fusionner mécaniquement maintenant (blast-radius large, et `element_cleanup` est un enum riche `ArrayElementCleanup` que `DropArray` n'a pas). Deux options graduées :

1. **Minimal, iso-sémantique** : rendre la frontière explicite dans la doc du type — `FreeArray` = « tableau d'éléments à cleanup (classe/Shared), header obligatoire » ; `DropArray` = « buffer POD/valeur, header et tier variables ». La doc actuelle le dit dispersé ; un encadré « FreeArray vs DropArray : la frontière est l'existence d'un cleanup par élément » au-dessus des deux variants ferme l'ambiguïté pour le contributeur.
2. **Structurel** (à planifier hors consolidation) : un unique `DropArrayBuffer { ptr, header: HeaderKind, free_size: Option<u64>, element_cleanup: ArrayElementCleanup }` où `FreeArray`/`DropArray` deviennent deux constructeurs. Supprime le chevauchement à la racine. Hors scope iso-sémantique strict car touche tous les consommateurs.

Recommandation : option 1 dans cette passe de consolidation.

---

## Finding 3 — Duplication des 4 champs « loop-meta » à travers 4 payloads de boucle (CONV-014)

**Sévérité : S3** (duplication de groupe de champs / CONV-014).

### Le fait

`HirWhileStmt`, `HirDoWhileStmt`, `HirForLoopStmt`, `HirForOfStmt` (`payloads.rs:46-116`) répètent chacun le même trio/quatuor de champs d'analyse, avec des doc-comments « See [`HirWhileStmt::...`] » qui signalent eux-mêmes la duplication :

```rust
pub vectorize_hint: Option<axle_common::VectorizeHint>,
pub arena_per_iteration: bool,
pub unroll_directive: LoopUnrollDirective,
// + has_outer_continue: bool sur ForOf
```

Soit le même groupe « décisions sema sur la boucle » dupliqué 4 fois (3 champs × 4 structs + 1).

### Pourquoi c'est un risque / un bug

C'est exactement le cas CONV-014 : « un groupe d'arguments/champs qui voyage ensemble à travers plusieurs sites → struct nommée ». Le risque concret : ajouter une 5e décision de boucle (p. ex. un futur `licm_hoisted: bool`) force 4 éditions de structs + N éditions de tous les sites de construction/lecture, avec le risque d'en oublier un. La cohésion (« ce sont les stamps sema de la boucle, lus par codegen sans inspecter le corps ») n'est pas matérialisée par le type.

### Correction / durcissement proposé (iso-sémantique)

Introduire `HirLoopMeta { vectorize_hint, arena_per_iteration, unroll_directive }` et l'embarquer comme champ `meta: HirLoopMeta` dans les 4 payloads (`has_outer_continue` reste spécifique à `ForOf`). Iso-sémantique (mêmes données, mêmes valeurs), supprime la duplication, donne un point unique pour la prochaine décision de boucle.

**Calibrage honnête** : le blast-radius est ~30 fichiers (sema construit, codegen lit, AST mirror). Ce n'est donc pas un changement « gratuit » d'une passe de consolidation. À faire en un commit dédié et atomique, pas en marge. Sévérité S3 et non S2 car le code actuel est correct — c'est de la dette, pas un bug.

---

## Finding 4 — `ArrayElementCleanup` ne dérive ni `PartialEq` ni `Eq` (testabilité / cohérence avec les enums frères)

**Sévérité : S4** (info / dette de test).

### Le fait

`ArrayElementCleanup` (`mod.rs:37`) dérive seulement `#[derive(Debug, Clone)]`. Ses voisins immédiats du même fichier de payloads dérivent davantage : `ArrayBulkMode` (`payloads.rs:214`) a `#[derive(Debug, Clone, Copy, PartialEq, Eq)]`, `NestedItemRef` (`payloads.rs:260`) a `PartialEq, Eq`, `LoopUnrollDirective` a `PartialEq, Eq`.

### Pourquoi c'est un risque / un bug

Sans `PartialEq`, un test unitaire de `ArrayElementCleanup::classify` (`mod.rs:73`) — qui est la fonction la plus chargée en logique de tout le module (ordre Shared-avant-classe, filtrage du dtor) — ne peut pas faire `assert_eq!(classify(...), ArrayElementCleanup::RefcountDec(Some(c)))`. Il doit passer par `matches!` + extraction manuelle, plus verbeux et moins lisible. Voir Finding 5 : `classify` n'a actuellement **aucun** test alors que c'est un classificateur de sûreté mémoire (mauvais variant → mauvais cleanup → double-free ou leak).

### Correction / durcissement proposé (iso-sémantique)

Ajouter `PartialEq, Eq` au derive d'`ArrayElementCleanup`. Les payloads contiennent `TypeId` (qui dérive déjà `PartialEq, Eq`) donc le derive compile. Strictement additif, aucun comportement observable.

---

## Finding 5 — Lacune de tests : `ArrayElementCleanup::classify`, le classificateur de cleanup mémoire, n'a aucun test unitaire (CONV-032/033)

**Sévérité : S3** (lacune de test sur un chemin de sûreté mémoire).

### Le fait

Le module `stmt::mod` a 3 tests (`mod.rs:316-340`) : `empty_block_construction`, `break_continue_kinds`, `for_pattern_variants` — tous des smoke-tests de construction triviale. La logique non-triviale du module, `ArrayElementCleanup::classify` (`mod.rs:73`), n'a **aucun** test. Or cette fonction décide, par élément de tableau :
- `HeapShared(_)` → `RefcountDec(class)` où `class` n'est porté que si le `U` interne a un dtor ;
- classe avec dtor → `DtorThenFree(class)` ;
- sinon → `None`.

L'ordre (Shared testé avant la classe) et le filtrage `.filter(|&c| has_dtor(c))` sont précisément le genre de logique dont une régression produit un double-free (Shared + dtor lancé deux fois) ou un leak (dtor jamais lancé).

### Pourquoi c'est un risque / un bug

CONV-032/033 exigent happy-path + au moins un cas d'erreur par unité testée. Ici la fonction la plus dangereuse du module est non couverte. Une refonte iso-sémantique (p. ex. réordonner les branches par inadvertance) passerait verte alors qu'elle corromprait le cleanup d'un `Shared<UserClassAvecDrop>[]`.

### Correction / durcissement proposé (iso-sémantique)

Ajouter sous `#[cfg(test)]` (avec le `PartialEq` du Finding 4) au moins 4 cas, chacun nommé `test_classify_<scenario>_<expected>` :
- `Shared<U>` avec `U` ayant un dtor → `RefcountDec(Some(u))` ;
- `Shared<U>` POD (closure `has_dtor` renvoie `false`) → `RefcountDec(None)` ;
- classe nue avec dtor → `DtorThenFree(class)` ;
- type POD (`HirType::I32`) → `None`.

Purement additif. Verrouille l'invariant d'exclusivité documenté à `mod.rs:64-68`.

---

## Finding 6 — Doc de module `mod.rs` ne mentionne pas les variants compiler-inserted (cleanup) ni le contrat d'exhaustivité multi-walker (CONV-030)

**Sévérité : S4** (doc).

### Le fait

Le `//!` de `mod.rs:1-12` décrit `HirStmtKind` comme « Mirrors the AST's `StatementKind` variants ». C'est exact pour les variants source (`If`, `While`, `Throw`, …) mais **8 variants n'ont aucun équivalent AST** : ce sont des nœuds synthétisés par les passes sema (`FreeArray`, `StringFree`, `MutexDestroy`, `StackDtor`, `DropOwnedObject`, `DropEnumPayload`, `DropArray`, et le `Free` inséré). Le `//!` ne signale pas cette double nature (source-mirror + compiler-inserted), alors que c'est l'information clé pour un lecteur qui découvre pourquoi `HirStmtKind` est plus riche que `StatementKind`.

### Pourquoi c'est un risque / un bug

CONV-030 : le `//!` est la première chose qu'un lecteur (humain ou LLM) voit. Présenter le type comme un simple miroir de l'AST induit en erreur — un contributeur cherchera l'origine de `DropArray` côté parser et ne la trouvera pas. La connaissance « ces variants sont stampés par les passes de drop-insertion » est non-recouvrable depuis le code seul.

### Correction / durcissement proposé (iso-sémantique)

Étendre le `//!` d'une phrase intemporelle : « Au-delà des variants miroir de l'AST, `HirStmtKind` porte une famille de variants *compiler-inserted* (libérations de scope-exit : `FreeArray`/`DropArray`/`StringFree`/`MutexDestroy`/`StackDtor`/`DropOwnedObject`/`DropEnumPayload`) synthétisés par les passes de drop-insertion ; ils n'ont pas d'équivalent source. » Documentation uniquement.

---

## Finding 7 — `HirBlock::empty` / `new` / `with_result` sans doc-comment `pub` complète (CONV-030)

**Sévérité : S4** (doc).

### Le fait

`HirBlock::empty` (`mod.rs:107`) et `HirBlock::new` (`mod.rs:115`) sont `pub` sans rustdoc ; seule `with_result` (`mod.rs:123`) en a une. De même `HirStmt::new` (`mod.rs:141`) est `pub` sans doc. CONV-030 : « every `pub` item carries a doc comment ».

### Pourquoi c'est un risque / un bug

Convention non respectée sur la surface publique d'un crate L1 largement importé. Mineur (les noms sont parlants) mais c'est une dette de surface API.

### Correction / durcissement proposé (iso-sémantique)

Ajouter une ligne de rustdoc sur `empty`, `new` (HirBlock et HirStmt). Documentation uniquement.

---

## Tableau de synthèse priorisé

| # | Finding | Fichier:ligne | Sévérité | Iso-sém. | Effort | Risque régression |
|---|---------|---------------|----------|----------|--------|-------------------|
| 1 | `HirSuperCall.base_class` champ mort + état illégal représentable | `payloads.rs:157` ; `super_call.rs:24` | **S3** | oui (suppression) | faible | faible |
| 5 | `ArrayElementCleanup::classify` non testé (cleanup mémoire) | `mod.rs:73` | **S3** | oui (additif) | faible | nul |
| 2 | Chevauchement `FreeArray` / `DropArray` (coin header+libc identique) | `mod.rs:208,272` | **S3** | oui (doc) | faible | nul |
| 3 | Duplication 4× du groupe loop-meta (CONV-014) | `payloads.rs:46-116` | **S3** | oui | élevé (~30 fich.) | moyen |
| 4 | `ArrayElementCleanup` sans `PartialEq`/`Eq` | `mod.rs:37` | **S4** | oui (additif) | trivial | nul |
| 6 | `//!` mod.rs n'évoque pas les variants compiler-inserted | `mod.rs:1-12` | **S4** | oui (doc) | trivial | nul |
| 7 | `HirBlock::empty/new`, `HirStmt::new` sans rustdoc | `mod.rs:107,115,141` | **S4** | oui (doc) | trivial | nul |

**Ordre d'attaque recommandé** : 4 (débloque 5) → 5 → 1 → 6, 7, 2 (docs) en un commit groupé → 3 en commit dédié atomique hors consolidation.

**Aucun S1 / S2.** Le modèle est sûr en mémoire, exhaustif chez tous ses consommateurs, et sans masquage d'erreur. Les corrections sont de la consolidation de dette, pas du sauvetage de bug.
