# Rapport d'audit — `axle_sema/hir_builder` ↔ `axle_codegen/hir_codegen`

> **Périmètre.** Audit de consolidation, sans nouvelles features.
> Lecture de `axle_sema/hir_builder` + `axle_codegen/hir_codegen` +
> `.claude/docs/*` (00‑SETUP → 09‑MEMORY).
>
> **Objectif.** Identifier les frictions structurelles, les responsabilités
> mal placées, les doublons, le code mort, les chaînes hardcodées, les
> fichiers trop gros, et **proposer une architecture corrigée** pour
> `hir_codegen` avec schémas ASCII + arbre d'appel complet.

---

## 0. Sommaire

1. [TL;DR — les 12 chantiers majeurs](#1-tldr--les-12-chantiers-majeurs)
2. [Constats d'architecture (haut niveau)](#2-constats-darchitecture-haut-niveau)
3. [Violations de la frontière sema ↔ codegen](#3-violations-de-la-frontière-sema--codegen)
4. [Bugs structurels & fragilités latentes](#4-bugs-structurels--fragilités-latentes)
5. [Responsabilités mal placées dans le codegen](#5-responsabilités-mal-placées-dans-le-codegen)
6. [Responsabilités mal placées / manquantes dans le sema](#6-responsabilités-mal-placées--manquantes-dans-le-sema)
7. [Doublons, chaînes hardcodées, super‑formatage](#7-doublons-chaînes-hardcodées-super-formatage)
8. [Fichiers trop gros, à découper](#8-fichiers-trop-gros-à-découper)
9. [Architecture corrigée — `hir_codegen`](#9-architecture-corrigée--hir_codegen)
10. [Architecture corrigée — `hir_builder` (sema)](#10-architecture-corrigée--hir_builder-sema)
11. [Plan algorithmique complet — l'arbre d'appel](#11-plan-algorithmique-complet--larbre-dappel)
12. [Helpers/classes à introduire (avec noms sémantiques)](#12-helperclasses-à-introduire)
13. [Constantes & messages d'erreur à centraliser](#13-constantes--messages-derreur-à-centraliser)
14. [Plan de migration par lots ordonnés](#14-plan-de-migration-par-lots-ordonnés)
15. [Invariants à conserver / tests à préserver](#15-invariants-à-conserver--tests-à-préserver)

---

## 1. TL;DR — les 12 chantiers majeurs

Classés par **gravité** (S = severity, 1 = bloquant prod, 5 = nice‑to‑have).

| #   | Chantier                                                                    | S   | Module(s) impacté(s)                                                |
| --- | --------------------------------------------------------------------------- | --- | ------------------------------------------------------------------- |
| 01  | **Destructeur perdu** — `convert_destructor` ne pose ni `KindTemplate::Destructor` ni `with_self`. Les destructeurs ressortent en `HirFunctionKind::Free`. | 1 | `sema/hir_builder/function/{builder.rs, mod.rs}` |
| 02  | **Snapshot de fonction imbriquée incomplet** — `bounds_scope` et `null_scope` ne sont pas sauvegardés/restaurés. Une fn imbriquée pollue le frame parent. | 1 | `sema/hir_builder/ctx/snapshot.rs` |
| 03  | **`current_this` calculé via `f.params.first()`** au lieu de `f.kind.self_param()`. Régression silencieuse si l'ordre des params change. | 2 | `codegen/hir_codegen/functions/emit_body.rs` |
| 04  | **`function_body_uses_arena`** — analyse HIR exécutée au codegen, devrait être un champ pré‑calculé sur `HirFunction` par sema. | 2 | `codegen/hir_codegen/functions/arena_reset.rs` |
| 05  | **`ctor_initializes_all_fields`** — analyse pure HIR (lecture du body du ctor) faite au codegen. À déplacer dans une `analysis::ctor_init_completeness` côté sema. | 2 | `codegen/hir_codegen/alloc/heap.rs` |
| 06  | **`body_contains_outer_continue`** — analyse HIR (visiteur récursif) au codegen. À pré‑calculer en sema (champ sur `HirForOfStmt`). | 2 | `codegen/hir_codegen/loops/range.rs` |
| 07  | **`srem_abs_peephole` (~400 L)** — peephole HIR (multi‑stmt) déclenché au codegen alors que la canonical form `abs(x % c)` peut être produite par `transforms::peephole`/`strength_reduce`. | 2 | `codegen/hir_codegen/ops/srem_abs_peephole.rs` |
| 08  | **`try_lower_array_fill_or_copy`/`idiom.rs` (~500 L)** — reconnaissance de pattern HIR (memset/memcpy) pilotée au codegen. À normaliser en sema (`HirExprKind::ArrayFill`/`ArrayCopy` ou flag sur `HirForOfStmt`). | 2 | `codegen/hir_codegen/loops/idiom.rs` |
| 09  | **`HirCallTarget::Lambda`/`Import` → `Unsupported` au codegen.** Si la feature n'est pas implémentée, sema doit refuser à la compilation (pas codegen). Sinon les erreurs n'ont pas de span source. | 3 | `codegen/hir_codegen/expr/calls.rs`, `sema/checks/` |
| 10  | **`HirStmtKind::TryResources/Unset/NestedItem(Type)` → `Unsupported` au codegen.** Idem. À refuser ou à lower côté sema. | 3 | `codegen/hir_codegen/stmt/dispatcher.rs` |
| 11  | **Erreurs sema en `format!("{:?}", ty)` inline** (`expr/ctrl/mod.rs:63`, `expr/binary/range.rs`). Doit passer par `error/msg/*.rs` + `pretty_type`. | 3 | `sema/hir_builder/expr/ctrl/mod.rs`, `expr/binary/range.rs` |
| 12  | **Réexports compat (`hir_codegen::mod.rs`)** — 4 blocs `pub(crate) use` qui prétendent être temporaires (`Phase J.1/J.2/J.3/J.5`). Source de confusion permanente. À éliminer en migrant les call sites. | 4 | `codegen/hir_codegen/mod.rs` |

**Bonus** (S=4–5) : doublons `ForOf`/`ForIn` dans `dispatch_stmt`, lecture
multiple de `cg.hir.types[ty.0 as usize]` non encapsulée, builder caches
(`local_load_cache` etc.) éparpillés sur `EmitState` sans façade unifiée,
fichiers > 400 L à découper.

---

## 2. Constats d'architecture (haut niveau)

### 2.1 Le pipeline actuel est fonctionnellement correct

La séparation **AST → HIR → LLVM** est respectée et le check `tools/check_layers.sh`
garantit que `axle_codegen` n'importe ni `axle_ast` ni `axle_sema`. Les
trois passes côté codegen (`decl_types` → `functions::declare` →
`functions::emit_body`) sont propres et bien ordonnées avec freeze de la
table de fonctions entre passes 2 et 3.

Le pipeline sema en 14 étapes (synth prelude → preregister × 2 → lower
decls → freeze → const_fold → escape → ownership → … → may_throw → bounds)
suit l'ordre canonique attendu pour un compilateur HIR-first.

### 2.2 Mais la frontière algorithme ↔ transcription est floue

Le contrat *« sema fait l'algorithmique, codegen retranscrit »* est
**violé sur 5 chemins** identifiés (chantiers 04‑08 du TL;DR). Chaque
violation a la même forme : un `HirVisit` ou un `match HirExprKind` est
exécuté **au moment du codegen** alors que :

1. Le résultat est une donnée pure (un `bool`, un `Option`, un masque).
2. Le calcul est déterministe à partir du HIR seul.
3. L'analyse pourrait être exécutée à la fin de `build_with_ctx` et
   stockée sur `HirFunction` / `HirForOfStmt` / `HirHeapAlloc`.

Conséquence directe :

- **Le codegen perd son rôle de transcripteur.** Il devient analyse +
  transcription, ce qui le rend plus fragile et plus difficile à
  unit‑tester (chaque test codegen doit reconstruire un body HIR
  cohérent avec la pré-analyse implicite que codegen fait lui‑même).
- **Les optimisations à venir au niveau HIR** ne peuvent pas s'appuyer
  sur les flags pré-calculés (parce qu'il n'y en a pas) et doivent les
  re-calculer.
- **Les erreurs structurelles "Unsupported"** émises par codegen
  (`Lambda`, `AsyncBlock`, `TryResources`, `Unset`, `NestedItem(Type)`,
  `HirCallTarget::Import`) n'ont **pas de span source utilisable**, donc
  l'utilisateur final voit `Unsupported feature: lambda` sans ligne ni
  colonne. C'est un bug de qualité produit.

### 2.3 La hiérarchie des modules dans `hir_codegen` n'est pas plate

Le `mod.rs` du codegen fait **65 lignes de re‑exports** dont 4 blocs
explicitement marqués comme « temporaires Phase J.x ». La motivation
documentée (« éviter de toucher 28 sites d'appel ») est compréhensible,
mais le résultat est qu'on a maintenant **deux noms canoniques** pour la
plupart des sous‑modules :

```
super::numeric        ↔  super::expr::numeric
super::dispatch_stmt  ↔  super::stmt::dispatcher
super::dispatch_expr  ↔  super::expr::dispatcher
super::allocation     ↔  super::alloc::heap
super::alloca         ↔  super::alloc::stack
super::free_stmt      ↔  super::alloc::free
super::refcount       ↔  super::alloc::refcount
super::runtime_call   ↔  super::runtime::call_builder
super::synchronized   ↔  super::runtime::synchronized
```

C'est de la dette pure. La cible doit avoir un seul chemin canonique
par symbole.

### 2.4 `EmitState` est devenu un fourre‑tout (398 L)

`EmitState` héberge aujourd'hui 14+ champs très hétérogènes :

```
locals, params, current_class, current_this, current_fp_mode,
loop_stack, defer_stack, try_catch_stack, cleanup_stack,
local_slot_classes, local_load_cache, heap_ptr_cache,
gep_addr_cache, gep_value_cache, arith_cache, lifetime_slots,
function_uses_arena, load_cache_block, entry_block, …
```

Il y a **3 strates conceptuelles distinctes** mélangées :

1. **Bindings** : `locals`, `params`, `local_slot_classes`,
   `current_this`, `current_class`, `current_fp_mode`.
2. **Pile de scopes** : `loop_stack`, `defer_stack`, `try_catch_stack`,
   `cleanup_stack`.
3. **Caches SSA per‑bloc** : `local_load_cache`, `heap_ptr_cache`,
   `gep_addr_cache`, `gep_value_cache`, `arith_cache`, `load_cache_block`.

À découper en 3 sous‑structs bien nommés (cf. §9.4).

### 2.5 Côté sema, `LowerCtx` est mieux en main mais traîne 3 frames per‑fonction non‑snapshottés

`LowerCtx` mélange **état per‑programme** (program, errors, naming,
stdlib_meta, simd_capabilities, is_stdlib_module, inline_trivial) et
**état per‑fonction** (scope, current_locals, current_class,
current_self_param, bounds_scope, null_scope, next_*_id). Le snapshot
nested‑fn (`save_function_state`) sauve les uns et **oublie**
`bounds_scope` + `null_scope`. Bug latent pour toute fn imbriquée qui
contient un `if x != null` ou un `for of 0..N`.


---

## 3. Violations de la frontière sema ↔ codegen

> **Règle.** *Sema fait l'algorithmique, codegen retranscrit.*
> Toute analyse HIR (visiteur, matching de pattern, fixpoint) doit
> s'exécuter **dans le pipeline sema** et déposer son résultat sur le
> HIR comme un champ ou une table. Codegen lit le résultat, ne le
> recalcule jamais.

### 3.1 `function_body_uses_arena` — analyse au codegen

**Localisation.** `codegen/hir_codegen/functions/arena_reset.rs:56‑85`.

**Symptôme.** Un `HirVisit` (struct `Detector`) parcourt récursivement
le body de la fonction pour déterminer si un `HirExprKind::ArenaAlloc`
est atteignable. Le résultat est stocké dans
`EmitState::function_uses_arena: Option<bool>` au début de `emit_body`
puis consulté à chaque `return` / `throw`.

**Pourquoi c'est mal placé.**
- Le calcul ne dépend que du HIR.
- Le résultat est un `bool` per-fonction, parfaitement cacheable.
- Sema a déjà la machinerie d'analyse per‑fonction (`analysis::may_throw`,
  `analysis::tail_call`, `analysis::purity`, `analysis::termination`).

**Correctif.**
1. Ajouter un champ `pub uses_arena: bool` sur `HirFunction`.
2. Ajouter `axle_sema::hir_builder::analysis::arena_usage::compute(&mut HirProgram)`
   exécuté juste après `analysis::may_throw::compute` dans
   `build_with_ctx`.
3. Codegen lit `f.uses_arena` directement, sans visiteur. Le champ
   `EmitState::function_uses_arena` disparaît, ainsi que
   `function_body_uses_arena`.

### 3.2 `ctor_initializes_all_fields` — analyse au codegen

**Localisation.** `codegen/hir_codegen/alloc/heap.rs:150‑194`.

**Symptôme.** Pour chaque `heap_alloc` / `stack_alloc` /
`arena_alloc` / `shared_alloc`, le codegen va chercher le constructeur
de la classe via `cg.indices.constructors.get(&ty)`, lit le body, et
décide si toutes les fields sont initialisées au top level pour skipper
le `memset 0`.

**Pourquoi c'est mal placé.** Pure analyse HIR — lecture du body du
ctor, classification statique. La donnée intéressante pour codegen est
*« faut-il poser un memset avant le ctor ? »* : un `bool` par
`(TypeId, AllocKind)` ou simplement par `TypeId`.

**Correctif.**
1. Champ `pub ctor_initializes_all_fields: bool` sur le ctor `HirFunction`
   (rempli par sema pendant `lower_declarations` ou par une nouvelle passe
   `analysis::ctor_init_completeness`). Alternative : flag sur la classe
   `HirTypeDef::Class { ..., ctor_inits_all: bool }`.
2. Codegen consulte `cg.hir.types[ty.0].ctor_inits_all` (ou via un
   helper sur `cg.indices`).

### 3.3 `body_contains_outer_continue` — visiteur récursif au codegen

**Localisation.** `codegen/hir_codegen/loops/range.rs:159‑220`.

**Symptôme.** Pour chaque `for x of (lo..hi)`, le codegen scanne le
body pour décider s'il a besoin d'un `update_bb` dédié (présence d'un
`continue` qui doit pointer vers un BB stable) ou si l'increment peut
être folded dans le tail du body.

**Correctif.** Champ pré‑calculé sur le statement HIR :

```rust
// dans axle_hir::stmt
pub struct HirForOfStmt {
    // … existant …
    /// `true` quand le body contient un `continue` qui s'évade
    /// directement vers ce for-of (pas vers une boucle nested).
    /// Calculé par sema, conservé sur le statement.
    pub has_outer_continue: bool,
}
```

Sema ajoute une mini‑passe `analysis::loop_shape::compute` qui
parcourt chaque `HirStmtKind::ForOf` / `ForIn` / `For` / `While` /
`DoWhile` et alimente le flag. Codegen consulte simplement `s.has_outer_continue`.

### 3.4 `srem_abs_peephole` — peephole multi‑stmt au codegen

**Localisation.** `codegen/hir_codegen/ops/srem_abs_peephole.rs` (402 L).

**Symptôme.** Le pattern :

```axle
let v = e % c;
if (v < 0) v = -v;
```

est matché statement‑par‑statement dans `lower_block` (du dispatcher
stmt) et collapsé en un seul `@llvm.abs.iN`. Le matcher fait :

- Vérification que stmt[0] est un `VariableDecl` ou `Assign` dont le
  RHS est un `ArithBinary { op: Mod, ... }`.
- Vérification que stmt[1] est un `If` sans `else` dont la condition
  est `Local(v) < 0` et dont le then est `v = 0 - v` ou `v = -v`.
- Soundness checks sur le type, sur le signe du divisor, etc.

**Pourquoi c'est mal placé.** Le pattern est **structural HIR pur**.
La forme canonique cible (`abs(x % c)`) peut être produite à
`transforms::peephole::run` (ou `transforms::strength_reduce::run`)
en exposant un nouveau builtin `BuiltinId::Abs` ou en synthétisant un
`HirExprKind::Call(Builtin(abs), [v])`. Le codegen, lui, lower
seulement la construction canonique.

**Bénéfice secondaire.** Si demain on ajoute un autre peephole HIR
(par exemple `(x >> 31) ^ x` → `abs(x)`), il vit dans la même passe
sema, pas en double avec le codegen.

**Correctif détaillé.**
1. Ajouter `BuiltinId::Abs` dans `axle_hir::builtins`.
2. Étendre `transforms::peephole` :
   - Match du pattern statement‑pair `[var/assign mod, if-abs]` ;
   - Réécriture du couple en un seul `Expression(Assign { target, Call(Builtin(Abs), [Mod(...)]) })`.
3. Côté codegen, `builtins/mod.rs` route `BuiltinId::Abs` vers le
   `@llvm.abs.iN` correspondant.
4. **Suppression** complète de `ops/srem_abs_peephole.rs` côté codegen.
5. Le `lower_block` de `stmt/dispatcher.rs` perd sa boucle
   « try peephole then dispatch », ne reste que `for s in stmts { lower(s) }`.

### 3.5 `try_lower_array_fill_or_copy` — idiom recognition au codegen

**Localisation.** `codegen/hir_codegen/loops/idiom.rs` (497 L).

**Symptôme.** Pour `for (i of lo..hi) { arr[i] = expr; }` ou
`for (i of lo..hi) { dst[i] = src[i]; }`, le codegen tente de matcher
un `memset` / `memcpy` LLVM intrinsic. C'est ~500 lignes d'analyse
HIR.

**Correctif.** Trois options, par ordre de pureté croissant :

1. **Mini.** Conserver le code mais déplacer la *décision* (`MemsetIdiom`,
   `MemcpyIdiom`, `Generic`) dans un champ de `HirForOfStmt`. Codegen
   consulte le champ et fait la transcription pure.
2. **Médium (recommandé).** Introduire deux variantes HIR explicites :
   `HirStmtKind::ArrayFill { dst, range, value }` et
   `HirStmtKind::ArrayCopy { dst, src, range }`. Sema réécrit les
   `for-of` qui matchent dans `transforms::array_idioms::run` (à créer).
   Codegen a deux dispatcheurs propres et triviaux.
3. **Maxi.** Idem médium mais le matcher est partagé avec un futur
   `simd::vectorize` qui vit en sema.

L'option **2** est la plus propre et respecte `« sema fait
l'algorithmique »`. C'est aussi celle qui permettra aux audits
d'optimisation futurs (loop‑idiom + reduction + SIMD) de ne pas
dupliquer le matcher.

### 3.6 Récapitulatif — analyses à déplacer en sema

| Aujourd'hui (codegen)             | Demain (sema, champ HIR)                          | Pass sema           |
| --------------------------------- | ------------------------------------------------- | ------------------- |
| `function_body_uses_arena(body)`  | `HirFunction::uses_arena: bool`                   | `analysis::arena_usage` |
| `ctor_initializes_all_fields(ty)` | `HirFunction::ctor_inits_all: bool` (sur le ctor) | `analysis::ctor_init_completeness` |
| `body_contains_outer_continue`    | `HirForOfStmt::has_outer_continue: bool` (idem ForIn / While / DoWhile / For) | `analysis::loop_shape` |
| `srem_abs_peephole` (multi‑stmt)  | Réécriture HIR vers `Call(Builtin(Abs), …)`       | `transforms::peephole` (étendu) |
| `try_lower_array_fill_or_copy`    | `HirStmtKind::ArrayFill` / `ArrayCopy`            | `transforms::array_idioms` (nouveau) |

---

## 4. Bugs structurels & fragilités latentes

### 4.1 `KindTemplate::Destructor` est manquant — destructeurs perdent leur classe

**Fichier.** `sema/hir_builder/function/{builder.rs:38‑43, mod.rs:129‑138}`.

**Détail.** L'enum `KindTemplate` contient `Free`, `Method`, `Constructor`
mais pas `Destructor`. La fonction `convert_destructor` :

```rust
pub fn convert_destructor(ctx: &mut LowerCtx, class_name: &str, body: &AstBlock, span: Span)
    -> HirFunction
{
    HirFunctionBuilder::new(ctx, naming::dtor_of(class_name), span)
        .with_return_type(HirType::Unit)
        .build(body)
}
```

n'appelle ni `with_self`, ni `pin_class`, ni `with_kind`. Donc :

- Le `HirFunction` produit a `kind = HirFunctionKind::Free`.
- Aucun `self_param`, donc le body ne peut pas accéder à `this.field`.
- Codegen, qui lit `f.kind.class()` pour décider si on peut accéder à
  `this`, ne saura jamais que c'est un destructeur.

`HirFunctionKind::Destructor { class, self_param }` existe pourtant
dans `axle_hir::program.rs:121‑123`. C'est un trou dans la chaîne de
construction.

**Correctif.**

```rust
// dans builder.rs
pub(in super::super) enum KindTemplate {
    Free,
    Method(TypeId),
    Constructor(TypeId),
    Destructor(TypeId),    // ← ajouter
}

// puis dans build():
let kind = match (kind_template, self_param_alloc_id) {
    (KindTemplate::Free, _) => HirFunctionKind::Free,
    (KindTemplate::Method(c), Some(sp))      => HirFunctionKind::Method      { class: c, self_param: sp },
    (KindTemplate::Constructor(c), Some(sp)) => HirFunctionKind::Constructor { class: c, self_param: sp },
    (KindTemplate::Destructor(c),  Some(sp)) => HirFunctionKind::Destructor  { class: c, self_param: sp },
    _ => HirFunctionKind::Free,
};

// dans function/mod.rs
pub fn convert_destructor(ctx, class_name, body, span) -> HirFunction {
    let class_type_id = match ctx.lookup_type_or_err(class_name, span) {
        Some(id) => id,
        None => return HirFunctionBuilder::new(ctx, naming::dtor_of(class_name), span)
            .with_return_type(HirType::Unit).build(body),
    };
    HirFunctionBuilder::new(ctx, naming::dtor_of(class_name), span)
        .with_self(class_type_id, true)             // ← il FAUT un self
        .with_return_type(HirType::Unit)
        .pin_class(class_type_id)                    // ← pour `this.x` dans le body
        .with_kind(KindTemplate::Destructor(class_type_id))
        .build(body)
}
```

### 4.2 `save_function_state` oublie `bounds_scope` + `null_scope`

**Fichier.** `sema/hir_builder/ctx/snapshot.rs:25‑118`.

**Détail.** `FunctionSnapshot` capture :

```rust
scope, current_locals, next_local_id, next_param_id,
current_class, current_self_param
```

mais **pas** `bounds_scope` ni `null_scope`. Or ces deux frames sont
explicitement documentés comme « per‑function » dans `LowerCtx`. Une
nested‑fn déclarée dans un `if (x != null) { fn helper() { … } }` va
hériter du `null_scope` parent au lieu de partir vide, et inversement
au retour le scope du parent peut avoir été mute par la lowering du
helper.

**Correctif.**

```rust
pub struct FunctionSnapshot {
    scope: ScopeEnv,
    current_locals: Vec<HirLocal>,
    next_local_id: u32,
    next_param_id: u32,
    current_class: Option<TypeId>,
    current_self_param: Option<ParamId>,
    bounds_scope: BoundsScope,        // ← ajouter
    null_scope: NullScope,            // ← ajouter
}

// save_function_state:
bounds_scope: std::mem::replace(&mut self.bounds_scope, BoundsScope::new()),
null_scope:   std::mem::replace(&mut self.null_scope, NullScope::new()),

// restore_function_state:
self.bounds_scope = snap.bounds_scope;
self.null_scope = snap.null_scope;
```

### 4.3 `current_this` calculé via `params.first()`

**Fichier.** `codegen/hir_codegen/functions/emit_body.rs:49‑53`.

**Détail.**

```rust
emit.state.current_this = if f.kind.class().is_some() {
    f.params.first().map(|p| p.id.0)
} else {
    None
};
```

Le commentaire reconnaît que c'est une heuristique (« la stdlib synthesis
path peut nommer le receiver `this` »). Mais **`HirFunctionKind::Method
/ Constructor / Destructor` carrient déjà le `self_param: ParamId`** qui
est l'autorité. Lire `params.first()` est :

- Fragile (toute évolution du layout des params casse silencieusement).
- Inutile (la donnée existe déjà sur `f.kind`).

**Correctif.**

```rust
emit.state.current_this = f.kind.self_param().map(|p| p.0);
emit.state.current_class = f.kind.class().map(|t| t.0);
```

(`self_param()` existe déjà sur `HirFunctionKind`, ligne 138 de
`program.rs`.)

### 4.4 Doublon `ForOf` / `ForIn` dans le dispatcher stmt

**Fichier.** `codegen/hir_codegen/stmt/dispatcher.rs:98‑129`.

Les deux variantes ont le même corps :

```rust
HirStmtKind::ForOf(HirForOfStmt { pattern, iterable, body, vectorize_hint }) => {
    match &iterable.ty {
        HirType::Range(elem_ty) => super::loops::for_of_range(cg, pattern, iterable, elem_ty, body, *vectorize_hint),
        _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
    }
}
HirStmtKind::ForIn(HirForInStmt { pattern, iterable, body, vectorize_hint }) => match &iterable.ty {
    HirType::Range(elem_ty) => super::loops::for_of_range(cg, pattern, iterable, elem_ty, body, *vectorize_hint),
    _ => Err(unsupported(msg::UNSUPPORTED_FOR_OVER_NON_RANGE)),
},
```

À factoriser dans un `lower_for_of_or_in(cg, pattern, iterable, body, vec)`.

**Plus important encore** : le check « iterable est un Range » est
**du sema, pas du codegen**. La passe `checks::range_check` émet déjà
E0517 quand l'iterable n'est pas un Range. Donc le `_ => Err(unsupported(...))`
est mort dans une compilation sema-clean : il vaut mieux qu'il soit
`Err(internal_err(...))` parce qu'il signale un bug sema, pas une feature
manquante.

### 4.5 `EmitState::function_uses_arena: Option<bool>` est une bombe à retardement

L'invariant courant est : `emit_body` met `Some(_)` au début ; tout
chemin de retour consulte `unwrap_or_else(|| { debug_assert!(false, ...); false })`.

Le `debug_assert!(false, …)` ne firre qu'en debug, et en release on
retombe silencieusement sur `false`. Si la pré-pass avait dû dire
`true` mais qu'un nouveau chemin oublie de la déclencher, on perd
l'arena reset → fuite mémoire en prod.

**Correctif** : déplacer la donnée sur `HirFunction::uses_arena` (déjà
prévu en §3.1) — pas d'option, un `bool` par fonction, calculé par
sema, lu directement par codegen.

### 4.6 `Unsupported` au codegen sans span source

**Fichiers concernés.**

```
codegen/hir_codegen/stmt/dispatcher.rs:149,163,164,170     (TryResources, Unset, NestedItem(Type))
codegen/hir_codegen/expr/calls.rs:81-83                    (Lambda, Import)
codegen/hir_codegen/expr/dispatcher.rs:34-42               (Global)
codegen/hir_codegen/expr/stubs.rs                          (lambda, async_block)
```

`CodegenError::Unsupported { feature: String }` n'a pas de span (cf.
`error/mod.rs:62 — pub fn span(&self) -> Option<Span> { None }`). Donc
si l'utilisateur écrit une closure et compile, il voit :

```
Unsupported feature: lambda
```

Sans ligne, sans colonne, sans contexte. C'est inacceptable pour un
projet « sérieux, pas un jouet ».

**Correctif structurel.** Toute feature non implémentée doit être
**rejetée par sema** avec un span source et un code d'erreur. Le code
sema (par exemple un nouveau `checks::unsupported_features`) émet :

```
error[E0700]: closures are not yet implemented
  --> file.axle:42:18
   |
42 |     let f = (x) => x + 1;
   |             ^^^^^^^^^^^^
```

Codegen ne voit ces variantes **jamais** dans une compilation
sema‑clean ; les arms équivalents deviennent
`Err(internal_err(msg::*_LEAKED_PAST_SEMA))`.

Pour transition douce : on peut conserver un `Err(unsupported(...))`
au codegen pendant la migration, mais en y ajoutant un **span carry**
(`HirExpr::span` / `HirStmt::span`) via une nouvelle variante :

```rust
// dans error/mod.rs
pub enum CodegenError {
    // …
    Unsupported { feature: String, span: Option<Span> },   // ← span ajouté
    // …
}
```

et `pub fn unsupported_at(feature, span)` factory.

### 4.7 `cg.hir.types[ty.0 as usize]` lu en boucle, non encapsulé

**Fichiers.** `alloc/heap.rs:98, 115, 159, 228`,
`expr/dispatcher.rs:36`, et au moins 5 autres. Pattern :

```rust
match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) {
    Some(HirTypeDef::Class { name, methods, .. }) => …,
    _ => return Err(internal_err(msg::stdlib_handle_not_class(ty))),
}
```

À factoriser dans des accesseurs typés sur `cg` ou sur
`ProgramCodegen` :

```rust
// dans ctx/resolve.rs (existe déjà comme fichier)
impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(crate) fn type_def(&self, id: TypeId) -> Option<&HirTypeDef> { … }
    pub(crate) fn class_def(&self, id: TypeId) -> Option<&ClassParts> { … }
    pub(crate) fn struct_def(&self, id: TypeId) -> Option<&StructParts> { … }
    pub(crate) fn type_name(&self, id: TypeId) -> Option<&str> { … }
}
```

`ClassParts` étant un struct typé qui regroupe `name / fields / methods / base / implements` (équivalent du `Class { … }` actuel mais
sans le pattern‑match au call site).

### 4.8 `freeze_functions` versus `IdTable::freeze` — vocabulaire incohérent

Les deux côtés du pipeline ont une notion de freeze (sema gèle les
`name → id`, codegen gèle la `Vec<FunctionValue>`), mais le naming
diverge :

- Sema : `naming.ids.freeze()` / `is_frozen()` / `assert_unfrozen()`.
- Codegen : `mcg.freeze_functions()` / champ privé `functions_frozen`.

Pas un bug fonctionnel, mais incohérence de vocabulaire qui complique
la lecture cross‑crate. Renommer côté codegen en `freeze()` /
`is_frozen()` sur un nouveau type `FrozenVec<T>` partagé serait propre.


---

## 5. Responsabilités mal placées dans le codegen

Au‑delà des analyses HIR explicites (§3), plusieurs comportements
algorithmiques se cachent dans des fichiers codegen.

### 5.1 `effective_return_type` — promotion `void main` → `i32 main`

**Fichier.** `codegen/hir_codegen/functions/return_policy.rs:18‑24`.

```rust
pub fn effective_return_type(f: &HirFunction) -> HirType {
    if f.name == fn_name::MAIN && matches!(f.return_type, HirType::Unit) {
        HirType::I32
    } else {
        f.return_type.clone()
    }
}
```

C'est une **règle de typage** (la signature externe d'`main` n'est pas
celle déclarée) qu'on cache au fond du codegen. Si on veut un jour
permettre `fn main() : void` sur cible WASM (où l'entry point peut
être void), il faudra la **désactiver**. Or la décision dépend de la
target → c'est une donnée sema, pas codegen.

**Correctif.** Soit ajouter `HirFunction::effective_return_type:
HirType` (filled by sema en lisant `target_spec`), soit faire la
promotion dans `lower_declarations` / une nouvelle passe
`analysis::main_signature::run`. Codegen lit
`f.effective_return_type` directement.

### 5.2 `is_by_value_scalar` / `call_is_pure` dans `expr/calls.rs`

**Fichier.** `codegen/hir_codegen/expr/calls.rs:88‑129`.

`is_by_value_scalar(ty: &HirType) -> bool` est une classification de
types (« scalar by‑value pour cache invalidation »). Elle vit en
codegen aujourd'hui mais c'est exactement le genre de prédicat que
plusieurs analyses sema voudront utiliser (purity, escape, alias).

**Correctif.** À déplacer dans `axle_hir::ty` comme méthode
`HirType::is_by_value_scalar(&self) -> bool` (à côté de
`is_pointer_like`, `peel_indexable`, etc.). Codegen et sema l'appellent
au même endroit.

### 5.3 `ll_field_gep`, `ll_string_global`, `ll_tuple_field` factories — labels LLVM

**Fichier.** `codegen/src/labels.rs` (~600 lignes selon §7 doc).
**Constat.** Centralisation déjà bien faite (60+ constantes + factories
indexées). Bon point. À conserver.

### 5.4 `numeric::coerce_numeric` — coercition de signes/tailles au codegen

**Fichier.** `codegen/hir_codegen/expr/numeric.rs`.

La fonction lit le HIR type de la valeur entrante et le compare au
HIR type de la slot pour choisir entre `build_int_z_extend`,
`build_int_s_extend`, `build_int_truncate`, `build_float_ext`,
`build_float_trunc`, etc.

**Question.** Pourquoi sema n'a pas déjà inséré un `HirExprKind::Cast`
explicite ? Si on veut la garantie « codegen ne fait que retranscrire »,
toute coercition doit être explicite dans le HIR.

**Statut.** À évaluer. Le HIR carry déjà `HirExprKind::Cast { expr, to,
kind }`. Si la coerce dans `assign` / `compound` se fait toujours
contre un type différent, c'est sema qui a raté le cast explicite. Cas
candidat à instrumenter : ajouter un `assert_eq!(value.ty, target_ty,
"expected explicit Cast")` pour identifier les chemins fautifs.

---

## 6. Responsabilités mal placées / manquantes dans le sema

### 6.1 `HirCallTarget::Lambda` / `Import` non vérifiés

Sema accepte ces variantes (parsing → AST → HIR), mais aucun check
sema n'émet d'erreur quand elles sont présentes. Le codegen jette un
`Unsupported`. Ajouter `checks::unsupported_features::run` qui parcourt
le HIR et émet :

- E0700 (à réserver) — Lambda not yet implemented
- E0701 — async block at expression position not yet implemented
- E0702 — Import target unresolved (= la passe de résolution
  d'imports n'a pas mappé l'import sur une fonction stdlib)
- E0703 — TryResources not yet implemented
- E0704 — Unset not yet implemented
- E0705 — Nested type declaration not yet implemented

Ces codes deviennent visibles à l'utilisateur, avec span, via le canal
diagnostics standard.

### 6.2 La passe `lower_declarations` est une fonction libre, pas un visiteur

Lecture des docs (`04‑SEMA.md` §3) : « Pass 3 (`passes::lower_declarations`)
is a free function — not a `DeclarationVisitor` impl ». La justification
est compréhensible (le visitor trait est conçu pour l'emission de
diagnostics, pas pour pousser des `HirFunction`/`HirTypeDef`).

Néanmoins, il y a une **opportunité de symétrie** : transformer
`DeclarationVisitor` en `DeclarationVisit` (read‑only, comme `HirVisit`)
et créer un `DeclarationVisitMut` (mutateur) dont `LowerDeclarationsVisitor`
serait l'unique impl. Ainsi les trois passes sont visiteurs et la
règle « ajouter une variante de `DeclarationKind` casse la compile dans
chaque pass » s'étend aussi à la pass 3.

**Priorité.** Faible (S=4). À ranger dans le backlog.

### 6.3 Pas d'analyse `tail_call` côté sema visible dans le pipeline ?

Le pipeline (`mod.rs:261`) appelle `analysis::tail_call::compute(&mut ctx.program)`.
La doc dit que codegen lit `cg.hir.tail_call_sites: HashSet<HirNodeId>`
pour stamper le bit `tail` LLVM. Bon. Mais :

- `analysis::tail_call.rs` fait 230 lignes — c'est correct.
- Codegen consulte `cg.hir.tail_call_sites.contains(&expr_id)` sur la
  ligne `lower_llvm_call:145`. Bien.

**Statut.** Pas un problème. C'est exactement le pattern à généraliser
pour les chantiers §3.

### 6.4 `synthesize_imports` + `synthesize_prelude` ne devraient pas vivre dans `mod.rs`

`hir_builder/mod.rs` fait 380 lignes dont 60 lignes pour ces deux
helpers. À déplacer dans un fichier dédié `hir_builder/synthesis.rs`
ou `hir_builder/passes/synthesis.rs`. Le `mod.rs` ne contient alors
que `build_with_ctx` + `AnalyzeOptions` + le sort des erreurs.

### 6.5 La passe `passes::collect_use_bindings` est mal nommée et mal placée

Localisée dans `passes/mod.rs:163` mais ce n'est ni une pass ni
spécifique à un visitor. C'est un parser de `UseTree`. Devrait vivre
dans `hir_builder/util/use_tree.rs`.

### 6.6 `error/diag.rs` — macro `def_error!` correcte, mais distribuée

La macro est bien faite. Mais la quantité de factories ad‑hoc dans
`error/msg/*.rs` (180 ligne+ pour `flow.rs`, 120 pour `types.rs`, etc.)
sans utiliser la macro reflète une dette : chaque module redéfinit
ses constructeurs à la main. À standardiser :

- Tout factory mono‑span `def_error!(name(arg: ty) = ECODE, "msg")` dans
  un seul `error/factories.rs`.
- Tout message multi‑ligne ou avec hint conditionnel en méthode libre
  dans `error/msg/<theme>.rs`.

### 6.7 Erreurs sema avec `format!` inline = doublons cachés

`expr/ctrl/mod.rs:63` :

```rust
ctx.err(SemanticError::type_mismatch(
    format!("Ternary condition must be boolean, got {:?}", cond.ty),
    cond.span,
));
```

Le `format!("{:?}", ty)` :

1. Utilise `Debug` au lieu de `Display`, donc l'utilisateur voit
   `HeapOwned(User(TypeId(3)))` au lieu de `Point*`.
2. Contourne `ctx.pretty_type` qui existe explicitement pour ça.
3. La règle sema (`outils/check_no_debug_format_in_diag.sh`) est précisément
   conçue pour interdire ce pattern. Si le check passe c'est parce qu'il
   ne grep pas ce fichier (à vérifier).

**Correctif.** Ajouter une factory dédiée :

```rust
// error/msg/flow.rs
impl SemanticError {
    pub fn ternary_cond_not_bool(found: &str, span: Span) -> Self { … }
}
```

et appeler `SemanticError::ternary_cond_not_bool(&ctx.pretty_type(&cond.ty), cond.span)`.

Idem pour `expr/binary/range.rs:18‑36` (3 factories à hisser dans
`error/msg/types.rs` ou `range.rs`).

---

## 7. Doublons, chaînes hardcodées, super‑formatage

### 7.1 Inventaire des chaînes hardcodées (codegen)

`grep -rn 'format!(' --include='*.rs'` dans `hir_codegen` :

| Fichier                       | Ligne | Pattern                                | Remède              |
| ----------------------------- | ----- | -------------------------------------- | ------------------- |
| `simd.rs`                     | 39    | `format!("llvm.fma.v{}{}", lanes, scalar)` | constante factory dans `labels.rs` ou `intrinsics.rs` |
| `decl_types.rs`               | 28    | `format!("T.{}", name)`                | factory `ll_user_struct_name(name)` dans `labels.rs` |
| `builtins/system.rs`          | 50    | `format!(...)`                         | factory dédiée |
| `expr/dispatcher.rs`          | 40    | `format!("<GlobalId({})>", id.0)`      | helper `unknown_global_label(id)` |

Les trois `format!` non triviaux dans le codegen passent tous par des
factories après remède.

### 7.2 Inventaire des chaînes hardcodées (sema)

`grep` dans `hir_builder` (déjà collecté en §6.7). Les sites pertinents
hors‑doublons :

- `tables.rs:118,127,134,142,150,157` — six `format!("insert_*({:?})", name)` dans `assert_unfrozen`. Mineurs : ce sont des messages de **panic interne**, pas des diagnostics utilisateur. À conserver tels quels.
- `passes/lower_decls.rs:42, 60, 78, 91, 111, 123, 158` — `format!("class method '{}'", key)` etc. pour le 2ᵉ argument de `reg_fn` / `reg_type`. À factoriser dans `error/msg/duplicates.rs` :

  ```rust
  pub fn dup_label_for_function(name: &str)         -> String { … }
  pub fn dup_label_for_struct(name: &str)           -> String { … }
  pub fn dup_label_for_class(name: &str)            -> String { … }
  pub fn dup_label_for_method(class: &str, m: &str) -> String { … }
  pub fn dup_label_for_ctor(class: &str)            -> String { … }
  pub fn dup_label_for_dtor(class: &str)            -> String { … }
  pub fn dup_label_for_impl_method(name: &str)      -> String { … }
  ```

- `expr/dispatch/concurrency.rs:76,77` — `format!("local#{}", id.0)` / `format!("param#{}", id.0)` en fallback de nommage. À mettre dans `axle_hir::naming` :

  ```rust
  pub fn fallback_local_label(id: u32) -> String { format!("local#{}", id) }
  pub fn fallback_param_label(id: u32) -> String { format!("param#{}", id) }
  ```

- `stdlib_class/{free_function.rs:48, native_fn.rs:38, mod.rs:191}` — `format!("arg{}", i)` pour des paramètres synthétiques. Idem, helper dans `axle_hir::naming::synthetic_arg_name(i)`.

### 7.3 Doublons fonctionnels identifiés (à factoriser)

| Sigle | Localisations | Helper proposé |
| ----- | ------------- | -------------- |
| **D‑01** | Le pattern `match cg.hir.types.get(ty.0 as usize).map(|(_, d)| d) { Some(HirTypeDef::Class { … }) => … }` apparaît 8+ fois en codegen. | `cg.class_def(ty) -> Option<&ClassParts>` dans `ctx/resolve.rs`. |
| **D‑02** | `cg.context.append_basic_block(function, LL_…)` répété ~50 fois. | `cg.append_bb(label) -> BasicBlock` qui résout `current_function()` une fois. |
| **D‑03** | `if !cg.current_block_is_terminated() { cg.mcg.builder.build_unconditional_branch(target)?; }` répété 12+ fois. | `cg.branch_if_live(target) -> Result<bool>` (déjà partiellement factorisé via `if_live`). |
| **D‑04** | `let ty = cg.mcg.type_mapper.map(elem_ty)?; let zero = cg.zero_of(ty);` (zero‑init init pattern). | `cg.zero_of_hir(elem_ty) -> Result<BasicValueEnum>`. |
| **D‑05** | Sema : `convert_expression(ctx, x); convert_expression(ctx, y);` puis check de types compatibles. Pattern dans cmp_binary, arith_binary, bit_binary, logic_binary. | Trait `BinaryLowerer` ou helper `lower_binary_pair(ctx, l, r) -> (HirExpr, HirExpr)` + `require_compatible_numeric`. |
| **D‑06** | Sema : la séquence `ctx.scope.push(); ... ctx.scope.pop();` ; déjà factorisée dans `ctx.with_scope` mais 4 sites continuent à pousser/poper à la main (lambda, match arms). À auditer. | Élargir `with_scope` ou créer `with_typed_scope(scope_kind)`. |
| **D‑07** | Codegen : `cg.lower_args(args)?; cg.mcg.builder.build_call(fn_val, &lowered, LABEL)?;` × N. | Méthode `cg.call_user_fn(fn_val, args, label)`. |

### 7.4 Re‑exports compat à éliminer (`mod.rs`)

```rust
// ── Compat re-exports for the Phase J.1 reorg ────────────────────
pub(crate) use expr::{args, calls, casts, control, dispatcher as dispatch_expr,
                       logic, match_expr, numeric, range_value, rtti, strings,
                       stubs, super_call};
// Phase J.2 — alloc/ aliases mirror the pre-reorg flat paths.
pub(crate) use alloc::{free as free_stmt, heap as allocation,
                        refcount, stack as alloca};
// Phase J.3 — runtime/ aliases.
pub(crate) use runtime::{call_builder as runtime_call, synchronized};
// Phase J.5 — stmt/ alias.
pub(crate) use stmt::dispatcher as dispatch_stmt;
```

→ **Plan de démantèlement.** Pour chaque alias, sed sur les call sites
qui l'utilisent (au pire 28 modifications `super::x` → `super::y::x`),
puis suppression. Une PR par bloc, ou une seule si tout passe au
`cargo check`.

### 7.5 Centralisation des labels LLVM — bonne, à étendre

`labels.rs` regroupe ~60 constantes + factories indexées. Conserver tel
quel et étendre :

- Toute nouvelle BB introduit une constante `LL_XXX_YYY`.
- Toute factory de nom indexé (`f.{i}`, `t.{i}`, `.str.{i}`) reste un
  `pub fn ll_*`. Pas de `format!` inline ailleurs.
- Test `tools/check_no_inline_ll_label.sh` à ajouter (cf. §15).

### 7.6 Centralisation des messages d'erreur — à compléter

**Sema.** `error/msg/*.rs` couvre déjà ~12 thèmes (access, arith,
bounds, concurrency, exception, flow, internal, name, ownership,
pattern, types). Ajouter :

- `error/msg/duplicates.rs` (pour les `format!` de §7.2).
- `error/msg/unsupported.rs` (pour les nouveaux E0700‑E0705).

**Codegen.** `error/msg/*.rs` couvre déjà ~7 thèmes (builtin, cast,
exception, invariants, layout, linker, runtime). Ajouter :

- `error/msg/leaked_past_sema.rs` — pour les `internal_err` qui signalent un sema bug (variante HIR qu'on ne devrait jamais voir).


---

## 8. Fichiers trop gros, à découper

Seuil : tout fichier > 350 L est candidat à split. Tout fichier > 450 L est obligatoire à split.

### Codegen — top 10

| Fichier                                   | Lignes | Découpe proposée |
| ----------------------------------------- | ------ | ---------------- |
| `loops/idiom.rs`                          | 497    | Disparaît après §3.5 (déplacé en sema) |
| `loops/range.rs`                          | 427    | `range/mod.rs` (orchestration) + `range/pattern.rs` (`unpack_range_pattern`) + `range/induction.rs` (phi, increment, body) + `range/compare.rs` (`emit_range_compare`) + `range/idiom.rs` (le hook idiom) |
| `aggregates/array.rs`                     | 427    | `aggregates/array/mod.rs` + `init.rs` + `repeat.rs` + `gep.rs` + `bounds_check.rs` |
| `ops/srem_abs_peephole.rs`                | 402    | Disparaît après §3.4 |
| `ops/mod.rs`                              | 371    | `ops/mod.rs` (dispatcher) + `ops/arith.rs` + `ops/cmp.rs` + `ops/bit.rs` + `ops/unary.rs` |
| `expr/control.rs`                         | 372    | `expr/control/mod.rs` (dispatcher) + `ternary.rs` + `if_expr.rs` + `block_expr.rs` + `null_coalesce.rs` |
| `alloc/heap.rs`                           | 360    | `alloc/heap.rs` (entry points) + `alloc/build.rs` (`build_alloc` + `runtime_alloc`) + `alloc/ctor.rs` (`invoke_ctor` + `stamp_type_id`). `ctor_initializes_all_fields` disparaît (§3.2). |
| `ctx/program_codegen.rs`                  | 359    | Plus simple après split `ModuleCg`/`ProgramCg`/`EmitState` ; cf. §9.4. |
| `ctx/emit_state.rs`                       | 397    | À découper en 3 sous‑structs (cf. §9.4). |
| `expr/match_expr.rs`                      | 356    | `match/mod.rs` + `match/scrutinee.rs` + `match/arms.rs` + `match/dispatch.rs` |

### Sema — top 8

| Fichier                                       | Lignes | Découpe proposée |
| --------------------------------------------- | ------ | ---------------- |
| `expr/ctrl/match_expr.rs`                     | 453    | `match/mod.rs` (dispatcher) + `match/arms.rs` + `match/patterns.rs` + `match/exhaustiveness.rs` |
| `type_def.rs`                                 | 438    | `type_def/mod.rs` + `type_def/struct_decl.rs` + `class_decl.rs` + `interface_decl.rs` + `enum_decl.rs` + `alias.rs` |
| `checks/ownership/flow/walk.rs`               | 424    | `flow/walk/mod.rs` + `walk/expr.rs` + `walk/lvalue.rs` + `walk/stmt.rs` |
| `transforms/escape/tests.rs`                  | 404    | OK (test). Conserver. |
| `tables.rs`                                   | 385    | Garder. C'est cohésif (IdTable + SignatureTable + NamingCache + ConflictKind). |
| `transforms/slot_class.rs`                    | 385    | `slot_class/mod.rs` + `slot_class/locals.rs` + `slot_class/params.rs` + `slot_class/escape.rs` |
| `mod.rs`                                      | 380    | `mod.rs` (build_with_ctx) + `synthesis.rs` (synthesize_prelude/imports) + `errors.rs` (sort_errors) |
| `stmt/loops.rs`                               | 380    | `stmt/loops/mod.rs` + `for_loop.rs` + `for_of.rs` + `while_stmt.rs` + `do_while.rs` |

---

## 9. Architecture corrigée — `hir_codegen`

### 9.1 Vue d'ensemble cible

```
crates/axle_codegen/src/
├── lib.rs                       (re‑exports publics)
├── compiler.rs                  (entry point Compiler::compile_*)
├── target.rs                    (TargetSpec)
├── error/
│   ├── mod.rs                   (CodegenError + factories)
│   └── msg/
│       ├── mod.rs               (re‑exports)
│       ├── builtin.rs
│       ├── cast.rs
│       ├── exception.rs
│       ├── invariants.rs
│       ├── layout.rs
│       ├── leaked_past_sema.rs  (NOUVEAU — sema bug variants)
│       ├── linker.rs
│       └── runtime.rs
├── labels.rs                    (TOUTES les constantes LLVM + factories)
├── abi_resolver.rs              (StdlibMetadata → symbol)
├── runtime/                     (FFI declarations — non hir_codegen)
│   ├── mod.rs
│   └── README.md
├── binary/                      (object/linker — non hir_codegen)
│   └── …
└── hir_codegen/
    ├── mod.rs                   (≤ 50 L : pub mod * + une seule paire d'entry points)
    ├── ctx/
    │   ├── mod.rs
    │   ├── module_cg.rs           (ModuleCg : LLVM resources, write‑once)
    │   ├── program_cg.rs          (ProgramCg : ModuleCg + hir + indices + stdlib_meta)
    │   ├── emit_state/            (NOUVEAU SOUS‑MODULE — cf. §9.4)
    │   │   ├── mod.rs             (struct EmitState assemblée)
    │   │   ├── bindings.rs        (locals, params, current_class, current_this, current_fp_mode)
    │   │   ├── scope_stacks.rs    (loop_stack, defer_stack, try_catch_stack, cleanup_stack)
    │   │   └── block_caches.rs    (local_load_cache, heap_ptr_cache, gep_*, arith_cache, load_cache_block)
    │   ├── emit_fn_ctx.rs         (RAII guard pour reset)
    │   ├── resolve.rs             (helpers de résolution typés : type_def, class_def, struct_def, fn_value, method)
    │   ├── runtime_attrs.rs       (purity attrs)
    │   └── llvm_helpers.rs        (zero_of, opaque_ptr_type, const_bool, current_function, …)
    ├── pipeline/                  (NOUVEAU — orchestration des 3 passes)
    │   ├── mod.rs                 (compile() = run_decl_types + run_declare_fns + run_emit_bodies)
    │   ├── decl_types.rs
    │   ├── declare_fns.rs
    │   └── emit_bodies.rs
    ├── types.rs                   (HirTypeMapper)
    ├── functions/
    │   ├── mod.rs
    │   ├── declare.rs
    │   ├── emit_body.rs
    │   ├── bind_params.rs
    │   ├── return_policy.rs
    │   └── arena_reset.rs         (juste consultation de f.uses_arena ; PLUS d'analyse interne)
    ├── stmt/                      (renommé de stmt/, suppression de l'alias dispatch_stmt)
    │   ├── mod.rs                 (re‑exports)
    │   ├── dispatcher.rs          (lower_block + lower)
    │   ├── return_stmt.rs
    │   ├── if_stmt.rs
    │   ├── switch_stmt.rs
    │   ├── var_decl.rs
    │   ├── break_continue.rs
    │   └── tests.rs
    ├── expr/                      (renommé, suppression de l'alias dispatch_expr)
    │   ├── mod.rs
    │   ├── dispatcher.rs
    │   ├── leaves/
    │   │   ├── mod.rs
    │   │   ├── literals.rs
    │   │   ├── locals.rs
    │   │   └── string_literal.rs
    │   ├── ops/                   (split de ops/mod.rs)
    │   │   ├── mod.rs
    │   │   ├── arith.rs
    │   │   ├── cmp.rs
    │   │   ├── bit.rs
    │   │   └── unary.rs
    │   ├── control/               (split de expr/control.rs)
    │   │   ├── mod.rs
    │   │   ├── ternary.rs
    │   │   ├── if_expr.rs
    │   │   ├── block_expr.rs
    │   │   └── null_coalesce.rs
    │   ├── calls.rs
    │   ├── casts.rs
    │   ├── numeric.rs
    │   ├── strings.rs
    │   ├── logic.rs
    │   ├── range_value.rs
    │   ├── rtti.rs
    │   ├── super_call.rs
    │   ├── match_expr/            (split de match_expr.rs)
    │   │   ├── mod.rs
    │   │   ├── scrutinee.rs
    │   │   ├── arms.rs
    │   │   └── dispatch.rs
    │   └── stubs.rs               (À TERME : disparaît, sema rejette)
    ├── mem/
    │   ├── mod.rs
    │   ├── field.rs
    │   ├── index.rs
    │   ├── struct_init.rs
    │   ├── malloc_array.rs
    │   └── tests.rs
    ├── aggregates/
    │   ├── mod.rs
    │   ├── tuple.rs
    │   ├── array/                 (split de array.rs)
    │   │   ├── mod.rs
    │   │   ├── init.rs
    │   │   ├── repeat.rs
    │   │   ├── gep.rs
    │   │   └── bounds_check.rs
    │   ├── this_expr.rs
    │   └── scoped_path.rs
    ├── alloc/
    │   ├── mod.rs                 (entry points heap/stack/arena/shared)
    │   ├── build.rs               (build_alloc + runtime_alloc factorisés)
    │   ├── ctor.rs                (invoke_ctor + stamp_type_id)
    │   ├── stack.rs               (alloca + entry block helper)
    │   ├── refcount.rs
    │   └── free.rs
    ├── loops/
    │   ├── mod.rs                 (HirLoopBuilder + while/do/for entry points)
    │   ├── range/                 (split de range.rs)
    │   │   ├── mod.rs
    │   │   ├── pattern.rs         (unpack_range_pattern)
    │   │   ├── compare.rs         (emit_range_compare)
    │   │   ├── induction.rs       (phi, increment, latch)
    │   │   └── idiom_hook.rs      (consulte le flag HIR rempli par sema, n'analyse plus)
    │   └── metadata.rs
    ├── concurrency/
    │   ├── mod.rs
    │   ├── spawn.rs
    │   ├── spawn_args_layout.rs
    │   ├── thunk.rs
    │   └── await_op.rs
    ├── exceptions/
    │   ├── mod.rs
    │   ├── throw.rs
    │   ├── try_catch.rs
    │   ├── try_layout.rs
    │   ├── dispatch.rs
    │   ├── post_call_check.rs
    │   └── unwind.rs
    ├── runtime/                   (RuntimeCall builder + synchronized)
    │   ├── mod.rs
    │   ├── call_builder.rs
    │   └── synchronized.rs
    ├── assignment/
    │   ├── mod.rs
    │   ├── lvalue.rs
    │   ├── assign.rs               (assign + compound)
    │   ├── inc_dec.rs
    │   └── tests.rs
    ├── builtins/
    │   ├── mod.rs
    │   ├── print.rs
    │   └── system.rs
    ├── optimization/              (tous les passes d'attribut LLVM)
    │   └── …
    ├── decl_types.rs
    ├── slot.rs
    ├── spill.rs
    ├── simd.rs
    ├── array_storage.rs
    ├── exit.rs
    └── termination.rs
```

### 9.2 Le `mod.rs` cible (≤ 50 L)

```rust
//! HIR → LLVM lowering.

pub mod aggregates;
pub mod alloc;
pub mod assignment;
pub mod builtins;
pub mod concurrency;
pub mod exceptions;
pub mod expr;
pub mod functions;
pub mod loops;
pub mod mem;
pub mod ops;          // ← réexporté depuis expr::ops
pub mod optimization;
pub mod runtime;
pub mod stmt;
pub mod types;

pub mod ctx;
pub mod pipeline;

pub(crate) mod array_storage;
pub(crate) mod decl_types;
pub(crate) mod exit;
pub(crate) mod simd;
pub(crate) mod slot;
pub(crate) mod spill;
pub(crate) mod termination;

use crate::error::CodegenError;
use axle_hir::{stdlib_metadata::StdlibMetadata, HirProgram};
use inkwell::{context::Context, module::Module};

pub fn compile_hir_to_module<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    compile_hir_to_module_with_meta(hir, context, module_name, &StdlibMetadata::with_defaults())
}

pub fn compile_hir_to_module_with_meta<'ctx>(
    hir: &HirProgram,
    context: &'ctx Context,
    module_name: &str,
    meta: &StdlibMetadata,
) -> Result<Module<'ctx>, Vec<CodegenError>> {
    let mut cg = ctx::ProgramCg::new(context, module_name, meta.clone(), hir).map_err(|e| vec![e])?;
    pipeline::compile(&mut cg, hir)?;
    Ok(cg.into_module())
}
```

**Suppression** de tous les blocs « Phase J.x compat re‑exports ». Si
des modules internes référencent encore l'ancien chemin, on `find&sed`
en une PR.

### 9.3 Diagramme — pipeline codegen cible

```
                    ┌─────────────────────────────────────────────┐
                    │        compile_hir_to_module(hir)           │
                    └──────────────┬──────────────────────────────┘
                                   │
                                   ▼
                    ┌──────────────────────────────────┐
                    │ ProgramCg::new                    │
                    │   - LLVM Context, Module, Builder │
                    │   - HirTypeMapper                 │
                    │   - hir borrow                    │
                    │   - StdlibMetadata                │
                    │   - empty EmitState               │
                    └──────────────┬───────────────────┘
                                   │
                                   ▼
              ┌────────────────────────────────────────────────┐
              │          pipeline::compile(cg, hir)             │
              │                                                 │
              │  ┌────────────────────────────────────────┐    │
              │  │ pass 1: pipeline::decl_types::run       │    │
              │  │   for each (TypeId, HirTypeDef):       │    │
              │  │     declare opaque LLVM struct          │    │
              │  │     fill body in topo order             │    │
              │  └─────────────┬──────────────────────────┘    │
              │                ▼                                │
              │  ┌────────────────────────────────────────┐    │
              │  │ pass 2: pipeline::declare_fns::run      │    │
              │  │   for each HirFunction:                │    │
              │  │     compute effective_return_type       │    │
              │  │     map types, add_function             │    │
              │  │     apply ALL attribute passes:         │    │
              │  │       inline_hint, fn_attrs,            │    │
              │  │       param_attrs, nullness, aliasing,  │    │
              │  │       nounwind, purity, termination     │    │
              │  └─────────────┬──────────────────────────┘    │
              │                ▼                                │
              │  ┌────────────────────────────────────────┐    │
              │  │ ── BARRIÈRE : indices.compute(hir) ──   │    │
              │  │ ── BARRIÈRE : mcg.freeze_functions() ── │    │
              │  └─────────────┬──────────────────────────┘    │
              │                ▼                                │
              │  ┌────────────────────────────────────────┐    │
              │  │ pass 3: pipeline::emit_bodies::run      │    │
              │  │   for each HirFunction:                 │    │
              │  │     if f.is_native: continue            │    │
              │  │     functions::emit_body(cg, i, f)      │    │
              │  └─────────────┬──────────────────────────┘    │
              └────────────────┴───────────────────────────────┘
                                   │
                                   ▼
                            Module<'ctx> renvoyé
```

### 9.4 La nouvelle `EmitState` (en 3 sous‑structs)

```
EmitState
├── bindings: BindingState<'ctx>           (← reset par EmitFnCtx::new)
│   ├── locals: HashMap<u32, LocalSlot>
│   ├── params: HashMap<u32, ParamSlot>
│   ├── local_slot_classes: HashMap<u32, SlotClass>
│   ├── current_this: Option<u32>
│   ├── current_class: Option<u32>
│   ├── current_fp_mode: FpMode
│   └── entry_block: Option<BasicBlock>
│
├── scopes: ScopeStacks<'ctx>               (← reset par EmitFnCtx::new)
│   ├── loop_stack: Vec<LoopContext>
│   ├── defer_stack: Vec<Vec<HirStmt>>
│   ├── try_catch_stack: Vec<TryScope>
│   └── cleanup_stack: Vec<Vec<Cleanup>>
│
└── caches: BlockCaches<'ctx>               (← reset par EmitFnCtx::new ET à chaque changement de BB)
    ├── load_cache_block: Option<BasicBlock>
    ├── local_load_cache: HashMap<u32, BasicValueEnum>
    ├── heap_ptr_cache: HashMap<HeapPtrSlot, PointerValue>
    ├── gep_addr_cache: HashMap<…, PointerValue>
    ├── gep_value_cache: HashMap<…, BasicValueEnum>
    └── arith_cache: HashMap<ArithCacheKey, BasicValueEnum>
```

`function_uses_arena` **disparaît** (§3.1).

L'invariant « rotation des caches sur changement de BB » est encapsulé
dans `BlockCaches::rotate_for_new_block(current_bb)` (déjà partiellement
fait dans le code actuel via `BlockCacheRegistry`, à finir de
généraliser).

L'invariant « les piles doivent être vides entre fonctions » est encapsulé
dans `ScopeStacks::assert_clean()`.

L'invariant « locals/params doivent être réinitialisés entre fonctions »
est encapsulé dans `BindingState::reset()`.

### 9.5 Diagramme — `EmitFnCtx` RAII

```
                                   ▼
            ┌─ EmitFnCtx::new(cg) ────────────────────────────────┐
            │   pre-check: cg.state.scopes.assert_clean()          │
            │   reset:     cg.state.bindings.reset()               │
            │              cg.state.caches.reset()                 │
            │              cg.state.scopes.reset()                 │
            └──────────────────┬────────────────────────────────────┘
                               │
        emit_body lower stmts
                               │
            ┌─ EmitFnCtx::drop ─────────────────────────────────────┐
            │   reset:     cg.state.bindings.reset()                 │
            │              cg.state.caches.reset()                   │
            │              cg.state.scopes.reset()                   │
            │   (NO assert — drop must not panic on unwind)          │
            └────────────────────────────────────────────────────────┘
```

### 9.6 Le contrat sema → codegen, version stricte

Aujourd'hui implicite, à expliciter dans `axle_hir/src/lib.rs` ou un
nouveau `axle_hir::contract.rs`. **Toute** info dont codegen a besoin
au‑delà de la transcription pure doit être un **champ** sur le HIR.

Tableau cible :

| Donnée                                  | Champ HIR                                   | Producteur sema                         |
| --------------------------------------- | ------------------------------------------- | --------------------------------------- |
| Function may throw                      | `HirFunction::may_throw: bool`              | `analysis::may_throw::compute`          |
| Function purity                         | `HirProgram::purity: HashMap<FnId, PurityInfo>` | `analysis::purity::run`             |
| Function termination                    | `HirProgram::termination: HashMap<FnId, …>` | `analysis::termination::run`            |
| Tail call sites                         | `HirProgram::tail_call_sites: HashSet<NodeId>` | `analysis::tail_call::compute`       |
| Function uses arena (NOUVEAU)           | `HirFunction::uses_arena: bool`             | `analysis::arena_usage::compute`        |
| Ctor initializes all fields (NOUVEAU)   | `HirFunction::ctor_inits_all: bool`         | `analysis::ctor_init::run`              |
| For-loop has outer continue (NOUVEAU)   | `HirForOfStmt::has_outer_continue: bool`    | `analysis::loop_shape::run`             |
| For-loop is a memset/memcpy idiom (NOUVEAU) | Variantes HIR `ArrayFill`/`ArrayCopy`   | `transforms::array_idioms::run`         |
| Local/param storage class               | `HirLocal::slot_class`, `HirParameter::slot_class` | `transforms::slot_class::run`    |
| Stack vs heap allocation                | `HirExprKind::HeapAlloc` vs `StackAlloc`    | `transforms::escape::promote_*`         |
| Effective return type for `main`        | `HirFunction::effective_return_type` (NOUVEAU) | `analysis::main_signature::run`     |

**Conséquence directe** : `cg.callee_may_throw(id)` lit
`hir.may_throw_for(id)` mais devrait directement consulter `f.may_throw`
(champ sur `HirFunction`). Idem pour les autres : suppression des
HashMap secondaires si chaque fn carry sa propre info.

**Note importante.** Cette consolidation rend codegen *forcément*
plus simple, plus rapide à lire, et plus testable.


---

## 10. Architecture corrigée — `hir_builder` (sema)

L'architecture actuelle est **mieux structurée** que celle du codegen.
Les corrections sont marginales — surtout du nettoyage de `mod.rs`,
des extractions de fichiers > 350 L, et la complétion de
`save_function_state`.

### 10.1 Vue d'ensemble cible

```
crates/axle_sema/src/
├── lib.rs
├── assignability.rs
├── pretty.rs
├── span_index.rs
├── tests/
└── error/
│   ├── mod.rs
│   ├── code.rs
│   ├── diag.rs                       (def_error! macro)
│   ├── factories.rs                  (NOUVEAU — tous les def_error! mono‑span)
│   └── msg/
│       ├── mod.rs
│       ├── access.rs
│       ├── arith.rs
│       ├── bounds.rs
│       ├── concurrency.rs
│       ├── duplicates.rs             (NOUVEAU — labels pour reg_fn/reg_type)
│       ├── exception.rs
│       ├── flow.rs
│       ├── internal.rs
│       ├── name.rs
│       ├── ownership.rs
│       ├── pattern.rs
│       ├── range.rs                  (NOUVEAU — sortir les format!() de expr/binary/range.rs)
│       ├── ternary.rs                (NOUVEAU — sortir les format!() de expr/ctrl/mod.rs)
│       ├── types.rs
│       └── unsupported.rs            (NOUVEAU — E0700‑E0705)
└── hir_builder/
    ├── mod.rs                        (≤ 80 L : build_with_ctx + AnalyzeOptions)
    ├── synthesis.rs                  (NOUVEAU — synthesize_prelude + synthesize_imports)
    ├── pipeline_orchestration.rs     (NOUVEAU — sort_errors + l'enchaînement des pré/post‑check transforms)
    ├── ctx/
    │   ├── mod.rs
    │   ├── lower_ctx.rs              (LowerCtx + helpers)
    │   ├── snapshot.rs               (FunctionSnapshot CORRIGÉ — bounds_scope + null_scope)
    │   └── callable.rs
    ├── declaration_visitor.rs
    ├── tables.rs                     (IdTable + SignatureTable + NamingCache + ConflictKind)
    ├── scope.rs                      (ScopeEnv)
    ├── int_eval/
    │   ├── mod.rs
    │   └── limits.rs
    ├── null_propagate.rs
    ├── null_scope.rs
    ├── bounds/
    │   ├── mod.rs
    │   ├── infer.rs
    │   └── propagate.rs
    ├── types/
    │   ├── mod.rs
    │   └── tests.rs
    ├── type_def/                     (split de type_def.rs 438 L)
    │   ├── mod.rs                    (dispatch)
    │   ├── struct_decl.rs
    │   ├── class_decl.rs
    │   ├── interface_decl.rs
    │   ├── enum_decl.rs
    │   └── alias.rs
    ├── stdlib_class/
    │   ├── mod.rs
    │   ├── free_function.rs
    │   ├── native_fn.rs
    │   └── type_ref.rs
    ├── util/
    │   ├── mod.rs
    │   ├── root_binding.rs
    │   └── use_tree.rs               (NOUVEAU — collect_use_bindings sorti de passes/mod.rs)
    ├── function/
    │   ├── mod.rs                    (convert/convert_method/convert_constructor/convert_destructor — corrigé)
    │   ├── builder.rs                (HirFunctionBuilder + KindTemplate AVEC Destructor)
    │   └── lower_param.rs
    ├── passes/
    │   ├── mod.rs                    (entry points, plus court — collect_use_bindings sorti)
    │   ├── lower_decls.rs
    │   ├── preregister_ids.rs
    │   └── preregister_signatures.rs
    ├── transforms/
    │   ├── mod.rs
    │   ├── pipeline.rs               (PipelineConfig + run_*)
    │   ├── const_fold.rs
    │   ├── peephole.rs               (étendu — pattern srem_abs)
    │   ├── strength_reduce.rs
    │   ├── dce.rs
    │   ├── escape/
    │   │   ├── mod.rs
    │   │   ├── collector.rs
    │   │   ├── promoter.rs
    │   │   └── tests.rs
    │   ├── inline_trivial.rs
    │   ├── array_idioms.rs           (NOUVEAU — for-of → ArrayFill/ArrayCopy)
    │   └── slot_class/               (split de slot_class.rs 385 L)
    │       ├── mod.rs
    │       ├── locals.rs
    │       ├── params.rs
    │       └── escape_taint.rs
    ├── analysis/
    │   ├── mod.rs
    │   ├── may_throw.rs
    │   ├── purity.rs
    │   ├── tail_call.rs
    │   ├── termination.rs
    │   ├── arena_usage.rs            (NOUVEAU — §3.1)
    │   ├── ctor_init.rs              (NOUVEAU — §3.2)
    │   ├── loop_shape.rs             (NOUVEAU — §3.3)
    │   └── main_signature.rs         (NOUVEAU — §5.1)
    ├── checks/
    │   ├── mod.rs
    │   ├── exception_check.rs
    │   ├── ownership/
    │   │   ├── mod.rs
    │   │   ├── mutate.rs
    │   │   └── flow/
    │   │       ├── mod.rs
    │   │       ├── walk/             (split de walk.rs 424 L)
    │   │       │   ├── mod.rs
    │   │       │   ├── expr.rs
    │   │       │   ├── lvalue.rs
    │   │       │   └── stmt.rs
    │   │       ├── state.rs
    │   │       ├── tracker.rs
    │   │       └── diagnostics.rs
    │   ├── flow/
    │   │   ├── mod.rs
    │   │   ├── bare_return.rs
    │   │   ├── bool_condition.rs
    │   │   ├── break_continue.rs
    │   │   └── reachable_return.rs
    │   ├── range_check.rs
    │   ├── return_type.rs
    │   ├── double_await.rs
    │   └── unsupported_features.rs   (NOUVEAU — §6.1)
    ├── stmt/
    │   ├── mod.rs
    │   ├── block.rs
    │   ├── exceptions.rs
    │   ├── if_stmt.rs
    │   ├── loops/                    (split de loops.rs 380 L)
    │   │   ├── mod.rs
    │   │   ├── for_loop.rs
    │   │   ├── for_of.rs
    │   │   ├── while_stmt.rs
    │   │   └── do_while.rs
    │   ├── misc.rs
    │   ├── return_stmt.rs
    │   ├── switch.rs
    │   └── var_decl.rs
    └── expr/
        ├── mod.rs
        ├── tests.rs
        ├── access_grp/
        │   ├── mod.rs
        │   ├── access.rs
        │   ├── lvalue.rs
        │   └── pointer_ops.rs
        ├── assignment.rs
        ├── binary/
        │   ├── mod.rs
        │   ├── arith.rs
        │   ├── bit.rs
        │   ├── cmp.rs
        │   ├── logic.rs
        │   └── range.rs              (format!() délocalisés vers error/msg/range.rs)
        ├── coerce/
        │   ├── mod.rs
        │   ├── string_concat.rs
        │   ├── type_ops.rs
        │   └── unary.rs
        ├── ctrl/
        │   ├── mod.rs                (format!() délocalisés vers error/msg/ternary.rs)
        │   ├── lambda.rs
        │   └── match_expr/           (split de match_expr.rs 453 L)
        │       ├── mod.rs
        │       ├── arms.rs
        │       ├── patterns.rs
        │       └── exhaustiveness.rs
        ├── dispatch/
        │   ├── mod.rs
        │   ├── calls.rs
        │   └── concurrency.rs
        ├── leaves/
        │   ├── mod.rs
        │   ├── identifier.rs
        │   ├── literals.rs
        │   ├── scoped_path.rs
        │   └── this_expr.rs
        └── mem/
            ├── mod.rs
            ├── allocation.rs
            └── collections.rs
```

### 10.2 Le `mod.rs` cible (≤ 80 L)

```rust
//! AST → HIR construction.

pub mod analysis;
pub mod bounds;
pub mod checks;
pub mod ctx;
pub mod declaration_visitor;
pub mod expr;
pub mod function;
pub mod int_eval;
pub mod null_propagate;
pub mod null_scope;
pub mod scope;
pub mod stdlib_class;
pub mod stmt;
pub mod tables;
pub mod transforms;
pub mod type_def;
pub mod types;
pub(crate) mod util;

mod passes;
mod pipeline_orchestration;
mod synthesis;

pub use ctx::LowerCtx;
pub use scope::{ScopeEnv, Symbol, SymbolKind};
pub use types::resolve_type;

mod options;                          // ← AnalyzeOptions extrait
pub use options::AnalyzeOptions;

use crate::SemanticError;
use axle_ast::Program;
use axle_hir::HirProgram;

pub(crate) fn build_hir_with_opts(
    ast: &Program,
    opts: AnalyzeOptions<'_>,
) -> Result<HirProgram, Vec<SemanticError>> {
    let ctx = ctx::LowerCtx::from_options(&opts);
    pipeline_orchestration::build(ast, ctx)
}
```

Tous les détails de l'orchestration (sort_errors, freeze, pre/post‑check
splitting) descendent dans `pipeline_orchestration.rs`. Le top‑level
`mod.rs` redevient un sommaire.

### 10.3 Diagramme — pipeline sema cible

```
                  ┌──────────────────────────────────┐
                  │ analyze_with_opts(ast, opts)     │
                  └─────────────┬────────────────────┘
                                │
                                ▼
        ┌────────────────────────────────────────────────┐
        │ pipeline_orchestration::build(ast, ctx)         │
        │                                                 │
        │  Phase 0 — synthèse                             │
        │   synthesis::prelude(ctx)                       │
        │   synthesis::imports(ctx, ast)                  │
        │                                                 │
        │  Phase 1 — preregister (3 sub‑passes)           │
        │   passes::preregister_ids(ctx, ast)             │
        │   passes::preregister_signatures(ctx, ast)      │
        │   passes::lower_declarations(ctx, ast)          │
        │                                                 │
        │  ── BARRIÈRE : ctx.naming.ids.freeze() ──        │
        │  ── BARRIÈRE : ctx.program.next_node_id = … ──   │
        │                                                 │
        │  Phase 2 — checks structurels (avant transforms)│
        │   checks::unsupported_features::run             │  ← NOUVEAU
        │                                                 │
        │  Phase 3 — transforms pre‑check                 │
        │   transforms::pipeline::run_pre_check           │
        │     ├ const_fold                                │
        │     ├ peephole (avec pattern srem_abs MIGRÉ)    │
        │     ├ array_idioms (NOUVEAU)                    │
        │     └ escape::promote_stack_allocations         │
        │                                                 │
        │  Phase 4 — checks bloquants                     │
        │   checks::ownership::check (E0281, E0501..E0508)│
        │   checks::exception_check::check (E0005)        │
        │   checks::flow::check (E0008/E0013/E0001/E0009) │
        │   checks::return_type::check (E0001)            │
        │   checks::range_check::check (E0517)            │
        │   checks::double_await::check (E0510)           │
        │                                                 │
        │  Phase 5 — transforms post‑check                │
        │   transforms::pipeline::run_post_check          │
        │     ├ inline_trivial                            │
        │     ├ strength_reduce                           │
        │     ├ dce                                       │
        │     └ slot_class                                │
        │                                                 │
        │  Phase 6 — analyses descriptives (consomme HIR) │
        │   analysis::may_throw::compute                  │
        │   analysis::tail_call::compute                  │
        │   analysis::purity::run                         │
        │   analysis::termination::run                    │
        │   analysis::arena_usage::compute   (NOUVEAU)    │
        │   analysis::ctor_init::run         (NOUVEAU)    │
        │   analysis::loop_shape::run        (NOUVEAU)    │
        │   analysis::main_signature::run    (NOUVEAU)    │
        │                                                 │
        │  Phase 7 — bounds                               │
        │   bounds::infer + bounds::propagate             │
        │                                                 │
        │  Phase 8 — sortie                               │
        │   if errors.is_empty() → Ok(ctx.program)        │
        │   else → Err(sort_errors(errors))               │
        └─────────────────────────────────────────────────┘
```

### 10.4 Le contrat « LowerCtx — état per‑programme vs per‑fonction »

À expliciter par split en deux types :

```rust
pub struct LowerCtx {
    // PER‑PROGRAMME (jamais reset par begin_function)
    pub program: HirProgram,
    pub errors: Vec<SemanticError>,
    pub naming: NamingCache,
    pub stdlib_meta: StdlibMetadata,
    pub is_stdlib_module: bool,
    pub inline_trivial: bool,
    pub simd_capabilities: Option<SimdCapabilities>,
    pub(super) next_hir_node_id: u32,

    // PER‑FONCTION (reset par begin_function, snapshot par save_function_state)
    pub fn_ctx: FunctionCtx,
}

pub struct FunctionCtx {
    pub scope: ScopeEnv,
    pub current_locals: Vec<HirLocal>,
    pub current_class: Option<TypeId>,
    pub current_self_param: Option<ParamId>,
    pub bounds_scope: BoundsScope,
    pub null_scope: NullScope,
    pub(super) next_local_id: u32,
    pub(super) next_param_id: u32,
}

impl FunctionCtx {
    pub fn fresh() -> Self { … }
    pub fn snapshot(&mut self) -> FunctionCtx { std::mem::replace(self, Self::fresh()) }
    pub fn restore(&mut self, snap: FunctionCtx) { *self = snap; }
}
```

`save_function_state` / `restore_function_state` deviennent triviaux et
**impossibles à oublier d'étendre** : tout nouveau champ per‑fonction
est forcément ajouté à `FunctionCtx`, donc forcément snapshotté.
Bug §4.2 fermé structurellement.


---

## 11. Plan algorithmique complet — l'arbre d'appel

> **Objectif.** Pour chaque entry point public, lister l'arbre d'appel
> exhaustif, tous les cas couverts, les conditions de fail (`internal_err`
> vs `unsupported`), et les invariants attendus.
> **Formalisme.** Indentation = profondeur d'appel. `→` = appel direct.
> `?` = conditionnel. `*` = boucle. `‖` = parallèle/disjoint.
> `[I]` = invariant à respecter. `[F]` = condition d'échec.

### 11.1 Sema — `analyze_with_opts(ast, opts)`

```
analyze_with_opts(ast, opts)
└─ build_hir_with_opts(ast, opts)
   └─ pipeline_orchestration::build(ast, ctx)
      │
      ├─ Phase 0 — synthèse stdlib
      │  ├─ synthesis::prelude(ctx)
      │  │  └─ * for free_fn in stdlib_meta.prelude.free_functions
      │  │     └─ stdlib_class::synthesize(ctx, name, span)
      │  │        ├─ ? if class‑shaped → register_synthetic_class(...)
      │  │        ├─ ? if free‑fn‑shaped → register_synthetic_free_function(...)
      │  │        └─ ? if native‑fn → register_native_fn(...)
      │  └─ synthesis::imports(ctx, ast)
      │     └─ * for use_decl in ast.declarations
      │        ├─ util::use_tree::collect_bindings(tree, &mut bindings)
      │        └─ * for (alias, original) in bindings
      │           └─ stdlib_class::synthesize(ctx, original, span)
      │
      ├─ Phase 1 — preregister
      │  ├─ passes::preregister_ids(ctx, ast)         [I1]
      │  │  └─ declaration_visitor::walk(ctx, ast, RegisterVisitor)
      │  │     └─ * for decl in ast.declarations
      │  │        ├─ ? Function → reg_fn(ids, errors, decl.name, FunctionId, span)
      │  │        ├─ ? Struct   → reg_type(ids, errors, decl.name, TypeId, span)
      │  │        │              + push_type(program, HirTypeDef::Struct{stub})
      │  │        ├─ ? Class    → reg_type + push_type(stub) + reg per‑member fn
      │  │        ├─ ? Interface → reg_type + push_type(stub)
      │  │        ├─ ? Enum     → reg_type + push_type
      │  │        ├─ ? TypeAlias → reg_type + push_type
      │  │        ├─ ? ImplBlock → reg per‑method fn (qualified key)
      │  │        ├─ ? Use      → register_import_binding for each leaf
      │  │        └─ ? Variable → ids.insert_global
      │  │
      │  ├─ passes::preregister_signatures(ctx, ast)  [I2]
      │  │  └─ declaration_visitor::walk(ctx, ast, SignatureVisitor)
      │  │     └─ * for fn in ast (top + methods + ctors + dtors)
      │  │        ├─ resolve_type(ctx, fn.return_type, span)
      │  │        ├─ resolve_throws(ctx, fn.throws, span)
      │  │        └─ naming.sigs.fn_return_types[fid] = (return_ty, throws)
      │  │
      │  └─ passes::lower_declarations(ctx, ast)      [I3]
      │     └─ declaration_visitor::walk(ctx, ast, LowerDeclarationsVisitor)
      │        └─ * for decl in ast.declarations
      │           ├─ ? Function → function::convert(ctx, fn, span)
      │           │              → program.set_function(fid, hir_fn)
      │           ├─ ? Struct   → type_def::struct_decl::lower(ctx, s)
      │           │              → program.set_type(tid, def)
      │           │              + naming.sigs.field_layouts[tid] = layout
      │           ├─ ? Class    → type_def::class_decl::lower(ctx, c)
      │           │              → ctor / dtor / methods via function::convert_*
      │           │              + naming.sigs.method_tables[tid] = methods
      │           │              + naming.sigs.class_type_ids.insert(tid)
      │           ├─ ? Interface → type_def::interface_decl::lower(ctx, i)
      │           ├─ ? Enum     → type_def::enum_decl::lower(ctx, e)
      │           ├─ ? TypeAlias → type_def::alias::lower(ctx, a)
      │           ├─ ? ImplBlock → type_def::class_decl::lower_impl_methods(...)
      │           ├─ ? Use / Variable → no‑op (déjà traité phase 1)
      │           └─ ? Synthetic → filtered by walk_declarations
      │
      ├─ ── BARRIÈRE : ctx.naming.ids.freeze() ──     [I4]
      ├─ ── BARRIÈRE : ctx.program.next_node_id = ctx.next_hir_node_id() ── [I5]
      │
      ├─ Phase 2 — checks structurels avant transforms
      │  └─ checks::unsupported_features::run(program, errors)
      │     └─ HirVisit walks program
      │        ├─ ? HirExprKind::Lambda          → E0700 + span
      │        ├─ ? HirExprKind::AsyncBlock      → E0701 + span
      │        ├─ ? HirCallTarget::Import        → E0702 + span
      │        ├─ ? HirStmtKind::TryResources    → E0703 + span
      │        ├─ ? HirStmtKind::Unset           → E0704 + span
      │        └─ ? HirStmtKind::NestedItem(Type)→ E0705 + span
      │
      ├─ Phase 3 — transforms pre‑check
      │  └─ transforms::pipeline::run_pre_check(program, cfg)
      │     ├─ ? cfg.const_fold       → const_fold::fold_program(program)
      │     ├─ ? cfg.peephole         → peephole::run(program)
      │     │                            (inclut rewrite srem_abs → Builtin(Abs))
      │     ├─ ? cfg.array_idioms     → array_idioms::run(program)  [NOUVEAU]
      │     │                            (rewrite for-of memset → ArrayFill,
      │     │                                          memcpy → ArrayCopy)
      │     └─ ? cfg.escape_promote   → escape::promote_stack_allocations(program)
      │        ├─ EscapeCollector → set of escaped HirNodeId
      │        └─ StackPromoter (HirVisitMut) → HeapAlloc → StackAlloc
      │
      ├─ Phase 4 — checks bloquants
      │  ├─ checks::ownership::check(program, errors)
      │  │  ├─ mutate::check(program, errors)             → E0281
      │  │  └─ flow::check(program, errors)
      │  │     └─ * for fn in program.functions
      │  │        └─ flow::check_function(fn, errors)
      │  │           └─ fixpoint(max 8 iters) over BindingKey states
      │  │              → E0501 / E0504 / E0505 / E0506 / E0508 / E0509
      │  ├─ checks::exception_check::check                → E0005
      │  ├─ checks::flow::check
      │  │  ├─ break_continue::check                      → E0008 / E0013
      │  │  ├─ bool_condition::check                      → E0001
      │  │  ├─ bare_return::check                         → E0009
      │  │  └─ reachable_return::check                    → E0001
      │  ├─ checks::return_type::check                    → E0001
      │  ├─ checks::range_check::check                    → E0517
      │  └─ checks::double_await::check                   → E0510
      │
      ├─ Phase 5 — transforms post‑check
      │  └─ transforms::pipeline::run_post_check(program, cfg)
      │     ├─ ? cfg.inline_trivial   → inline_trivial::run(program)
      │     ├─ ? cfg.strength_reduce  → strength_reduce::run(program)
      │     ├─ ? cfg.dce              → dce::run(program)
      │     └─ ? cfg.slot_class       → slot_class::run(program)
      │        ├─ slot_class::params::run
      │        └─ slot_class::locals::run
      │
      ├─ Phase 6 — analyses descriptives
      │  ├─ analysis::may_throw::compute(program)
      │  │  └─ fixpoint over fn‑graph → HirFunction.may_throw + program.may_throw
      │  ├─ analysis::tail_call::compute(program)
      │  │  └─ HirVisit tail‑position → program.tail_call_sites
      │  ├─ analysis::purity::run(program)             → program.purity
      │  ├─ analysis::termination::run(program)         → program.termination
      │  ├─ analysis::arena_usage::compute(program)     → HirFunction.uses_arena       [NOUVEAU]
      │  ├─ analysis::ctor_init::run(program)           → HirFunction.ctor_inits_all   [NOUVEAU]
      │  ├─ analysis::loop_shape::run(program)          → HirForOfStmt.has_outer_continue, etc. [NOUVEAU]
      │  └─ analysis::main_signature::run(program)      → HirFunction.effective_return_type [NOUVEAU]
      │
      ├─ Phase 7 — bounds
      │  ├─ bounds::infer::infer_program(program)
      │  └─ bounds::propagate::propagate_program(program)
      │
      └─ Phase 8 — sortie
         ├─ #[cfg(debug_assertions)] program.assert_well_formed()
         ├─ #[cfg(debug_assertions)] program.validate_references()
         ├─ ? errors.is_empty() → Ok(program)
         └─ ? else              → Err(sort_errors(errors))
```

**Invariants.**

- **[I1]** Après preregister_ids : pour toute déclaration top‑level, son
  `name → id` est dans `naming.ids` ; `program.functions` /
  `program.types` ont des stubs aux indices correspondants.
- **[I2]** Après preregister_signatures : tout `FunctionId` enregistré a
  une entrée dans `naming.sigs.fn_return_types`.
- **[I3]** Après lower_declarations : tout stub a été remplacé par un
  `HirFunction` ou `HirTypeDef` complet ; `current_locals` est drainé ;
  `program.next_node_id` reflète tous les ids alloués.
- **[I4]** Après freeze : aucun `IdTable::insert_*` ne peut plus
  réussir. Les passes 2‑8 ne touchent plus aux noms.
- **[I5]** `program.next_node_id` ≥ tous les `HirNodeId.0` existants ;
  les passes ultérieures (inline_trivial, peephole, array_idioms) qui
  clonent des subtrees demandent des ids via `program.alloc_node_id()`.

**Conditions d'échec.**

- **[F1]** Une variante de `DeclarationKind` ou de `HirExprKind` /
  `HirStmtKind` ajoutée sans MAJ d'un visiteur : compile error.
- **[F2]** Une `IdTable` mutée après freeze : panic (assert).
- **[F3]** `assert_well_formed` ou `validate_references` qui échoue :
  panic en debug.
- **[F4]** Un check sema qui émet une erreur : push dans `errors`,
  jamais d'abort.

### 11.2 Codegen — `compile_hir_to_module(hir, ctx, name)`

```
compile_hir_to_module(hir, ctx, name)
└─ compile_hir_to_module_with_meta(hir, ctx, name, meta)
   └─ ProgramCg::new(ctx, name, meta, hir)
      ├─ Target::initialize_native(InitializationConfig::default())  [F1]
      ├─ ctx.create_module(name)
      ├─ module.set_triple(default_triple)
      ├─ ctx.create_builder()
      ├─ HirTypeMapper::new(ctx).set_stdlib_handle_classes(...)
      └─ → ProgramCg { mcg: ModuleCg{...}, hir, indices: empty, meta, state: empty }
   │
   ▼
   pipeline::compile(cg, hir)
   │
   ├─ Pass 1 — pipeline::decl_types::run(cg, hir)
   │  └─ * for (name, def) in hir.types (topo order)
   │     ├─ ? Struct → ctx.opaque_struct_type("T.{name}").set_body(fields)
   │     ├─ ? Class  → idem + RTTI tag i32 trailing slot
   │     ├─ ? Enum   → discriminant‑backed struct
   │     ├─ ? TypeAlias → no LLVM declaration
   │     └─ ? Interface → no LLVM declaration (vtable later)
   │
   ├─ Pass 2 — pipeline::declare_fns::run(cg, hir)
   │  └─ * for f in hir.functions
   │     └─ functions::declare(cg, f)                        [F2]
   │        ├─ effective_ret = f.effective_return_type     // ← lit le champ HIR
   │        ├─ fn_ty = type_mapper.function_type(...)
   │        ├─ llvm_fn = module.add_function(f.name, fn_ty)
   │        ├─ inline_hint::apply_if_trivial(...)
   │        ├─ fn_attrs::apply(...)
   │        ├─ param_attrs::apply(...)        // legacy
   │        ├─ nullness::apply(...)
   │        ├─ aliasing::apply(...)
   │        ├─ apply_nounwind_if_pure         // f.may_throw
   │        ├─ apply_purity_attrs              // hir.purity[f.id]
   │        └─ mcg.declare_function(llvm_fn)  // assert !frozen
   │
   ├─ ── BARRIÈRE : indices = TypeIndices::compute(hir) ──
   ├─ ── BARRIÈRE : mcg.freeze_functions() ──               [I‑frozen]
   │
   └─ Pass 3 — pipeline::emit_bodies::run(cg, hir)
      └─ * for (i, f) in hir.functions
         ├─ ? f.is_native → continue
         └─ functions::emit_body(cg, i, f)                   [F3]
            │
            ├─ entry_bb = ctx.append_basic_block(llvm_fn, LL_ENTRY_BB)
            ├─ builder.position_at_end(entry_bb)
            │
            ├─ EmitFnCtx::new(cg)                            // RAII reset
            │  ├─ cg.state.scopes.assert_clean()
            │  ├─ cg.state.bindings.reset()
            │  ├─ cg.state.caches.reset()
            │  └─ cg.state.scopes.reset()
            │
            ├─ cg.state.bindings.entry_block = Some(entry_bb)
            ├─ cg.state.bindings.current_this  = f.kind.self_param().map(|p| p.0)  // ← FIX §4.3
            ├─ cg.state.bindings.current_class = f.kind.class().map(|t| t.0)
            ├─ cg.state.bindings.current_fp_mode = f.fp_mode
            ├─ for l in f.locals  → bindings.local_slot_classes.insert(l.id.0, l.slot_class)
            ├─ // function_uses_arena disparaît : on lit f.uses_arena à la volée
            │
            ├─ functions::bind_params(cg, llvm_fn, f)
            │  └─ * for p in f.params
            │     ├─ ? p.slot_class == Direct  → ParamSlot::Direct(value)
            │     └─ ? p.slot_class == Alloca  → alloca + store + ParamSlot::Alloca(ptr)
            │
            ├─ cg.state.scopes.defer_stack.push(Vec::new())
            │
            ├─ stmt::dispatcher::lower_block_or_tail(cg, f)
            │  ├─ ? if has_implicit_tail (block.result.is_some && return_ty != Unit)
            │  │   ├─ * for s in body.stmts
            │  │   │  └─ stmt::dispatcher::lower(cg, s)      // arrête si terminated
            │  │   └─ value = expr::dispatcher::lower(cg, tail)
            │  │      → cg.emit_function_exit(ExitReason::TailExpr { value })
            │  └─ ? else
            │     └─ stmt::dispatcher::lower_block(cg, &f.body)
            │
            ├─ ? !cg.current_block_is_terminated()
            │  └─ functions::return_policy::emit_default_return(cg, f, &eff_ret)
            │     ├─ ? eff_ret == Unit          → emit_function_exit(Return { value: None })
            │     ├─ ? main_promoted (eff_ret == I32 && f.return_type == Unit)
            │     │                                → emit_function_exit(Return { value: Some(0) })
            │     └─ ? else                      → builder.build_unreachable()
            │
            ├─ cg.state.scopes.defer_stack.pop()
            │
            ├─ ? body_result.is_ok()
            │  └─ cg.assert_per_function_state_clean()
            │
            └─ EmitFnCtx::drop  → bindings.reset + caches.reset + scopes.reset
```

#### 11.2.1 `stmt::dispatcher::lower(cg, stmt)` — arbre exhaustif

```
lower(cg, stmt) match stmt.kind
├─ Return(opt)               → return_stmt::lower_return(cg, opt)
│                                ├─ flush_pending_defers
│                                ├─ emit_pending_cleanups
│                                ├─ ? f.uses_arena → emit_arena_reset_if_used
│                                └─ build_return(opt)
│
├─ Expression(e)             → expr::dispatcher::lower(cg, e)  // valeur ignorée
│
├─ VariableDecl(v)           → var_decl::lower_variable_decl(cg, ...)
│                                ├─ ? v.local.slot_class == Direct → bindings.locals[v.id] = LocalSlot::Direct(value)
│                                └─ ? v.local.slot_class == Alloca → entry alloca + store + LocalSlot::Alloca(ptr)
│
├─ If(i)                     → if_stmt::lower_if(cg, cond, then, else, else_if)
│                                ├─ build_conditional_branch(cond, then_bb, else_bb)
│                                ├─ position_at_end(then_bb) → lower_block(then)
│                                ├─ ? else → position_at_end(else_bb) → lower_block(else)
│                                ├─ ? else_if → recurse
│                                └─ position_at_end(merge_bb)
│
├─ While(w)                  → loops::while_stmt(cg, w)
│                                └─ HirLoopBuilder::new(cg, While).with_condition(w.cond)
│                                                                .with_vectorize_hint(w.hint)
│                                                                .build(w.body)
├─ DoWhile(dw)               → loops::do_while(cg, dw)
│                                └─ HirLoopBuilder::new(cg, DoWhile)...build(...)
├─ ForLoop(fl)               → loops::for_loop(cg, fl)
│                                └─ HirLoopBuilder::new(cg, For).with_init/cond/update.build(...)
│
├─ ForOf(fos) ‖ ForIn(fis)   → fold via lower_for_iter(cg, pattern, iterable, body, hint)
│                                ├─ ? iterable.ty is Range(elem) → loops::range::lower(cg, ...)
│                                │     ├─ ? has_outer_continue (HIR field) → variant `with update_bb`
│                                │     └─ ? else                            → variant `increment in body tail`
│                                └─ ? else → internal_err(msg::FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA)
│                                            // sema's range_check aurait dû filtrer
│
├─ Switch(sw)                → switch_stmt::lower_switch(cg, value, cases, default)
│
├─ Break                     → break_continue::lower_break(cg)
│                                └─ emit_cleanups_above_depth(loop_ctx.cleanup_depth)
│                                   + build_unconditional_branch(loop_ctx.break_block)
│
├─ Continue                  → break_continue::lower_continue(cg)
│                                └─ emit_cleanups_above_depth + br loop_ctx.continue_block
│
├─ Block(b)                  → lower_block(cg, b)            // recurse
│
├─ Throw(e)                  → exceptions::throw_stmt(cg, e)
│                                ├─ store value/class into try‑scope OR runtime
│                                ├─ flush defers + cleanups + arena_reset
│                                └─ branch dispatch_bb OR runtime abort
│
├─ Free(e)                   → free_stmt::free_stmt(cg, e)
│                                └─ RuntimeCall::new(_, FREE, Void).arg_ptr(p).build(label)
│
├─ TryCatch(tc)              → exceptions::try_catch_stmt(cg, try, catches)
│
├─ Synchronized(s)           → runtime::synchronized::lower(cg, s.lock, s.body)
│                                ├─ mutex_lock RuntimeCall
│                                ├─ push Cleanup::MutexUnlock(lock)
│                                ├─ lower_block(body)
│                                ├─ ? !terminated → emit_cleanup(MutexUnlock)
│                                └─ pop cleanup
│
├─ Defer(inner)              → state.scopes.defer_stack.last_mut().push(inner.clone())
│                                // pas d'IR émise ici
│
├─ SuperCall(sc)             → super_call::lower(cg, sc)
│
├─ NestedItem(NestedItemRef::Function(_)) → ()  // déjà lifted
│
├─ TryResources(_) ‖ Unset(_) ‖ NestedItem(Type)
│                            → internal_err(msg::*_LEAKED_PAST_SEMA)  // §4.6
│
└─ Error                     → internal_err(msg::HIR_STMT_ERROR_REACHED_CODEGEN)
```

#### 11.2.2 `expr::dispatcher::lower(cg, expr)` — arbre exhaustif

```
lower(cg, expr) match expr.kind
├─ Literals
│  ├─ IntLiteral(v)          → leaves::literals::lower_int(cg, v, &expr.ty)
│  ├─ FloatLiteral(v)        → leaves::literals::lower_float(cg, v, &expr.ty)
│  ├─ BoolLiteral(b)         → ctx.bool_type().const_int(b as u64, false)
│  ├─ CharLiteral(c)         → ctx.i32_type().const_int(c as u64, false)
│  ├─ StringLiteral(id)      → leaves::string_literal::lower(cg, id.0)
│  └─ NullLiteral            → cg.opaque_ptr_type().const_null()
│
├─ Bindings
│  ├─ Local(id)              → leaves::locals::load_local(cg, id.0, &expr.ty)
│  │                            ├─ ? cache hit → return cached
│  │                            ├─ ? slot Direct → return value
│  │                            └─ ? slot Alloca → build_load + cache.record
│  ├─ Param(id)              → leaves::locals::load_param(cg, id.0, &expr.ty)
│  └─ Global(id)             → internal_err(msg::TOP_LEVEL_GLOBAL_LEAKED_PAST_SEMA)
│                                // sema doit avoir filtré (§6.1) — ou implémenter
│
├─ Arith
│  ├─ ArithBinary(b)         → ops::arith::lower(cg, b.op, &b.lhs, &b.rhs, &expr.ty)
│  ├─ CmpBinary(b)           → ops::cmp::lower(cg, b.op, &b.lhs, &b.rhs)
│  ├─ BitBinary(b)           → ops::bit::lower(cg, b.op, &b.lhs, &b.rhs)
│  ├─ Unary(u)               → ops::unary::lower(cg, u.op, &u.operand, &expr.ty)
│  └─ LogicBinary(b)         → expr::logic::short_circuit(cg, b.op, &b.lhs, &b.rhs)
│
├─ Calls
│  ├─ Call(c) match c.target
│  │  ├─ Function(id)        → calls::lower_user_call(cg, fn_value, &c.args, &expr.ty, Some(id), expr.id)
│  │  ├─ Method{class,m}     → calls::lower_user_call(cg, method, args, ty, Some(method_fid), expr.id)
│  │  ├─ Builtin(id)         → builtins::lower(cg, id, &c.args)
│  │  ├─ Constructor(ty)     → alloc::heap_alloc(cg, ty, &c.args)  // escape‑promoted déjà rewrite
│  │  ├─ Lambda(_)           → internal_err(msg::LAMBDA_CALL_LEAKED_PAST_SEMA)  // sema E0700
│  │  └─ Import(_)           → internal_err(msg::IMPORT_CALL_LEAKED_PAST_SEMA) // sema E0702
│  │
│  └─ Spawn(inner)           → concurrency::spawn_expr(cg, inner)
│
├─ Assignment / addr
│  ├─ Assign(a)              → assignment::assign(cg, &a.target, &a.value, &expr.ty)
│  ├─ Compound(c)            → assignment::compound(cg, c.op, &c.target, &c.value, &expr.ty)
│  ├─ IncDec(d)              → assignment::inc_dec(cg, &d.target, d.op, &expr.ty)
│  ├─ AddrOf(inner)          → assignment::addr_of(cg, inner)
│  └─ Deref(inner)           → assignment::deref(cg, inner, &expr.ty)
│
├─ Control
│  ├─ Ternary(c)             → control::ternary::lower(cg, ...)
│  ├─ If(c)                  → control::if_expr::lower(cg, ...)
│  ├─ Block(b)               → control::block_expr::lower(cg, b)
│  ├─ NullCoalesce(nc)       → control::null_coalesce::lower(cg, &nc.lhs, &nc.rhs, &expr.ty)
│  └─ Match(m)               → match_expr::lower(cg, &m.scrutinee, &m.arms, &expr.ty)
│
├─ Casts
│  └─ Cast(c)                → casts::lower(cg, &c.expr, &c.to, c.kind)
│
├─ Aggregates
│  ├─ TupleInit(elems)       → aggregates::tuple_init(cg, elems, &expr.ty)
│  ├─ ArrayInit(elems)       → aggregates::array::init(cg, elems, &expr.ty)
│  ├─ ArrayRepeat{value,count}→ aggregates::array::repeat(cg, value, count)
│  ├─ This                   → aggregates::this_expr(cg, &expr.ty)
│  └─ ScopedPath{ns,name}    → aggregates::scoped_path(cg, ns, name)
│
├─ Memory
│  ├─ Field(f)               → mem::field::lower(cg, &f.receiver, f.index, f.origin, &expr.ty)
│  ├─ SafeField(f)           → mem::safe_field::lower(cg, ...)  // null‑guard diamond
│  ├─ Index(i)               → mem::index::lower(cg, &i.receiver, &i.idx, &expr.ty)
│  ├─ StructInit(s)          → mem::struct_init(cg, s.ty, &s.fields)
│  ├─ HeapAlloc(a)           → alloc::heap_alloc(cg, a.ty, &a.args)
│  ├─ StackAlloc(a)          → alloc::stack_alloc(cg, a.ty, &a.args)
│  ├─ ArenaAlloc(a)          → alloc::arena_alloc(cg, a.ty, &a.args)
│  ├─ SharedAlloc(a)         → alloc::shared_alloc(cg, a.ty, &a.args)
│  └─ MallocArray(m)         → mem::malloc_array(cg, &m.elem, &m.count)
│
├─ Refcount
│  ├─ RefcountInc(inner)     → alloc::refcount::inc(cg, inner)
│  └─ RefcountDec(inner)     → alloc::refcount::dec(cg, inner)
│
├─ Range / String
│  ├─ RangeBinary(r)         → range_value::range_binary(cg, &r.lo, &r.hi, r.inclusive, elem)
│  └─ StringConcat{parts}    → strings::string_concat(cg, parts)
│
├─ Async
│  ├─ AsyncBlock(b)          → internal_err(msg::ASYNC_BLOCK_LEAKED_PAST_SEMA)  // sema E0701
│  └─ Await(a)               → concurrency::await_expr(cg, &a.future, a.timeout, &expr.ty)
│
├─ RTTI
│  └─ TypeCheck(t)           → rtti::type_check(cg, &t.expr, t.against, t.negated)
│
├─ Lambda(_)                 → internal_err(msg::LAMBDA_LEAKED_PAST_SEMA)  // sema E0700
│
└─ Error                     → internal_err(msg::HIR_EXPR_ERROR_REACHED_CODEGEN)
```

**Invariants codegen.**

- **[I‑frozen]** À l'entrée de pass 3, `mcg.functions` est figé. Toute
  tentative d'ajouter une `FunctionId`-indexée panique. Les runtime
  externes (`axle_arena_allocate`, …) et les thunks spawn sont déclarés
  par symbole, pas par index, donc passent.
- **[I‑exhaustive]** `dispatch_expr` et `dispatch_stmt` sont
  exhaustifs sans `_ =>`. L'ajout d'une variante HIR casse la compile.
- **[I‑labels]** Tous les noms BB / valeurs LLVM viennent de `labels.rs`.
  `format!()` inline = régression.
- **[I‑abi]** Tous les symboles runtime FFI viennent de
  `axle_common::abi::symbol::*`. Pas de `"axle_arena_alloc"` littéral
  hors de `axle_common`.

**Conditions d'échec.**

- **[F1]** `Target::initialize_native` échoue → `internal_err(LLVM_NATIVE_TARGET_INIT)`.
- **[F2]** `decl_types` ou `declare_fns` échoue → l'erreur est
  accumulée, pass 3 n'est pas exécuté (les bodies seraient générés
  contre des décls partielles).
- **[F3]** `emit_body` échoue → l'erreur est accumulée, on continue
  avec les fns suivantes pour montrer plus d'erreurs.
- **[F4]** Variante HIR `Lambda`, `AsyncBlock`, `Import`, `Global`,
  `TryResources`, `Unset`, `NestedItem(Type)` rencontrée :
  `internal_err` (parce que sema *aurait dû* la filtrer en phase 2 via
  `checks::unsupported_features::run`).
- **[F5]** Tout `assert_per_function_state_clean` qui détecte un leak
  → debug_assert, surface le bug à l'instant T.


---

## 12. Helpers/classes à introduire

Cette section liste **les helpers et structs à créer** avec leur nom
sémantique, leur rôle, et leur emplacement cible. Tous sont motivés
par la suppression d'un doublon repéré en §7.3 ou par une refonte
architecturale en §9.

### 12.1 Côté codegen

| Nom                                          | Emplacement                          | Rôle                                                                                  | Remplace                  |
| -------------------------------------------- | ------------------------------------ | ------------------------------------------------------------------------------------- | ------------------------- |
| `pub struct ProgramCg<'ctx, 'hir>`           | `hir_codegen/ctx/program_cg.rs`      | Renommé de `ProgramCodegen` (plus court, parallèle avec `ModuleCg`)                  | `ProgramCodegen`          |
| `pub struct BindingState<'ctx>`              | `hir_codegen/ctx/emit_state/bindings.rs` | locals + params + current_this/class/fp_mode + slot_classes + entry_block         | partie de `EmitState`     |
| `pub struct ScopeStacks<'ctx>`               | `hir_codegen/ctx/emit_state/scope_stacks.rs` | loop_stack + defer_stack + try_catch_stack + cleanup_stack                       | partie de `EmitState`     |
| `pub struct BlockCaches<'ctx>`               | `hir_codegen/ctx/emit_state/block_caches.rs` | local_load_cache + heap_ptr_cache + gep_*_cache + arith_cache + load_cache_block | partie de `EmitState`     |
| `pub struct ClassParts<'a>`                  | `hir_codegen/ctx/resolve.rs`         | view typée sur HirTypeDef::Class { name, fields, methods, base, implements }         | match répété (D‑01)       |
| `cg.class_def(TypeId) -> Option<&ClassParts>` | `hir_codegen/ctx/resolve.rs`         | accesseur typé                                                                         | D‑01                      |
| `cg.struct_def(TypeId) -> Option<&StructParts>` | idem                              | idem pour les Struct                                                                  | D‑01                      |
| `cg.append_bb(label) -> BasicBlock`          | `hir_codegen/ctx/llvm_helpers.rs`    | append_basic_block(current_function, label) en un seul appel                          | D‑02                      |
| `cg.branch_if_live(target) -> Result<bool>`  | `hir_codegen/ctx/llvm_helpers.rs`    | si !is_terminated → unconditional branch + return true                                | D‑03                      |
| `cg.zero_of_hir(&HirType) -> Result<BasicValueEnum>` | `hir_codegen/ctx/llvm_helpers.rs` | shortcut zero_of(map(ty))                                                             | D‑04                      |
| `cg.call_user_fn(fn_value, args, label)`     | `hir_codegen/expr/calls.rs`          | lower_args + build_call (sans le post‑call check)                                     | D‑07                      |
| `cg.call_user_fn_with_unwind_check(...)`      | `hir_codegen/expr/calls.rs`          | idem + emit_post_call_unwind_check si callee_may_throw                                | D‑07 + factor             |
| `pub struct HirAllocBuilder<'cg, ...>`       | `hir_codegen/alloc/build.rs`         | déjà partiellement présent, à clarifier (kind, ty, args, labels)                      | clarification             |
| `pub struct ExitChain<'cg, ...>`             | `hir_codegen/ctx/cleanup_chain.rs`   | regroupe defers + cleanups + arena_reset autour d'un terminator                        | flush manuels             |
| `cg.lower_for_iter(pattern, iterable, body, hint)` | `hir_codegen/loops/range/mod.rs` | factorise `ForOf` + `ForIn` (§4.4)                                                    | doublon ForOf/ForIn       |

### 12.2 Côté sema

| Nom                                          | Emplacement                          | Rôle                                                                                  | Remplace                  |
| -------------------------------------------- | ------------------------------------ | ------------------------------------------------------------------------------------- | ------------------------- |
| `pub struct FunctionCtx`                     | `hir_builder/ctx/function_ctx.rs`    | regroupe scope + current_locals + current_class + current_self_param + bounds_scope + null_scope + per‑fn id counters | partie de `LowerCtx`      |
| `FunctionCtx::fresh()`, `snapshot()`, `restore(snap)` | idem                       | API de save/restore garantie complète                                                  | bug §4.2                  |
| `KindTemplate::Destructor(TypeId)`           | `hir_builder/function/builder.rs`    | variant manquant, débloque `convert_destructor`                                       | bug §4.1                  |
| `pub fn lower_for_iter(ctx, pattern, iterable, body) -> HirStmt` | `hir_builder/stmt/loops/for_iter.rs` | factorise les paths ForOf+ForIn côté sema                                  | doublon                   |
| `pub fn require_compatible_numeric(ctx, lhs, rhs, span) -> Result<HirType>` | `hir_builder/expr/binary/util.rs` | numeric type compatibility check pour arith_binary, bit_binary, cmp_binary | D‑05                      |
| `pub trait BinaryLowerer`                    | `hir_builder/expr/binary/util.rs`    | abstraction commune des arith/bit/cmp/logic/range checks                              | D‑05                      |
| `pub fn ctx.with_typed_scope(kind, f)`       | `hir_builder/ctx/lower_ctx.rs`       | élargit `with_scope` avec un tag (Block, Loop, MatchArm, …)                            | D‑06                      |
| `pub mod analysis::arena_usage`              | `hir_builder/analysis/arena_usage.rs` | calcule HirFunction::uses_arena                                                       | §3.1                      |
| `pub mod analysis::ctor_init`                | `hir_builder/analysis/ctor_init.rs`  | calcule HirFunction::ctor_inits_all                                                    | §3.2                      |
| `pub mod analysis::loop_shape`               | `hir_builder/analysis/loop_shape.rs` | calcule HirForOfStmt::has_outer_continue (etc.)                                       | §3.3                      |
| `pub mod analysis::main_signature`           | `hir_builder/analysis/main_signature.rs` | calcule HirFunction::effective_return_type                                          | §5.1                      |
| `pub mod transforms::array_idioms`           | `hir_builder/transforms/array_idioms.rs` | rewrite ForOf{memset/memcpy} → ArrayFill/ArrayCopy                                  | §3.5                      |
| `pub mod checks::unsupported_features`       | `hir_builder/checks/unsupported_features.rs` | refuse Lambda/AsyncBlock/TryResources/Unset/NestedItem(Type)/Import avec span    | §4.6, §6.1                |

### 12.3 Côté axle_hir (commun)

| Nom                                          | Emplacement                          | Rôle                                                                                  | Remplace                  |
| -------------------------------------------- | ------------------------------------ | ------------------------------------------------------------------------------------- | ------------------------- |
| `HirFunction::uses_arena: bool`              | `axle_hir/src/program.rs`            | nouveau champ                                                                          | §3.1                      |
| `HirFunction::ctor_inits_all: bool`          | idem                                 | nouveau champ (utile uniquement quand kind == Constructor)                             | §3.2                      |
| `HirFunction::effective_return_type: HirType` | idem                                | nouveau champ                                                                          | §5.1                      |
| `HirForOfStmt::has_outer_continue: bool`     | `axle_hir/src/stmt.rs`               | nouveau champ                                                                          | §3.3                      |
| `HirStmtKind::ArrayFill { dst, range, value }` | idem                               | nouvelle variante (introduite par transforms::array_idioms)                            | §3.5                      |
| `HirStmtKind::ArrayCopy { dst, src, range }` | idem                                 | idem                                                                                   | §3.5                      |
| `BuiltinId::Abs`                             | `axle_hir/src/builtins.rs`           | nouveau builtin pour `@llvm.abs.iN` après peephole                                    | §3.4                      |
| `HirType::is_by_value_scalar(&self)`         | `axle_hir/src/ty.rs`                 | méthode de classification scalar/pointer‑like                                          | §5.2                      |
| `naming::fallback_local_label(u32)` / `fallback_param_label(u32)` / `synthetic_arg_name(usize)` | `axle_hir/src/naming.rs` | helpers pour les labels par défaut | §7.2 |

### 12.4 Côté axle_common

| Nom                                          | Emplacement                          | Rôle                                                                                  | Remplace                  |
| -------------------------------------------- | ------------------------------------ | ------------------------------------------------------------------------------------- | ------------------------- |
| `pub struct FrozenVec<T>`                    | `axle_common/src/frozen_vec.rs`      | Vec append‑only avec freeze() / assert_unfrozen(). Réutilisable par sema (`IdTable`) et codegen (`ModuleCg::functions`) | §4.8 |


---

## 13. Constantes & messages d'erreur à centraliser

### 13.1 Codegen — fichiers `error/msg/*.rs` à étendre

À ajouter à `error/msg/`, en plus de l'existant :

```rust
// error/msg/leaked_past_sema.rs

//! Variantes HIR qui ne devraient jamais atteindre codegen dans une
//! compilation sema-clean. Tout `internal_err` ici signale un sema
//! bug (le contrat checks::unsupported_features::run a été violé).

pub const LAMBDA_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::Lambda reached codegen — sema's \
     checks::unsupported_features::run should have rejected it (E0700)";

pub const ASYNC_BLOCK_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::AsyncBlock reached codegen (E0701)";

pub const IMPORT_CALL_LEAKED_PAST_SEMA: &str =
    "HIR: HirCallTarget::Import reached codegen (E0702)";

pub const TRY_RESOURCES_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::TryResources reached codegen (E0703)";

pub const UNSET_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::Unset reached codegen (E0704)";

pub const NESTED_TYPE_LEAKED_PAST_SEMA: &str =
    "HIR: HirStmtKind::NestedItem(Type) reached codegen (E0705)";

pub const TOP_LEVEL_GLOBAL_LEAKED_PAST_SEMA: &str =
    "HIR: HirExprKind::Global reached codegen — module-level globals \
     are not yet implemented and should be rejected by sema";

pub const FOR_OVER_NON_RANGE_LEAKED_PAST_SEMA: &str =
    "HIR: ForOf/ForIn over non-Range iterable reached codegen — \
     sema's checks::range_check::check should have emitted E0517";

pub const HIR_EXPR_ERROR_REACHED_CODEGEN: &str =
    "HIR: HirExprKind::Error reached codegen — \
     sema must abort before codegen on errored programs";

pub const HIR_STMT_ERROR_REACHED_CODEGEN: &str =
    "HIR: HirStmtKind::Error reached codegen";
```

### 13.2 Sema — fichiers `error/msg/*.rs` à étendre

```rust
// error/msg/duplicates.rs

//! Labels passés en 1er argument à `reg_fn` / `reg_type` /
//! `register_import_binding`. Centralisés ici pour éviter les
//! `format!()` ad-hoc dans `passes/lower_decls.rs` et
//! `type_def/*.rs`.

pub fn dup_label_for_function(name: &str) -> String {
    format!("top-level fn `{}`", name)
}
pub fn dup_label_for_struct(name: &str) -> String { format!("struct `{}`", name) }
pub fn dup_label_for_class(name: &str) -> String { format!("class `{}`", name) }
pub fn dup_label_for_method(class: &str, m: &str) -> String {
    format!("class method `{}::{}`", class, m)
}
pub fn dup_label_for_ctor(class: &str) -> String {
    format!("constructor `{}`", class)
}
pub fn dup_label_for_dtor(class: &str) -> String {
    format!("destructor `{}`", class)
}
pub fn dup_label_for_impl_method(class: &str, m: &str) -> String {
    format!("impl-block method `{}::{}`", class, m)
}
pub fn dup_label_for_interface(name: &str) -> String { format!("interface `{}`", name) }
pub fn dup_label_for_enum(name: &str) -> String { format!("enum `{}`", name) }
pub fn dup_label_for_alias(name: &str) -> String { format!("type alias `{}`", name) }

// error/msg/unsupported.rs (NOUVEAU)

//! Diagnostics pour les features parsées+lowerées mais pas encore
//! supportées. Émis par `checks::unsupported_features::run`.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        unsupported_lambda() = E0700,
        "lambdas (closures) are not yet implemented"
    );
    def_error!(
        unsupported_async_block() = E0701,
        "block-level `async {{ ... }}` expressions are not yet implemented"
    );
    def_error!(
        unsupported_import_call(name: &str) = E0702,
        "call to unresolved import `{name}` — only stdlib imports are currently supported"
    );
    def_error!(
        unsupported_try_resources() = E0703,
        "`try (resource) {{ ... }}` is not yet implemented"
    );
    def_error!(
        unsupported_unset_stmt() = E0704,
        "`unset` is not yet implemented"
    );
    def_error!(
        unsupported_nested_type() = E0705,
        "nested type declarations are not yet implemented"
    );
}

// error/msg/ternary.rs (NOUVEAU)

impl SemanticError {
    def_error!(
        ternary_cond_not_bool(found: &str) = E0001,
        "ternary condition must be `bool`, found `{found}`"
    );
}

// error/msg/range.rs (NOUVEAU — extrait de expr/binary/range.rs)

impl SemanticError {
    def_error!(
        range_lhs_not_int(found: &str) = E0001,
        "range lower bound must be an integer, found `{found}`"
    );
    def_error!(
        range_rhs_not_int(found: &str) = E0001,
        "range upper bound must be an integer, found `{found}`"
    );
    def_error!(
        range_bound_type_mismatch(lhs: &str, rhs: &str) = E0001,
        "range bounds must have the same type, found `{lhs}` and `{rhs}`"
    );
}
```

Et ajouter au moins un nouveau code d'erreur :

```rust
// error/code.rs
pub enum ErrorCode {
    // … existant …
    // ── Features parsed + lowered but rejected at codegen.
    E0700,  // Lambdas not yet implemented
    E0701,  // Async block expression not yet implemented
    E0702,  // Unresolved import call
    E0703,  // try-with-resources not yet implemented
    E0704,  // unset not yet implemented
    E0705,  // Nested type declaration not yet implemented
}
```

### 13.3 Constantes de naming HIR

Ajouter dans `axle_hir::naming` :

```rust
/// Génère un label de fallback pour un local sans nom déclaré
/// (induction var d'un `for of`, binding synthétique d'un `match`,
/// etc.). Garantit l'unicité par ID.
pub fn fallback_local_label(id: u32) -> String { format!("local#{}", id) }

pub fn fallback_param_label(id: u32) -> String { format!("param#{}", id) }

/// Génère un nom synthétique pour un argument de fonction stdlib
/// quand le binding source ne fournit pas de nom (ABI shape).
pub fn synthetic_arg_name(idx: usize) -> String { format!("arg{}", idx) }

/// Préfixe LLVM pour les structs user.
pub const LL_USER_STRUCT_PREFIX: &str = "T.";

pub fn ll_user_struct_name(name: &str) -> String { format!("{}{}", LL_USER_STRUCT_PREFIX, name) }
```

### 13.4 Récap : checks scriptés à ajouter dans `tools/`

Pour empêcher la régression :

1. **`tools/check_no_inline_ll_label.sh`** — grep dans `axle_codegen/src/hir_codegen/` pour `format!(".str."` / `format!("f."` / `format!("t."` / `cg.context.append_basic_block(_, "<literal>")` qui ne provient pas de `labels::`.

2. **`tools/check_no_format_in_diag.sh`** — étendu pour aussi grep dans `axle_sema/src/hir_builder/` les `SemanticError::*(format!(...), span)` (un `format!()` à la place du paramètre devrait être interdit ; la factory doit prendre les morceaux séparément).

3. **`tools/check_no_hir_visit_in_codegen.sh`** — grep dans `axle_codegen/src/hir_codegen/` pour `impl HirVisit` ou `walk_hir_*`. Doit être vide après les chantiers §3.1‑§3.5 ; toute nouvelle apparition est une régression.

4. **`tools/check_unsupported_in_codegen.sh`** — grep `unsupported(` dans `hir_codegen/`. Cible long terme : 0 résultats. Court terme : whitelist des résiduels en attente de sema check.

5. **`tools/check_no_internal_err_without_span_marker.sh`** — toute `internal_err` doit utiliser une constante `*_LEAKED_PAST_SEMA` ou `msg::*_INVARIANT_*` (si lien à un invariant), pas une string libre.


---

## 14. Plan de migration par lots ordonnés

> Chaque **lot** est un PR autonome qui doit compiler + faire passer
> les tests. L'ordre garantit que chaque lot s'appuie sur les invariants
> du précédent.

### Lot 1 — Bugs structurels (sans nouveau code)

> **Critère d'acceptation.** `cargo test` vert, mêmes tests + 4 nouveaux
> qui couvrent les bugs §4.1, §4.2, §4.3.

1. **§4.1** — Ajouter `KindTemplate::Destructor(TypeId)` dans
   `function/builder.rs`. MAJ `convert_destructor` pour appeler
   `.with_self(class, true).pin_class(class).with_kind(Destructor(class))`.
2. **§4.2** — Étendre `FunctionSnapshot` avec `bounds_scope` +
   `null_scope` ; MAJ `save_function_state` / `restore_function_state`.
3. **§4.3** — Dans `functions/emit_body.rs`, remplacer
   `f.params.first().map(|p| p.id.0)` par
   `f.kind.self_param().map(|p| p.0)`.
4. **§4.4** — Factoriser `ForOf` + `ForIn` dans le dispatcher stmt
   codegen.

**Tests à ajouter.** Un test sema vérifiant qu'un destructeur
référencant `this.field` ne lève pas E0002. Un test sema vérifiant
qu'une fn imbriquée dans un `if (x != null) {}` ne hérite pas du
narrowing parent. Un test codegen synthétisant un `HirFunctionKind::Method`
avec `self_param: ParamId(2)` et vérifiant que codegen utilise le bon
slot.

### Lot 2 — Centralisation des messages d'erreur

> **Critère d'acceptation.** `tools/check_no_format_in_diag.sh` (étendu)
> passe.

1. Créer `error/msg/duplicates.rs` (sema), migrer les `format!("class
   method `{}`", key)` etc. de `passes/lower_decls.rs` et
   `type_def/*.rs`.
2. Créer `error/msg/ternary.rs` (sema), migrer le `format!("Ternary
   condition must be boolean, got {:?}", cond.ty)` d'`expr/ctrl/mod.rs`.
3. Créer `error/msg/range.rs` (sema), migrer les 3 `format!()` de
   `expr/binary/range.rs`.
4. Créer `error/msg/leaked_past_sema.rs` (codegen), migrer toutes les
   constantes `*_LEAKED_PAST_SEMA` introduites en lot 4.
5. Étendre `naming.rs` (axle_hir) avec `fallback_local_label`,
   `fallback_param_label`, `synthetic_arg_name`,
   `ll_user_struct_name`.

### Lot 3 — Démantèlement des compat re‑exports

> **Critère d'acceptation.** `axle_codegen/src/hir_codegen/mod.rs`
> ≤ 50 lignes ; `cargo check` vert.

1. Phase J.1 (expr aliases) : sed `super::numeric` →
   `super::expr::numeric` etc., un par un.
2. Phase J.2 (alloc aliases) : sed `super::allocation` →
   `super::alloc::heap`, etc.
3. Phase J.3 (runtime aliases).
4. Phase J.5 (stmt alias).
5. Suppression complète des blocs `pub(crate) use` dans `mod.rs`.

### Lot 4 — Nouvelles analyses sema (non encore branchées)

> **Critère d'acceptation.** Les analyses calculent les bons résultats
> mais codegen ne les consomme pas encore.

1. **§3.1** — Ajouter champ `HirFunction::uses_arena: bool` (axle_hir).
   Créer `analysis/arena_usage.rs` (sema). Wire dans
   `pipeline_orchestration` après `may_throw`.
2. **§3.2** — Ajouter champ `HirFunction::ctor_inits_all: bool`. Créer
   `analysis/ctor_init.rs`.
3. **§3.3** — Ajouter champ `HirForOfStmt::has_outer_continue: bool`
   (et symétriques). Créer `analysis/loop_shape.rs`.
4. **§5.1** — Ajouter champ `HirFunction::effective_return_type:
   HirType`. Créer `analysis/main_signature.rs`.

Tests : asserts d'invariants dans le pipeline orchestration
(`debug_assert!(f.uses_arena == legacy_function_body_uses_arena(&f.body))`)
le temps de la transition. Suppression à lot 6.

### Lot 5 — Migration codegen vers les champs HIR pré‑calculés

> **Critère d'acceptation.** Codegen lit les champs au lieu de
> recalculer. Le fichier `arena_reset.rs` perd `function_body_uses_arena`,
> `alloc/heap.rs` perd `ctor_initializes_all_fields`, `loops/range.rs`
> perd `body_contains_outer_continue`, `return_policy.rs` perd
> `effective_return_type` (lit le champ).

1. **§3.1** — `arena_reset.rs` consulte `f.uses_arena` directement.
   Le champ `EmitState::function_uses_arena` disparaît. La fn
   `function_body_uses_arena` disparaît.
2. **§3.2** — `alloc/heap.rs` consulte `cg.indices.constructors[ty]
   .ctor_inits_all` (à exposer via un helper). La fn
   `ctor_initializes_all_fields` disparaît.
3. **§3.3** — `loops/range.rs` consulte le HIR, les fns
   `body_contains_outer_continue` et `stmt_has_outer_continue`
   disparaissent.
4. **§5.1** — `return_policy::effective_return_type` devient :
   `f.effective_return_type.clone()`.

### Lot 6 — Peephole srem_abs migré en sema

> **Critère d'acceptation.** Les tests qui validaient l'émission de
> `@llvm.abs.iN` passent toujours, par un chemin différent.

1. Ajouter `BuiltinId::Abs` (axle_hir).
2. Étendre `transforms::peephole::run` (sema) pour matcher la paire
   `[var/assign mod, if-abs]` et la réécrire en
   `Expression(Assign { target, Call(Builtin(Abs), [Mod(...)]) })`.
3. Routes `BuiltinId::Abs` vers `@llvm.abs.iN` dans
   `builtins/mod.rs` (codegen).
4. **Suppression** de `ops/srem_abs_peephole.rs` (codegen).
5. `lower_block` (codegen) perd la boucle multi‑stmt peephole.

### Lot 7 — Array idioms migrés en sema

> **Critère d'acceptation.** Les tests `arena_using_function_emits_*`
> et idiom passent toujours.

1. Ajouter `HirStmtKind::ArrayFill` + `HirStmtKind::ArrayCopy` (axle_hir).
2. Créer `transforms::array_idioms::run` (sema).
3. Codegen lower simplement `ArrayFill` → `@llvm.memset.iN` et
   `ArrayCopy` → `@llvm.memcpy.iN` (deux fns courtes, ~30 L chacune).
4. **Suppression** de `loops/idiom.rs` (codegen). 497 L → 0.
5. `loops/range/mod.rs` perd l'appel à `try_lower_array_fill_or_copy`.

### Lot 8 — Sema rejette les variantes Unsupported avec span

> **Critère d'acceptation.** Compiler un programme avec `let f = (x) =>
> x + 1;` produit `error[E0700]: ... at file.axle:LINE:COL`. Les
> codegen `Err(unsupported(...))` correspondants disparaissent.

1. Ajouter codes `E0700‑E0705` dans `error/code.rs`.
2. Créer `error/msg/unsupported.rs`.
3. Créer `checks::unsupported_features::run` (sema), wired en phase 2
   du pipeline (avant les transforms).
4. Codegen : remplacer `Err(unsupported(...))` par
   `Err(internal_err(msg::*_LEAKED_PAST_SEMA))` aux 6 sites concernés.
5. **Suppression** de `expr/stubs.rs` (codegen) si vide.

### Lot 9 — Split de `EmitState`

> **Critère d'acceptation.** `EmitState` est composé de 3 sous‑structs
> bien nommées. `cg.state.locals` devient `cg.state.bindings.locals`,
> etc.

1. Créer `ctx/emit_state/{bindings,scope_stacks,block_caches}.rs`.
2. Migrer les champs un par un. Les lignes deviennent :
   `cg.state.bindings.locals` / `cg.state.scopes.loop_stack` /
   `cg.state.caches.local_load_cache`.
3. `EmitFnCtx::new` appelle `bindings.reset()` + `scopes.reset()` +
   `caches.reset()` (les trois `Default` sub‑structs).
4. `assert_per_function_state_clean()` consulte `scopes.assert_clean()`.

### Lot 10 — Split des fichiers > 350 L

> **Critère d'acceptation.** Aucun fichier > 350 L hors tests, ni dans
> `hir_builder` ni dans `hir_codegen`.

Pour chaque fichier listé en §8 :

1. Créer le sous‑dossier cible.
2. Copier le contenu morceau par morceau dans les fichiers cibles.
3. `mod.rs` du sous‑dossier ré‑exporte la même API publique.
4. Lancer `cargo check` puis `cargo test`.

### Lot 11 — Split de `LowerCtx` en `LowerCtx + FunctionCtx`

> **Critère d'acceptation.** `LowerCtx` ne contient plus que de l'état
> per‑programme. Les champs per‑fonction vivent dans `LowerCtx::fn_ctx:
> FunctionCtx`. `save_function_state` / `restore_function_state` font
> juste `mem::replace` sur `fn_ctx`.

C'est le plus invasif (touche tous les call sites de
`ctx.scope` / `ctx.current_locals` / `ctx.current_class`). À faire en
dernier, en une PR mécanique.

### Lot 12 — Renommage `ProgramCodegen → ProgramCg` + `mcg → cg.module`

> **Critère d'acceptation.** Symétrie avec `ProgramCg` / `ModuleCg` /
> `BindingState` / etc.

Mécanique. Une PR.

---

## 15. Invariants à conserver / tests à préserver

> **Règle d'or rappelée.** Aucune régression sur les tests existants
> ni sur les programmes Axle qui doivent réussir / échouer.

### 15.1 Tests à conserver intacts

- **Sema.** Tous les `#[cfg(test)] mod tests` dans `hir_builder/` —
  ~30 fichiers, ~120 tests. Cibles : ordres d'allocation d'IDs,
  collision de noms, gel de la table, transformations idempotentes,
  pretty‑printing.
- **Codegen.** Tous les `#[cfg(test)] mod tests` dans `hir_codegen/` —
  les plus discriminants : `arena_using_function_emits_axle_arena_reset_before_return`,
  `arena_free_function_does_not_emit_arena_reset`,
  `main_returning_42_produces_valid_ir`, `param_passthrough_compiles`,
  `void_function_returns_void`, `empty_main_compiles_and_verifies`,
  `i32_returning_function_emits_ret_zero`. Ces tests synthétisent
  directement du HIR (pas d'AST), ils valident le contrat HIR↔LLVM.
- **Codegen — assignment / mem / ops / stmt tests** (~60 tests
  agrégés). À conserver. Les chantiers ne doivent pas casser un
  pattern HIR → IR existant.
- **Codegen — match expression tests**. Idem.
- **`tests/samples/`** — programmes Axle entiers qui doivent
  compiler + s'exécuter avec un exit code attendu, ou qui doivent
  faire échouer la compilation avec un code d'erreur précis. Ces
  samples sont la régression de bout‑en‑bout. À conserver.

### 15.2 Tests négatifs (programmes qui doivent `result.is_failed()`)

D'après les docs (`04‑SEMA.md` §6) la table des codes E0001‑E0008,
E0009, E0013‑E0019, E0021, E0281‑E0282, E0290, E0293‑E0295,
E0501/E0504/E0505/E0506/E0508, E0509, E0510. Tout test qui
spécifiquement vérifie qu'un programme produit un code donné doit
continuer à produire ce code après les chantiers.

**Précautions par lot :**

| Lot                                 | Risque de régression                                                          | Mitigation                                                                |
| ----------------------------------- | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| 1 (bugs structurels)                | Destructeurs deviennent fonctionnels — code Axle qui s'appuyait sur leur "no-op" silencieux pourrait se mettre à panic | Aucun sample ne dépend du non‑fonctionnement des destructeurs. À vérifier par recherche `~`/`__dtor` dans `tests/samples/`. |
| 4‑5 (analyses pré‑calculées)        | Si le calcul sema diverge du calcul codegen retiré, des fonctions arena‑less émettent quand même `arena_reset` (ou inversement) | Pendant la transition, faire tourner les deux calculs en debug et `assert_eq!` |
| 6 (peephole srem_abs migré)         | La forme `let v = e % c; if v < 0 v = -v;` doit toujours produire `@llvm.abs.iN` | Tests existants vérifient l'IR. Conserver. Nouveau test : la même forme mais avec un `else` doit NE PAS être rewrite. |
| 7 (array idioms)                    | Les programmes qui émettaient `memset`/`memcpy` ne doivent pas perdre cette optimisation | Tests existants. Bonus : ajouter test pour `dst[i] = src[i]` cross‑array. |
| 8 (Unsupported → sema)              | Code Axle utilisant lambda/async block était auparavant accepté par sema mais rejeté à codegen ; désormais rejeté plus tôt | Recoder les tests qui validaient `result.is_err()` au niveau codegen pour valider `result.is_err()` au niveau sema avec le bon code E0700‑E0705 |

### 15.3 Invariants compilateurs **à formaliser** dans des asserts

Pour empêcher la régression, ajouter ces asserts en debug (via les
`assert_well_formed()` / `validate_references()` de `HirProgram`) :

1. **Tous les `HirFunctionKind::Method/Constructor/Destructor` ont
   `self_param.0 < params.len()`.**
2. **Tous les `HirFunction::is_native = true` ont `body.stmts.is_empty()`
   et `body.result.is_none()`.**
3. **Aucun `HirExprKind::Lambda` / `AsyncBlock` / `Global` / `Error`
   ne reste dans le HIR retourné** (à condition que sema ait passé
   `checks::unsupported_features::run`).
4. **`program.may_throw_for(fid)` est cohérent avec
   `program.functions[fid].may_throw`** — single source of truth.
5. **Tout `HirNodeId` < `program.next_node_id`.**
6. **Tout `LocalId` / `ParamId` référencé dans `HirExpr` est dans la
   `HirFunction::locals` / `HirFunction::params` correspondante.**
7. **Toute `TypeId` référencée existe dans `program.types` (déjà
   couvert par `validate_references`).**

### 15.4 CI à durcir

Ajouter aux gates :

```bash
tools/check_layers.sh                            # déjà existant
tools/check_no_debug_format_in_diag.sh           # déjà existant — étendu
tools/check_no_dummy_span.sh                     # déjà existant
tools/check_no_inline_ll_label.sh                # NOUVEAU
tools/check_no_hir_visit_in_codegen.sh           # NOUVEAU
tools/check_unsupported_in_codegen.sh            # NOUVEAU (whitelist)
tools/check_no_format_in_diag.sh                 # NOUVEAU
```

Et le CI valide `cargo test --workspace` + `cargo clippy --workspace --
‑D warnings`.

---

## Annexe A — Récap des règles à imposer

| Règle                                                                 | Stratégie de mise en œuvre                                          |
| --------------------------------------------------------------------- | ------------------------------------------------------------------- |
| **Codegen ne fait pas d'analyse HIR.**                                 | `tools/check_no_hir_visit_in_codegen.sh`                            |
| **Toute feature non implémentée = erreur sema avec span.**             | `tools/check_unsupported_in_codegen.sh` (whitelist transitoire)     |
| **Tous les labels LLVM viennent de `labels.rs`.**                      | `tools/check_no_inline_ll_label.sh`                                 |
| **Tous les symboles ABI viennent de `axle_common::abi`.**              | grep `tools/check_no_inline_abi_symbol.sh`                          |
| **Tout message d'erreur sema vient de `error/msg/*.rs`.**              | `tools/check_no_format_in_diag.sh` (étendu pour `format!()`)        |
| **`IdTable` figé après preregister.**                                  | `assert_unfrozen` runtime (déjà en place)                            |
| **`mcg.functions` figé après pass 2.**                                 | `assert!(!self.functions_frozen)` runtime (déjà en place)            |
| **Pas de `format!("{:?}", ty)` dans un diag.**                         | `tools/check_no_debug_format_in_diag.sh` étendu                     |
| **Pas de `Span::dummy()` en prod.**                                    | `tools/check_no_dummy_span.sh` (déjà en place)                       |
| **Tout `HirFunctionKind::Method/Constructor/Destructor` a son `self_param`.** | `assert_well_formed`                                          |
| **Tout fichier du compilo < 450 lignes hors tests.**                   | grep `tools/check_file_lengths.sh` (NOUVEAU)                         |

---

## Annexe B — Mapping rapide « avant → après » pour le reviewer

```
SEMA — hir_builder
───────────────────────────────────────────────────────────────
mod.rs (380 L)
  ├─ build_hir_with_opts ─────────────► pipeline_orchestration::build
  ├─ build_with_ctx ──────────────────► pipeline_orchestration::build
  ├─ synthesize_prelude ──────────────► synthesis::prelude
  ├─ synthesize_imports ──────────────► synthesis::imports
  ├─ sort_errors ─────────────────────► pipeline_orchestration::sort_errors
  └─ AnalyzeOptions ──────────────────► options::AnalyzeOptions

ctx/lower_ctx.rs (368 L)
  ├─ champs per‑prog ─────────────────► LowerCtx (réduit)
  └─ champs per‑fn ───────────────────► LowerCtx::fn_ctx: FunctionCtx (NOUVEAU)

function/builder.rs
  └─ KindTemplate::Destructor ────────► AJOUT (Lot 1)

function/mod.rs
  └─ convert_destructor ──────────────► .with_self + .pin_class + .with_kind (Lot 1)

ctx/snapshot.rs
  └─ FunctionSnapshot ────────────────► + bounds_scope + null_scope (Lot 1)

passes/mod.rs
  └─ collect_use_bindings ────────────► util/use_tree::collect_bindings

type_def.rs (438 L) ────────────────► type_def/{struct_decl,class_decl,interface_decl,enum_decl,alias}.rs
expr/ctrl/match_expr.rs (453 L) ────► expr/ctrl/match_expr/{mod,arms,patterns,exhaustiveness}.rs
checks/ownership/flow/walk.rs (424 L)► checks/ownership/flow/walk/{mod,expr,lvalue,stmt}.rs
transforms/slot_class.rs (385 L) ───► transforms/slot_class/{mod,locals,params,escape_taint}.rs
stmt/loops.rs (380 L) ──────────────► stmt/loops/{mod,for_loop,for_of,while_stmt,do_while}.rs

NOUVEAUX modules :
  analysis/{arena_usage, ctor_init, loop_shape, main_signature}.rs
  transforms/array_idioms.rs
  checks/unsupported_features.rs
  error/msg/{duplicates, ternary, range, unsupported}.rs


CODEGEN — hir_codegen
───────────────────────────────────────────────────────────────
mod.rs (127 L) ─────────────────────► mod.rs (≤ 50 L) ; tous les blocs « Phase J.x » disparaissent

ctx/emit_state.rs (397 L) ──────────► ctx/emit_state/{mod,bindings,scope_stacks,block_caches}.rs
ctx/program_codegen.rs (359 L) ─────► ctx/{program_cg.rs, module_cg.rs} ; renommé ProgramCg

functions/arena_reset.rs
  └─ function_body_uses_arena ───────► SUPPRIMÉ (lit f.uses_arena)
functions/return_policy.rs
  └─ effective_return_type ──────────► lit f.effective_return_type
functions/emit_body.rs
  └─ current_this = params.first() ──► current_this = f.kind.self_param().map(...)

alloc/heap.rs (360 L)
  └─ ctor_initializes_all_fields ───► SUPPRIMÉ (lit f.ctor_inits_all)
  └─ build_alloc / runtime_alloc ───► alloc/build.rs
  └─ invoke_ctor / stamp_type_id ───► alloc/ctor.rs

loops/range.rs (427 L) ─────────────► loops/range/{mod,pattern,compare,induction,idiom_hook}.rs
  └─ body_contains_outer_continue ──► SUPPRIMÉ (lit s.has_outer_continue)
loops/idiom.rs (497 L) ─────────────► SUPPRIMÉ (transforms::array_idioms côté sema)

ops/srem_abs_peephole.rs (402 L) ───► SUPPRIMÉ (transforms::peephole étendu côté sema)
ops/mod.rs (371 L) ─────────────────► ops/{mod,arith,cmp,bit,unary}.rs

expr/control.rs (372 L) ────────────► expr/control/{mod,ternary,if_expr,block_expr,null_coalesce}.rs
expr/match_expr.rs (356 L) ─────────► expr/match_expr/{mod,scrutinee,arms,dispatch}.rs
aggregates/array.rs (427 L) ────────► aggregates/array/{mod,init,repeat,gep,bounds_check}.rs
stmt/dispatcher.rs
  └─ ForOf + ForIn doublon ─────────► lower_for_iter helper

expr/calls.rs
  └─ Lambda / Import → unsupported ─► → internal_err(LEAKED_PAST_SEMA)
stmt/dispatcher.rs
  └─ TryResources/Unset/Nested(Type)→ → internal_err(LEAKED_PAST_SEMA)
expr/stubs.rs ──────────────────────► SUPPRIMÉ (vide après lot 8)

NOUVEAUX modules :
  pipeline/{mod, decl_types, declare_fns, emit_bodies}.rs
  ctx/emit_state/{bindings, scope_stacks, block_caches}.rs
  alloc/{build, ctor}.rs
  error/msg/leaked_past_sema.rs
```

---

## Annexe C — Points NON traités volontairement

Pour rester dans le mandat *« on consolide l'existant, pas de
feature »* :

- **Lambda lowering** (closures + capture). Reste `Unsupported` →
  remplacé par E0700 sema (rejet propre).
- **Async block** (au‑delà de spawn/await déjà fonctionnels). E0701.
- **TryResources** / **Unset** / **NestedItem(Type)**. E0703/E0704/E0705.
- **Top‑level globals** (`HirExprKind::Global`). Rejeté par sema, codegen
  voit toujours `internal_err`.
- **Range value type** (`Range<T>` retournable comme valeur). Reste
  `Unsupported` au codegen, à promouvoir en E0706 dès que sema le
  vérifie systématiquement.
- **Iterator protocol** pour `for-of` non‑Range. Aujourd'hui sema émet
  E0517 ; codegen voit toujours `internal_err` (LEAKED_PAST_SEMA).

Aucun de ces sujets ne fait partie du mandat « consolider ». Ils
restent ouverts pour un futur jalon.

---

*Fin du rapport. Le périmètre est fermé : `axle_sema/hir_builder` et
`axle_codegen/hir_codegen` audités, frontière sema↔codegen redessinée,
arbre d'appel complet décrit, plan de migration séquencé en 12 lots
avec garanties de tests préservés.*
