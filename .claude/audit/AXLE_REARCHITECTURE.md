# Axle — Rapport d'audit & nouvelle architecture sema/codegen

> **But du document.** Identifier *exhaustivement* les défauts
> structurels, algorithmiques et opérationnels des modules
> `axle_sema` et `axle_codegen` tels qu'ils sont écrits aujourd'hui,
> puis proposer une nouvelle architecture qui ferme — par
> construction — les classes de bugs récurrents : spans erronés,
> mélange thématique, états globaux fragiles, ownership flou,
> diagnostics formatés via `Debug`, etc.
>
> Le document est divisé en cinq parties :
>
> - **§1** — État des lieux : ce qui marche, ce qui *prétend*
>   marcher, et les écarts entre la spec et le code livré.
> - **§2** — Catalogue des problèmes (P-01 … P-NN), classés par
>   sévérité et par axe (architecture, données, algorithme, span,
>   ownership, ergonomie diagnostics, dette).
> - **§3** — Nouvelle architecture cible. Schémas ASCII, couches,
>   responsabilités, frontières.
> - **§4** — Plan algorithmique complet : arbre d'appel, contrats
>   d'entrée/sortie de chaque fonction, invariants exhaustifs.
> - **§5** — Migration : ordre des phases, garanties pour les
>   tests existants (`tests/samples/compile_pass/**/*.axle` doivent
>   continuer à passer ; `tests/samples/compile_fail/**/*.axle`
>   doivent continuer à échouer avec **le bon code d'erreur**).

---

## Table des matières

- [Conventions de notation](#conventions-de-notation)
- [§1. État des lieux](#1-état-des-lieux)
  - [1.1 Carte du territoire](#11-carte-du-territoire)
  - [1.2 Dette de spec : la doc ment](#12-dette-de-spec--la-doc-ment)
  - [1.3 Métriques de surface](#13-métriques-de-surface)
- [§2. Catalogue des problèmes](#2-catalogue-des-problèmes)
  - [2.1 Architecture & couches](#21-architecture--couches)
  - [2.2 État partagé : `SemaCtx`, `HirCodegen`](#22-état-partagé--semactx-hircodegen)
  - [2.3 Pipeline & ordre des passes](#23-pipeline--ordre-des-passes)
  - [2.4 Spans : le talon d'Achille](#24-spans--le-talon-dachille)
  - [2.5 Ownership & mémoire](#25-ownership--mémoire)
  - [2.6 Diagnostics & UX d'erreur](#26-diagnostics--ux-derreur)
  - [2.7 Mélanges thématiques](#27-mélanges-thématiques)
  - [2.8 Dette tactique (unwrap, expect, panics implicites)](#28-dette-tactique-unwrap-expect-panics-implicites)
  - [2.9 Codegen — bugs spécifiques](#29-codegen--bugs-spécifiques)
  - [2.10 Récapitulatif des problèmes](#210-récapitulatif-des-problèmes)
- [§3. Nouvelle architecture](#3-nouvelle-architecture)
  - [3.1 Vue d'ensemble (10 000 ft)](#31-vue-densemble-10-000-ft)
  - [3.2 Couches L1–L4 redéfinies](#32-couches-l1l4-redéfinies)
  - [3.3 Crates & frontières](#33-crates--frontières)
  - [3.4 Pipeline sema en 7 phases déterministes](#34-pipeline-sema-en-7-phases-déterministes)
  - [3.5 Pipeline codegen en 4 phases déterministes](#35-pipeline-codegen-en-4-phases-déterministes)
  - [3.6 Le système de spans repensé](#36-le-système-de-spans-repensé)
  - [3.7 Le système d'ownership repensé](#37-le-système-downership-repensé)
- [§4. Plan algorithmique complet](#4-plan-algorithmique-complet)
  - [4.1 Conventions de signature](#41-conventions-de-signature)
  - [4.2 Arbre d'appel sema](#42-arbre-dappel-sema)
  - [4.3 Arbre d'appel codegen](#43-arbre-dappel-codegen)
  - [4.4 Contrats par fonction](#44-contrats-par-fonction)
  - [4.5 Tableau de couverture exhaustive](#45-tableau-de-couverture-exhaustive)
- [§5. Plan de migration](#5-plan-de-migration)
  - [5.1 Phasage](#51-phasage)
  - [5.2 Garanties testuelles](#52-garanties-testuelles)
  - [5.3 Backstops & invariants vérifiés](#53-backstops--invariants-vérifiés)
- [Annexes](#annexes)

---

## Conventions de notation

- `[P-NN]` — identifiant de problème (Problem). Suivi d'un niveau
  `S1` (bloquant) / `S2` (sérieux) / `S3` (warning) / `S4` (info).
- `[I-NN]` — identifiant d'invariant à imposer (Invariant) dans la
  nouvelle architecture.
- `[F-NN]` — identifiant de fix (Fix) appliqué par la nouvelle
  architecture, en regard d'un ou plusieurs `P-NN`.
- Les flèches `→` dans les schémas représentent des dépendances
  *consommatrices* (le côté `→ X` consomme `X`). Les flèches `⇢`
  marquent une dépendance *contractuelle uniquement* (trait, type
  exposé, pas de couplage d'implémentation).
- Code Rust en *bloc fenced* avec `rust` ; code Axle avec `axle`.

---

# §1. État des lieux

## 1.1 Carte du territoire

Le pipeline livré aujourd'hui est :

```
                 .axle source file
                       │
                       ▼
              ┌─────────────────┐
              │   axle_lexer    │  logos
              └────────┬────────┘
                       ▼
                Vec<SpannedToken>
                       │
                       ▼
              ┌─────────────────┐
              │  axle_parser    │  Pratt + RD
              └────────┬────────┘
                       ▼
              axle_ast::Program  (NodeId, Span partout)
                       │
                       ▼
              ┌──────────────────────────────────┐
              │             axle_sema             │
              │                                   │
              │  synthesize_imports               │  (mod.rs)
              │  preregister_ids                  │  (passes.rs / RegisterVisitor)
              │  preregister_signatures           │  (passes.rs / SignatureVisitor)
              │  lower_declarations               │  (passes.rs / LowerVisitor)
              │  ──── si erreurs : abort ────     │
              │  escape::promote_stack_alloc      │  (escape.rs)
              │  ownership_check::check           │  (ownership_check.rs)
              │  exception_check::check           │  (exception_check.rs)
              │  flow::check                      │  (flow.rs)        ← non documenté en §4 doc
              │  return_type::check               │  (return_type.rs) ← non documenté en §4 doc
              │  range_check::check               │  (range_check.rs) ← non documenté en §4 doc
              │  assert_well_formed (debug)       │
              │  validate_references (debug)      │
              └────────┬──────────────────────────┘
                       ▼
              axle_hir::HirProgram
                       │
                       ▼
              ┌──────────────────────────────────┐
              │          axle_codegen             │
              │                                   │
              │  HirCodegen::new                  │
              │  decl_types::declare_all          │  (struct LLVM types)
              │  for f in functions:              │
              │      functions::declare(f)        │  (signatures)
              │  TypeIndices::compute             │  (lookup index)
              │  for f in functions:              │
              │      functions::emit_body(f)      │  (corps)
              └────────┬──────────────────────────┘
                       ▼
                 inkwell::Module
                       │
                       ▼
            ┌─────────────────┐
            │  llc + ld.lld   │
            └────────┬────────┘
                     ▼
                 binaire
```

À première vue c'est propre. Le problème commence dès qu'on
enlève le couvercle.

## 1.2 Dette de spec : la doc ment

Premier signal d'alarme : **la spec `04-SEMA.md` ne décrit pas le
code livré**.

| Document `04-SEMA.md` annonce            | Code réel livré                                                        |
| ---------------------------------------- | ---------------------------------------------------------------------- |
| `type_check::check` une seule passe à 4 visiteurs | `flow::check` + `return_type::check` + `range_check::check` (3 fichiers) |
| `5. exception_check` puis `6.` puis `7.` | `escape` → `ownership` → `exception` → `flow` → `return_type` → `range` |
| Erreurs E0007/E0010-E0012 « retirées »   | E0010 toujours utilisé ailleurs ; numérotation incohérente            |
| 1 entrée publique `analyze_with_opts`    | 4 entrées (`analyze`, `analyze_with_stdlib`, `analyze_stdlib_module`, `analyze_with_opts`) |
| « `lib.rs` est un thin delegator »       | `lib.rs` ré-exporte 5 symboles, `mod.rs` du `hir_builder` en exporte 28 |
| Module `type_check.rs`                   | Le fichier **n'existe pas** ; il a été éclaté sans mise à jour de la doc |

**[P-01 / S2] La doc et le code ne convergent pas.** C'est en
soi un bug : la doc est une spécification, donc *dérive sémantique*
inévitable à chaque refactor sans validation croisée. Le code
finit par devenir la spec ; la spec devient un wiki obsolète qui
trompe les nouveaux contributeurs.

## 1.3 Métriques de surface

| Crate           | Lignes  | Fichiers `.rs` | Notes                              |
| --------------- | ------- | -------------- | ---------------------------------- |
| `axle_sema`     | ~14 800 | 39             | dont 4 431 dans `hir_builder/`     |
| `axle_codegen`  | ~10 200 | 26             | dont 6 608 dans `hir_codegen/`     |
| `axle_hir`      | ~5 800  | —              | nœuds + visiteurs                  |
| `axle_common`   | ~2 100  | —              | `Span`, `NodeId`, ABI              |

`hir_builder/` contient 23 sous-fichiers `expr/` et 9 sous-fichiers
`stmt/`. La granularité est saine *en surface* — chaque thème a son
fichier. Mais l'aiguillage `expr/mod.rs::dispatch_binary` mélange
encore concaténation string et arithmétique (cf. §2.7).

---

# §2. Catalogue des problèmes

## 2.1 Architecture & couches

### `[P-02 / S2]` Le `SemaCtx` est un *god object*

`SemaCtx` (cf. `crates/axle_sema/src/hir_builder/ctx.rs`)
agrège **17 champs** mutables traversant 100 % du code. Extraits :

```rust
pub struct SemaCtx {
    pub program: HirProgram,         // résultat en construction
    pub errors: Vec<SemanticError>,  // accumulateur
    pub scope: ScopeEnv,             // état per-fn
    pub current_locals: Vec<HirLocal>,
    pub is_stdlib_module: bool,
    pub naming: NamingCache,         // 8 sous-tables
    pub stdlib_meta: StdlibMetadata,
    pub current_class: Option<TypeId>,
    pub current_self_param: Option<ParamId>,
    next_hir_node_id: u32,
    next_local_id: u32,
    next_param_id: u32,
}
```

Et `NamingCache` :

```rust
pub struct NamingCache {
    pub types_by_name:    HashMap<String, TypeId>,
    pub functions_by_name: HashMap<String, FunctionId>,
    pub imports_by_name:  HashMap<String, String>,
    pub globals_by_name:  HashMap<String, (GlobalId, HirType)>,
    pub field_layouts:    HashMap<TypeId, Vec<FieldLayoutEntry>>,
    pub method_tables:    HashMap<TypeId, HashMap<String, MethodEntry>>,
    pub class_type_ids:   HashSet<TypeId>,
    pub stdlib_handle_classes: HashSet<TypeId>,
    pub fn_return_types:  HashMap<FunctionId, HirType>,
}
```

**Conséquences observables** :

1. **Chaque sous-passe accède à un super-ensemble de l'état dont
   elle a vraiment besoin.** Personne n'a besoin de
   *toute* la `NamingCache` ; mais comme c'est `&mut SemaCtx`,
   personne n'a la possibilité d'exprimer une dépendance plus
   fine.
2. **Le borrow checker souffre** : on voit déjà dans
   `expr/calls.rs:139` un `Vec<HirType>` cloné juste pour
   « relâcher l'emprunt sur `ctx.program` afin d'émettre
   `ctx.err()` ». C'est un symptôme : la même structure mute le
   `program` *et* la liste d'erreurs, donc on est obligé de
   cloner pour libérer un emprunt.
3. **Deux sources de vérité.** Le retour-type d'une fonction est
   stocké à *deux* endroits :
   - `ctx.naming.fn_return_types[fid]` (alimenté par
     `preregister_signatures`)
   - `ctx.program.functions[fid].return_type` (écrit par
     `lower_declarations`)
   Le helper `fn_return_type` (`expr/calls.rs:186`) lit le
   premier, *fallback* sur le second. Quand ils divergent, on a
   un bug silencieux.

### `[P-03 / S2]` `HirCodegen` est lui aussi un *god object*

Même schéma côté codegen (`hir_codegen/mod.rs:84`) :

```rust
pub(crate) struct HirCodegen<'ctx, 'hir> {
    pub(crate) context: &'ctx Context,
    pub(crate) module: Module<'ctx>,
    pub(crate) builder: Builder<'ctx>,
    pub(crate) type_mapper: HirTypeMapper<'ctx>,
    pub(crate) hir: &'hir HirProgram,
    pub(crate) functions: Vec<FunctionValue<'ctx>>,
    pub(crate) indices: TypeIndices<'hir>,
    pub(crate) current_class: Option<u32>,
    pub(crate) string_globals: HashMap<u32, GlobalValue<'ctx>>,
    pub(crate) locals: HashMap<u32, PointerValue<'ctx>>,
    pub(crate) params: HashMap<u32, PointerValue<'ctx>>,
    pub(crate) loop_stack: Vec<LoopContext<'ctx>>,
    pub(crate) stdlib_meta: StdlibMetadata,
    pub(crate) current_this: Option<u32>,
    pub(crate) defer_stack: Vec<Vec<HirStmt>>,
    pub(crate) thunk_counter: u32,
}
```

Tous les champs sont `pub(crate)`, donc tous les sous-modules
peuvent muter n'importe quoi à n'importe quel moment. Pas
d'invariants protégés ; toute la cohérence est *implicite*.

### `[P-04 / S3]` Les couches L1–L4 sont annoncées mais pas vérifiées

La spec `00-SETUP.md` annonce 8 règles architecturales et un
agent `@coherence`. En pratique :

- L'agent `@coherence` est un prompt, pas un linter. Aucun CI
  enforce les couches.
- L'invariant « codegen ne dépend que de `axle_common` +
  `axle_hir` » est respecté en surface mais **pas exprimé dans
  `Cargo.toml`** par un mécanisme bloquant. Quelqu'un pourrait
  ajouter `axle_ast = …` à `axle_codegen/Cargo.toml` sans alerte.

## 2.2 État partagé : `SemaCtx`, `HirCodegen`

### `[P-05 / S2]` Mutation libre = bugs d'ordre

`SemaCtx` mute pendant le *lowering* d'une expression. Exemple
typique dans `function_builder.rs:170` :

```rust
let prev_class = pin_class.map(|c| ctx.current_class.replace(c));
let prev_self  = self_param_id.map(|id| ctx.current_self_param.replace(id));
let hir_body   = block::convert(ctx, body);
if let Some(p) = prev_class { ctx.current_class = p; }
if let Some(p) = prev_self  { ctx.current_self_param = p; }
```

Ce pattern *save-restore* est :
- **non-RAII** — un `?` au milieu de `block::convert` quitte sans
  restaurer (ici `block::convert` ne renvoie pas `Result`, donc
  ça passe pour le moment, mais c'est un *footgun* qui apparaîtra
  dès qu'on remontera des erreurs « fatales » par `?`).
- **non-composable** — on ne peut pas pousser deux contextes en
  parallèle (penser : deux lambdas imbriquées avec leur propre
  `current_class`).
- **muet** — si quelqu'un oublie de restaurer, la fonction
  *suivante* hérite du `current_class` précédent. Bug silencieux.

### `[P-06 / S2]` `next_local_id` / `next_param_id` partagés entre fonctions

`begin_function()` réinitialise les compteurs. Mais le code de
*body lowering* peut, en théorie, allouer un local *avant* le
`begin_function` correspondant si on commet une erreur d'ordre
des passes. Aucune garantie de type ne l'empêche. Une convention
documentée n'est pas une garantie.

### `[P-07 / S3]` Dépendance circulaire latente

`SemaCtx` détient le `HirProgram`. Pendant les passes 4-7
(escape, ownership, exception, flow, return_type, range), on
appelle des modules qui prennent `&HirProgram` *sans* le
`SemaCtx`. Mais `flow.rs` et `return_type.rs` accumulent leurs
erreurs dans un `Vec<SemanticError>` *passé séparément*, alors
que `lower_declarations` les met dans `ctx.errors`. Deux canaux
d'erreurs pour le même type. Il faut savoir lequel utiliser à
quel moment.

## 2.3 Pipeline & ordre des passes

### `[P-08 / S1]` Forward references et timing

Le pipeline est :

```
1. preregister_ids        ──→ remplit functions_by_name, types_by_name
2. preregister_signatures ──→ remplit fn_return_types, params (arity)
3. lower_declarations     ──→ lower les corps
   ├── pendant le lowering, on consulte fn_return_types
   ├── on consulte program.functions[fid].params
   └── on appelle check_call_signature qui compare
       les types d'arguments aux types de paramètres
       de la fonction *appelée*
```

Le hic : pendant `lower_declarations`, l'ordre dans lequel on
traite les fonctions est l'ordre AST. Si `f` appelle `g` et que
`g` est déclaré *après* `f`, à l'instant où on lower l'appel à
`g(x)` :

- `g.return_type` est dans `fn_return_types` → OK.
- `g.params` est posé dans `program.functions[g_id]` par
  `preregister_signatures` → **OK aussi**, mais via un mécanisme
  fragile : `SignatureVisitor::record` écrit dans `slot.params`
  *via un `if let Some(slot) = ctx.program.functions.get_mut(fid.0 as usize)`*.

  Si la fonction n'a pas été pré-réservée par `RegisterVisitor`
  (cas : un nom dupliqué a été rejeté en phase 1, donc le slot
  n'existe pas), la ligne `slot.params = …` est silencieusement
  skippée. Conséquence : l'arity check fait `expected = 0` pour la
  fonction fantôme, et tout appel valide est diagnostiqué E0006
  *en plus* de l'E0003 originel.

### `[P-09 / S2]` Cascade de diagnostics

Une seule erreur en phase 1 (duplicate, undefined type, etc.)
produit un effet domino sur les phases 2-7. Les compilateurs
matures ont une notion de **failure mode** — quand une erreur
critique est rencontrée, on annote ses descendants pour qu'ils
soient ignorés par les passes ultérieures.

Axle a une demi-tentative : `HirType::Error` est censé
*absorber silencieusement* tout type-check downstream. Mais :

1. C'est appliqué de manière *ad hoc* (cf.
   `arith_binary.rs:46` : `is_numeric_or_deferred` accepte
   `HirType::Unit | HirType::Error` — pourquoi `Unit` ? c'est
   « parce qu'on suppose qu'un Unit qui arrive ici a déjà émis
   une erreur ». Ça fonctionne par coïncidence, pas par design.)
2. Aucun mécanisme pour les *expressions* error-flagged
   (l'expression elle-même peut être `HirExprKind::Error`, mais
   son type n'est pas forcément `HirType::Error` — voir
   `error_placeholder` dans `expr/mod.rs:215` qui fixe le type à
   `HirType::Unit`).

### `[P-10 / S2]` Les passes HIR ne sont pas idempotentes

`escape::promote_stack_allocations` mute le `program` en place.
Si on l'appelle deux fois, la seconde fois ne fait rien — OK.
Mais `ownership_check::check` itère sur `program.functions` et
peut produire des doublons d'erreurs s'il est appelé deux fois.
Pas critique pour l'instant (rien ne le rappelle), mais c'est une
fragilité — la *signature* de la fonction ne distingue pas
« j'analyse » de « j'ai déjà analysé ».

### `[P-11 / S2]` Synthesize-imports tient à un fil

`synthesize_imports` (mod.rs) doit tourner **avant**
`preregister_ids` pour que les ids stdlib occupent les slots
0..N. C'est documenté en commentaire. Aucune assertion, aucun
type, aucun test. Si quelqu'un inverse les deux lignes par
accident, tout l'index `functions_by_name` pointe sur les
mauvaises fonctions et le compilateur produit silencieusement
du code qui appelle la mauvaise routine.

## 2.4 Spans : le talon d'Achille

Les bugs liés aux spans, mentionnés explicitement par l'auteur
du projet, ont une cause structurelle claire.

### `[P-12 / S1]` Pas de distinction *type-level* entre span réel, hérité, synthétique

```rust
pub struct Span {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: u32, end: u32) -> Self { … }   // span sans source
    pub fn dummy() -> Span { /* SYNTHETIC = u32::MAX */ }
    pub fn is_synthetic(&self) -> bool { /* start == SYNTHETIC */ }
}
```

Tous les nœuds (AST, HIR) embarquent un `Span` du même type.
Conséquences :

- Le lowering peut *réutiliser* le span d'un parent sur un
  enfant synthétique (très courant dans `string_concat.rs`,
  `allocation.rs`, etc.).
- Le codegen synthétise des HirExpr / HirStmt avec
  `Span::dummy()` à 9 endroits (logic.rs, calls.rs, ops.rs).
  Quand un diagnostic surgit en phase de vérification *post-codegen*
  sur un de ces nœuds, l'utilisateur voit `<synthetic>`.
- La fonction `Span::is_empty()` retourne `true` pour un span
  synthétique (puisque `start == end == u32::MAX`, donc
  `start >= end` est `true`), ce qui est **incohérent** avec
  l'intention du flag `is_synthetic`.

### `[P-13 / S1]` Span d'un nœud composé = span concatené, mais pas calculé

L'AST a un `Span` par nœud. Quand on lower une expression `a + b`,
le HIR `HirExpr` final reçoit un span — lequel ? Selon le
fichier :

- `arith_binary::check(ctx, op, lhs, rhs, span)` → `span` est
  passé par le dispatcher (`expr/mod.rs:dispatch_binary`).
- Mais `dispatch_binary` reçoit `span` du caller… qui est
  `convert_expression(ctx, expr)` qui passe `expr.span` — le span
  du nœud Binary entier.

Donc le HIR `ArithBinary` carries le span du Binary, pas la
*plage* `lhs.span ⨃ rhs.span`. C'est cohérent *si* le parser
produit un span Binary qui couvre les deux opérandes — *si*. Or
le parser, en cas de récupération d'erreur, peut produire un span
court (juste l'opérateur). Le diagnostic résultant pointe alors
sur l'opérateur seul : `1 + ghost` souligne `+` au lieu de `ghost`.

### `[P-14 / S1]` Span de paramètre `self` synthétique invisible

Dans `function_builder.rs:160`, le `self` injecté reçoit le span
de la **fonction entière**, pas un span pointu. Diagnostic E0280
sur `self` pointe sur la signature, pas sur l'usage incriminé.
(Cas extrême : aucun usage propre n'est facile à pointer car le
self est implicite.)

### `[P-15 / S1]` Span synthetique en codegen → erreur Internal qui fuit

Le codegen renvoie `CodegenError::Internal(msg)` à plusieurs
endroits avec un message qui ne contient pas de span. Si l'erreur
remonte à la CLI, l'utilisateur voit un texte sans localisation.
Pour l'utilisateur final c'est : « le compilateur a planté quelque
part ». Pour debug : galère.

### `[P-16 / S2]` `format!("{:?}", ty)` dans les diagnostics

```
crates/axle_sema/src/hir_builder/return_type.rs:49: &format!("{:?}", self.expected),
crates/axle_sema/src/hir_builder/return_type.rs:50: &format!("{:?}", e.ty),
crates/axle_sema/src/hir_builder/flow.rs:35:        &format!("{:?}", f.return_type),
crates/axle_sema/src/hir_builder/flow.rs:80:        &format!("{:?}", expr.ty),
```

Tu te ramasses des messages d'erreur du genre :

```
expected HeapOwned(User(TypeId(3))) found I32
```

au lieu de :

```
expected Point* found i32
```

Alors qu'il existe `ctx.pretty_type(&ty)` qui fait exactement le
bon rendu. Ces 4 sites sont des oublis. Mais surtout : il n'existe
**aucun mécanisme** pour empêcher qu'on en ajoute. Un simple
`grep` en CI résoudrait ça mais n'est pas en place.

## 2.5 Ownership & mémoire

### `[P-17 / S1]` `mut<T>` est un marqueur cosmétique

D'après `09-MEMORY.md` §2.2 :

> `mut<>` est un marqueur de lisibilité **compile-time**, dans
> l'esprit du `readonly` de TypeScript. Il ne change ni
> l'ownership ni le code généré.

Ce design *en soi* est défendable mais a une conséquence
problématique : le compilateur émet **E0281** quand un `mut<T>` n'est
jamais muté dans le corps de la fonction. Or, en codegen :
*aucune différence n'est émise* entre un paramètre `mut<T>` et un
paramètre normal. Donc `mut<>` est *purement* du sucre
diagnostique — ça ne contraint rien à l'exécution. C'est une
forme faible d'ownership.

### `[P-18 / S1]` `own<T>` ne suit qu'à l'intérieur d'une fonction

`ownership_check::check` (cf. `ownership_check.rs:40`) compte les
usages de `Param(id)` dans le corps **d'une seule fonction**.
Mais l'ownership *traverse* les appels :

```axle
fn consume(u: own<User>) : void { … }

fn pipeline(u: own<User>) : void {
    consume(u);   // u est consommé ici
    consume(u);   // E0280 — détecté ✓
}

fn no_ownership_at_all(u: User) : void {
    consume(u);   // u devrait être consommé. Détection ?
    consume(u);   // ★ pas d'erreur émise ★
}
```

Le second cas n'est *pas* détecté parce que `u` est un paramètre
*borrowed* (default), pas `own`. La sémantique « passer à un
`own` consume le caller's binding » n'est pas implémentée.

### `[P-19 / S2]` Pas de check du double-free explicite

`free(ptr)` est dans le langage. Aucune passe ne vérifie qu'on ne
free pas deux fois la même valeur ; ni qu'on ne free pas une
valeur stack-allouée ; ni qu'on ne free pas dans un chemin
inaccessible.

### `[P-20 / S2]` Refcount ops sans flow analysis

`HirExprKind::RefcountInc` / `RefcountDec` sont émis par le
lowering quand le code source contient explicitement
`__retain` / `__release`. Aucun *balance check* :

```axle
if (cond) {
    __retain(x);
}
__release(x);   // pas balanced si cond=false → use-after-free
```

Aucune passe ne détecte ça aujourd'hui. La doc reconnaît la
limitation (cf. `09-MEMORY.md:445` : « Auto-promotion to shared<T>
for collection elements — sema sees the flow but doesn't yet
synthesise the RefcountInc on collection insertion »).

### `[P-21 / S2]` Escape analysis post-erreurs

Le pipeline est :

```rust
if errors.is_empty() {
    escape::promote_stack_allocations(&mut ctx.program);
    ownership_check::check(...);
    …
}
```

Donc si `lower_declarations` produit *une seule* erreur, on
court-circuite tout — pas d'escape analysis, pas d'ownership
check. Le HIR partiel n'est *pas* validé. Mais on le retourne
quand même par `Err(errors)` ! Si un consommateur de l'API utilise
le HIR partiel d'une manière ou d'une autre (cas : LSP qui veut
des suggestions même en présence d'erreurs), il accède à un HIR
non-vérifié, potentiellement non-bien-formé.

## 2.6 Diagnostics & UX d'erreur

### `[P-22 / S2]` Codes E0xxx désordonnés

```
E0001 .. E0006   — types et arguments
E0008 .. E0013   — control flow + types (mélangés)
E0014 .. E0018   — résolution
E0280 .. E0282   — ownership
```

Trous : E0007, E0010, E0011, E0012 retirés silencieusement. Les
codes ne *racontent* pas le langage — un utilisateur qui voit
E0013 doit aller chercher dans la doc.

### `[P-23 / S3]` Pas de hint systématique

`SemanticError` a un champ `hint: Option<String>`. En pratique,
**aucun** des 49 constructeurs ne le remplit. Le hint reste
toujours `None`. Conséquence : pas de suggestion (« peut-être
voulais-tu écrire X ? ») jamais générée.

### `[P-24 / S3]` Multi-line `format!` proscrit mais utilisé

La règle CLAUDE.md (« Multi-line inline `format!(` in error sites
is banned (grep returns zero matches) ») est… violée dans
`expr/access.rs:60-67` :

```rust
ctx.err(crate::error::SemanticError::new(
    crate::error::ErrorCode::E0004,
    format!(
        "Cannot access field `{}` — it is `{:?}` and \
         its owning class was not declared in this module.",
        field, entry.visibility
    ),
    span,
));
```

Multi-line. Avec `{:?}` sur `Visibility`. Doublement contre les
règles.

## 2.7 Mélanges thématiques

### `[P-25 / S2]` Concat string et arith dans le même dispatcher

Dans `expr/mod.rs:dispatch_binary` :

```rust
AstBinaryOp::Add => {
    if matches!(lhs.ty, HirType::String) || matches!(rhs.ty, HirType::String) {
        string_concat::concat_two(ctx, lhs, rhs, span)
    } else {
        arith_binary::check(ctx, ArithOp::Add, lhs, rhs, span)
    }
}
```

L'aiguillage est contextuel (dépend du type des opérandes). C'est
légitime sémantiquement, mais le **lieu** où il se fait est
mauvais : ça met deux thèmes (concat / arith) dans un même `match`
arm. Quand on voudra ajouter `BigInt + BigInt`, ou `Vector + Vector`,
ce dispatcher va gonfler.

Au-delà : la condition `matches!(lhs.ty, HirType::String) || …`
écrase silencieusement les cas `String + Object`, `null + String`,
etc. Le concat traite *toute* combinaison comme légitime, même
quand l'un des opérandes est `HirType::Error`.

### `[P-26 / S3]` `expr/access.rs` mélange field + safe_field + spawn + await

```rust
pub fn field_access(...)         // .x
pub fn safe_field_access(...)    // ?.x
pub fn spawn(...)                // spawn f()
pub fn await_expr(...)           // await fut
pub(super) fn self_field_ref(...) // implicit self.x
```

Quatre thèmes, un fichier. La justification : « `spawn` et
`await` sont les deux moitiés de la même surface de
concurrence ». OK, mais alors ils ne devraient pas être avec
`field_access`. Le fichier ne respecte pas son propre nom.

### `[P-27 / S2]` `flow.rs` mêle 4 thèmes différents

`flow::check` exécute :

1. **E0001** non-bool condition (typage)
2. **E0008/E0013** break/continue outside loop (flow)
3. **E0009** bare `return;` in non-void fn (typage de retour)
4. **E0001** missing return (reachability)

Chacun mérite son propre fichier *et* son propre code d'erreur
distinct (E0001 utilisé pour deux choses différentes — c'est
ambigu).

### `[P-28 / S3]` `stdlib_class.rs` est un monstre de 19 KB

`crates/axle_sema/src/hir_builder/stdlib_class.rs` mêle :
- synthèse de classes stdlib
- détection de classes-handle
- mangling de noms FFI
- résolution de modules
- réécriture d'imports

Tout en un. Chaque sous-thème devrait avoir son propre fichier.

## 2.8 Dette tactique (unwrap, expect, panics implicites)

### `[P-29 / S1]` `unwrap()` / `expect()` en code de prod

- `expr/access.rs:35,92` — `origin.unwrap()` après un `and_then`
  qui *garantit* `Some`. Acceptable mais fragile : un refacteur
  trivial casse l'invariant.
- `expr/lvalue.rs:56` — même pattern.
- `expr/pointer_ops.rs:107` — `peel_pointer_strict(...).unwrap()`.
  Ici si l'invariant ne tient pas, panic.
- `expr/type_ops.rs:193` — `.expect("pointer cast should classify")`.
  Idem.
- `flow.rs:191` — `stmts.last().expect("non-empty")`.
- `type_def.rs:309` — `field_layouts.get(&id).unwrap()` (test
  helper, mais en lib).

Côté codegen :
- `hir_codegen/logic.rs:42,55` — `get_insert_block().unwrap()`.
- `hir_codegen/loops.rs:121` — `condition.expect("do-while requires a condition")`.
- `hir_codegen/control.rs:74,75,85,93` — 4× `.expect("live branch …")`.
- `hir_codegen/casts.rs:184,186` — 2× `.unwrap()`.
- `hir_codegen/functions.rs:114` — `tail.expect("tail_returns implies Some")`.
- `hir_codegen/types.rs:164,169,182,193,201` — 5× `.unwrap()` (en partie tests).
- `hir_codegen/abi_resolver.rs:87,101` — 2× `.unwrap()` (lib).
- `hir_codegen/lib.rs:61,64,108,154,162,167,212,264,269` — neuf en
  tests / docs ; on les laisse.

Total **~25 unwraps/expects en code de production**. Chacun est
un panic potentiel.

### `[P-30 / S3]` `format!("{:?}", e).contains("...")` pour matcher des erreurs

```rust
crates/axle_codegen/src/hir_codegen/builtins.rs:432
    .any(|e| format!("{:?}", e).contains("BuiltinId(99)"))
crates/axle_codegen/src/hir_codegen/casts.rs:141
    errs.iter().any(|e| format!("{:?}", e).contains("downcast"))
```

Ce sont *des assertions de tests*, mais quand même : on sérialise
une enum pour matcher du texte. Si la variante change, le test
passe vert sans avoir testé ce qu'il prétend tester.

## 2.9 Codegen — bugs spécifiques

### `[P-31 / S2]` 9 `Span::dummy()` en dur

```
hir_codegen/logic.rs   : 6
hir_codegen/calls.rs   : 4
hir_codegen/ops.rs     : ~6
```

Ce sont *en partie* dans des helpers de *tests internes*. Mais
certains sont dans `concurrency.rs` (thunk synthesis) — un nœud
HIR synthétisé avec un span dummy, qui peut surfacer dans un
diagnostic.

### `[P-32 / S2]` `flush_pending_defers` — borrow checker dance

```rust
pub(crate) fn flush_pending_defers(&mut self) -> Result<(), CodegenError> {
    loop {
        let Some(frame) = self.defer_stack.last_mut() else { return Ok(()); };
        let Some(stmt) = frame.pop() else { return Ok(()); };
        stmt::lower(self, &stmt)?;
    }
}
```

Bug subtil : `stmt` est popped *avant* d'être lowered. Si
`stmt::lower` ajoute un autre defer (ce qui est possible — un
defer peut contenir un appel qui contient un defer), le nouveau
defer va dans la *même frame*, et sera flushé au prochain tour.
OK. Mais si `stmt::lower` retourne `Err`, le `stmt` qu'on était
en train d'émettre est perdu (déjà popped). Le `defer_stack` est
maintenant dans un état partiel — si quelqu'un appelle
`flush_pending_defers` à nouveau, on aura *peut-être* re-flushé
des defers déjà flushés, mais le current était lui perdu.

Pas critique tant que l'erreur fait remonter ; mais si un caller
intercepte l'erreur et continue, on a une corruption silencieuse.

### `[P-33 / S2]` Dispatcher exhaustif... avec des arms `pending::*`

`expr.rs:117-132` :

```rust
HirExprKind::Spawn(inner) => super::concurrency::spawn_expr(cg, inner),
HirExprKind::AsyncBlock(b) => super::pending::async_block(cg, b),
HirExprKind::Await(...)   => super::concurrency::await_expr(...),
HirExprKind::TypeCheck(_) => super::pending::type_check(cg),
HirExprKind::Lambda(_)    => super::pending::lambda(cg),
```

`pending` retourne `CodegenError::Unsupported`. C'est *honnête*
(loud-fail au lieu de silently bad code). Mais alors la sema
*devrait* déjà avoir rejeté ces variantes. Aujourd'hui : sema
laisse passer `lambda`, codegen rejette. La frontière est floue.

### `[P-34 / S3]` `ScopedPath` lowering — branche cachée

`expr.rs:89` :

```rust
HirExprKind::ScopedPath { namespace, name } => {
    super::aggregates::scoped_path(cg, *namespace, name)
}
```

`namespace` est un `TypeId`. Mais regardons sema dans
`expr/scoped_path.rs` — le HIR retourne `ScopedPath { namespace,
name }` où `namespace` est un *TypeId* (et non un nom). C'est
fragile : si `scoped_path::check` ne trouve pas le namespace, il
émet un sentinel `TypeId::new(0)` (regression :
`hir_builder/expr/scoped_path.rs:19`). En codegen ça pointe sur
n'importe quoi. Aucune assertion — le `TypeIndices` n'est pas
consulté pour vérifier que `namespace` est un enum.

### `[P-35 / S2]` `current_class` / `current_this` dupliqués entre sema et codegen

Côté sema : `ctx.current_class: Option<TypeId>` + `ctx.current_self_param: Option<ParamId>`.
Côté codegen : `cg.current_class: Option<u32>` + `cg.current_this: Option<u32>`.

Quatre champs, deux niveaux, même information conceptuelle. Codegen
**re-dérive** `current_this` à partir du nom du paramètre dont il
*sait* qu'il s'appelle `self` — fragile. La meilleure façon serait
que **le HIR** porte explicitement `self_param: Option<ParamId>`
sur `HirFunction` au lieu de re-dériver côté codegen.

## 2.10 Récapitulatif des problèmes

| ID    | Sév. | Titre                                                          |
| ----- | ---- | -------------------------------------------------------------- |
| P-01  | S2   | Doc et code divergent                                          |
| P-02  | S2   | `SemaCtx` god object                                           |
| P-03  | S2   | `HirCodegen` god object                                        |
| P-04  | S3   | Couches L1–L4 non vérifiées par CI                             |
| P-05  | S2   | Save-restore non-RAII de `current_class`                       |
| P-06  | S2   | Compteurs d'id partagés entre fonctions                        |
| P-07  | S3   | Deux canaux d'erreurs                                          |
| P-08  | S1   | Forward references silencieusement bugées si registration KO   |
| P-09  | S2   | Cascade de diagnostics — pas de short-circuit propre           |
| P-10  | S2   | Passes HIR non-idempotentes                                    |
| P-11  | S2   | `synthesize_imports` ordre fragile                             |
| P-12  | S1   | `Span` indistinct (réel/hérité/synthétique)                    |
| P-13  | S1   | Span de nœud composé hérité du parent, pas calculé             |
| P-14  | S1   | Span `self` synthétique invisible                              |
| P-15  | S1   | Span synthétique en codegen → erreur internal sans source      |
| P-16  | S2   | `format!("{:?}", ty)` dans diagnostics                         |
| P-17  | S1   | `mut<T>` purement cosmétique                                   |
| P-18  | S1   | `own<T>` non transitif aux call sites                          |
| P-19  | S2   | Pas de check du double-free                                    |
| P-20  | S2   | RefcountInc/Dec sans balance analysis                          |
| P-21  | S2   | Escape & ownership skipped si erreurs préalables               |
| P-22  | S2   | Codes Exxxx désordonnés                                        |
| P-23  | S3   | Hints jamais remplis                                           |
| P-24  | S3   | Multi-line format! interdit mais présent                       |
| P-25  | S2   | Concat string et arith dans même dispatcher                    |
| P-26  | S3   | `access.rs` mélange field/safe_field/spawn/await               |
| P-27  | S2   | `flow.rs` mêle 4 thèmes                                        |
| P-28  | S3   | `stdlib_class.rs` monolithe 19 KB                              |
| P-29  | S1   | ~25 unwrap/expect en code de prod                              |
| P-30  | S3   | Tests qui matchent du texte format!{:?}                        |
| P-31  | S2   | 9 `Span::dummy()` en dur dans codegen                          |
| P-32  | S2   | `flush_pending_defers` perd un stmt sur Err                    |
| P-33  | S2   | Dispatcher exhaustif avec `pending::*` — frontière floue       |
| P-34  | S3   | `ScopedPath` codegen avec sentinel `TypeId(0)` possible        |
| P-35  | S2   | `current_class` / `current_this` dupliqués sema/codegen        |

35 problèmes. Sévérité S1 (7 items) : correction obligatoire
*avant* prod. S2 (16 items) : correction très souhaitable. S3
(12 items) : à inclure dans la nouvelle architecture.


---

# §3. Nouvelle architecture

> **Principe directeur.** *Tout invariant qui n'est pas vérifié
> par le compilateur Rust à la compilation est, à terme, violé.*
> Donc on ne *documente* plus les invariants — on les **encode**
> dans les types. On préfère une type explosion contrôlée à un
> god-object qui a tous les pouvoirs.

## 3.1 Vue d'ensemble (10 000 ft)

```
                              ┌────────────────────────────────────┐
                              │         axle_diagnostics            │  L1
                              │  Span, SourceMap, Diagnostic,       │
                              │  ErrorCode, hint catalog            │
                              └─────────────────┬───────────────────┘
                                                │
                              ┌─────────────────┼───────────────────┐
                              │                 │                   │
                              ▼                 ▼                   ▼
                        ┌──────────┐      ┌──────────┐        ┌──────────┐
                        │ axle_ast │      │ axle_hir │        │axle_common│ L1
                        └────┬─────┘      └────┬─────┘        └────┬─────┘
                             │                 │                   │
                             │                 │                   │
                             ▼                 │                   │
                        ┌──────────┐           │                   │
                        │axle_lexer│  L2       │                   │
                        └────┬─────┘           │                   │
                             ▼                 │                   │
                        ┌──────────┐           │                   │
                        │axle_parser│ L2       │                   │
                        └────┬─────┘           │                   │
                             │                 │                   │
                             ▼                 │                   │
              ┌──────────────────────────────────────────────┐    │
              │                axle_sema                      │ L2 │
              │                                                │    │
              │   ┌──────────────────────────────────────┐     │    │
              │   │  collect/   resolve/    lower/        │     │    │
              │   │  ──────     ───────     ──────        │     │    │
              │   │  IDs        types       AST→HIR       │     │    │
              │   └──────────────────────────────────────┘     │    │
              │                                                │    │
              │   ┌──────────────────────────────────────┐     │    │
              │   │ check/                                │     │    │
              │   │   types/ flow/ ownership/ exception/  │     │    │
              │   │   escape/ refcount/ range/ visibility │     │    │
              │   └──────────────────────────────────────┘     │    │
              └────────────────────┬──────────────────────────┘    │
                                   ▼                                │
                       SemaResult { hir, diagnostics }              │
                                   │                                │
                                   ▼                                │
              ┌──────────────────────────────────────────────┐    │
              │                axle_codegen                    │ L3 │
              │                                                │    │
              │   ┌──────────────────────────────────────┐    │    │
              │   │  declare/  emit/  link/              │    │    │
              │   │  types     bodies binary              │    │    │
              │   └──────────────────────────────────────┘    │    │
              │                                                │    │
              │   ┌──────────────────────────────────────┐    │    │
              │   │  builders/                            │    │    │
              │   │   alloc loop runtime_call string      │    │    │
              │   └──────────────────────────────────────┘    │    │
              └────────────────────┬──────────────────────────┘    │
                                   ▼                                │
                            inkwell::Module                          │
                                                                     │
              ┌─────────────────┐                                   │
              │ axle_runtime    │  L3      ─────────────────────────┘
              └─────────────────┘
                       ▲
              ┌─────────────────┐
              │ axle_stdlib     │  L3
              └─────────────────┘
                       ▲
              ┌─────────────────┐
              │ axle_cli        │  L4
              └─────────────────┘
```

Ce qui a changé par rapport à l'existant :

- **`axle_diagnostics`** est extrait en crate L1 dédié. Il
  centralise `Span`, `SourceMap`, `Diagnostic`, `ErrorCode`,
  hints. Toutes les phases produisent des
  `Diagnostic` (et non plus chacune son propre `XxxError`).
- **`SemaCtx`** disparaît. Remplacé par des **passes typées**
  qui prennent en entrée *exactement* ce dont elles ont besoin
  et produisent *exactement* ce qu'elles fournissent.
- **`HirCodegen`** disparaît aussi. Remplacé par une `LlvmCtx`
  immutable + des builders éphémères qui se passent l'état
  qu'ils mutent par références ciblées.

## 3.2 Couches L1–L4 redéfinies

```
L1 — Pure data + traits
─────────────────────────
axle_diagnostics    Span, SourceMap, Diagnostic, ErrorCode, Hint
axle_common         IDs (NodeId, FunctionId, TypeId, …), ABI constants
axle_ast            AST nodes + Visitor (no I/O, no globals)
axle_hir            HIR nodes + HirVisit + HirVisitMut + TypeIndices

L2 — Pure transformations (input → output)
─────────────────────────
axle_lexer          source → tokens
axle_parser         tokens → AST
axle_sema           AST → (HIR, diagnostics)

L3 — Effets externes
─────────────────────────
axle_codegen        HIR → LLVM IR (+ effet : module LLVM)
axle_runtime        FFI runtime (Rust → C ABI)
axle_stdlib         .axle compilé en bitcode

L4 — Orchestration
─────────────────────────
axle_cli            argv → CompileSession → exit code
axle_lsp            JSON-RPC → CompileSession → JSON-RPC
```

**Règles vérifiées par CI** (script `tools/check_layers.sh`) :

- L1 ne peut dépendre que de L1.
- L2 ne peut dépendre que de L1 + L2 amont.
- L3 ne peut dépendre que de L1 + L2 (jamais L4).
- L4 peut dépendre de tout.

Implémentation : un script grep-based sur les `Cargo.toml` qui
fail le CI si une dépendance interdite apparaît.

## 3.3 Crates & frontières

### `axle_diagnostics` (nouveau crate, L1)

```rust
// crates/axle_diagnostics/src/lib.rs

pub mod span;       // Span (3 variants), SourceMap
pub mod code;       // ErrorCode (enum exhaustive)
pub mod diagnostic; // Diagnostic + Severity + Hint
pub mod render;     // Diagnostic → ariadne::Report

pub use span::{Span, SourceMap, SourceId};
pub use code::ErrorCode;
pub use diagnostic::{Diagnostic, Severity, Hint};

/// Toutes les phases produisent des Diagnostic et seulement
/// des Diagnostic. Plus de XxxError par phase.
pub type DiagResult<T> = Result<T, Vec<Diagnostic>>;
```

### `axle_sema` (réorganisé, L2)

Trois sous-modules **horizontaux** orthogonaux, plus un
sous-module dispatch :

```
crates/axle_sema/src/
├── lib.rs                         analyze() public
├── ctx/                           contextes typés (un par phase)
│   ├── collect.rs                 CollectCtx — uniquement les tables d'ids
│   ├── resolve.rs                 ResolveCtx — read-only tables + write into HIR
│   ├── lower.rs                   LowerCtx   — état per-fn (scope, locals, ids)
│   └── check.rs                   CheckCtx   — ro HIR + write into diagnostics
├── collect/                       phase 1
│   ├── ids.rs                     RegisterVisitor → IdTable
│   └── signatures.rs              SignatureVisitor → SignatureTable
├── resolve/                       phase 2 — résolution de noms et types
│   ├── types.rs                   AxleType → HirType
│   ├── imports.rs                 use … as …
│   └── methods.rs                 méthodes de classe + base chain
├── lower/                         phase 3 — AST → HIR
│   ├── decl/                      function, struct, class, interface, enum, alias
│   ├── stmt/                      block, var_decl, if, loops, switch, return, exceptions, …
│   └── expr/                      arith, cmp, bit, logic, range, string_concat, calls,
│                                  allocation, access, control, lambda, match, …
├── check/                         phases 4–10
│   ├── types/                     un fichier par règle de typage
│   ├── flow/                      one file per flow rule (break, continue, return reach)
│   ├── ownership/                 one file per ownership rule
│   ├── exceptions.rs
│   ├── escape.rs
│   ├── refcount.rs
│   ├── range.rs
│   └── visibility.rs
└── tests/
```

Chaque sous-module **n'expose qu'une seule fonction publique** :

```rust
pub fn run(input: PhaseInput) -> PhaseOutput;
```

où `PhaseInput` et `PhaseOutput` sont des structs **immuables**
de l'extérieur. La phase suivante reçoit le `PhaseOutput` de la
précédente, point.

### `axle_codegen` (réorganisé, L3)

```
crates/axle_codegen/src/
├── lib.rs                         compile_hir_to_*  public
├── ctx.rs                         LlvmCtx (immutable) + EmitState (mutable, scoped)
├── target.rs
├── error/
│   ├── code.rs                    CodegenError → Diagnostic
│   └── msg.rs                     factories
├── labels.rs                      LL_* + factories ll_*()
├── abi.rs                         AbiResolver
├── declare/                       phase 1 — déclarations
│   ├── types.rs                   struct LLVM types (topo order)
│   └── functions.rs               signatures
├── emit/                          phase 2 — corps
│   ├── function.rs                emit_body, entry block, params binding
│   ├── stmt/                      one file per HirStmtKind variant
│   └── expr/                      one file per HirExprKind cluster
├── builders/                      reusable helpers
│   ├── alloc.rs                   HirAllocBuilder
│   ├── loop_.rs                   HirLoopBuilder
│   ├── runtime_call.rs            RuntimeCall
│   ├── string.rs                  string_concat fold
│   └── defer.rs                   DeferStack
├── link/
│   ├── object.rs                  → .o
│   └── binary.rs                  → exe via lld
└── tests/
```

`LlvmCtx` est **immuable** :

```rust
pub struct LlvmCtx<'ctx, 'hir> {
    pub context:    &'ctx Context,
    pub hir:        &'hir HirProgram,
    pub indices:    &'hir TypeIndices<'hir>,
    pub abi:        AbiResolver,
    pub stdlib:     StdlibMetadata,
}
```

L'état mutable vit dans `EmitState`, *créé fraîchement par
fonction* :

```rust
pub struct EmitState<'ctx> {
    pub builder:        Builder<'ctx>,
    pub current_fn:     FunctionValue<'ctx>,
    pub locals:         HashMap<LocalId, PointerValue<'ctx>>,
    pub params:         HashMap<ParamId, PointerValue<'ctx>>,
    pub loop_stack:     Vec<LoopScope<'ctx>>,
    pub defer:          DeferStack,
    pub current_class:  Option<TypeId>,
    pub current_this:   Option<ParamId>,
}
```

Plus jamais de `current_class` qui « fuit » d'une fonction à
l'autre — `EmitState` est consommé à la fin de `emit_body` et
recréé pour la suivante.

## 3.4 Pipeline sema en 7 phases déterministes

Chaque phase a une **entrée immuable** et produit une **sortie
immuable**. Aucune phase ne peut écrire dans la structure d'une
autre.

```
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 1 — COLLECT                                                       │
│  ─────────────────                                                       │
│  in:  &Program, &SourceMap                                               │
│  out: IdTable        (types_by_name, functions_by_name,                  │
│                       imports_by_name, globals_by_name)                  │
│       Vec<Diagnostic> (E0003 duplicates uniquement)                      │
│                                                                          │
│  Pure, en un seul walk de l'AST. Aucun lowering.                         │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 2 — RESOLVE                                                       │
│  ─────────────────                                                       │
│  in:  &Program, &IdTable, &StdlibMetadata                                │
│  out: SignatureTable (fn_return_types, fn_params,                        │
│                       field_layouts, method_tables, class_bases)         │
│       Vec<Diagnostic> (E0014 undefined type, E0017 undefined namespace)  │
│                                                                          │
│  Résout tous les types nommés, signatures, layouts, hierarchies.         │
│  Aucun lowering de bodies.                                               │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 3 — LOWER                                                         │
│  ───────────                                                             │
│  in:  &Program, &IdTable, &SignatureTable, &StdlibMetadata               │
│  out: HirProgram                                                         │
│       Vec<Diagnostic> (E0002 undef variable, E0006 wrong arity,          │
│                        E0015 method not found, E0016 field not found,    │
│                        E0018 callee not callable)                        │
│                                                                          │
│  Walk de chaque body. Émet HirExprKind::Error/HirType::Error              │
│  pour les nœuds défaillants. Pas d'abort sur erreur.                     │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
        ┌──────────────────────────────────────────┐
        │     Si Phase 3 a produit ≥ 1 Error,      │
        │     on continue quand même les checks    │
        │     mais on annote `hir.has_blocking`.    │
        │     Codegen refusera ensuite.            │
        └──────────────────────┬────────────────────┘
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 4 — CHECK::TYPES                                                  │
│  ────────────────────                                                    │
│  in:  &HirProgram                                                        │
│  out: Vec<Diagnostic>                                                    │
│                                                                          │
│  Visitors typés (un par règle) :                                         │
│    • assignability_check      E0001 type mismatch on var_decl/assign     │
│    • return_expr_check        E0009 return expr type mismatch            │
│    • bool_condition_check     E0001 if/while/for non-bool                │
│    • call_arg_type_check      E0001 mauvais type d'argument              │
│                                                                          │
│  Tous absorbent silencieusement HirType::Error.                          │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 5 — CHECK::FLOW                                                   │
│  ───────────────────                                                     │
│  in:  &HirProgram                                                        │
│  out: Vec<Diagnostic>                                                    │
│                                                                          │
│    • break_continue_check     E0008/E0013                                │
│    • bare_return_check        E0009                                      │
│    • reachable_return_check   E0019 missing return                       │
│    • unreachable_code_check   W0001 unreachable code (warning)           │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 6 — CHECK::OWNERSHIP                                              │
│  ────────────────────────                                                │
│  in:  &HirProgram                                                        │
│  out: Vec<Diagnostic>                                                    │
│                                                                          │
│    • param_consume_check      E0280 own<T> used >1                       │
│    • param_mutation_check     E0281 mut<T> never mutated                 │
│    • own_transit_check        E0283 own<T> argument not transferred      │
│                               (passé à un borrowed param sans clone)     │
│    • free_balance_check       E0284 free in unreachable branch           │
│    • refcount_balance_check   E0285 retain/release imbalance             │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 7 — CHECK::EXCEPTIONS / RANGE / VISIBILITY                        │
│  ──────────────────────────────────────────                              │
│  in:  &HirProgram                                                        │
│  out: Vec<Diagnostic>                                                    │
│                                                                          │
│    • exception_propagation    E0005                                      │
│    • range_outside_for_of     E0020                                      │
│    • visibility_check         E0021 (private hors module)                │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 8 — TRANSFORM::ESCAPE                                             │
│  ───────────────────────                                                 │
│  in:  HirProgram                                                         │
│  out: HirProgram (rewritten)                                             │
│                                                                          │
│  HeapAlloc non-escapé → StackAlloc. PURE rewrite, ne lit ni n'écrit       │
│  de diagnostics.                                                         │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
                  HirProgram + Vec<Diagnostic>
```

**Différences clés** vs. l'existant :

1. **Chaque phase a un type d'entrée et de sortie distinct.** Pas
   de `&mut SemaCtx` partagé. (cf. F-02, F-03)
2. **Les checks (4-7) ne mutent pas le HIR**, ils ne font qu'écrire
   dans `Vec<Diagnostic>`. (cf. F-10)
3. **L'escape analysis est isolée** comme une phase de
   *transformation*, pas un check. Elle ne peut pas émettre de
   diagnostic. (cf. F-21)
4. **Les phases 4 à 7 tournent même si la phase 3 a produit des
   erreurs**, parce que `HirType::Error` court-circuite proprement.
   (cf. F-09)

## 3.5 Pipeline codegen en 4 phases déterministes

```
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 1 — DECLARE::TYPES                                                │
│  ───────────────────────                                                 │
│  in:  &HirProgram, &mut Module                                           │
│  out: TypeMapper (TypeId → BasicTypeEnum)                                │
│                                                                          │
│  Tri topologique des classes/structs, déclaration en avance des          │
│  opaques, puis remplissage. Pas d'IR de body.                            │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 2 — DECLARE::FUNCTIONS                                            │
│  ──────────────────────────                                              │
│  in:  &HirProgram, &TypeMapper, &mut Module                              │
│  out: FunctionTable (FunctionId → FunctionValue)                         │
│                                                                          │
│  Déclare *toutes* les signatures avant tout body, pour permettre les     │
│  forward references.                                                     │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 3 — EMIT                                                          │
│  ───────────                                                             │
│  in:  &HirProgram, &TypeMapper, &FunctionTable, &mut Module              │
│  out: Module (corps émis)                                                │
│                                                                          │
│  Pour chaque non-native fonction :                                       │
│    1. Crée un EmitState frais.                                           │
│    2. Alloca'e les params dans entry BB.                                 │
│    3. Lower le body via emit::stmt::lower_block.                         │
│    4. Flush des defers, default return.                                  │
│    5. Drop EmitState (pas de fuite).                                     │
│                                                                          │
│  EmitState n'existe que pendant le body. Aucun champ « current_X »       │
│  ne survit entre fonctions.                                              │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
                                │
                                ▼
┌────────────────────────────────────────────────────────────────────────┐
│                                                                          │
│  Phase 4 — LINK (optionnelle, selon caller)                              │
│  ─────────────                                                           │
│  in:  Module                                                             │
│  out: .o, .bc, ou exe                                                    │
│                                                                          │
└────────────────────────────────────────────────────────────────────────┘
```

## 3.6 Le système de spans repensé

C'est le point que tu mentionnes explicitement. La nouvelle
hiérarchie type-level :

```rust
// crates/axle_diagnostics/src/span.rs

/// Position dans une source. Toujours réelle — jamais synthétique.
/// Construite uniquement par le lexer/parser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SourceSpan {
    pub source: SourceId,
    pub start: u32,
    pub end: u32,
}

impl SourceSpan {
    pub fn new(source: SourceId, start: u32, end: u32) -> Self { … }
    pub fn merge(self, other: SourceSpan) -> Self { … }   // requires same source
    pub fn from_token(t: &SpannedToken) -> Self { … }
}

/// Origine d'un nœud. Encode la *raison* de l'absence éventuelle
/// de span source — chaque variante a un usage explicite, et
/// aucune ne s'appelle « dummy ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Span {
    /// Span direct du source — le cas dominant.
    Source(SourceSpan),
    /// Nœud synthétisé par le lowerer — porte le span de son
    /// *parent* dans l'AST. La structure encode explicitement
    /// que le span n'est pas littéral.
    Inherited { from: SourceSpan, reason: SyntheticReason },
    /// Nœud synthétisé par le codegen pour un thunk runtime.
    /// Aucun span source pertinent — plutôt qu'un dummy, on
    /// pointe le span de la *function-body* qui a déclenché
    /// la synthèse. Toujours rattachable.
    RuntimeSynth { function: SourceSpan },
}

/// Pourquoi a-t-on fait un span hérité ?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SyntheticReason {
    /// Wrapper (ex: HirAllocation autour d'un User type) qui
    /// hérite naturellement de son contenu.
    Wrap,
    /// Lowering d'une `string interpolation` en concat — chaque
    /// part hérite du span de l'interpolation entière.
    Interpolation,
    /// Le `self` injecté dans une méthode — hérite du span de
    /// la signature.
    SelfInjection,
    /// Default return ajouté en fin de body Unit.
    DefaultReturn,
    /// Le `init`-statement implicite d'une for-loop sans init.
    LoopInit,
}

impl Span {
    /// Récupérer le SourceSpan, en remontant la chaîne d'héritage.
    /// Toujours retourne quelque chose d'utile pour l'affichage —
    /// pas de None.
    pub fn primary(&self) -> SourceSpan {
        match self {
            Span::Source(s) => *s,
            Span::Inherited { from, .. } => *from,
            Span::RuntimeSynth { function } => *function,
        }
    }

    /// Pour les diagnostics avec note "(synthesized at this site)".
    pub fn synthetic_reason(&self) -> Option<SyntheticReason> {
        match self {
            Span::Source(_) | Span::RuntimeSynth { .. } => None,
            Span::Inherited { reason, .. } => Some(*reason),
        }
    }
}
```

**Conséquences directes** :

| Avant                                           | Après                                                            |
| ----------------------------------------------- | ---------------------------------------------------------------- |
| `Span::dummy()` n'importe où                    | `Span::RuntimeSynth { function }` — toujours rattaché à un site |
| Lowering construit `make_expr(span_parent, …)` | Lowering construit `make_expr(Span::Inherited { from, reason }, …)` |
| Diagnostics affichent `<synthetic>`             | Diagnostics affichent `at <function_span> (synthesized for runtime)` |
| `Span::new(0, 1)` dans tests partout            | Tests doivent utiliser `Span::test()` factory, qui empile dans `SourceMap::test_id` |
| `is_empty()` ambigu                             | Méthode supprimée — utiliser `primary().len() == 0`              |

**Vérification statique** : un *grep* en CI rejette tout
`Span::Source(SourceSpan::new(0, 0, 0))` outside `tests/`.

**Migration des sites existants** :

```rust
// Ancien :
ctx.make_expr(span, ty, kind)

// Nouveau, dans un lowerer normal :
make_expr(Span::Source(span), ty, kind)

// Dans un wrapper synthetic :
make_expr(Span::Inherited { from: parent_span, reason: Wrap }, ty, kind)

// Dans codegen pour un thunk :
HirExpr::new(node_id, Span::RuntimeSynth { function: fn_span }, ty, kind)
```

### Calcul correct du span d'une opération binaire

Aujourd'hui : `convert_expression` reçoit `expr.span` (le span
fourni par le parser pour le Binary). Si le parser fait n'importe
quoi en récupération, on hérite de la connerie.

Nouveau : le span d'un `HirArithBinary` est *toujours*
`lhs.span.primary().merge(rhs.span.primary())`. Le span fourni
par le parser sert seulement comme *fallback* si le merge échoue
(les deux opérandes sont des Inherited venus de sources
différentes — pratiquement impossible mais on a une issue
de secours).

```rust
fn span_of_binary(lhs: &HirExpr, rhs: &HirExpr, parser_span: SourceSpan) -> Span {
    let l = lhs.span.primary();
    let r = rhs.span.primary();
    if l.source == r.source {
        Span::Source(l.merge(r))
    } else {
        Span::Source(parser_span)   // fallback rare
    }
}
```

Cela règle [P-13] : le span pointe vraiment sur la plage
`a + b`, pas sur `+`.

## 3.7 Le système d'ownership repensé

### Problèmes existants à fermer

- [P-17] `mut<T>` cosmétique — on en fait un check *transitif*.
- [P-18] `own<T>` non transitif aux call sites — on rajoute un
  flow-sensitive consume tracker.
- [P-19/P-20] free/refcount sans balance — on rajoute deux passes
  dédiées.

### Ownership-State Lattice

Pour chaque binding (local ou param) on track un état dans un
*lattice* :

```
                  Live
                   │
       ┌───────────┼───────────┐
       │           │           │
    LiveOwned   LiveBorrow  LiveShared
       │           │           │
       └───────────┼───────────┘
                   │
                Consumed         (own<T> passé / déplacé)
                   │
                Dropped          (sortie de scope ou free explicite)
```

Règles :
- `Live` est l'état initial après assignment.
- `Consumed` : le binding a été passé à un `own<T>` paramètre
  *ou* assigné à un autre binding `own`. Toute lecture suivante :
  E0280.
- `Dropped` : le binding est sorti de scope ou un `free()`
  explicite a tourné. Toute lecture suivante : E0286 use-after-free.
- Le *meet* aux jonctions de flow : si une branche consume et pas
  l'autre, l'état devient `MaybeConsumed` — toute lecture après
  la jonction : E0287 conditional-consume.

Cela vit dans une nouvelle passe `check::ownership::flow.rs` qui
fait une analyse par flow-control sur le HIR. C'est plus lourd
que ce qui existe (cf. `ParamCounter` qui se contente de compter)
mais c'est *correct*.

### `mut<T>` redéfini

Le marker n'est plus seulement diagnostic. Il est *contractuel* :

- À l'appel d'une fonction qui prend `mut<T>`, le binding source
  doit être déclaré mutable.
- Codegen *peut* l'utiliser comme hint d'optimisation (`noalias`,
  `nocapture`).

### `own<T>` transitif

Quand on appelle `f(x)` où `f` prend `own<X>` :

- Si `x` est une *valeur* (`new ...`, retour de fonction) : OK.
- Si `x` est un binding `Live` : il passe à `Consumed`.
- Si `x` est un binding `LiveBorrow` (paramètre borrowed du
  caller) : E0288 — on ne peut pas transférer ce qu'on n'a que
  borrowé. Sauf si `x` est `mut<X>` : alors le borrow est aussi
  ré-bindable (cas spécial, à traiter avec finesse).


---

# §4. Plan algorithmique complet

> **But.** Faire en sorte que *chaque cas* d'AST soit explicitement
> traité par exactement une fonction nommée, et que cette fonction
> ait un contrat clair (entrée, sortie, échecs possibles). Aucun
> match `_ => …` qui se contente d'un fallback. Aucun défaut
> implicite.

## 4.1 Conventions de signature

Toutes les fonctions de phase suivent le canon :

```rust
pub fn <verb>_<noun>(
    <inputs immutables>: ...,
    out: &mut Output,
) -> ()
```

ou, pour les fonctions qui produisent un nouveau nœud :

```rust
pub fn <verb>_<noun>(
    <inputs>: ...,
    out: &mut Output,
) -> NodeBuilt
```

`Output` agrège les écritures : `&mut Vec<Diagnostic>`,
`&mut HirProgram` (selon la phase). On ne cache jamais une
écriture dans une signature qui semble pure.

**Verbes canoniques** (conventions strictes) :

| Verbe       | Sens                                                         |
| ----------- | ------------------------------------------------------------ |
| `collect_*` | Phase 1 — remplir une table d'ids, pas de lowering.          |
| `resolve_*` | Phase 2 — résoudre un type/symbole.                          |
| `lower_*`   | Phase 3 — AST → HIR.                                         |
| `check_*`   | Phases 4-7 — lire HIR, écrire dans `Vec<Diagnostic>`.        |
| `transform_*` | Phase 8 — réécrire HIR en place.                           |
| `declare_*` | Codegen phase 1-2 — déclaration LLVM.                        |
| `emit_*`    | Codegen phase 3 — émission de body.                          |
| `build_*`   | Helper qui retourne un `BasicValueEnum` ou un fragment IR.   |

## 4.2 Arbre d'appel sema

```
analyze(source: &str, source_id: SourceId, options: Options)
│
├── 1. lex_and_parse(source, source_id)           [external: axle_parser]
│       → Program, Vec<ParseDiagnostic>
│
├── 2. collect::run(&program)
│       │
│       ├── collect_ids(&program, &mut id_table, &mut diag)
│       │       └── for decl in &program.declarations:
│       │               ├── collect_id_function(f, …)
│       │               ├── collect_id_struct(s, …)
│       │               ├── collect_id_class(c, …)
│       │               │       ├── collect_id_class_method(m, …)
│       │               │       ├── collect_id_class_constructor(c, …)
│       │               │       └── collect_id_class_destructor(d, …)
│       │               ├── collect_id_interface(i, …)
│       │               ├── collect_id_enum(e, …)
│       │               ├── collect_id_type_alias(a, …)
│       │               ├── collect_id_impl_block(b, …)
│       │               │       └── collect_id_impl_method(m, …)
│       │               ├── collect_id_use(u, …)
│       │               │       └── walk_use_tree(tree, &mut |alias, name| …)
│       │               └── collect_id_global(g, …)
│       │
│       └── collect_signatures(&program, &id_table, &mut sig_table, &mut diag)
│               └── for decl in &program.declarations:
│                       ├── collect_signature_function(f, …)
│                       │       ├── resolve::resolve_type(p.param_type, …)   for each param
│                       │       └── resolve::resolve_type(f.return_type, …)
│                       ├── collect_signature_class(c, …)
│                       │       ├── for member in &c.members:
│                       │       │       ├── method:    collect_signature_method
│                       │       │       ├── ctor:      collect_signature_constructor
│                       │       │       ├── dtor:      collect_signature_destructor
│                       │       │       └── field:     collect_signature_field
│                       │       └── collect_class_field_layout(c, …)
│                       └── …
│
├── 3. lower::run(&program, &id_table, &sig_table, &mut hir, &mut diag)
│       │
│       └── for decl in &program.declarations:
│               │  switch on decl.kind:
│               ├── lower_decl_function(f, span)
│               │       └── lower_function_with_shape(name, span, sig, body, FnShape::FreeFunction)
│               │
│               ├── lower_decl_struct(s, span)
│               │       └── lower_struct_def(id, s, span)
│               │
│               ├── lower_decl_class(c, span)
│               │       ├── lower_class_def(id, c, span)
│               │       └── for member in &c.members:
│               │               ├── method:  lower_function_with_shape(.., Method)
│               │               ├── ctor:    lower_function_with_shape(.., Constructor)
│               │               ├── dtor:    lower_function_with_shape(.., Destructor)
│               │               └── field:   already in lower_class_def
│               │
│               ├── lower_decl_interface(i, span)
│               ├── lower_decl_enum(e, span)
│               ├── lower_decl_type_alias(a, span)
│               ├── lower_decl_impl_block(b, span)
│               │       └── for method in &b.methods:
│               │               └── lower_function_with_shape(.., ImplMethod)
│               ├── lower_decl_use(u, span)         (no-op : déjà collecté)
│               └── lower_decl_global(g, span)
│
│   où lower_function_with_shape :
│       │
│       ├── 1. ctx = LowerCtx::begin_function(shape)
│       │
│       ├── 2. inject_self_param(&mut ctx, shape)        [si Method/Ctor/Dtor]
│       │
│       ├── 3. for p in params:
│       │       └── lower_parameter(&mut ctx, p)
│       │
│       ├── 4. lower_block(&mut ctx, body)
│       │       │
│       │       └── for stmt in &body.stmts:
│       │               │  switch on stmt.kind:
│       │               ├── VariableDecl   → lower_stmt_var_decl
│       │               ├── Block          → lower_stmt_block
│       │               ├── If             → lower_stmt_if
│       │               ├── While          → lower_stmt_while
│       │               ├── DoWhile        → lower_stmt_do_while
│       │               ├── For            → lower_stmt_for
│       │               ├── ForOf          → lower_stmt_for_of
│       │               ├── ForIn          → lower_stmt_for_in
│       │               ├── Switch         → lower_stmt_switch
│       │               ├── Return         → lower_stmt_return
│       │               ├── Break          → lower_stmt_break
│       │               ├── Continue       → lower_stmt_continue
│       │               ├── Throw          → lower_stmt_throw
│       │               ├── TryCatch       → lower_stmt_try_catch
│       │               ├── TryResources   → lower_stmt_try_resources
│       │               ├── Synchronized   → lower_stmt_synchronized
│       │               ├── Defer          → lower_stmt_defer
│       │               ├── Free           → lower_stmt_free
│       │               ├── Unset          → lower_stmt_unset
│       │               ├── NestedItem     → lower_stmt_nested_item
│       │               └── Expression(e)  → lower_stmt_expression
│       │
│       ├── 5. drain locals onto HirFunction
│       │
│       └── 6. hir.set_function(reserved_id, hir_fn)
│
│
│   et lower_expression dispatcher :
│       │
│       │  switch on expr.kind, par cluster thématique :
│       │
│       ├── littéraux ────────── lower_expr_int_literal
│       │                        lower_expr_float_literal
│       │                        lower_expr_bool_literal
│       │                        lower_expr_char_literal
│       │                        lower_expr_string_literal
│       │                        lower_expr_null_literal
│       │
│       ├── identifiants ─────── lower_expr_identifier
│       │                        lower_expr_this
│       │                        lower_expr_scoped_path
│       │
│       ├── arithmetic ───────── lower_expr_unary
│       │   (par opérateur)      lower_expr_arith_add
│       │                        lower_expr_arith_sub
│       │                        lower_expr_arith_mul
│       │                        lower_expr_arith_div
│       │                        lower_expr_arith_mod
│       │
│       ├── comparison ────────  lower_expr_cmp_eq
│       │                        lower_expr_cmp_neq
│       │                        lower_expr_cmp_lt   (≤, >, ≥ idem)
│       │
│       ├── logical ──────────── lower_expr_logic_and
│       │                        lower_expr_logic_or
│       │
│       ├── bitwise ──────────── lower_expr_bit_and
│       │                        lower_expr_bit_or
│       │                        lower_expr_bit_xor
│       │                        lower_expr_bit_shl
│       │                        lower_expr_bit_shr
│       │
│       ├── range ─────────────  lower_expr_range_exclusive
│       │                        lower_expr_range_inclusive
│       │
│       ├── string ────────────  lower_expr_string_concat   ← séparé !
│       │                        lower_expr_string_interpolation
│       │
│       ├── memory access ─────  lower_expr_field_access
│       │                        lower_expr_safe_field_access
│       │                        lower_expr_index_access
│       │                        lower_expr_address_of
│       │                        lower_expr_dereference
│       │
│       ├── allocation ─────────  lower_expr_new
│       │                        lower_expr_arena_allocate
│       │                        lower_expr_malloc
│       │                        lower_expr_struct_init
│       │
│       ├── control ──────────── lower_expr_block
│       │                        lower_expr_async_block
│       │                        lower_expr_ternary
│       │                        lower_expr_if_expr
│       │                        lower_expr_match
│       │
│       ├── calls ────────────── lower_expr_function_call
│       │                        lower_expr_method_call
│       │
│       ├── lambda ───────────── lower_expr_lambda
│       │
│       ├── concurrency ────── lower_expr_spawn
│       │                        lower_expr_await
│       │
│       ├── refcount ──────────  lower_expr_refcount_inc
│       │                        lower_expr_refcount_dec
│       │
│       ├── assignment ────────  lower_expr_assign
│       │                        lower_expr_compound_assign
│       │                        lower_expr_inc_dec_pre
│       │                        lower_expr_inc_dec_post
│       │
│       ├── type ops ──────────  lower_expr_cast
│       │                        lower_expr_type_check
│       │
│       └── collections ──────── lower_expr_array_init
│                                lower_expr_array_repeat
│                                lower_expr_tuple_init
│
├── 4. check::types::run(&hir, &mut diag)
│       ├── check_type_assignability(&hir, &mut diag)
│       │       └── walk all VariableDecl + Assign + Compound
│       ├── check_type_return_expr(&hir, &mut diag)
│       │       └── walk all Return(Some(e))
│       ├── check_type_bool_condition(&hir, &mut diag)
│       │       └── walk all If/While/DoWhile/For
│       └── check_type_call_arg(&hir, &mut diag)
│               └── walk all Call(_)
│
├── 5. check::flow::run(&hir, &mut diag)
│       ├── check_flow_break_continue(&hir, &mut diag)
│       ├── check_flow_bare_return(&hir, &mut diag)
│       ├── check_flow_reachable_return(&hir, &mut diag)
│       └── check_flow_unreachable_code(&hir, &mut diag)
│
├── 6. check::ownership::run(&hir, &mut diag)
│       ├── check_ownership_param_consume(&hir, &mut diag)
│       ├── check_ownership_param_mutation(&hir, &mut diag)
│       ├── check_ownership_own_transit(&hir, &mut diag)
│       ├── check_ownership_free_balance(&hir, &mut diag)
│       └── check_ownership_refcount_balance(&hir, &mut diag)
│
├── 7. check::misc::run(&hir, &mut diag)
│       ├── check_exception_propagation(&hir, &mut diag)
│       ├── check_range_outside_for_of(&hir, &mut diag)
│       └── check_visibility(&hir, &mut diag)
│
├── 8. transform::escape::run(&mut hir)            [pas de diag possible]
│       ├── transform_collect_escapes(&hir, &mut escape_set)
│       └── transform_promote_stack(&mut hir, &escape_set)
│
└── 9. (debug only)
        ├── hir::assert_well_formed(&hir)
        └── hir::validate_references(&hir)
```

## 4.3 Arbre d'appel codegen

```
compile(&hir, target, options)
│
├── 1. llvm_ctx = LlvmCtx::new(context, hir, target)
│
├── 2. declare::run(&llvm_ctx, &mut module)
│       │
│       ├── declare_types(&llvm_ctx, &mut module, &mut type_mapper)
│       │       ├── declare_types_topological_sort(&hir.types) → Vec<TypeId>
│       │       ├── for tid in sorted:
│       │       │       ├── declare_type_struct(&llvm_ctx, …)
│       │       │       ├── declare_type_class(&llvm_ctx, …)
│       │       │       ├── declare_type_enum(&llvm_ctx, …)
│       │       │       └── declare_type_alias(&llvm_ctx, …)
│       │       └── declare_types_handle_classes(…)
│       │
│       ├── declare_functions(&llvm_ctx, &mut module, &type_mapper, &mut fn_table)
│       │       └── for f in &hir.functions:
│       │               └── declare_function_signature(&llvm_ctx, f, …)
│       │
│       └── declare_runtime_externs(&llvm_ctx, &mut module)
│               └── déclare lazy ; on ajoute *vraiment* à la 1re utilisation.
│
├── 3. emit::run(&llvm_ctx, &type_mapper, &fn_table, &mut module)
│       │
│       └── for (i, f) in &hir.functions:
│               ├── if f.is_native: continue
│               └── emit_function(&llvm_ctx, &fn_table, &type_mapper, &mut module, i, f)
│                       │
│                       ├── 1. state = EmitState::new(builder, fn_value)
│                       │
│                       ├── 2. emit_function_entry(&mut state, f)
│                       │       └── emit_param_alloca for each p in f.params
│                       │
│                       ├── 3. emit_block(&mut state, &llvm_ctx, &f.body)
│                       │       │
│                       │       └── for stmt in &block.stmts:
│                       │               │  switch on stmt.kind:
│                       │               ├── VariableDecl  → emit_stmt_var_decl
│                       │               ├── Block         → emit_stmt_block
│                       │               ├── If            → emit_stmt_if
│                       │               ├── While         → emit_stmt_while
│                       │               ├── DoWhile       → emit_stmt_do_while
│                       │               ├── ForLoop       → emit_stmt_for
│                       │               ├── ForOf         → emit_stmt_for_of
│                       │               ├── ForIn         → emit_stmt_for_in
│                       │               ├── Switch        → emit_stmt_switch
│                       │               ├── Return        → emit_stmt_return
│                       │               ├── Break         → emit_stmt_break
│                       │               ├── Continue      → emit_stmt_continue
│                       │               ├── Throw         → emit_stmt_throw
│                       │               ├── TryCatch      → emit_stmt_try_catch
│                       │               ├── Synchronized  → emit_stmt_synchronized
│                       │               ├── Defer         → emit_stmt_defer (push only)
│                       │               ├── Free          → emit_stmt_free
│                       │               └── Expression(e) → emit_stmt_expression
│                       │
│                       ├── 4. emit_function_terminator(&mut state, f)
│                       │       ├── flush_pending_defers(&mut state)
│                       │       └── emit_default_return(&mut state, f.return_type)
│                       │           [si block n'est pas terminé]
│                       │
│                       └── 5. drop(state)         ← libère builder etc.
│
│   et emit_expr dispatcher (mêmes clusters thématiques que sema) :
│       ├── littéraux       (5 fns)
│       ├── identifiants    (3 fns)
│       ├── arith           (5 fns par opérateur)
│       ├── cmp             (6 fns)
│       ├── logic           (2 fns short-circuit)
│       ├── bit             (5 fns)
│       ├── range           (1 fn — pour for-of seulement)
│       ├── string          (2 fns concat / interpolation)
│       ├── memory access   (5 fns)
│       ├── allocation      (4 fns — heap/stack/arena/shared)
│       ├── control         (5 fns)
│       ├── calls           (3 fns — fn / method / builtin)
│       ├── lambda          (Unsupported — gardé behind feature flag)
│       ├── concurrency     (2 fns — spawn / await)
│       ├── refcount        (2 fns)
│       ├── assignment      (4 fns)
│       ├── type ops        (2 fns)
│       └── collections     (3 fns)
│
└── 4. link (selon caller)
        ├── link_to_object(&module, target, output_path)
        ├── link_to_bitcode(&module, output_path)
        └── link_to_executable(&module, target, output_path)
                ├── module → .o via TargetMachine
                └── ld.lld stdlib + obj
```

## 4.4 Contrats par fonction

> Format : pour les fonctions critiques uniquement. Les fonctions
> triviales suivent les conventions de §4.1.

### `collect::collect_ids(program, id_table, diag)`

- **Précondition** : `id_table.is_empty()`. `program` est issu d'un parse réussi.
- **Postcondition** :
  - Tout `DeclarationKind::Function` a une entry dans
    `id_table.functions_by_name`.
  - Tout `DeclarationKind::Class/Struct/...` a une entry dans
    `id_table.types_by_name`.
  - Tout doublon de nom : exactement un `Diagnostic E0003`.
- **Invariant respecté** : aucune méthode/ctor/dtor avec nom
  collidant avec une free fn (cas que sema actuel rate parfois).

### `lower::lower_function_with_shape(ctx, name, span, sig, body, shape) → HirFunction`

- **Précondition** :
  - `id_table.functions_by_name[name]` existe.
  - `sig_table.fn_signatures[fid]` existe.
  - `ctx.current_locals.is_empty()`, `ctx.scope` est root.
- **Postcondition** :
  - `HirFunction` complet avec `params`, `body`, `locals`,
    `return_type`, `throws`, `is_async`, `is_native`.
  - `ctx.current_locals.is_empty()` à la sortie (drained).
  - Aucun `HirNodeId` allloué pour ce body ne fuit.
- **Échecs partiels possibles** :
  - Body contient référence undef → `HirExprKind::Error` au site,
    diagnostics dans `out.diag`. Le lowering continue.
  - Type d'un param non résoluble → `HirType::Error` sur le param.
- **Invariant** : à la sortie, le HirFunction est *bien-formé*
  (`hir::assert_well_formed` passe).

### `lower::lower_expr_arith_add(ctx, lhs_ast, rhs_ast, span)`

> ★ Cette fonction est désormais exclusivement responsable de
>   l'addition *numérique*. La concaténation string vit ailleurs.

- **Algorithme** :
  1. `lhs = lower_expression(ctx, lhs_ast)`
  2. `rhs = lower_expression(ctx, rhs_ast)`
  3. Si `lhs.ty == HirType::String || rhs.ty == HirType::String` :
     **erreur de routing** — le dispatcher binaire aurait dû
     router vers `lower_expr_string_concat`. Émet
     `Diagnostic::internal("string add reached arith")` et
     retourne `HirExpr::Error`.
  4. Si `!is_numeric(lhs.ty) || !is_numeric(rhs.ty)` (et aucun
     n'est `Error`) : `Diagnostic::E0001 arithmetic on non-numeric`,
     retourne un nœud avec `HirType::Error`.
  5. Type résultat = `promote_numeric(lhs.ty, rhs.ty)`.
  6. Construit `HirArithBinary` avec `span = span_of_binary(lhs, rhs, parser_span)`.
- **Postcondition** : le HirExpr retourné a un type qui est soit
  numeric soit `Error`. Aucun `String`.

### Le dispatcher binaire `lower_expression_binary(ctx, ast)`

- **Algorithme** :
  1. `lhs = lower_expression(ctx, ast.left)`
  2. `rhs = lower_expression(ctx, ast.right)`
  3. **Routing typé** :
     ```rust
     match ast.op {
         AstBinaryOp::Add => {
             // Routing à un seul site, basé sur le HIR type
             // déjà calculé. Aucune surprise.
             if is_string_addy(&lhs, &rhs) {
                 string::lower_expr_string_concat_binary(ctx, lhs, rhs, span)
             } else {
                 arith::lower_expr_arith_add(ctx, lhs, rhs, span)
             }
         }
         AstBinaryOp::Sub => arith::lower_expr_arith_sub(ctx, lhs, rhs, span),
         …
     }
     ```
  4. `is_string_addy(lhs, rhs) = lhs.ty.is_string() || rhs.ty.is_string()`.
     Si exactement un est string et l'autre est `Error`, on accepte
     (string_concat propage Error). Si les deux sont `Error`, on
     route arbitrairement vers arith — diagnostic déjà émis.

### `check::ownership::flow::check_ownership_own_transit(hir, diag)`

- **Algorithme** : analyse de flot par fonction.
  1. Pour chaque fonction non-native, construire le CFG des bindings.
  2. État initial : tous les `own<T>` params en `Live`, tous les
     locaux non encore déclarés.
  3. Pour chaque `Local(id)` ou `Param(id)` lu : exiger
     `state[id].is_consumable()`. Si `Consumed` → E0280. Si
     `MaybeConsumed` → E0287.
  4. Pour chaque appel `f(args)` :
     - Pour chaque arg passé à un param `own<T>` du callee :
       transition `state[arg_binding] = Consumed`.
     - Pour chaque arg passé à un param `mut<T>` ou borrowed : pas
       de transition.
  5. Aux jonctions de flow (after if/match/switch/loop body) :
     `state = meet(state_then, state_else)`. Si la jonction
     produit `MaybeConsumed`, le warning est mémorisé pour le
     prochain accès.
- **Coût** : O(N × E) où N = nombre de bindings, E = arêtes CFG.
  Pour un body normal (~100 stmts) c'est imperceptible.

## 4.5 Tableau de couverture exhaustive

Pour vérifier que **chaque variant AST** a **exactement une
fonction de lowering qui le traite**, on maintient un tableau
auto-vérifié. Le test `tests/coverage.rs` itère sur les variantes
via `strum::VariantNames` et fail si une fonction lowering
manque.

| Variant `ExpressionKind`  | Fonction lowering                       |
| ------------------------- | --------------------------------------- |
| `IntLiteral`              | `literals::lower_expr_int_literal`      |
| `FloatLiteral`            | `literals::lower_expr_float_literal`    |
| `BoolLiteral`             | `literals::lower_expr_bool_literal`     |
| `CharLiteral`             | `literals::lower_expr_char_literal`     |
| `StringLiteral`           | `literals::lower_expr_string_literal`   |
| `NullLiteral`             | `literals::lower_expr_null_literal`     |
| `Identifier`              | `identifier::lower_expr_identifier`     |
| `This`                    | `identifier::lower_expr_this`           |
| `ScopedPath`              | `identifier::lower_expr_scoped_path`    |
| `Unary`                   | `arith::lower_expr_unary`               |
| `Binary { Add, … }`       | dispatcher → `arith::*` ou `string::*`  |
| `StringInterpolation`     | `string::lower_expr_string_interpolation` |
| `ArrayInit`               | `collections::lower_expr_array_init`    |
| `ArrayRepeat`             | `collections::lower_expr_array_repeat`  |
| `TupleInit`               | `collections::lower_expr_tuple_init`    |
| `IndexAccess`             | `access::lower_expr_index_access`       |
| `AddressOf`               | `access::lower_expr_address_of`         |
| `Dereference`             | `access::lower_expr_dereference`        |
| `Spawn`                   | `concurrency::lower_expr_spawn`         |
| `RefcountIncrement`       | `refcount::lower_expr_refcount_inc`     |
| `RefcountDecrement`       | `refcount::lower_expr_refcount_dec`     |
| `Block`                   | `control::lower_expr_block`             |
| `AsyncBlock`              | `control::lower_expr_async_block`       |
| `Ternary`                 | `control::lower_expr_ternary`           |
| `Cast`                    | `type_ops::lower_expr_cast`             |
| `TypeCheck`               | `type_ops::lower_expr_type_check`       |
| `Assignment`              | `assignment::lower_expr_assign`         |
| `CompoundAssignment`      | `assignment::lower_expr_compound`       |
| `PostIncrement`           | `assignment::lower_expr_inc_dec_post_inc` |
| `PostDecrement`           | `assignment::lower_expr_inc_dec_post_dec` |
| `PreIncrement`            | `assignment::lower_expr_inc_dec_pre_inc` |
| `PreDecrement`            | `assignment::lower_expr_inc_dec_pre_dec` |
| `FieldAccess`             | `access::lower_expr_field_access`       |
| `SafeFieldAccess`         | `access::lower_expr_safe_field_access`  |
| `Await`                   | `concurrency::lower_expr_await`         |
| `FunctionCall`            | `calls::lower_expr_function_call`       |
| `MethodCall`              | `calls::lower_expr_method_call`         |
| `New`                     | `allocation::lower_expr_new`            |
| `ArenaAllocate`           | `allocation::lower_expr_arena_allocate` |
| `Malloc`                  | `allocation::lower_expr_malloc`         |
| `StructInit`              | `allocation::lower_expr_struct_init`    |
| `Match`                   | `match_expr::lower_expr_match`          |
| `Lambda`                  | `lambda::lower_expr_lambda`             |
| `Error`                   | `lower_expr_error_placeholder`          |

Idem pour `StatementKind` et `HirExprKind` côté codegen — un
tableau, un test, aucun fallback `_ => …`.


---

# §5. Plan de migration

## 5.1 Phasage

> **Principe.** Aucun *big bang*. Migration en strangler-fig : la
> nouvelle structure pousse à côté de l'ancienne, on bascule un
> module à la fois, on retire l'ancien quand le nouveau est
> couvert par les tests.

### Vague 1 — Fondations (Span, Diagnostics) — *durée estimée 2-3 jours*

1. **F-12 / F-13 / F-14 / F-15** Créer `axle_diagnostics` :
   - `Span` enum (Source / Inherited / RuntimeSynth).
   - `Diagnostic` struct.
   - `ErrorCode` enum re-numéroté (cf. §5.4).
   - `SourceMap` migré depuis `axle_common::source`.
2. Migrer mécaniquement les 5 cas `Span::dummy()` en codegen vers
   `Span::RuntimeSynth { function }`. Le span de fonction est
   facilement accessible — `EmitState.current_fn_span`.
3. Migrer les 4 `format!("{:?}", ty)` en `ctx.pretty_type(&ty)`.
4. Ajouter le grep CI :
   ```bash
   ! grep -rn 'Span::dummy\|format!("{:\?}".*\.ty\|format!("{:\?}".*return_type' \
       --include='*.rs' crates/axle_codegen/src crates/axle_sema/src \
       | grep -v -E '(test|#\[cfg)'
   ```

**Tests à ce stade** : tout le `cargo test --workspace` doit
passer sans modification — c'est une migration de représentation,
pas de comportement.

### Vague 2 — Découplage SemaCtx (god object → contextes typés) — *4-5 jours*

5. **F-02** Extraire `IdTable` de `NamingCache`. Faire de
   `collect_ids` une fonction qui ne touche que `IdTable + diag`.
6. **F-03** Extraire `SignatureTable`. Faire de
   `collect_signatures` une fonction qui prend `&IdTable, &Program`
   et écrit dans `SignatureTable`.
7. **F-04** Réécrire `lower_declarations` pour prendre un
   `LowerCtx` *minimal* (scope, locals, ids per-fn) qui *emprunte*
   les tables précédentes en lecture seule.

**Tests à ce stade** : à nouveau `cargo test --workspace`. Aucune
nouvelle erreur attendue, aucun changement de comportement.

### Vague 3 — Séparer les checks (1 fichier = 1 règle) — *3-4 jours*

8. **F-25** Sortir `string_concat` du dispatcher binaire — déjà
   fait à 80 %, finir le routing typé propre.
9. **F-27** Éclater `flow.rs` en 4 fichiers (un par règle) sous
   `check/flow/`.
10. **F-26** Éclater `expr/access.rs` : déplacer `spawn`, `await`
    dans `expr/concurrency.rs` ; garder `field_access` /
    `safe_field_access` / `index_access` / `address_of` /
    `dereference` dans `expr/access.rs`.
11. **F-28** Éclater `stdlib_class.rs` : `synthesize_classes.rs`,
    `handle_classes.rs`, `mangling.rs`, `imports.rs`.

**Tests à ce stade** : `cargo test --workspace` + nouveau test de
*coverage* (§4.5) qui exige une fonction par variant.

### Vague 4 — Ownership dur (own transitif, free balance) — *5-7 jours*

12. **F-17** Faire de `mut<T>` un check transitif (caller-side).
13. **F-18** Implémenter le flow-sensitive ownership tracker.
    Ajout d'erreurs **E0283-E0288** au catalogue.
14. **F-19** Implémenter `check_ownership_free_balance`.
15. **F-20** Implémenter `check_ownership_refcount_balance`.

**Tests à ce stade** : ajouter `tests/samples/compile_fail/ownership/*`
qui exercent chaque nouvelle erreur. Vérifier que l'ancien
comportement E0280/E0281 reste 100 % conservé sur les samples
existants.

### Vague 5 — Découplage HirCodegen (god object → LlvmCtx + EmitState) — *3-4 jours*

16. **F-03** (codegen) Diviser `HirCodegen` en `LlvmCtx`
    (immutable) + `EmitState` (créé fraîchement par fonction).
17. **F-29** Remplacer chaque `unwrap()`/`expect()` en code de
    prod par un `?` propre — soit retourner
    `CodegenError::Internal`, soit propager en `Diagnostic`.
18. **F-31** Remplacer les `Span::dummy()` codegen par
    `Span::RuntimeSynth`.
19. **F-32** Réparer `flush_pending_defers` :
    ```rust
    // Pop *après* avoir réussi à lower
    if let Some(stmt) = frame.last() {
        let stmt = stmt.clone();
        stmt::lower(self, &stmt)?;
        frame.pop();
    }
    ```
    ou mieux : repenser la sémantique `defer` pour qu'elle ne
    puisse pas re-pousser pendant un flush.

**Tests à ce stade** : tous les samples `compile_pass` doivent
continuer à compiler et produire un binaire identique
(comparaison hash-de-IR).

### Vague 6 — Layer enforcement + doc sync — *1-2 jours*

20. Ajouter `tools/check_layers.sh` qui parse les `Cargo.toml` et
    fail le CI si une dépendance interdite apparaît.
21. Réécrire `.claude/docs/04-SEMA.md` et `06-CODEGEN.md` *à
    partir* du code (générer un squelette par introspection des
    modules).
22. Ajouter un test `tests/doc_in_sync.rs` qui valide que les
    listes de modules dans la doc correspondent au code.

## 5.2 Garanties testuelles

### Règle 1 — Aucun sample `compile_pass` ne régresse

Le test d'intégration `tests/integration_samples.rs` doit
continuer de passer à 100 % à *chaque vague*. C'est la garantie
qu'on ne casse pas le langage.

```rust
// existant, à conserver tel quel pendant toutes les vagues :
fn collect_samples_recursive(dir: &PathBuf, samples: &mut Vec<...>, base: &PathBuf) { … }
```

À chaque PR de migration : `cargo test -p axle-dev integration_samples`
doit passer **avant et après**.

### Règle 2 — Chaque sample `compile_fail` doit produire le bon code d'erreur

Les samples sous `tests/samples/compile_fail/**/*.axle` doivent
non seulement échouer (`result.is_err()`), mais avec **le bon
ErrorCode**. Un fichier `expected.txt` à côté de chaque sample :

```
// tests/samples/compile_fail/types/int_to_string.expected.txt
E0001: Type mismatch ...
```

Et le harness compare. C'est ce qui empêche un refactor de
silencieusement transformer une erreur en une autre.

### Règle 3 — Le HIR produit est *byte-for-byte* identique avant/après refactor structurel

Pour les vagues 1 et 2 (qui ne changent que la représentation
interne, pas le langage), le `Debug`-print du `HirProgram` doit
être identique. Ajouter un test `tests/hir_snapshot.rs` qui
sérialise le HIR de chaque sample et compare à un snapshot (via
`insta`).

```rust
#[test]
fn snapshot_hir_for_each_sample() {
    for (rel, path) in collect_samples() {
        let src = fs::read_to_string(&path).unwrap();
        let hir = compile_to_hir(&src).unwrap();
        insta::assert_debug_snapshot!(rel, hir);
    }
}
```

### Règle 4 — L'IR LLVM produit est sémantiquement équivalent

Pour les vagues codegen, on ne peut pas demander un IR
*syntaxiquement* identique (les noms de blocks bougent). Mais on
peut exiger qu'il soit *équivalent à la compilation* :

```rust
#[test]
fn binary_outputs_match_for_each_sample() {
    for (rel, path) in collect_samples_with_main() {
        let bin_old = compile_with_old_codegen(&path);
        let bin_new = compile_with_new_codegen(&path);
        let out_old = run(bin_old);
        let out_new = run(bin_new);
        assert_eq!(out_old, out_new, "diverge on {}", rel);
    }
}
```

## 5.3 Backstops & invariants vérifiés

### CI gates ajoutés

| Gate                                         | Quoi                                                                |
| -------------------------------------------- | ------------------------------------------------------------------- |
| `cargo build --workspace`                    | Existant. Doit passer.                                              |
| `cargo test --workspace`                     | Existant. Doit passer.                                              |
| `cargo clippy -- -D warnings`                | Existant. Doit passer sans warning.                                 |
| `cargo fmt --check`                          | Existant. Doit passer.                                              |
| **`tools/check_layers.sh`**                  | Nouveau. Vérifie que `axle_codegen/Cargo.toml` ne dépend ni de `axle_ast` ni de `axle_sema`, etc. |
| **`tools/check_no_dummy_span.sh`**           | Nouveau. Grep qui interdit `Span::dummy()` hors tests.              |
| **`tools/check_no_debug_format_in_diag.sh`** | Nouveau. Grep qui interdit `format!("{:?}", *_ty)` dans les diag.   |
| **`tools/check_coverage_table.sh`**          | Nouveau. Compile un binaire qui itère sur les variantes (via `strum`) et vérifie qu'une fn lowering existe. |
| **`cargo test snapshot_hir`**                | Nouveau. Snapshot du HIR.                                           |

### Invariants de runtime (debug-only `assert_well_formed`)

`axle_hir::HirProgram::assert_well_formed` doit vérifier (en
plus de l'existant) :

- `[I-01]` Aucun `HirType::Error` dans une signature de fonction
  *non* native.
- `[I-02]` Tout `HirExprKind::Param(id)` référence un id
  effectivement présent dans `params` de la fonction englobante.
- `[I-03]` Tout `HirExprKind::Local(id)` référence un local
  effectivement déclaré dans la fonction englobante.
- `[I-04]` Tout `HirExprKind::Call(target)` :
  - si `Function(fid)` : `fid < hir.functions.len()`.
  - si `Method { class, method }` : la classe a effectivement
    cette méthode dans `hir.types[class]`.
- `[I-05]` Tout `HirExprKind::Field { origin, index }` :
  `index < hir.types[origin].fields.len()`.
- `[I-06]` Tout span `Span::Source` a `start <= end` et
  `source != ANONYMOUS` (sauf en `#[cfg(test)]`).
- `[I-07]` Toute fonction non-native a un body terminant : soit
  par `Return`, soit par tail-expression compatible.
- `[I-08]` Aucun `HirNodeId` n'est dupliqué dans un même body.

Ces invariants tournent en debug-build à chaque `analyze`.
Failure → panic explicite indiquant *quel* invariant a échoué et
*où* (avec le span).

### Tests de fuzzing minimal

Ajouter un test long-running sous feature flag :

```rust
#[cfg(feature = "fuzz")]
#[test]
fn fuzz_random_axle_programs() {
    use proptest::prelude::*;
    proptest!(|(p in arb_program())| {
        let _ = compile_to_hir(&format!("{}", p));
        // L'objectif : ne jamais panic, peu importe l'input.
    });
}
```

C'est la backstop ultime contre les `unwrap()` qui restent.

## 5.4 Code d'erreur — re-numérotation propre

Comme on rompt avec l'existant pour ajouter E0283-E0288 + W0001 +
E0019-E0021, on profite pour renuméroter par familles :

```
E0xxx — Types (xxx = 1xx)
  E0101  Type mismatch (was E0001)
  E0102  Undefined variable (was E0002)
  E0103  Undefined type (was E0014)
  E0104  Undefined namespace (was E0017)
  E0105  Callee not callable (was E0018)
  E0106  Method not found (was E0015)
  E0107  Field not found (was E0016)
  E0108  Wrong argument count (was E0006)
  E0109  Return type mismatch (was E0009)
  E0110  Non-bool condition

E0xxx — Declarations (xxx = 2xx)
  E0201  Duplicate declaration (was E0003)
  E0202  Cannot assign to immutable (was E0004)
  E0203  Visibility violation (was part of E0004)

E0xxx — Control flow (xxx = 3xx)
  E0301  Break outside loop (was E0008)
  E0302  Continue outside loop (was E0013)
  E0303  Missing return statement
  E0304  Missing return value
  E0305  Range outside for-of

E0xxx — Exceptions (xxx = 4xx)
  E0401  Unhandled exception (was E0005)
  E0402  Throw on non-throwable
  E0403  Catch on non-class

E0xxx — Ownership / memory (xxx = 5xx)
  E0501  own<T> consumed multiple times (was E0280)
  E0502  mut<T> never mutated (was E0281)
  E0503  Refcount op on non-refcounted (was E0282)
  E0504  own<T> argument from borrowed binding
  E0505  Conditional consume
  E0506  Use after free
  E0507  Free in unreachable branch
  E0508  Refcount imbalance

W0xxx — Warnings
  W0101  Unreachable code
  W0102  Unused variable
  W0103  Dead code (function defined but never called from main)
```

**Migration** : un table mapping (HashMap<OldCode, NewCode>) +
un test `tests/error_code_migration.rs` qui valide que chaque
sample `compile_fail/*.expected.txt` est mis à jour.

Pour la rétrocompat de la doc utilisateur on peut maintenir
provisoirement un alias :

```rust
impl ErrorCode {
    pub fn legacy_name(&self) -> Option<&'static str> {
        match self {
            ErrorCode::E0101 => Some("E0001"),
            …
        }
    }
}
```

À supprimer une release plus tard.


---

# Annexes

## Annexe A — Invariants à imposer dans la nouvelle architecture

Liste exhaustive, vérifiable :

| ID    | Invariant                                                      | Vérification                                       |
| ----- | -------------------------------------------------------------- | -------------------------------------------------- |
| I-01  | Aucun `HirType::Error` dans signature non-native               | `assert_well_formed` debug                         |
| I-02  | `Param(id)` toujours valide                                    | `validate_references` debug                        |
| I-03  | `Local(id)` toujours valide                                    | `validate_references` debug                        |
| I-04  | `Call(target)` toujours résolu                                 | `validate_references` debug                        |
| I-05  | `Field { origin, index }` index dans bounds                    | `validate_references` debug                        |
| I-06  | `Span::Source` valide (source != ANONYMOUS hors tests)         | grep CI + assert_well_formed                       |
| I-07  | Toute fn non-native termine par return                         | check::flow                                        |
| I-08  | Aucun `HirNodeId` dupliqué                                     | `validate_references` debug                        |
| I-09  | Codegen ne dépend pas de `axle_ast`                            | `tools/check_layers.sh`                            |
| I-10  | `Span::dummy()` interdit hors tests                            | grep CI                                            |
| I-11  | `format!("{:?}", ty)` interdit en diagnostics                  | grep CI                                            |
| I-12  | Multi-line `format!` interdit en diagnostics                   | grep CI                                            |
| I-13  | Aucun `unwrap()`/`expect()` en code de prod (hors tests)       | clippy lint custom + grep CI                       |
| I-14  | Chaque variant `ExpressionKind` a une fn lowering              | `tests/coverage.rs`                                |
| I-15  | Chaque variant `StatementKind` a une fn lowering               | `tests/coverage.rs`                                |
| I-16  | Chaque variant `HirExprKind` a une fn d'émission codegen       | `tests/coverage.rs`                                |
| I-17  | Chaque `HirExprKind::Error` produit *avant* la codegen — codegen reject loud | `Internal` error en codegen sur Error |
| I-18  | `IdTable.functions_by_name[fid].fid == fid`                    | `assert_well_formed` debug                         |
| I-19  | `EmitState` est local-stack à `emit_function`                  | type system : pas de `'a` de longue vie            |

## Annexe B — Tableau « Avant / Après » par fix

| Fix    | Problème(s) résolus  | Mécanisme                                                |
| ------ | -------------------- | -------------------------------------------------------- |
| F-01   | P-01                 | Doc générée from code via cargo doc + test sync         |
| F-02   | P-02, P-05, P-06     | `IdTable + SignatureTable + LowerCtx + CheckCtx` typés   |
| F-03   | P-03, P-35           | `LlvmCtx` immutable + `EmitState` éphémère              |
| F-04   | P-04                 | `tools/check_layers.sh` en CI                           |
| F-05   | P-08, P-11           | Phase order encoded in types (`IdTable` requis pour `SignatureTable`, etc.) |
| F-06   | P-09                 | `HirType::Error` + `HirExprKind::Error` propagation systématique |
| F-07   | P-07                 | Toutes les phases prennent `&mut Vec<Diagnostic>` exclusivement |
| F-08   | P-10                 | Phases consomment leur input par valeur ou `&` immutable |
| F-09   | P-21                 | Phases 4-7 tournent toujours, on n'aborte qu'à codegen   |
| F-10   | P-22, P-23           | Re-numérotation + hint catalog                           |
| F-11   | P-24                 | grep CI                                                  |
| F-12   | P-12, P-15           | `Span` enum à 3 variants                                 |
| F-13   | P-13                 | `span_of_binary` calcule un span propre                  |
| F-14   | P-14                 | `Span::Inherited { reason: SelfInjection }`              |
| F-15   | P-16                 | grep CI + factories qui prennent `pretty_type(&ty)`     |
| F-17   | P-17                 | `mut<T>` devient un check transitif côté caller          |
| F-18   | P-18                 | Flow-sensitive ownership tracker                         |
| F-19   | P-19                 | `check_ownership_free_balance`                           |
| F-20   | P-20                 | `check_ownership_refcount_balance`                       |
| F-21   | P-21                 | Escape isolée comme `transform`, séparée des `check`    |
| F-25   | P-25                 | Routing typé hors du dispatcher binaire                 |
| F-26   | P-26                 | Éclatement `expr/access.rs`                              |
| F-27   | P-27                 | Éclatement `flow.rs` en 4 fichiers                      |
| F-28   | P-28                 | Éclatement `stdlib_class.rs`                             |
| F-29   | P-29                 | clippy custom lint + remplacement systématique           |
| F-30   | P-30                 | Tests qui matchent sur `ErrorCode` enum, pas string      |
| F-31   | P-31                 | `Span::RuntimeSynth` partout en codegen                  |
| F-32   | P-32                 | `flush_pending_defers` repensé : pop after success       |
| F-33   | P-33                 | Sema rejette ce que codegen ne peut pas (lambda, etc.)  |
| F-34   | P-34                 | `ScopedPath` validé à la lower (pas de TypeId(0))        |

## Annexe C — Exemple de migration concrète : `expr/access.rs`

### Avant (état actuel)

```
crates/axle_sema/src/hir_builder/expr/access.rs   (343 lignes)
├── pub fn field_access
├── pub fn safe_field_access
├── pub fn await_expr
├── pub fn spawn
├── pub(super) fn receiver_type_id
├── pub(super) fn lookup_field
├── pub(super) fn self_field_ref
└── helpers privés
```

### Après

```
crates/axle_sema/src/lower/expr/access.rs  (~150 lignes)
├── pub fn lower_expr_field_access
├── pub fn lower_expr_safe_field_access
├── pub fn lower_expr_index_access     ← rapatrié de collections.rs
├── pub fn lower_expr_address_of       ← rapatrié de pointer_ops.rs
├── pub fn lower_expr_dereference      ← rapatrié de pointer_ops.rs
└── (helpers internal au module)

crates/axle_sema/src/lower/expr/concurrency.rs  (~80 lignes)
├── pub fn lower_expr_spawn
├── pub fn lower_expr_await
└── pub fn lower_expr_async_block

crates/axle_sema/src/lower/expr/self_resolution.rs  (~50 lignes)
├── pub fn resolve_implicit_self_field
└── helpers

crates/axle_sema/src/resolve/types.rs  (~100 lignes)
├── pub fn resolve_field_layout
├── pub fn lookup_field
└── pub fn receiver_type_id
```

Chaque fichier :
- Une seule famille de responsabilités.
- Tests internes (le `#[cfg(test)]` reste en bas du fichier).
- `pub fn` minimal — tout le reste est `pub(super)` ou privé.

## Annexe D — Listes de checks à conserver vs. ajouter

### Checks à conserver tels quels (logique testée, juste à déplacer)

- E0001 type mismatch on var_decl
- E0002 undefined variable
- E0003 duplicate declaration
- E0004 cannot assign to immutable
- E0005 unhandled exception
- E0006 wrong arg count
- E0008 break outside loop
- E0009 return type mismatch
- E0013 continue outside loop
- E0014 undefined type
- E0015 method not found
- E0016 field not found
- E0017 undefined namespace
- E0018 callee not callable
- E0280 own<T> multi-use
- E0281 mut<T> never mutated
- E0282 refcount on non-refcounted

### Checks à *renforcer*

- E0009 (réparti en `check_flow_bare_return` + `check_flow_reachable_return` + `check_type_return_expr`)
- E0001 (réparti par contexte : assignability vs bool-condition vs call-arg vs return-expr)

### Checks à *ajouter*

- E0019 missing return statement (extracted)
- E0020 range outside for-of (extracted from current range_check.rs)
- E0021 visibility violation (currently silently elided)
- E0283 own<T> argument from borrowed binding
- E0284 free in unreachable branch
- E0285 refcount imbalance
- E0286 use after free
- E0287 conditional consume
- E0288 own<T> argument from non-mut borrow
- W0001 unreachable code
- W0002 unused variable
- W0003 dead function

## Annexe E — Schéma complet des phases avec types I/O

```
                                  ┌────────────────────┐
                                  │   &str (source)    │
                                  └─────────┬──────────┘
                                            │
                                            ▼
                                  ┌────────────────────┐
                                  │ axle_lexer::lex    │
                                  └─────────┬──────────┘
                                            ▼
                              Vec<SpannedToken>
                                            │
                                            ▼
                                  ┌────────────────────┐
                                  │ axle_parser::parse │
                                  └─────────┬──────────┘
                                            ▼
                              Program  +  Vec<Diagnostic>
                                            │
                                            ▼
                                  ┌────────────────────┐
                                  │ collect::collect_ids│
                                  └─────────┬──────────┘
                                            ▼
                              IdTable  +  Vec<Diagnostic>
                                            │
                                            ▼
                                  ┌────────────────────┐
                                  │collect::signatures │
                                  └─────────┬──────────┘
                                            ▼
                              SignatureTable  +  Vec<Diagnostic>
                                            │
                                            ▼
                                  ┌────────────────────┐
                                  │ lower::lower_program│
                                  └─────────┬──────────┘
                                            ▼
                              HirProgram  +  Vec<Diagnostic>
                                            │
                              ┌─────────────┼─────────────┐
                              ▼             ▼             ▼
                         check::types  check::flow   check::ownership
                              │             │             │
                              └─────────────┼─────────────┘
                                            ▼
                                  Vec<Diagnostic>
                                            │
                                            ▼
                                  ┌────────────────────┐
                                  │transform::escape   │
                                  └─────────┬──────────┘
                                            ▼
                              HirProgram (rewritten)
                                            │
                              if diagnostics.is_empty() ?
                              ┌─────────────┴─────────────┐
                              yes                          no
                              │                            │
                              ▼                            ▼
                       declare::types               return Err(diagnostics)
                              │
                              ▼
                       declare::functions
                              │
                              ▼
                              emit
                              │
                              ▼
                          link
                              │
                              ▼
                          Binary
```

Chaque flèche est un type Rust concret, donc une dépendance de
compilation. Si quelqu'un essaie de skipper une phase, le compilateur
Rust refuse.

## Annexe F — Glossaire de fonctions à éliminer

Ces fonctions / structs disparaissent dans la nouvelle architecture
(à supprimer en fin de migration) :

```
crates/axle_sema/
├── hir_builder/ctx.rs::SemaCtx                  → IdTable + SignatureTable + LowerCtx + CheckCtx
├── hir_builder/ctx.rs::NamingCache              → idem
├── hir_builder/passes.rs::RegisterVisitor       → collect::collect_ids
├── hir_builder/passes.rs::SignatureVisitor      → collect::collect_signatures
├── hir_builder/passes.rs::LowerVisitor          → lower::lower_program
├── hir_builder/declaration_visitor.rs           → walks dispersed in collect/ et lower/decl/
├── hir_builder/mod.rs::synthesize_imports       → resolve::imports::resolve_use_directive
├── hir_builder/flow.rs                          → 4 fichiers sous check/flow/
├── hir_builder/return_type.rs                   → check/types/return_expr.rs
├── hir_builder/range_check.rs                   → check/range.rs
├── hir_builder/expr/                            → lower/expr/
└── hir_builder/stmt/                            → lower/stmt/

crates/axle_codegen/
├── hir_codegen/mod.rs::HirCodegen               → LlvmCtx + EmitState
├── hir_codegen/pending.rs                       → arms en sema émettent diagnostic, ou suppression du variant
└── hir_codegen/{expr,stmt}.rs                   → emit/{expr,stmt}/ avec un fichier par cluster

crates/axle_common/src/span.rs::Span             → axle_diagnostics::span::Span (enum)
crates/axle_common/src/span.rs::Span::dummy      → SUPPRIMÉ
crates/axle_common/src/span.rs::Span::is_empty   → SUPPRIMÉ (ambigu)
```

## Annexe G — Estimation budgétaire & risques

| Vague | Durée  | Risque  | Backstop                                                  |
| ----- | ------ | ------- | --------------------------------------------------------- |
| 1     | 2-3 j  | Faible  | Tests workspace doivent rester verts                     |
| 2     | 4-5 j  | Moyen   | Tests workspace + snapshot HIR (vague 1)                 |
| 3     | 3-4 j  | Faible  | Tests workspace + coverage table                         |
| 4     | 5-7 j  | Élevé   | Nouveaux samples ownership + tests legacy verts          |
| 5     | 3-4 j  | Moyen   | Tests workspace + binaire-equivalence (vague 2 IR-snapshot) |
| 6     | 1-2 j  | Faible  | Doc-test                                                  |

**Total** : ~3 à 4 semaines de travail focalisé.

**Risques majeurs** :

1. **Vague 4 (ownership flow analysis)** est un nouveau check non
   trivial. Risque de produire des faux-positifs sur du code Axle
   existant. Mitigation : le merger derrière un feature flag
   `--experimental-ownership` pendant 2 releases, monitorer les
   reports utilisateur.
2. **Vague 5 (codegen refactor)** peut casser des paths edge-case
   (try-catch, async, etc.). Mitigation : `binary_outputs_match`
   test avant la merge.
3. **Vague 6 (renumérotation)** casse l'API utilisateur des codes
   d'erreur. Mitigation : alias legacy + bump major.

## Annexe H — Ordre de lecture suggéré pour un nouveau contributeur

1. Lire **§3.1 / 3.2** pour la vue d'ensemble.
2. Lire **§3.6** pour comprendre le système de spans.
3. Lire **§4.2 / 4.3** pour avoir l'arbre d'appel complet en tête.
4. Lire **§2** *seulement* quand un bug spécifique est rencontré
   — pour comprendre *pourquoi* tel patron de code est interdit.
5. Lire **§5** lorsqu'on commence à implémenter une vague.

---

## Conclusion

L'architecture actuelle de `axle_sema` et `axle_codegen` est
**fonctionnelle mais structurellement instable**. Les bugs
récurrents sur les spans, les diagnostics formatés via `Debug`,
les fuites de `current_class` entre fonctions, la cascade de
diagnostics non maîtrisée — tous tracent à un même choix de
design : un *god object* mutable partagé, dont les invariants
sont *documentés* mais *non encodés dans les types*.

La nouvelle architecture proposée :

- **Décompose le god object** en contextes typés (`IdTable`,
  `SignatureTable`, `LowerCtx`, `CheckCtx` ; `LlvmCtx` +
  `EmitState`). Chaque phase reçoit *exactement* ce dont elle a
  besoin, ni plus, ni moins. Le compilateur Rust empêche les
  dépendances cachées.
- **Encode les spans dans le type system** via une enum à 3
  variantes (`Source`, `Inherited`, `RuntimeSynth`), supprimant
  le concept de span « dummy ». Toute instance de span pointe
  vers une localisation utile.
- **Sépare concat string et arithmétique**, sépare les 4 thèmes
  de `flow.rs` en 4 fichiers, sépare access/spawn/await,
  éclate `stdlib_class.rs`. *Une famille de responsabilités =
  un fichier.*
- **Renforce ownership** avec un flow-sensitive tracker qui
  attrape les patterns que l'analyse-par-comptage actuelle rate.
- **Garantit l'exhaustivité** par un tableau de couverture
  testé à chaque build. Aucun fallback `_ => …`. Aucune
  variante AST sans fonction de lowering nommée.
- **Vérifie les couches** par CI grep des `Cargo.toml`, plutôt
  que par convention orale.

Migration en 6 vagues, ~3-4 semaines, chaque vague *backstoppée*
par les tests samples existants — qui doivent rester 100 % verts
à chaque pas. Les tests `compile_pass` continueront à passer ;
les tests `compile_fail` continueront à échouer avec **le bon
code d'erreur** (vérifié via `*.expected.txt`).

Le but final : que l'auteur du projet ne puisse plus dire « il y
a beaucoup de bugs » — parce que la classe entière de bugs sera
fermée par construction.


---

# §6. Compléments d'audit — bugs trouvés en deuxième passe

> Cette section ajoute 5 problèmes découverts en relisant
> `functions.rs`, `calls.rs`, `casts.rs`, `lvalue.rs` et
> `concurrency.rs`. Numérotation continuée : P-36 à P-40.

## 6.1 `bind_parameters` viole sa propre règle

`crates/axle_codegen/src/hir_codegen/functions.rs:127` :

```rust
fn bind_parameters<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    llvm_fn: FunctionValue<'ctx>,
    params: &[HirParameter],
) -> Result<(), CodegenError> {
    for (i, p) in params.iter().enumerate() {
        let llvm_ty = cg.type_mapper.map(&p.ty)?;
        let alloca = cg.builder.build_alloca(llvm_ty, &p.name)?;   // ★ bug
        ...
```

### `[P-36 / S2]` `cg.builder.build_alloca` direct au lieu de `cg.build_entry_alloca`

L'audit `AXLE_AUDIT.md` énonce explicitement :

> **Every alloca routes through `cg.build_entry_alloca`**. Don't
> call `self.builder.build_alloca` directly — the entry-block
> positioning is what keeps `mem2reg` happy and prevents
> alloca-in-loop stack overflows.

Or `bind_parameters` viole cette règle au site même où elle est
le plus facile à respecter. Aujourd'hui ça marche par accident :
`emit_body` positionne le builder sur l'entry block (ligne 44)
juste avant. Si quelqu'un déplace l'appel à `bind_parameters` (ex:
nouveau pattern où on lower les params *après* un préambule
runtime), la règle est violée silencieusement.

**Fix** : remplacer par `cg.build_entry_alloca(llvm_ty, &p.name)?`.
Coût : 1 ligne. Bénéfice : règle **vraiment** respectée.

## 6.2 `current_class` reconstitué par parsing du nom

`functions.rs:60-62` :

```rust
cg.current_class = axle_hir::naming::strip_qualifier(&f.name)
    .and_then(|(class_name, _)| cg.indices.class_by_name.get(class_name).copied())
    .map(|tid| tid.0);
```

### `[P-37 / S2]` `current_class` est dérivé du *nom* de la fonction LLVM

Le codegen *parse* `Class::method` à chaque `emit_body`. Si le
schéma de mangling change (ex: `Class$method`, ou Unicode), tout
casse. Si une classe a un nom qui contient `::` (impossible
aujourd'hui mais on ne sait jamais), résolution erronée.

**Fix structurel** : faire de `HirFunction` un produit qui *carry*
explicitement son contexte de classe :

```rust
pub struct HirFunction {
    pub id:          FunctionId,
    pub name:        String,
    pub kind:        HirFunctionKind,   // ★ nouveau champ
    pub params:      Vec<HirParameter>,
    pub return_type: HirType,
    pub body:        HirBlock,
    pub throws:      Vec<HirType>,
    pub is_async:    bool,
    pub is_native:   bool,
    pub locals:      Vec<HirLocal>,
    pub span:        Span,
}

pub enum HirFunctionKind {
    Free,
    Method      { class: TypeId, self_param: ParamId },
    Constructor { class: TypeId, self_param: ParamId },
    Destructor  { class: TypeId, self_param: ParamId },
}
```

Le codegen lit `f.kind` au lieu de re-dériver. Plus jamais de
parsing de nom. Bonus : ferme aussi P-35 (current_this dupliqué) —
le `self_param` est dans `kind`.

## 6.3 `CastKind::Reinterpret` — fallback silencieux sur types incompatibles

`crates/axle_codegen/src/hir_codegen/casts.rs:63-69` :

```rust
CastKind::Reinterpret => match (v, target_ty) {
    (BasicValueEnum::IntValue(_), inkwell::types::BasicTypeEnum::IntType(_))
    | (BasicValueEnum::FloatValue(_), inkwell::types::BasicTypeEnum::FloatType(_)) => {
        b.build_bit_cast(v, target_ty, labels::LL_BITCAST)?
    }
    _ => v,                 // ★ fallback silencieux
},
```

### `[P-38 / S1]` `Reinterpret` retourne l'opérande tel quel si les types ne matchent pas

Si sema émet un `Cast { kind: Reinterpret, from: i32, to: f32 }`
(les deux sont primitifs mais pas de la même catégorie LLVM —
`IntValue` vs `FloatType`), la branche `_ => v` retourne l'`i32`
tel quel, **sans aucune transformation**. L'expression a alors
le mauvais type LLVM par rapport à ce que sema annonce ; LLVM
verifier va se plaindre, dans le meilleur cas. Dans le pire :
silence et UB.

**Fix** :

```rust
CastKind::Reinterpret => match (v, target_ty) {
    (BasicValueEnum::IntValue(_), inkwell::types::BasicTypeEnum::IntType(_))
    | (BasicValueEnum::FloatValue(_), inkwell::types::BasicTypeEnum::FloatType(_)) => {
        b.build_bit_cast(v, target_ty, labels::LL_BITCAST)?
    }
    (BasicValueEnum::PointerValue(_), inkwell::types::BasicTypeEnum::PointerType(_)) => {
        // Pointers are opaque post-LLVM 15 — no-op.
        v
    }
    (got, expected) => {
        return Err(internal_err(msg::reinterpret_type_mismatch(got, expected)));
    }
},
```

Et sema doit, *avant* d'émettre `Reinterpret`, vérifier que les
deux types ont la même catégorie LLVM. Si non, c'est `Upcast` /
`Downcast` / `IntToFloat` / `FloatToInt` — ces variantes
existent justement pour ça.

## 6.4 `IndexAccess` lvalue sans vérification de receiver indexable

`crates/axle_sema/src/hir_builder/expr/lvalue.rs:68-75` :

```rust
ExpressionKind::IndexAccess { object, index } => {
    let receiver = convert_expression(ctx, object);
    let idx = convert_expression(ctx, index);
    HirLValue::Index {
        receiver: Box::new(receiver),
        idx: Box::new(idx),
    }
}
```

### `[P-39 / S2]` `42[0] = 1` lower silencieusement à un `HirLValue::Index` invalide

Le sema ne vérifie pas que `receiver.ty` soit indexable (Array,
String, pointer-to-array, etc.). Le HIR produit a un `receiver`
de type `i32` (un literal), un `idx` de type `i32`, et le codegen
va ramer dessus en aval — soit un crash inkwell, soit une
exception runtime, soit (cas extrême) un load à une adresse
arbitrairement reinterprétée.

**Fix** : aligner `lvalue::IndexAccess` sur le pattern de
`expr::collections::index_access` (rvalue) — vérifier explicitement
que `receiver.ty` est indexable, émettre **E0107** field/index not
found sinon, et retourner `HirLValue::Error`.

## 6.5 `concurrency.rs` monolithe 519 lignes / 16 fonctions

### `[P-40 / S3]` `concurrency.rs` mélange 5 responsabilités

```
crates/axle_codegen/src/hir_codegen/concurrency.rs (519 lignes)
├── spawn_expr / await_expr             (entry points)
├── resolve_target                      (resolution du callable)
├── lower_arg_types / lower_spawn_args  (arg evaluation)
├── pack_args                           (heap struct synthesis)
├── build_thunk / unpack_args           (thunk LLVM body)
├── emit_ctor_alloc_call                (cas spécial new)
└── widen_value_to_i64 / narrow_i64_to_hir_type  (ABI conversions)
```

À éclater en :

```
crates/axle_codegen/src/emit/expr/concurrency/
├── mod.rs                  (re-exports)
├── spawn.rs                (spawn_expr + resolve_target)
├── await_.rs               (await_expr + narrow_i64_to_hir_type)
├── thunk.rs                (build_thunk + unpack_args)
├── arg_packing.rs          (pack_args + widen_value_to_i64)
└── ctor_spawn.rs           (emit_ctor_alloc_call — cas spécial)
```

Chaque fichier ~100 lignes au max. Plus facile à raisonner,
chaque thème a son propre cycle de tests.

## 6.6 Tableau récapitulatif étendu

| ID    | Sév. | Titre                                                            |
| ----- | ---- | ---------------------------------------------------------------- |
| P-36  | S2   | `bind_parameters` utilise `build_alloca` direct                  |
| P-37  | S2   | `current_class` re-dérivé du nom de fonction                     |
| P-38  | S1   | `CastKind::Reinterpret` fallback silencieux sur type-mismatch    |
| P-39  | S2   | lvalue `IndexAccess` sans vérif d'indexabilité                   |
| P-40  | S3   | `concurrency.rs` monolithe                                        |

**Total problèmes catalogués** : 35 (§2.10) + 5 (§6.6) = **40**.

Sévérités cumulées :
- **S1 : 8** — span (4) + ownership (2) + Reinterpret silencieux (1) + unwraps en prod (1).
- **S2 : 19**
- **S3 : 13**

