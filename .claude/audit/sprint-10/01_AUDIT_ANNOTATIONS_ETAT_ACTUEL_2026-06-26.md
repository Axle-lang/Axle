# 01 — Audit sourcé : l'état actuel des annotations dans Axle

> **Date** : 26 juin 2026 · **Sprint** : sprint-10
> **Méthode** : lecture intégrale de `axle_ast/declaration`, `axle_hir/program`, `axle_sema/hir_builder` + `hir_analyses`, `axle_codegen/hir_codegen/{ctx/attr,optimization,loops}`, `axle_common/vectorize`. Chaque finding est sourcé `fichier:ligne`. Aucune mesure n'est estimée — toutes sont issues de `grep`/`wc`.

---

## Table des matières

1. Les trois mécanismes disjoints (vue d'ensemble)
2. Mécanisme (A) — annotations surface : 4 chemins incohérents
3. Mécanisme (B) — faits compilateur : 45 champs + 25 bits + 26 passes
4. Mécanisme (C) — annotations de champ/classe : inexistantes
5. États illégaux représentables (defensive gaps)
6. Métriques consolidées
7. Synthèse : ce que chaque finding coûte

---

## 1. Les trois mécanismes disjoints

```
            ┌────────────────────────────────────────────────────────────────┐
  SOURCE    │  @derive(Eq)   @link_name("x")   @vectorize   @Entity   inline  │
            └───────┬──────────────┬───────────────┬────────────┬─────────┬───┘
                    │              │               │            │         │
        PARSE-TIME  │   SEMA       │   PARSE→AST→   │   (rien)   │  mot-clé│
        desugar     │   string-    │   HIR enum     │            │  is_inline
        (DERIVABLES)│   match      │   VectorizeHint│            │         │
                    ▼              ▼               ▼            ▼         ▼
            ClassMembers     HirFunction      HirStmt loop   ABANDONNÉ  HirFunction
            synthétisés      .link_name       .vectorize     (perdu)    .is_inline
                                                                          + 44 autres
                                                                          champs stampés
                                                                          par 26 passes
```

Aucune de ces quatre colonnes ne partage une ligne de code avec les autres. Il n'y a **ni type
commun « annotation résolue », ni registre, ni point de validation unique**.

---

## 2. Mécanisme (A) — annotations surface : 4 chemins incohérents

### 2.1 Le modèle AST commun existe (et c'est tout ce qui est commun)

`crates/axle_ast/src/declaration/annotation.rs:7`

```rust
pub struct Annotation { pub name: String, pub args: Vec<AnnotationArg>, pub span: Span }
pub enum AnnotationArg {
    Named { name: String, value: Expression },   // @GPU(backend="cuda")
    Positional(Expression),                       // @GPU("cuda")
}
```

Le parseur produit ce nœud uniformément (`crates/axle_parser/src/declarations/annotations.rs:25`,
`parse_annotations`). Il est attaché à :
- `Declaration.annotations` (`axle_ast/declaration/mod.rs:68`)
- `StructDecl`/`StructField.annotations` (`axle_ast/declaration/struct_decl.rs:23`)

**À partir de là, plus rien n'est commun.** Chaque nom prend un chemin distinct.

### 2.2 Chemin `@derive` — le **seul bon motif** (data-driven, parse-time)

`crates/axle_parser/src/declarations/derive/mod.rs:39`

```rust
const DERIVABLES: &[Derivable] = &[
    Derivable { name: "Eq",       synthesise: Parser::derive_eq },
    Derivable { name: "Ord",      synthesise: Parser::derive_ord },
    Derivable { name: "Hashable", synthesise: Parser::derive_hashable },
    Derivable { name: "ToString", synthesise: Parser::derive_tostring },
    Derivable { name: "Clone",    synthesise: Parser::derive_clone },
];
```

C'est exactement la forme cible : *une table nom→handler, l'ajout d'une entrée = un fichier + une
ligne*. **Mais** elle est isolée au parseur, ne couvre que `@derive`, et désugare immédiatement
(les annotations ne survivent pas). Le moteur cible **généralise ce motif** à toutes les annotations,
à tous les étages.

### 2.3 Chemin `@link_name` — string-match en sema

`crates/axle_sema/src/hir_builder/function/mod.rs:61`

```rust
pub(crate) fn extract_link_name(annotations: &[Annotation]) -> LinkName {
    for a in annotations {
        if a.name != "link_name" { continue; }      // ← littéral hardcodé, ligne 63
        ...
    }
}
```

- Le nom `"link_name"` est un **littéral** (l. 63), réécrit une seconde fois en l. 407
  (`name: "link_name".into()` lors du re-stamp crate-symbol).
- C'est la **seule** annotation déclarative que sema consomme. Toutes les autres tombent dans le
  vide (cf. §2.5).
- La validation (« present-but-malformed ») est *ad hoc* dans cette fonction, dupliquant la logique
  que le moteur centraliserait dans `AttrSchema`.

### 2.4 Chemin `@vectorize` / `@unroll` — un enum dispersé sur **16 fichiers**

`crates/axle_common/src/vectorize.rs:30` définit `VectorizeHint { Enable, Disable, Width, Unroll, UnrollDisable }`.
Ce seul concept de hint touche **16 fichiers** (mesuré) :

```
axle_common/src/{lib.rs, vectorize.rs, abi/loop_hints.rs}
axle_ast/src/{statement.rs, lib.rs}
axle_parser/src/statements/{loops.rs, mod.rs, tests.rs}
axle_hir/src/stmt/{loop_unroll.rs, payloads.rs}, axle_hir/src/lib.rs
axle_sema/src/hir_builder/stmt/loops.rs
axle_sema/src/hir_analyses/loop_unroll/mod.rs
axle_codegen/src/hir_codegen/loops/{range.rs, metadata.rs, mod.rs}
```

Le hint est : parsé (parser) → champ AST (statement) → copié champ HIR (stmt) → lu en codegen
(loops/metadata) → plus une analyse `loop_unroll` qui *infère* d'autres `VectorizeHint::UnrollDisable`.
**C'est la preuve du symptôme** : un attribut = un type + N copies manuelles à travers les couches,
là où le moteur transporte *tous* les attributs dans un seul `AttrSet` générique.

### 2.5 Chemin « tout le reste » — abandonné silencieusement

`docs/src/vectorisation/annotations.md` (§ *Unknown annotations*) :

> « Declaration slot … Names the compiler doesn't understand are not a hard error — they're
> carried through silently. »

En pratique « carried through » est inexact : après `function::convert` (qui ne lit que
`link_name`), la `Vec<Annotation>` de la déclaration **n'est jamais relue ni stockée** — elle est
*droppée* avec l'AST. Conséquence directe : **aucune annotation utilisateur ne peut survivre au
lowering**. `@deprecated`, `@cfg`, `@Entity`, `@Column`, `@Test` sont, à ce jour, des *no-op
invisibles*.

---

## 3. Mécanisme (B) — faits compilateur : 45 champs + 25 bits + 26 passes

Les « faits compilateur » (inline, cold, pureté, terminaison, fp_mode, intrinsic…) sont
conceptuellement des **annotations internes** : un nom + un fait booléen/enum attaché à une fonction.
Aujourd'hui chacun est un **champ HIR hardcodé**.

### 3.1 `HirFunction` — 45 items publics, dont ~15 sont des stamps d'analyse

`crates/axle_hir/src/program/function.rs:182` (`pub struct HirFunction`). Champs qui sont des
*sorties d'analyse* (donc des « attributs internes » déguisés en champs) :

```
is_inline · fp_mode · may_throw · returns_owned_string · uses_arena · ctor_inits_all
effective_return_type · tail_expr_returns · inline_hint · link_name · intrinsic
async_frame · async_owned_string_fields · is_template_body · carried_body
```

Chacun :
- est un champ dédié (taille mémoire fixe par fn, qu'il soit pertinent ou non) ;
- a une passe dédiée dans `hir_analyses/` qui le stampe ;
- est lu par un site codegen dédié (ex. `optimization/attrs/inline_hint.rs:25` lit `f.inline_hint`).

### 3.2 `AnalysesRun` — 25 bits de bookkeeping, N points de synchronisation

`crates/axle_hir/src/program/mod.rs:268`

```rust
pub struct AnalysesRun {
    pub may_throw: bool, pub tail_call: bool, pub call_effects: bool, pub purity: bool,
    pub termination: bool, pub cold_fn: bool, pub arena_usage: bool,
    pub returns_owned_string: bool, pub ffi_string_ownership: bool, pub ctor_init: bool,
    pub zero_init: bool, pub loop_shape: bool, pub alloc_routing: bool,
    pub loop_arena_scope: bool, pub loop_unroll: bool, pub index_signedness: bool,
    pub main_signature: bool, pub tail_expr: bool, pub param_abi_attrs: bool,
    pub load_abi_attrs: bool, pub inline_decision: bool, pub subclass_closure: bool,
    pub trait_vtables: bool, pub template_body: bool, pub intrinsic_lowering: bool,
}
```

Le **doc-comment du champ avoue le coût** (l. 260-266) :

> « adding a new analysis means adding its bit AND its flip in the `run` site AND a check in
> `HirProgram::assert_analyses_ran`. »

Mesure : **29 sites** touchent `analyses_run.*` / `assert_analyses_ran` (grep). Ajouter *une*
analyse = toucher **au minimum 4 endroits** (champ HIR + bit + flip + assert), souvent 6 (le reader
codegen + la doc). C'est précisément la dette « muter le langage sans toucher 100 fichiers » que la
consigne vise.

### 3.3 26 passes `hir_analyses`, sans surface de déclaration commune

`crates/axle_sema/src/hir_analyses/` contient 26 modules. Leur ordre + dépendances sont encodés
*impérativement* dans `mod.rs::run_all` (commentaires « must run after X ») au lieu d'être une
**table de dépendances vérifiée**. Exemple `hir_analyses/mod.rs:107` : « run AFTER `ctor_init`
(it reads `ctor_inits_all`) » — une précondition exprimée en prose, non vérifiée mécaniquement.

> Note : le sprint-09 (`axle_sema_pass`) propose déjà un ordonnanceur générique de passes. Le moteur
> d'annotations s'y **branche** : un fait compilateur devient « un handler enregistré avec
> `requires: [..]} » au lieu d'un commentaire + un bit.

---

## 4. Mécanisme (C) — annotations de champ / classe : inexistantes

`crates/axle_hir/src/program/type_def.rs:13`

```rust
pub struct HirField { pub name: String, pub ty: HirType, pub span: Span }   // ← pas d'attrs
```

Et `HirTypeDef::Class { name, base, traits, fields, methods, type_params, type_args, template_id, span }`
(l. 31) — **aucune liste d'annotations**. Pourtant l'AST *les a* (`StructField.annotations:23`).
Elles sont donc :
1. parsées,
2. validées par personne,
3. **jetées** au lowering (`type_def/mod.rs:109` construit les champs HIR sans relire `annotations`).

**Conséquence ORM** : il est *structurellement impossible* aujourd'hui d'exprimer
`@Column("user_id") id : i64` et de retrouver `"user_id"` plus tard — l'information n'a aucun support
dans le HIR. C'est le manque le plus béant vis-à-vis de la consigne (« voir quels fields ont quels
annotations », « construire des objets ORM »).

---

## 5. États illégaux représentables (defensive gaps)

| # | État illégal actuellement représentable | Site | Conséquence |
|---|---|---|---|
| I-1 | Une annotation sur une cible illégale (`@vectorize` sur une `fn`, `@link_name` sur une `class`) n'est rejetée que *si* un chemin ad hoc la regarde ; sinon silencieuse | (A) §2.5 | Annotation utilisateur qui « ne fait rien » sans diagnostic — piège LSP |
| I-2 | `@link_name` malformé géré par un `enum LinkName` *local* à `function/mod.rs` ; aucune autre annotation n'a d'équivalent | function/mod.rs:48 | Validation non réutilisable ; chaque future annotation réinvente sa propre détection de malformé |
| I-3 | `AnalysesRun` peut être lu *avant* que la passe ait tourné — le défaut `false` se confond avec « non analysé » | program/mod.rs:268 | « empty set just means no analysis ran » : conservatisme correct mais fragile, non typé |
| I-4 | Deux annotations contradictoires sur le même item (`@inline` + `@cold`) ne sont conciliées nulle part | — | Comportement dépend de l'ordre des passes, non spécifié |
| I-5 | Annotation de champ totalement perdue | §4 | ORM/réflexion impossible |

Le moteur ferme I-1…I-5 par construction : la validation de cible + arguments + conflits vit dans
`AttrSchema`, un seul `AttrResolver` la fait tourner, et l'absence d'analyse devient un `Option`
typé (pas un `false` ambigu).

---

## 6. Métriques consolidées

```
  Annotations surface reconnues  ............. 4 noms câblés (@derive, @link_name, @vectorize, @unroll)
                                               + 0 utilisateur survivant au lowering
  Chemins de traitement distincts  .......... 4 (parse-desugar | sema string-match | enum dédié | abandon)
  Champs « stamp d'analyse » sur HirFunction  ~15 / 45 champs publics
  Bits AnalysesRun  ......................... 25
  Sites touchant analyses_run / assert  ..... 29
  Passes hir_analyses  ...................... 26 (ordre en prose, non vérifié)
  Fichiers touchés par VectorizeHint  ....... 16 (un seul concept de hint)
  Stockage d'attribut sur HirField/Class  ... 0
  Type commun « annotation résolue »  ....... 0  (n'existe pas)
  Registre nom→schéma+handler  .............. 0  (n'existe pas)
  Réflexion runtime  ........................ 0  (n'existe pas ; seul __type_id:i32 présent)
```

---

## 7. Synthèse — ce que chaque finding coûte

| Finding | Coût présent | Levé par |
|---|---|---|
| (A) 4 chemins incohérents | toute nouvelle annotation choisit *quel* chemin réinventer | registre + `AttrResolver` unique (rapport 02/03) |
| (A) noms hardcodés (`"link_name"`, …) | typo silencieuse, pas de SSOT | `attr_names.rs` (rapport 05) |
| (A) `VectorizeHint` ×16 | un hint = 16 fichiers | `AttrSet` générique porté sur le nœud (rapport 02) |
| (A) reste abandonné | features utilisateur impossibles | `AttrSet` survit au lowering (rapport 02) |
| (B) 45 champs + 25 bits + 29 sites | une analyse = ≥4 endroits | handler enregistré + `requires` (rapport 02/03/06) |
| (B) ordre en prose | régressions silencieuses d'ordre | table de dépendances vérifiée (rapport 03) |
| (C) 0 stockage champ/classe | ORM/réflexion impossibles | `AttrSet` sur `HirField`/`HirTypeDef` (rapport 02/04) |
| (I-1…I-5) états illégaux | diagnostics manquants / fragiles | `AttrSchema` + `Option` typé (rapport 02) |

---

*Fin du document 01. Suite : `02_ARCHITECTURE_MOTEUR_ANNOTATIONS_2026-06-26.md`.*
