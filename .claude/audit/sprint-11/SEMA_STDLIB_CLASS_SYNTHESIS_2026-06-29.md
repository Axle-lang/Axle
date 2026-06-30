# Sema — Stdlib Class Synthesis & Monomorphisation Audit

**Date:** 2026-06-29

**Scope:** `crates/axle_sema/src/hir_builder/stdlib_class/` — the lazy
synthesis of stdlib classes/traits/enums from `StdlibMetadata`, and the
full-monomorphisation of pure-Axle generic collections (`HashMap` /
`HashSet` / `ArrayList`) in the user compilation. Files read in full:

```
stdlib_class/
├── mod.rs                       (159)  entry + module-namespace reachability
├── synthesize.rs                (296)  HirClassExport → HirTypeDef::Class
├── synthesize_trait.rs          (197)  trait + enum + implementors synthesis
├── register.rs                  (494)  4 ctor synthesisers + table-entry helper
├── register_methods.rs          (83)   per-method native/template registration
├── native_fn.rs                 (146)  native-method HirFunction synthesis
├── free_function.rs             (211)  free-fn + qualified synthesis + counter guard
├── generic_template.rs          (257)  rebuild generic template from carried body
├── body_remap.rs                (433)  StdlibBodyRemapper + MethodSlotRemapper
├── type_ref.rs                  (162)  HirTypeRef → HirType resolution
└── instantiate/
    ├── mod.rs                    (529)  try_instantiate orchestrator
    ├── body_subst.rs             (521)  BodySubstituter (TypeParam→arg walk)
    ├── method_clone.rs           (271)  per-instance method clone + symbol mangle
    ├── subst.rs                  (297)  substitute / map_user_ids / remap_user_id
    ├── queries.rs                (45)   method_substitution / wrap_class_or_handle
    └── bounds.rs                 (69)   trait-bound verification at instantiation
```

Cross-referenced: `docs/sema/lowering/stdlib-class-synthesis.md`,
`stdlib-generic-monomorphisation.md`, `axle_hir/src/ty/{dimension,peel}.rs`,
`axle_common/src/abi/stdlib_naming.rs`, `axle_hir/src/naming.rs`.

---

## Résumé

| Severité | Compte |
|---|---|
| S1 (crash/memory/miscompile) | 1 |
| S2 (logic/architecture)      | 4 |
| S3 (convention/debt/oversized) | 7 |
| S4 (naming/idiom)            | 4 |
| **Total**                    | **16** |

| Catégorie | Verdict |
|---|---|
| Correctness — id remapping / collisions | Solide dans l'ensemble ; **un** fallback identité non gardé sur `StringId` (F-1) est le seul risque de miscompile silencieux. Les deux walkers couvrent un ensemble identique de sites porteurs d'id, tous exhaustifs (CONV-003/028). |
| `TypeId::new(0)` fuités (CONV-025) | **Aucun** en production. `FunctionId::new(0)` est le placeholder standard réécrit par `push_function`. `ArenaId::new(0)` ≠ `TypeId`. |
| `.unwrap()` / `panic!` (CONV-021/023) | **Aucun** en production. `.expect()` (generic_template:57) porte l'invariant. `Span::dummy()` confiné aux tests. |
| Architecture / responsabilités | Découpage par rôle correct, mais **triplication structurelle** des walkers d'id (F-2) et **dual-key constructeur** non centralisé (F-4). |
| Duplication | Forte entre `body_subst.rs` et `body_remap.rs` (F-2) ; `rebind_kind_class` dupliqué (F-7). |
| SSOT / hardcoding | Tags mono-dimension (`"i64"`) et clé `"Class.method"` dispersés (F-9, F-12). |
| File size (CONV-017) | **Aucune violation** du cap dur (450 lignes *production*, hors `#[cfg(test)]`). 3 fichiers proches du plafond (F-8). |

---

## Findings

### F-1 — [S1] `StdlibBodyRemapper::visit_expr` : fallback identité silencieux sur `StringId` → miscompile potentiel
`body_remap.rs:124-128`. Un `StringLiteral(sid)` dont l'id est absent de
`string_map` est **laissé inchangé** :

```rust
HirExprKind::StringLiteral(sid) => {
    if let Some(mapped) = self.string_map.get(sid) {
        *sid = *mapped;
    }
}
```

`build_string_map` (`generic_template.rs:164-171`) ré-interne **chaque**
entrée de `refs.strings`, donc tout `StringId` que la table de noms connaît
est mappé. Mais si le corps porte un `StringId` *absent* de `refs.strings`
(défaut de lockstep collecteur/remapper, ou blob `stdlib_meta.bin` périmé),
l'id stdlib-relatif survit et indexe **une autre entrée valide** de la table
de chaînes utilisateur — un `throw E("msg")` qui résout vers le mauvais
littéral, ou un index hors-borne. Contrairement au fallback identité sur
`TypeId` (`map_tid` → `unwrap_or(id)`, `body_remap.rs:44-46`), aucun passage
d'analyse aval (`assert_well_formed`, assignabilité) ne rattrape un
`StringId` « faux mais valide » : c'est une corruption IR sans diagnostic
(CONV-001). `map_fid` (`:54-58`) a la même forme mais une fonction mal
re-liée casse au link (symbole indéfini), donc bruyant ; le `StringId` est
le seul des trois à miscompiler en silence.

**Reco :** sur un `StringId`/`FunctionId` absent de sa map, pousser un
`internal_err` (drift métadonnée) plutôt que conserver l'id stdlib — le
contrat « names are the only stable key » (doc monomorphisation §metadata)
veut qu'un id non-nommé échoue, pas qu'il fuie. (à confirmer : prouver
qu'aucun corps de collection actuel ne porte un `StringId` hors `refs` —
si garanti, rétrograder en S2 « defensive gap ».)

### F-2 — [S2] Triplication du walker d'id : `BodySubstituter` ⟷ `StdlibBodyRemapper` ⟷ `BodyRefCollector`
`body_subst.rs` (`BodySubstituter`, ~250 lignes de match) et `body_remap.rs`
(`StdlibBodyRemapper`, ~190 lignes) sont deux `HirVisitMut` dont la
**structure de match est identique** sur l'ensemble exhaustif des sites
porteurs d'id : `visit_expr` (le grand match `HirExprKind`), `visit_stmt`
(`HirStmtKind`), `visit_call_target`, `visit_lvalue`, `visit_match_arm`,
`visit_catch_clause`, `visit_resource_decl`, `remap_pattern`,
`remap_array_cleanup`. Ils ne diffèrent que par **l'opération feuille**
appliquée à chaque `TypeId`/`HirType`/`FunctionId`/`StringId` :

- remapper : `self.map_tid(id)` (table de noms, many-to-many) ;
- substituter : `if id == template { instance }` + `substitute(TypeParam)`.

Le doc (`stdlib-generic-monomorphisation.md:44-49`) érige ceci en invariant :
trois walkers (collecteur côté build + ces deux côté user) doivent énumérer
le **même** ensemble, sous peine de fuite d'id. L'exhaustivité compile-time
est le filet, mais **chaque nouveau variant HIR porteur d'id force l'édition
synchrone de trois grands match** dans deux crates.

**Reco :** introduire un trait `IdRewriter { fn map_type_id(&mut, TypeId)
-> TypeId; fn map_type(&mut, &HirType) -> HirType; fn map_fn_id; fn
map_string_id; fn fresh_node_id; }` et **un seul** `HirVisitMut`
générique `IdWalk<R: IdRewriter>` qui porte l'unique squelette de match.
`StdlibBodyRemapper` et `BodySubstituter` deviennent deux `impl IdRewriter`
(quelques lignes chacun). La résolution `match type` propre au substituter
(`body_subst.rs:174-204`) se branche via un hook `pre_visit_expr` à défaut
no-op. Cela réduit ~440 lignes mirrorées à ~120 + un squelette, et fait du
*type system* (un seul match à maintenir) le garant du lockstep plutôt que
la discipline manuelle. C'est aussi le levier naturel de découpage de F-8.

### F-3 — [S2] Convention dual-key du constructeur dans `method_tables`, non centralisée
`register.rs`. La même map `naming.sigs.method_tables[class]` indexe « le
constructeur » sous **deux clés différentes selon la forme de classe** :

- handle natif → `register_synthetic_ctor` insère sous
  `stdlib_naming::CTOR_METHOD_KEY` = `"new"` (`register.rs:129`) ;
- exception / external / empty / generic → `register_exception_ctor`,
  `register_external_ctor`, `register_empty_ctor`, `register_ctor_table_entry`
  insèrent sous `axle_hir::naming::CTOR_NAME` = `"__ctor"`
  (`:231, :257, :347, :418`).

Confirmé : `CTOR_METHOD_KEY = "new"` (`abi/stdlib_naming.rs:17`) ≠
`CTOR_NAME = "__ctor"` (`naming.rs:30`). Le choix est *intentionnel* (codegen
`stdlib_handle_new` cherche `find_method(class, "new")`, le chemin heap
`invoke_ctor` cherche `"__ctor"`), mais la règle « quelle clé pour quelle
forme » est **dispersée sur 5 synthétiseurs** sans point unique. Un 6e
synthétiseur de ctor qui choisit la mauvaise clé produit un `new C()`
introuvable (S2 latent).

**Reco :** un helper unique `ctor_table_key(ctx, class_id) -> &str` (decide
handle vs heap), appelé par les 5 sites, pour matérialiser la décision en un
seul endroit (mirror de `ctor_self_param`, qui centralise déjà l'ABI du self).

### F-4 — [S2] `remap_template_method_slots` : collision de nom en release = mis-dispatch silencieux
`generic_template.rs:201-213`. La table `name_to_slot` est bâtie sur le
*short name* ; une collision n'est rattrapée que par `debug_assert!`
(`:206`). En release, un doublon de short-name **écrase** silencieusement le
slot et tout appel interne `this.method()` mis-dispatche. Acceptable au titre
du « debug-only invariant harness » (CONV-023) *si* l'unicité des membres est
garantie ailleurs pour les classes stdlib — mais aucune garde de production
n'existe. (à confirmer : `assert_well_formed` ou la lowering de classe
rejette-t-elle deux membres homonymes ? Si oui, rétrograder S3→S4.)

### F-5 — [S2] `instantiation_key` via `format!("{args:?}")` : clé de cache stringly-typed et fragile
`instantiate/mod.rs:61-63`. L'identité d'instanciation est la **chaîne Debug**
de `Vec<HirType>`. Justification réelle confirmée : `HirType` est `PartialEq`
mais **pas `Eq`/`Hash`** (`ty/mod.rs:59-65`, « callers that key maps on types
should intern via TypeId »), donc on ne *peut pas* keyer une `HashMap` sur
`Vec<HirType>` directement — le Debug-string est un contournement légitime.
Néanmoins : (a) coût — une allocation `String` par sonde de cache ; (b)
fragilité sémantique — l'identité du cache repose sur la stabilité du `Debug`
dérivé ; un changement de `Debug` casse silencieusement l'identité (soit
ré-instanciation dupliquée, soit collision → partage de `type_args` erronés,
ré-ouvrant le « frozen-return hole » que le design prétend fermer).

**Reco :** dériver une clé structurelle canonique stable (p.ex. un
`fn type_key(&HirType) -> CanonKey` réduisant chaque `HirType` à ses `TypeId`
+ tags d'enveloppe, indépendant de `Debug`), ou interner le tuple d'arguments
en un id. À défaut, documenter explicitement la dépendance au `Debug` comme
invariant testé.

### F-6 — [S3] Duplication `rebind_kind_class` (deux copies exhaustives identiques)
`generic_template.rs:240-257` et `method_clone.rs:170-193` : même match 5-arm
(`Method`/`StaticMethod`/`Constructor`/`Destructor`/`Free`) rebindant le
`class` et portant `self_param`. Le commentaire de `generic_template`
(`:238-239`) revendique la copie « kept local so the synthesis path and the
instantiation path stay decoupled ». Justification faible : c'est la *même*
opération, sans divergence. Les deux étant exhaustifs, un nouveau
`HirFunctionKind` casse les deux — mais autant n'en maintenir qu'un.

**Reco :** un seul `pub(super) fn rebind_kind_class(kind, class_id)` dans un
module partagé (`instantiate/subst.rs` ou un `kind.rs`), appelé des deux côtés.

### F-7 — [S3] `remap_pattern` + `remap_array_cleanup` dupliqués entre les deux walkers
`body_subst.rs:73-104` et `body_remap.rs:66-99` : `remap_pattern` (match
`HirPattern` avec récursion `Or`/`Struct`) et `remap_array_cleanup` (match
`ArrayElementCleanup`) sont **byte-identiques modulo `self.tid` vs
`self.map_tid`**. Absorbé par F-2 si le walker est unifié ; sinon extraire
deux helpers libres `remap_pattern_with(&impl Fn(TypeId)->TypeId, ...)`.

### F-8 — [S3] Trois fichiers proches du plafond CONV-017 (dense, pas en violation)
Comptes *production* (hors `#[cfg(test)]`, méthode `test_boundary.sh`) :
`instantiate/mod.rs` ~434, `body_subst.rs` ~442, `register.rs` ~426. **Aucun
ne dépasse 450** — les totaux bruts (529/521/494) incluent de gros modules de
test. Pas de violation mécanique, mais densité élevée et marge nulle.
Découpage suggéré, motivé par la cohésion (pas par le cap) :

- `instantiate/mod.rs` : extraire `clone_field_layout` + `rebuild_method_table`
  (et l'héritage handle/class-id) vers `instantiate/instance_tables.rs` ;
  le `DepthGuard` RAII vers `instantiate/depth.rs`. Laisse
  `try_instantiate_inner` comme orchestrateur pur.
- `body_subst.rs` / `body_remap.rs` : fondus par F-2 (le squelette unique
  vit dans `id_walk.rs`, les deux `IdRewriter` restent courts).
- `register.rs` : les 4 synthétiseurs de ctor partagent un préambule
  (`with_saved_fn_counters` + `ctor_self_param` + boucle de params) ; un
  helper `build_ctor_params(ctx, class_id, params_meta, span)` réduirait
  chaque synthétiseur de ~15 lignes.

### F-9 — [S3] Tags mono-dimension (`"i64"`, `"i32"`, `"f64"`, `"string"`) en littéraux dispersés
`instantiate/mod.rs:99` code en dur `Some("i64")` pour le repli classe, tandis
que `HirType::mono_dimension` (`ty/dimension.rs:114-145`) code les mêmes tags
pour les primitifs (`"i64"` pour `I64`, etc.). Le doc de `dimension.rs`
reconnaît que `mono_dimension_in` est « the sole decider of the class → i64
rule », mais le **tag `"i64"` lui-même** est dupliqué entre les deux fonctions
et entre crates. Drift improbable (tag ABI) mais non-SSOT.

**Reco :** des `pub const MONO_DIM_I64 / _I32 / _F64 / _STRING: &str` dans
`axle_common` (ou `axle_hir::ty::dimension`), consommés par les deux sites.

### F-10 — [S3] Deux substitutions parallèles du layout de champs (risque de drift de cohérence)
`instantiate/mod.rs` : `substituted_fields` (`:300-307`, pour
`HirTypeDef::Class.fields`) et `clone_field_layout` (`:372-394`, pour
`naming.sigs.field_layouts`) substituent **indépendamment** le même
`substitute(&ty, resolved_args)` sur deux représentations du layout. Elles
doivent rester ordre-pour-ordre et type-pour-type cohérentes ; rien dans le
code ne le verrouille. Coût de divergence : GEP/offset incohérent entre les
deux lectures aval. (à confirmer : un check valide-t-il `fields` ↔
`field_layouts` ?)

**Reco :** dériver l'un de l'autre, ou un helper `substitute_layout_pair`
unique produisant les deux à partir d'une seule source.

### F-11 — [S3] `synthesize_module_namespace` : `m.path.starts_with(&format!("{}/", prefix))` alloue par module
`mod.rs:95`. Le `format!` dans le filtre s'exécute pour chaque module à chaque
import-namespace. Mineur (n modules), mais le préfixe peut être calculé une
fois hors de la fermeture `filter`.

### F-12 — [S3] Convention `"Class.method"` répétée en `format!` inline
`format!("{}.{}", class_name, method_name)` apparaît `register_methods.rs:35`,
`synthesize.rs:163`, et la détection `export.name.contains('.')`
(`mod.rs:108`, `free_function.rs:154`). La forme « qualified method export
key » est une convention partagée avec `axle_stdlib/build.rs` mais sans
helper. CONV-006/SSOT en esprit (clé de table dérivée).

**Reco :** `axle_hir::naming::qualified_method_key(class, method) -> String`
+ `is_qualified_method_key(&str) -> bool`, déjà voisins de `ctor_of` /
`short_method_name`.

### F-13 — [S4] `mono_dimension_in` doc/comportement `Shared<i32>` : commentaire long, logique correcte
`instantiate/mod.rs:80-92`. Le bloc doc explique pourquoi `HeapShared<i32>`
est rejeté (pas de class id). Correct et testé (`:484-490`). Juste un
commentaire surdimensionné pour la règle « peel → None → defer ». Idiome OK.

### F-14 — [S4] `rebrand_user_class_symbol` fallback `format!("{}::<{}>", ...)`
`method_clone.rs:253`. Le repli produit des symboles exotiques
(`Box::get::<Box<i32>>`) quand aucun séparateur (`::`/`.`) ne matche. Unique
et inoffensif, mais lisible-douteux ; un commentaire d'exemple sur la sortie
aiderait. (Le doc de fonction le mentionne déjà — purement cosmétique.)

### F-15 — [S4] `try_instantiate_inner` : commentaire RAII redondant avec le code
`instantiate/mod.rs:142-148`. 7 lignes de commentaire sur le `DepthGuard`
RAII, alors que `DepthGuard`/`Drop` (`:164-183`) sont auto-explicatifs.
CONV-029 (intent, pas what) — le « pourquoi RAII » tient en une ligne.

### F-16 — [S4] `instantiation_key` et `format!("{}<{}>")` du pretty-name : deux conventions de rendu de nom
`instantiate/mod.rs:313` (`pretty_name = "{}<{}>"`) et `method_clone.rs:73`
(fallback `"{}<{}>"` avec `mono_dims.join(",")`) re-formattent le nom
d'instance. Le rendu canonique passe par `ctx.pretty_type` ; la cohérence du
nom affiché (`--emit=hir`, diagnostics) dépend de la convergence de ces
`format!`. Mineur, mais un `instance_display_name(name, &arg_names)` unique
fiabiliserait l'affichage.

---

## Doublons

| # | Sites | Nature | Action |
|---|---|---|---|
| F-2 | `body_subst.rs` (BodySubstituter) ⟷ `body_remap.rs` (StdlibBodyRemapper) + collecteur build | ~440 lignes de match exhaustif mirroré, ne différant que par l'op feuille | trait `IdRewriter` + un walker générique `IdWalk` |
| F-6 | `generic_template.rs:240` ⟷ `method_clone.rs:170` | `rebind_kind_class` identique | un helper partagé |
| F-7 | `body_subst.rs:73,84` ⟷ `body_remap.rs:66,77` | `remap_pattern` + `remap_array_cleanup` identiques modulo le mapper | absorbé par F-2, sinon helper libre |
| F-10 | `instantiate/mod.rs:300` ⟷ `:372` | double substitution du layout (`fields` vs `field_layouts`) | dériver l'un de l'autre |
| F-12 | `register_methods.rs:35`, `synthesize.rs:163`, `mod.rs:108`, `free_function.rs:154` | clé `"Class.method"` en `format!`/`contains('.')` | helper `naming::qualified_method_key` |

Le code de substitution de signature (`map_ty` dans `method_clone.rs:116`,
`map_t` dans `generic_template.rs:69`) applique la même paire
`remap_user_id(&substitute(...))` / `map_user_ids(...)` — convergente mais via
deux closures distinctes ; tolérable car les sources d'id diffèrent
(table-de-noms vs paire template/instance).

---

## Fichiers trop longs / découpage

**Aucun fichier ne viole le cap dur CONV-017 (≤450 lignes *production*).**
Les chiffres bruts cités dans la commande (mod 529, body_subst 521, register
494, body_remap 433) incluent les modules `#[cfg(test)]`, exclus par
`tools/lib/test_boundary.sh`. Production réelle :

| Fichier | Brut | `#[cfg(test)]` à | Production | Statut |
|---|---|---|---|---|
| `instantiate/mod.rs` | 529 | ~435 | ~434 | OK, marge nulle |
| `instantiate/body_subst.rs` | 521 | ~443 | ~442 | OK, marge nulle |
| `register.rs` | 494 | ~427 | ~426 | OK, marge nulle |
| `body_remap.rs` | 433 | ~309 | ~308 | OK |
| autres | — | — | <300 | OK |

Découpage **recommandé pour la cohésion** (pas pour le cap), détaillé en F-8 :
- `instantiate/mod.rs` → `instance_tables.rs` (`clone_field_layout` +
  `rebuild_method_table`) + `depth.rs` (`DepthGuard`).
- `body_subst.rs` + `body_remap.rs` → `id_walk.rs` (squelette) + deux
  `IdRewriter` courts (via F-2) : c'est le découpage à plus fort levier.
- `register.rs` → helper `build_ctor_params` partagé par les 4 synthétiseurs.

---

## Centralisation / SSOT

| Sujet | État actuel | Reco |
|---|---|---|
| Clé table-de-méthodes du constructeur | `"new"` (handle) vs `"__ctor"` (heap) choisis sur 5 sites (F-3) | helper `ctor_table_key(ctx, class_id)` unique |
| Tags mono-dimension `"i64"`/`"i32"`/`"f64"`/`"string"` | littéraux dans `dimension.rs` **et** `instantiate/mod.rs:99` (F-9) | `pub const` partagés dans `axle_common`/`ty::dimension` |
| Clé export `"Class.method"` | `format!`/`contains('.')` sur 4 sites (F-12) | `naming::qualified_method_key` / `is_qualified_method_key` |
| `rebind_kind_class` | dupliqué (F-6) | un helper partagé |
| Rendu nom d'instance `"{}<{}>"` | deux `format!` (F-16) | `instance_display_name` |
| `FunctionId::new(0)` placeholder | ~6 sites avant `push_function` | idiome standard et sûr — **pas** une violation ; ne pas toucher |
| Symboles FFI / mangling | passent tous par `axle_common::abi::symbol_dispatch::*` / `stdlib_symbol::*` | conforme CONV-005 |

---

## Synthèse priorisée

1. **F-1 (S1)** — Fermer le fallback identité silencieux sur `StringId`
   (et idéalement `FunctionId`) dans `StdlibBodyRemapper` : un id absent de
   la map doit lever un `internal_err` de drift métadonnée, jamais survivre.
   Seul chemin de miscompile silencieux identifié dans tout le périmètre.
2. **F-2 (S2)** — Unifier les deux walkers d'id derrière un trait
   `IdRewriter` + un `HirVisitMut` générique. Élimine la triplication la plus
   coûteuse à maintenir, réduit ~440 lignes mirrorées, et déplace le garant du
   lockstep vers le type system. Levier de découpage de F-8.
3. **F-3 (S2)** — Centraliser la décision de clé constructeur
   (`"new"` vs `"__ctor"`) en un seul helper ; convention dual-key
   actuellement éparpillée et fragile à étendre.
4. **F-4 / F-5 (S2)** — Confirmer la garde d'unicité de noms (F-4) ; remplacer
   la clé de cache `Debug`-string par une clé structurelle ou interner le
   tuple d'args (F-5).
5. **F-6, F-7, F-10, F-12 (S3 dedup)** — Helpers partagés ; F-7 absorbé par F-2.
6. **F-8 (S3)** — Découpage de cohésion (aucune violation de cap) une fois F-2
   appliqué.
7. **F-9, F-11, F-13..F-16 (S3/S4)** — SSOT des tags + nettoyages
   commentaires/format mineurs.

**Garanties préservées (rien à corriger) :** zéro `TypeId::new(0)`, zéro
`unwrap`/`panic`/`Span::dummy()` en production ; walkers exhaustifs sans `_`
(CONV-003/028) ; gestion du compteur de node-ids correcte
(`NodeIdAllocator` seedé après les synthèses ré-entrantes, high-water
republié sur `ctx` **et** `program`, `method_clone.rs:224-231` /
`generic_template.rs:82-94`) ; `with_saved_fn_counters` protège les compteurs
local/param du caller à chaque synthèse mid-lowering ; `DepthGuard` RAII borne
la récursion sur tous les chemins de sortie ; le contrat « sema decides »
tenu — codegen ne lit que les champs stampés. Le contrat de test
(`tests/samples`, `invariants.rs`) n'est touché par aucune des recommandations
(toutes sont des refactors internes iso-comportement, sauf F-1 qui transforme
un miscompile silencieux en diagnostic — à couvrir par un sample
`compile_fail` ciblé sur un blob `stdlib_meta.bin` incohérent).
