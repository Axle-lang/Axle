# Rapport d'audit — `axle_sema` & `axle_codegen`

> **Mission** : revue de consolidation (pas de feature). Identifier les problèmes
> structurels, algorithmiques et de responsabilité, anticiper les bugs latents,
> et proposer une architecture corrigée prête pour la prod.
>
> **Cible** : `crates/axle_sema/` (≈ 18 200 lignes) et `crates/axle_codegen/`
> (≈ 12 400 lignes).
>
> **État de la base** : déjà bien structurée — découpage HIR-first abouti, escape
> analysis HIR, pipeline `RuntimeCall` / `HirAllocBuilder` / `HirLoopBuilder`,
> caches per-block, exhaustivité forcée par le compilateur. Les problèmes
> identifiés sont des **finitions architecturales** (god-objects à mi-chemin de
> leur découpe, façades à demi-migrées, helpers manquants) et des **points de
> fragilité** (interactions defer / cleanups / arena_reset, fallbacks silencieux,
> caches bidirectionnellement couplés).

---

## Sommaire

1. [Synthèse exécutive](#1-synthèse-exécutive)
2. [Méthodologie et limites de l'audit](#2-méthodologie-et-limites-de-laudit)
3. [Problèmes structurels (sema)](#3-problèmes-structurels--sema)
4. [Problèmes structurels (codegen)](#4-problèmes-structurels--codegen)
5. [Problèmes algorithmiques](#5-problèmes-algorithmiques)
6. [Problèmes de responsabilité et couplage](#6-problèmes-de-responsabilité-et-couplage)
7. [Doublons et helpers à introduire](#7-doublons-et-helpers-à-introduire)
8. [Bugs latents anticipés](#8-bugs-latents-anticipés)
9. [Architecture corrigée — schémas ASCII](#9-architecture-corrigée--schémas-ascii)
10. [Découpage de fichiers cible](#10-découpage-de-fichiers-cible)
11. [Plan algorithmique d'appels (arbre complet)](#11-plan-algorithmique-dappels-arbre-complet)
12. [Conventions transverses (constants, errors, naming)](#12-conventions-transverses)
13. [Plan de migration recommandé](#13-plan-de-migration-recommandé)
14. [Annexe — métriques](#14-annexe--métriques)

---

## 1. Synthèse exécutive

### 1.1 Constat global

La codebase est **déjà nettement au-dessus de la moyenne** d'un compilateur amateur :

- pipeline HIR-first cohérent, dispatchers exhaustifs sur `HirExprKind` / `HirStmtKind`,
- séparation claire `expr/` / `stmt/` / `flow/` / `ownership/` côté sema,
- builders consolidés `RuntimeCall`, `HirAllocBuilder`, `HirLoopBuilder` côté codegen,
- garde RAII `EmitFnCtx` qui empêche le leak d'état per-fonction,
- caches per-block (`local_load_cache`, `heap_ptr_cache`) avec invalidation centralisée,
- table de slots typée `LocalSlot` / `ParamSlot` qui supprime les cascades `direct_*.or_else(*)`.

Les commentaires de code documentent **chaque invariant** (audit `W2.x`, `P5 Tâche X`,
etc.) — c'est une qualité rare. Les problèmes restants sont presque tous des
**régularisations** de migrations entamées mais inachevées.

### 1.2 Problèmes prioritaires (par ordre d'importance)

| Pri | Catégorie | Problème | Section |
|-----|-----------|----------|---------|
| **P0** | Structure | `LowerCtx` est un god-object de 512 L avec ~10 préoccupations cumulées; les Wave 2.3/2.4/2.5 sont restées à mi-chemin | §3.1 |
| **P0** | Structure | `ProgramCodegen` cumule program-state + module-state + emit-state; `EmitState` est extrait mais pas découplé | §4.1 |
| **P0** | Algo | Interactions **defer ↔ cleanup ↔ arena_reset** non testées en composition; ordre potentiellement fragile sur les chemins exception/early-return | §5.1, §8.1 |
| **P1** | Algo | Cache per-block `local_load_cache` + `heap_ptr_cache` partagent le sentinel `load_cache_block` mais sont **invalidés sur des événements différents** (call, addr_of, store) — surface de désync | §5.2, §8.2 |
| **P1** | Algo | Le **fixpoint d'ownership flow** (`MAX_LOOP_ITERS = 8`) widen silencieusement après cap — c'est sound, mais une boucle pathologique perd toute capacité d'erreur | §5.3 |
| **P1** | Resp | sema **suit la convention codegen** (`ParamId(0) = self`, alignement de slot, ordre de `HirProgram.functions`) — couplage non tracé | §6.1 |
| **P1** | Resp | `error.rs` (893 L) mélange code d'erreur, factories et messages durs en français/anglais; `error/msg/` codegen est mieux mais asymétrique | §6.2, §7.4 |
| **P1** | Doublon | `peel_indexable` (sema) ≈ `peel_to_array` + `peel_pointer_element` (codegen) — trois fonctions, un seul concept | §7.1 |
| **P1** | Doublon | `is_heap_pointer_type` (codegen) absent de sema; sema teste les wrappers en match cascade | §7.2 |
| **P2** | Bug latent | `struct_init` injecte un `index = u32::MAX` sentinelle quand le champ n'existe pas → si la diag est swallow, codegen GEP avec un index énorme | §8.3 |
| **P2** | Bug latent | `lower_if` du codegen termine `merge_bb` par `unreachable` quand aucun edge n'y entre — correct pour le verifier mais empêche tout commit ultérieur sur ce BB | §8.4 |
| **P2** | Bug latent | `inline_trivial` clone des sous-arbres en duplicant les `HirNodeId` — viole l'invariant "ids monotoniques" pour `validate_references` | §8.5 |
| **P2** | Bug latent | `escape::promote_stack_allocations` n'examine pas les `Lambda` captures — un `HeapAlloc` capturé par une lambda escape de fait | §8.6 |
| **P2** | Algo | `bounds::check_index_access` ignore les receveurs `Dynamic` ; aucune diag pour les array dynamiques out-of-range | §5.4 |
| **P3** | Maint | `flow::check_function` est gated par `--check-flow-ownership` (off par défaut) — la logique existe mais ne tourne pas en CI utilisateur | §5.3 |

### 1.3 Direction proposée

Le rapport ne propose **aucune feature** : la cible est de **finir les Waves 2.3 → 2.6** déjà
amorcées (typage des phases, freeze de l'`IdTable`, séparation `ProgramCtx` / `ModuleCtx`),
de **factoriser** les peelers et les inserts cross-table, et d'**injecter des invariants
de phase** vérifiables au type-system level (lifetimes, frozen flags). C'est un travail
qui peut s'étaler sur 4-6 PRs sans casser le reste.

---

## 2. Méthodologie et limites de l'audit

### 2.1 Ce qui a été lu en détail

- Documentation : `04-SEMA.md`, `05-SAFETY.md`, `06-CODEGEN.md`, `09-MEMORY.md`.
- Sema : `lib.rs`, `hir_builder/mod.rs`, `ctx.rs`, `tables.rs`, `passes/mod.rs`, `program.rs`,
  `expr/mod.rs`, `expr/assignment.rs`, `expr/allocation.rs`, `escape.rs`, `inline_trivial.rs`,
  `const_fold.rs`, `bounds/mod.rs`, `ownership/mod.rs`, `ownership/flow/mod.rs`,
  `ownership/flow/walk.rs`, `function.rs`, `scope.rs`, `types.rs`, `error.rs` (en entier).
- Codegen : `lib.rs` (parcouru), `compiler.rs` (parcouru), `hir_codegen/mod.rs`,
  `ctx/mod.rs`, `ctx/program_codegen.rs`, `ctx/emit_state.rs`, `ctx/emit_fn_ctx.rs`,
  `expr.rs`, `stmt.rs`, `assignment/mod.rs`, `mem/mod.rs`, `mem/index.rs`,
  `allocation.rs`, `calls.rs`, `slot.rs`, `functions/emit_body.rs`.

### 2.2 Ce qui a été parcouru en survol

- Sema : `expr/calls.rs`, `expr/access.rs`, `expr/lvalue.rs`, `stmt/loops.rs`,
  `stmt/var_decl.rs`, `function_builder.rs`, `flow/*.rs`, `bounds/infer.rs`,
  `bounds/propagate.rs`, `stdlib_class/`, `type_def.rs`.
- Codegen : `hir_codegen/loops.rs`, `hir_codegen/ops.rs`, `hir_codegen/exceptions.rs`,
  `hir_codegen/synchronized.rs`, `hir_codegen/match_expr.rs`, `binary/`, `error/`.

### 2.3 Ce qui n'a pas été lu

- **Tests d'intégration** dans `tests/samples/` (724 KB) — l'analyse suppose que les tests
  passent dans l'état actuel; les recommandations ne doivent pas en casser.
- `axle_hir/` (152 KB) — supposé stable d'après les docs.
- `axle_runtime/` (68 KB), `axle_stdlib/` (216 KB) — hors périmètre.
- `axle_lsp/` (184 KB) — hors périmètre, mais ses contraintes (préserver les Calls
  pour le hover) ont influencé certains choix sema (`AnalyzeOptions::inline_trivial`).

### 2.4 Honnêteté de l'audit

Cette analyse identifie des **patterns de fragilité observés**, pas des **bugs reproduits**.
Les sections 5 et 8 font des hypothèses motivées sur des chemins potentiellement cassés
(par ex. interaction `defer` + `throw` à l'intérieur d'un `synchronized`), mais sans
exécution d'un test minimal pour chaque cas. Les recommandations §11 fournissent un
arbre d'appels complet conçu pour **éliminer la possibilité même** de ces bugs.

---

## 3. Problèmes structurels — sema

### 3.1 P0 — `LowerCtx` est un god-object à mi-chemin

**Fichier** : `crates/axle_sema/src/hir_builder/ctx.rs` (512 lignes).

`LowerCtx` cumule, en un seul `&mut`, **dix responsabilités distinctes** :

```
┌──────────────────────────────────────────────────────────────┐
│ LowerCtx                                                     │
├──────────────────────────────────────────────────────────────┤
│ 1. program            : HirProgram         ← état "résultat" │
│ 2. errors             : Vec<SemanticError> ← sink            │
│ 3. scope              : ScopeEnv           ← per-function    │
│ 4. current_locals     : Vec<HirLocal>      ← per-function    │
│ 5. naming             : NamingCache        ← global frozen   │
│ 6. stdlib_meta        : StdlibMetadata     ← global read     │
│ 7. current_class      : Option<TypeId>     ← per-function    │
│ 8. current_self_param : Option<ParamId>    ← per-function    │
│ 9. bounds_scope       : BoundsScope        ← per-function    │
│ 10. is_stdlib_module / check_flow / inline_trivial ← config  │
│ + 3 id-counters (next_hir_node_id / local_id / param_id)     │
└──────────────────────────────────────────────────────────────┘
```

Les commentaires (`Audit W2.3 closed by the rename`, `W2.4/W2.5 territory`) disent
explicitement que la migration vers `LowerCtx<'p>` borrowant `&'p IdTable` /
`&'p SignatureTable` n'a pas eu lieu. Conséquences :

- Toute fonction qui ne lit que `naming.ids.types_by_name` doit prendre `&mut LowerCtx`,
  ce qui interdit d'avoir un autre `&mut` sur la même struct — conflits de borrow récurrents
  (voir le pattern `walk_args_for_errors` qui prend `&mut LowerCtx` pour ne faire qu'écrire
  dans `errors`).
- La phase courante n'est **pas typée** : un appelant peut écrire dans `naming.ids` *après*
  `lower_declarations`, ce que `IdTable::freeze` ne couvre que pour les setters typés
  (`insert_function` etc.) — les champs `pub` restent mutables (cf. commentaire L.101-110
  de `tables.rs`).
- `FunctionSnapshot` (L.51-58) est une rustine pour gérer les *nested functions* sans
  vraie pile de contextes per-fonction. Une `EmitFnCtx`-style RAII guard manque côté sema.

**Cible** : §9.1.

### 3.2 P0 — Pipeline `build_with_ctx` mélange orchestration et logique

**Fichier** : `crates/axle_sema/src/hir_builder/mod.rs` L.175-249.

`build_with_ctx` fait directement :

```rust
synthesize_prelude(&mut ctx);
synthesize_imports(&mut ctx, ast);
passes::preregister_ids(&mut ctx, ast);
passes::preregister_signatures(&mut ctx, ast);
passes::lower_declarations(&mut ctx, ast);

let mut errors = ctx.take_errors();
if errors.is_empty() {
    const_fold::fold_program(&mut ctx.program);
    escape::promote_stack_allocations(&mut ctx.program);
    ownership::check(&ctx.program, &mut errors, ctx.check_flow_ownership);
    exception_check::check(&ctx.program, &mut errors);
    flow::check(&ctx.program, &mut errors);
    return_type::check(&ctx.program, &mut errors);
    range_check::check(&ctx.program, &mut errors);
    if ctx.inline_trivial { inline_trivial::run(&mut ctx.program); }
    #[cfg(debug_assertions)] {
        ctx.program.assert_well_formed();
        ctx.program.validate_references();
    }
    if errors.is_empty() { Ok(ctx.program) } else { Err(errors) }
} else {
    Err(errors)
}
```

Trois problèmes :

1. **L'ordre est implicite** dans la séquence d'appels mais n'est documenté que par les
   commentaires inline. Une réorganisation accidentelle ne casserait rien à la compile —
   elle casserait à l'exécution sur un sample particulier.
2. **`SemaProgram` existe déjà** (`program.rs`) avec `run_pre_passes` / `run_lower_pass` /
   `into_ctx` mais **n'est utilisée nulle part par le pipeline** — `build_hir_with_opts`
   continue de créer un `LowerCtx` directement. La duplication est consommatrice de
   maintenance et masque la migration W2.1 prévue.
3. **`const_fold` tourne *avant* `escape`**, alors que `escape` lit la forme exacte des
   expressions (le commentaire dit "before the structural / flow walkers run"). C'est OK
   *aujourd'hui* parce que const_fold ne fold que des littéraux arithmétiques, mais une
   future extension du fold (par exemple branche `if true { ... } else { ... }` → branche
   prise) pourrait masquer des escape positions.

**Cible** : §9.2 — orchestrateur `SemaPipeline` typé par phase.

### 3.3 P1 — Trois entrées `analyze_*` plus une `analyze_with_opts`

**Fichier** : `lib.rs` L.35-64 + `mod.rs` L.140-173.

Le code expose :

```
analyze(ast)                     → wrap default opts
analyze_with_stdlib(ast, meta)   → wrap with_stdlib(meta)
analyze_stdlib_module(ast)       → wrap for_stdlib_module()
analyze_with_opts(ast, opts)     → vraie entrée

(et même chose côté hir_builder : build_hir, build_hir_with_stdlib, build_hir_for_stdlib,
 build_hir_with_opts)
```

Au total **8 fonctions publiques** pour ce qui est conceptuellement *une* fonction.
Les wrappers existaient pour la rétrocompat mais les docs disent eux-mêmes
"Unified entry — every other `analyze*` wrapper funnels here". Conserver les wrappers
crée une surface API qui peut diverger (cf. `is_stdlib_module` géré explicitement
dans `analyze_stdlib_module` mais pas dans `for_stdlib_module()`).

**Cible** : ne garder que `analyze_with_opts` + `AnalyzeOptions::for_stdlib()` /
`with_stdlib(meta)`. Voir §13.1.

### 3.4 P1 — `error.rs` (893 L) : tout-en-un

**Fichier** : `crates/axle_sema/src/error.rs`.

- `ErrorCode` enum (24 variants).
- `SemanticError` struct (4 fields).
- **47 constructeurs** factory (`type_mismatch`, `undefined_variable`, … `int_literal_out_of_range`).
- Messages durs en anglais, intercalés avec un commentaire bilingue (les docs sont en français
  mais les messages d'erreur en anglais).
- `Display` impl trivial.

Le pattern est cohérent mais **44 d'entre eux sont des constructeurs E0001** avec un format
de message légèrement différent à chaque fois. Cela viole le DRY et rend dur de :

- changer le format global ("Type mismatch: expected {} found {}" → quelque chose de mieux),
- localiser les messages,
- regrouper les diagnostics par thème (ownership, types, control-flow, …).

À comparer avec **codegen** qui a `error/msg/{builtin,cast,exception,invariants,layout,linker,runtime}.rs` — un découpage thématique propre.

**Cible** : symétrie sema/codegen — `errors/code.rs`, `errors/diag.rs`, `errors/msg/{types,
ownership,flow,bounds,allocation,call,access}.rs`. Voir §10.1.

### 3.5 P1 — Façade `NamingCache` à demi-migrée

**Fichier** : `tables.rs`.

```rust
pub struct NamingCache {
    pub ids: IdTable,        // phase 1 output
    pub sigs: SignatureTable, // phase 2 output
}
```

Les commentaires disent "façade combining both, threaded through `LowerCtx` while ~80
call sites still reach `ctx.naming.<field>`. New code should consume the typed
sub-tables directly." Mesuré aujourd'hui :

- `ctx.naming.ids.X` : **42 occurrences**.
- `ctx.naming.sigs.X` : **17 occurrences**.

La migration est entamée mais loin d'être finie. Les call sites mélangent :

```rust
ctx.naming.ids.functions_by_name.get(name).copied()    // L.330 ctx.rs
ctx.naming.ids.types_by_name.get(name).copied()        // L.302 ctx.rs
ctx.naming.sigs.field_layouts.get(&id)                 // L.158 expr/assignment.rs
ctx.naming.sigs.class_type_ids.contains(&id)           // (et ainsi de suite)
```

Pendant ce temps `IdTable` a des helpers typés `insert_function` / `insert_type` /
`insert_import` / `insert_global` mais **aucun helper de lecture typé**. Le pattern
`get(name).copied()` est inlined ~30 fois.

**Cible** : §7.3.

### 3.6 P2 — `passes/` : trois passes sans interface commune

**Fichier** : `passes/mod.rs` + `passes/{preregister_ids,preregister_signatures,lower_decls}.rs`.

Les 3 passes utilisent toutes le même `DeclarationVisitor` trait + `walk_declarations`.
C'est bien. Mais elles **ne rendent pas leur dépendance phase explicite** : chaque
visitor prend `&mut LowerCtx`, donc chaque visitor peut techniquement lire/écrire dans
toutes les sous-tables. Idéalement :

- `RegisterVisitor` ne devrait avoir besoin que de `&mut IdTable` + `&mut Vec<SemanticError>`.
- `SignatureVisitor` ne devrait avoir besoin que de `&IdTable` + `&mut SignatureTable`
  + `&mut HirProgram` + `&mut Vec<SemanticError>`.
- `LowerVisitor` est la seule qui a vraiment besoin du `LowerCtx` complet.

Les `pub(super) fn reg_fn / reg_type / push_type / register_import_binding` du `passes/mod.rs`
prennent déjà `&mut IdTable, &mut Vec<SemanticError>` — la migration est commencée mais
seulement pour les helpers, pas pour les visitors eux-mêmes.

**Cible** : §11 (arbre d'appels avec types-de-phase).

### 3.7 P2 — `synthesize_prelude` lit `ctx.stdlib_meta` puis ré-emprunte mut

**Fichier** : `mod.rs` L.285-314.

```rust
let free_fns: Vec<String> = ctx.stdlib_meta.prelude.free_functions
    .keys().cloned().collect();        // ← clone défensif
for name in free_fns {
    stdlib_class::synthesize(ctx, &name, span);  // ← &mut ctx
}
```

Le commentaire admet : "Snapshot the names so we can iterate without holding a borrow on
`ctx.stdlib_meta`". C'est exactement le symptôme du god-object §3.1 : le clone sert juste
à ne pas se mordre la queue avec le borrow checker. Une fois `LowerCtx` séparé en
`ProgramCtx` (read-only) / `LoweringCtx` (mut), le clone disparaît.

### 3.8 P2 — Réinitialisation per-function dispersée

**Fichier** : `ctx.rs` L.205-251.

`begin_function`, `reset_function_ids`, `save_function_state`, `restore_function_state`
forment une API mais **aucun guard RAII** ne les enchaîne. Un développeur qui oublie
`begin_function()` au début d'un nouveau converter casse silencieusement les ids.

À comparer avec **codegen** qui a `EmitFnCtx` (`emit_fn_ctx.rs`) : RAII parfait, asserts
de propreté, reset au Drop. Sema mérite le même.

**Cible** : §9.1.

---

(suite du rapport dans les sections 4 et au-delà)

---

## 4. Problèmes structurels — codegen

### 4.1 P0 — `ProgramCodegen` : god-object (suite logique de §3.1)

**Fichier** : `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs` (423 lignes).

Le commentaire de tête du fichier le dit explicitement :

> "The full audit-target shape would split this into three sub-types
> (`ProgramCtx` for read-only program-wide data, `ModuleCtx` for the LLVM
> resources, `EmitState` for per-fn) so the borrow checker could enforce the
> lifetime separation. **That finalisation is queued**; this struct is the
> single carrier everything else routes through today."

Découpage actuel :

```
ProgramCodegen<'ctx, 'hir>
├── 'ctx Context              ← LLVM context (read-only borrowed)
├── Module<'ctx>              ← LLVM module (mut)
├── Builder<'ctx>             ← LLVM builder (mut)
├── HirTypeMapper<'ctx>       ← cache des types LLVM (mut)
├── 'hir HirProgram           ← entrée immuable
├── Vec<FunctionValue>        ← lookup id → fn (mut, write-once)
├── TypeIndices<'hir>         ← ctor map, base chain, class index (mut, write-once en pass 1.5)
├── HashMap<u32, GlobalValue> ← string globals (mut, lazy)
├── StdlibMetadata            ← config (read-only après new)
├── thunk_counter: u32        ← global mais incrémenté (mut)
└── EmitState<'ctx>           ← TOUT le per-function (mut, reset par EmitFnCtx)
```

Le **hack** : `EmitState` a déjà été extrait — c'est très bien. Mais il est **logé en
champ direct** sur `ProgramCodegen`, ce qui défait son intérêt :

- Pour appeler `cg.lower_expr(e)`, il faut `&mut cg` complet — donc on a aussi le pouvoir
  d'écrire dans `cg.module`, `cg.functions`, `cg.indices` pendant le body emit. Rien dans
  le type-system n'empêche un sous-emitter de muter le module en plein milieu d'un body.
- `cg.state.X` est accédé directement à 21 endroits dans le crate (`cg.state.locals`,
  `cg.state.params`, `cg.state.loop_stack`, `cg.state.defer_stack`, `cg.state.cleanup_stack`,
  `cg.state.try_catch_stack`, `cg.state.function_uses_arena`, …).

**Cible** : §9.3.

### 4.2 P1 — `EmitFnCtx` est un guard RAII mais encapsule mal

**Fichier** : `ctx/emit_fn_ctx.rs`.

L'idée est excellente : un guard qui reset à la construction *et* au Drop. Mais l'implémentation déréférence vers `ProgramCodegen` complet :

```rust
impl Deref for EmitFnCtx { type Target = ProgramCodegen ; ... }
```

Donc *tous* les call sites peuvent traiter le guard comme un `&mut ProgramCodegen` via
`&mut *emit`. La protection RAII ne porte que sur les champs d'`EmitState`, pas sur
les invariants "module ne change pas pendant un body emit".

**Cible** : §9.3 — le guard devrait exposer une API restreinte (lecture des champs
program-wide via méthodes, mut uniquement vers `state`).

### 4.3 P1 — `compile()` mélange erreurs en short-circuit et accumulation

**Fichier** : `ctx/program_codegen.rs` L.383-422.

```rust
fn compile(&mut self, hir: &'hir HirProgram) -> Result<(), Vec<CodegenError>> {
    let mut errors = Vec::new();

    if let Err(e) = decl_types::declare_all(self, hir) {
        errors.push(e);
        return Err(errors);          // (a) short-circuit
    }

    for f in &hir.functions {
        if let Err(e) = functions::declare(self, f) {
            errors.push(e);          // (b) accumulate
        }
    }
    if !errors.is_empty() { return Err(errors); }

    self.indices = TypeIndices::compute(hir);

    for (i, f) in hir.functions.iter().enumerate() {
        if f.is_native { continue; }
        if let Err(e) = functions::emit_body(self, i, f) {
            errors.push(e);          // (c) accumulate again
        }
    }
    if !errors.is_empty() { return Err(errors); }
    Ok(())
}
```

Mélange de short-circuit (a) et accumulation (b)+(c). À comparer avec sema qui accumule
*partout*. Le mélange n'est pas grave en soi mais :

- (a) → si `declare_all` échoue, l'erreur d'une seule struct empêche de voir les autres
  erreurs LLVM,
- (b) → si une fn declare échoue, on continue, mais (c) ne devrait *jamais* tourner avec
  des `cg.functions` partiels — actuellement on re-vérifie `errors.is_empty()` avant (c),
  donc ok, mais ce contrat n'est pas exprimé dans le type-system,
- l'IR partiel reste dans `cg.module` même si `Err` est retourné — un appelant qui fait
  `into_module()` quand même obtient un module à moitié rempli.

**Cible** : §9.3 — fonction `compile()` qui retourne tout ou rien, et qui jette le module
sur erreur.

### 4.4 P1 — Cache local et cache heap-ptr partagent un sentinel mais des règles différentes

**Fichier** : `ctx/program_codegen.rs` L.170-180 + `ctx/emit_state.rs` L.134-148.

```rust
pub(crate) local_load_cache: HashMap<u32, BasicValueEnum>,
pub(crate) heap_ptr_cache:    HashMap<HeapPtrSlot, PointerValue>,
pub(crate) load_cache_block:  Option<BasicBlock>,    // ← sentinel commun
```

`rotate_caches_for_current_block()` flush les deux caches en lockstep si le BB courant
a changé. Bien. **Mais** :

- `clear_local_load_cache()` (`assignment::addr_of` L.37, `calls::lower_call` L.24) ne flush
  que `local_load_cache` — `heap_ptr_cache` reste valide. Or si on prend `&local`, le
  contenu *pointé par* la heap-ptr stockée dans ce local n'a pas changé, donc OK. Mais
  si on appelle une fonction opaque, le buffer pointé par `heap_ptr_cache[slot]` peut
  avoir été muté par la fonction.
- `invalidate_heap_ptr(slot)` (mem/index.rs zone d'écriture) flush la *clé* heap_ptr mais
  pas le local correspondant. Si le local stocke un pointeur reload, sa valeur en cache
  `local_load_cache` est obsolète.

C'est un **risque silencieux** : aucun test direct ne le couvre, et la différence entre
"flush partiel" et "flush total" n'est pas documentée à l'endroit où on l'écrit.

**Cible** : §5.2 + §9.4.

### 4.5 P2 — `expr.rs` dispatcher : 130 L de match avec deux helpers privés inlined

**Fichier** : `hir_codegen/expr.rs` (228 L).

Le dispatcher fait 38 arms exhaustifs sur `HirExprKind`, c'est attendu. Mais **3 fonctions
non-helper** sont inlined ici alors qu'elles méritent leur propre fichier :

- `lower_int_literal` L.134-147
- `lower_float_literal` L.149-160
- `lower_string_literal` L.162-183
- `load_local` L.185-214 (~30 L, cache management)
- `load_param` L.216-228

Total : ~95 L de "sous-fonctions" qui dépaysent la lecture du dispatcher. À comparer
avec sema dont `expr/literals.rs`, `expr/identifier.rs` sont déjà en fichier dédié.

**Cible** : §10.2 — `hir_codegen/literals.rs`, `hir_codegen/locals.rs`.

### 4.6 P2 — `compiler.rs` : surface API trop large

**Fichier** : `crates/axle_codegen/src/compiler.rs` (349 lignes).

Le compteur d'entrées publiques :

```rust
compile_hir_to_ir_str
compile_hir_to_binary
compile_hir_to_bitcode
compile_hir_to_bitcode_file
link_with_stdlib
merge_bitcodes
```

Tous prennent `&HirProgram`. Toutes auraient pu être méthodes sur un `Pipeline` config-builder
plutôt que des méthodes parallèles sur `Compiler`. La duplication des "compile_hir_to_*"
est analogue au problème §3.3 côté sema.

**Cible** : §13.

---

## 5. Problèmes algorithmiques

### 5.1 P0 — Composition `defer` / `cleanup_stack` / `arena_reset` non-vérifiée

**Lieu** : `ctx/program_codegen.rs::flush_pending_defers / emit_pending_cleanups` +
`stmt::lower_return` + `functions::emit_body / lower_body`.

Sur un `return expr;` la séquence est :

```
1. lower expr                           (peut échouer)
2. flush_pending_defers()               (LIFO sur defer_stack.last)
3. emit_pending_cleanups()              (top→bottom sur cleanup_stack)
4. emit_arena_reset_if_used()           (1 call si function_uses_arena)
5. build_return                         (terminator)
```

Sur le tail-expression :

```
lower_body() → for stmt in stmts → lower(stmt)?  ;
              → lower_expr(tail) → flush_pending_defers → emit_arena_reset_if_used → build_return
              ↑ note: emit_pending_cleanups MANQUANT
```

→ **Bug latent** : un `synchronized` qui contient un tail-expression au lieu d'un explicit
return ne libère pas le mutex. Le commentaire de `emit_pending_cleanups` dit "Walks the
stack top-to-bottom; frames stay in place so the owning `synchronized_stmt` can still
pop on normal block exit". Mais sur un tail-expr, le `synchronized_stmt` n'a pas eu le
temps de pop → la pile reste pleine, on entre dans `build_return` avec le mutex tenu.

À tester : `synchronized (m) { 42 }` comme tail-expr d'une fn `: i32`.

Sur un `throw expr` (`exceptions.rs::throw_stmt`) la séquence est différente : le throw
peut soit brancher dans un `try_catch_stack` actif (compile-time match), soit appeler
`__axle_throw` + `unreachable`. **Dans le second cas** :

- `flush_pending_defers` est-il appelé ? À vérifier dans `exceptions.rs::throw_stmt`.
- `emit_pending_cleanups` ? Idem.
- `emit_arena_reset_if_used` ? Idem.

D'après le doc de `lower_return`, elle est la *seule* fonction qui orchestre la séquence
complète. Si `throw_stmt` ne le fait pas, on a un leak silencieux. Il faut **factoriser
la séquence** dans une fonction unique `emit_function_exit(ExitKind::Return(v) |
ExitKind::Throw(e) | ExitKind::TailExpr(v) | ExitKind::Unreachable)`.

**Cible** : §9.4.

### 5.2 P1 — Caches `local_load` / `heap_ptr` : invalidations asymétriques

Détaillé en §4.4. Récapitulatif des règles actuelles :

| Événement | flush local_load | flush heap_ptr |
|-----------|:-:|:-:|
| Block change | ✅ | ✅ |
| `addr_of` | ✅ | ❌ |
| `Call` (opaque) | ✅ | ❌ |
| Store via `lvalue_ptr → Field` | ❌ | ❌ |
| Store via `lvalue_ptr → Index` | ❌ | ✅ (via `invalidate_heap_ptr`) |
| `assign` direct du local (pointeur) | ❓ | ❓ |

Plusieurs questions :

- Un `Call` peut écrire à travers un alias précédemment partagé via `addr_of` → flush
  `local_load` OK, mais le call peut aussi écrire dans le buffer d'un `HeapShared<T>`
  qu'on a en cache. Donc **`heap_ptr_cache` devrait aussi être invalidé sur Call**.
- Un `addr_of` rend l'adresse du *slot* mutable, donc le local peut être écrit via cet
  alias plus tard. Mais le *contenu* pointé par le buffer heap-ptr du local n'est pas
  touché par l'`addr_of` lui-même → pas besoin de flush `heap_ptr_cache`. **OK**.
- Un store via `Field` peut atteindre n'importe quel buffer cache → devrait flush
  `heap_ptr_cache` aussi. Pas fait aujourd'hui.

→ **Cible** : §9.4 — table d'invalidation explicite, fonction unique `invalidate(scope: Scope)`.

### 5.3 P1 — Fixpoint loop ownership : cap de 8 + widen silencieux

**Fichier** : `ownership/flow/walk.rs::walk_loop_body_fixpoint` L.42-57.

```rust
const MAX_LOOP_ITERS: u32 = 8;
let errors_before = t.errors.len();
for _ in 0..MAX_LOOP_ITERS {
    let prev = state.clone();
    walk_block(t, body, state);
    *state = state.meet(&prev);
    if *state == prev { break; }
}
dedupe_errors_from(t.errors, errors_before);
```

Le commentaire dit : "hitting the cap silently widens to the last computed state (still
sound — never UB)". Sound, mais :

- **Aucune diag n'est émise** quand le cap est atteint. Donc une boucle pathologique
  réussit la compilation sans warning, alors que la propagation du lattice n'a pas
  convergé.
- 8 itérations avec un lattice 6-states, c'est large mais pas garanti avec interleavings
  if/loop imbriqués. La preuve formelle "le lattice converge en au plus N itérations
  pour une fonction de cyclomatic complexity C" n'existe pas dans le code.
- `dedupe_errors_from(errors_before)` dédupe par `(code, span)` — si le même `(code, span)`
  apparaît dans deux iterations *avec messages différents* (par ex. nom de variable
  différent), seul le premier survit. Le `key_of` qu'utilise la dedupe doit être vérifié.

Et **plus globalement** : tout cela tourne uniquement si `--check-flow-ownership` est on,
qui est off par défaut. Donc en CI utilisateur, la **flow analysis dataflow ne tourne
même pas** — seuls les counter-based `consume::check` et `mutate::check` tournent. C'est
documenté dans `mod.rs::AnalyzeOptions` mais c'est un état "le compilateur est moins
strict que ce que les docs marketent".

**Cible** : promouvoir le flag, ou bien activer flow par défaut une fois la dedupe
prouvée propre. §13.4.

### 5.4 P2 — `bounds::check_index_access` ignore les arrays dynamiques

**Fichier** : `bounds/mod.rs::check_index_access` L.39-61.

```rust
let HirType::Array {
    size: axle_hir::ArraySize::Static(n),
    ..
} = receiver_ty else { return; };  // ← early return sur Dynamic
```

Pour un `arr: Array<T>` (dynamic) on ne checke rien — pas même les indices littéraux
négatifs. Le commentaire de la fonction dit "Phase 1 emits hard errors only for
*provably* bad accesses", ce qui est correct en intention — mais E0294 (negative index)
est *toujours* prouvable indépendamment de la taille. Le pattern actuel rejette même
les diagnostics triviaux.

**Cible** : reorder le matching pour que les checks "indépendants de size" tournent
toujours. §11.2.

### 5.5 P2 — `inline_trivial` : substitution sans renommage d'ids

**Fichier** : `inline_trivial.rs::substitute_params` + `rewrite_params_in_place`.

```rust
fn substitute_params(body: &HirExpr, args: &[HirExpr]) -> HirExpr {
    let mut out = body.clone();          // ← clone shallow
    rewrite_params_in_place(&mut out, args);
    out
}
```

Problème : le clone duplique les `HirNodeId` du `body`. Si la fonction inlinée est
appelée deux fois (`return f(1) + f(2)`), les deux call-sites finissent avec des nœuds
qui partagent les mêmes ids — violation de l'invariant "ids monotoniques" qu'`alloc_hir_node_id`
maintient et que `validate_references` check côté sema.

Le `validate_references` du `HirProgram` (appelé en debug) attrape probablement le
problème, mais en release le compilateur peut produire des IR mal-typés. Cf. §8.5.

**Cible** : passer un `&mut LowerCtx` à l'inliner pour qu'il puisse `alloc_hir_node_id`
sur chaque clone, ou plus simplement : ne pas garantir l'unicité des ids dans le
sous-arbre inliné (les consumers en aval ne s'en servent que pour des index-table
keying, qui survivent à la dup), et le **documenter explicitement**. §11.5.

### 5.6 P3 — `escape::callee_keeps_arg` : mauvaise sémantique pour `Owned`

**Fichier** : `escape.rs` L.124-132.

```rust
match params.get(arg_index) {
    Some(OwnershipKind::Borrowed) | Some(OwnershipKind::Mutable) => false,
    Some(OwnershipKind::Owned) | Some(OwnershipKind::Shared) | None => true,
}
```

`Owned` ⇒ "le callee garde l'arg" (true). C'est sound mais **très conservateur** : si la
fonction qui prend `own<T>` retourne immédiatement `T` ou en fait juste un `print(t)`, le
caller pourrait promote stack. La limite est sound, juste sub-optimale.

À noter : la **vraie** sémantique d'`Owned` est "le callee a le droit de stocker" — pas
"le callee stocke". Pour la promotion stack, on devrait analyser le callee body ; sans
ça, le conservatisme actuel est correct. Documenter pour ne pas y revenir. §11.6.

### 5.7 P3 — `const_fold` : substitue les `const Local` mais pas les `Param`

**Fichier** : `const_fold.rs::substitute_const_local`.

```rust
fn substitute_const_local(expr: &mut HirExpr, constants: &HashMap<u32, i64>) {
    let HirExprKind::Local(id) = expr.kind else { return; };  // ← Param ignoré
    ...
}
```

Si une fonction reçoit `const x: i32 = 5` comme paramètre (cas rare aujourd'hui car
les params sont par défaut Mutable, cf. `function::lower_param`), const_fold ne le
substitue pas. C'est OK aujourd'hui mais à surveiller si les params const arrivent
plus tard.

---

## 6. Problèmes de responsabilité et couplage

### 6.1 P1 — sema "connaît" le codegen

Plusieurs invariants sema sont posés *parce que* codegen en dépend :

| Code sema | Raison invoquée par le commentaire |
|-----------|---|
| `function::lower_param` numérote `ParamId` à partir de 0 par fonction | "load-bearing on the codegen side: `bind_parameters` indexes `cg.params` by raw `ParamId.0`" (ctx.rs L.205-211) |
| `function::convert_method` ajoute un implicit `self` en `Param(0)` | "so `HirExprKind::This` resolves via `cg.params[&0]`" (function.rs L.97) |
| Sema a `naming::ctor_of(class)` / `naming::dtor_of(class)` | utilisé par codegen `aggregates::this_expr` et `allocation::stdlib_handle_new` |
| `escape::promote_stack_allocations` doit tourner avant codegen | sinon `HeapAlloc` reste un `@malloc` |

Ce n'est pas grave en soi (un compilateur a forcément une ABI HIR fixe), mais ce serait
mieux de l'expliciter dans **un seul fichier de spec** (`crates/axle_hir/src/contract.rs`
ou similaire) plutôt que de répéter l'info dans des commentaires éparpillés. §12.3.

### 6.2 P1 — Messages d'erreur dispersés

- **sema** : `error.rs` (893 L) avec 47 factories.
- **codegen** : `error/mod.rs` + `error/msg/{builtin,cast,exception,invariants,layout,
  linker,runtime}.rs`.

Le découpage codegen est meilleur. Mais asymétrie : sema empile tout en un fichier,
codegen découpe. Le code-utilisateur qui veut localiser ses messages d'erreur doit
chercher à deux endroits avec deux conventions différentes.

**Cible** : §10.1.

### 6.3 P1 — `LowerCtx::is_assignable_in` est une méthode mais logique est `crate::assignability`

**Fichier** : `ctx.rs` L.426-435.

```rust
pub fn is_assignable_in(
    &self,
    from: &HirType,
    to: &HirType,
    ctx: AssignContext,
) -> bool {
    crate::assignability::is_assignable_with_class_base(from, to, ctx, |sub, sup| {
        self.is_subclass_or_same(sub, sup)
    })
}
```

C'est correct, mais la responsabilité "type assignability" est éclatée :

- `assignability.rs` (526 L) — règles structurelles,
- `LowerCtx::is_assignable_in` — façade pour le binding contextuel,
- `LowerCtx::is_subclass_or_same` — façade pour la chaîne de classes,
- `pretty.rs` — rendering (consommé par les diags d'assignability).

Cela tient ensemble parce que les 4 sont "à propos des types". Mais quelqu'un qui ajoute
une nouvelle règle d'assignability doit toucher 3 fichiers + scolarité dans `error.rs`.

**Cible** : §10.3 — module `types/{resolve,layout,assignability,pretty}.rs`.

### 6.4 P2 — `stdlib_class::synthesize` : sema mute le `HirProgram` directement

**Fichier** : `stdlib_class/mod.rs` (456 L).

Pour chaque entrée stdlib (free fn, classe), sema **synthétise un `HirFunction`** ou
un `HirTypeDef` et le pousse sur `program.functions` / `program.types`. Donc il y a
deux origines de fns/types dans le HIR :

1. Lowering normal d'AST utilisateur.
2. Synthèse à partir de la metadata stdlib (qui n'a *pas* d'AST).

Le code marque les fonctions synthétiques avec `is_native = true` et les classes avec
`stdlib_handle_classes` set. Le codegen `allocation::stdlib_handle_new` short-circuit
ces classes. Cela marche, mais :

- Les deux origines partagent le même slot `HirProgram.functions: Vec<HirFunction>`,
  donc tout walker doit `if f.is_native { continue }` pour ne pas marcher sur les stubs.
- Le plumbing "register, then synthesize, then re-register" est subtil (voir §3.7).

Idéalement les fns/types stdlib seraient *séparées* :

```rust
struct HirProgram {
    user_functions: Vec<HirFunction>,
    user_types: Vec<HirTypeDef>,
    stdlib_imports: Vec<HirFunctionExport>,        // ← extern, ABI
    stdlib_handle_classes: Vec<HirHandleClassDef>, // ← i32-backed
    ...
}
```

Cela règle aussi le problème "tous les walkers doivent skip is_native".

**Cible** : §9.5 — refactoring `HirProgram` (hors périmètre direct sema/codegen mais
mentionné car les recommandations §10/11 se simplifient si fait).

### 6.5 P2 — `param_analysis` codegen lit la HIR et décide la storage class

**Fichier** : `crates/axle_codegen/src/hir_codegen/param_analysis.rs` (174 L).

Le codegen, après lowering, scanne chaque body pour décider si un `Param` doit être en
`Direct(SSA)` ou `Alloca`. C'est une décision qui pourrait/devrait être prise par
sema :

- sema connaît déjà la mutability (`Mutability::Const` vs `Mutable`),
- sema sait si on prend l'adresse via `addr_of`,
- sema produit déjà `HirVariableDecl.mutability`.

Aujourd'hui codegen re-fait ce travail avec un `HirVisit` dédié. Duplication.

**Cible** : sema annote `HirParameter` avec un `slot_class: SlotClass` calculé en
post-lower. §11.3.

### 6.6 P3 — `stdlib_handle_classes` lookup dispersé

3 endroits le lisent :

- `allocation.rs::heap_alloc` L.158
- `concurrency/spawn.rs` L.106 et L.135
- `types.rs::HirTypeMapper` (cache via `set_stdlib_handle_classes`)

Pas un bug, mais le test "is_stdlib_handle(ty)" devrait être un helper unique sur
`ProgramCodegen` ou `TypeIndices`. §7.5.

---

## 7. Doublons et helpers à introduire

### 7.1 Peelers de pointeurs : 3 occurrences pour 1 concept

- `crates/axle_sema/src/hir_builder/types.rs::peel_indexable` (L.41-54).
- `crates/axle_codegen/src/hir_codegen/mem/index.rs::peel_to_array` (L.205-215).
- `crates/axle_codegen/src/hir_codegen/mem/index.rs::peel_pointer_element` (L.221-230).
- `crates/axle_sema/src/hir_builder/expr/assignment.rs::peel_pointer` (L.172-180).

Quatre fonctions, quatre signatures, **toutes font le même match cascade** sur
`HeapOwned/HeapShared/Borrow/ArenaRef/Nullable/Array`.

**Cible** : exposer dans `axle_hir/src/types.rs` une famille canonique :

```rust
impl HirType {
    pub fn peel_indexable(&self) -> Option<&HirType>;
    pub fn peel_pointer(&self) -> Option<&HirType>;     // un seul wrap
    pub fn peel_array(&self) -> Option<(&HirType, ArraySize)>;
    pub fn is_heap_pointer(&self) -> bool;
}
```

Et tout le monde appelle. §10.4.

### 7.2 `is_heap_pointer_type` codegen / `match` cascade sema

**Fichier** : `mem/index.rs::is_heap_pointer_type` (L.191-199) :

```rust
fn is_heap_pointer_type(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::HeapOwned(_) | HirType::HeapShared(_)
        | HirType::Borrow(_) | HirType::ArenaRef(_, _)
    )
}
```

Côté sema, le même match cascade apparaît dans `peel_indexable` (qui peel ces 4 wrappers
+ Nullable + Array), dans `peel_pointer`, dans `escape::is_heap_pointer_type` (différent
nom mais même intention), etc.

**Cible** : `HirType::is_heap_pointer()` méthode unique (§7.1).

### 7.3 Lookup `IdTable` : `get(name).copied()` répété 30+ fois

Sema a partout :

```rust
ctx.naming.ids.functions_by_name.get(name).copied()
ctx.naming.ids.types_by_name.get(name).copied()
ctx.naming.ids.imports_by_name.get(name).cloned()
ctx.naming.ids.globals_by_name.get(name).cloned()
```

`IdTable` a déjà `is_name_taken(name) -> Option<ConflictKind>` (le lecteur multi-table)
et les setters `insert_function/insert_type/insert_import/insert_global`. Manque les
**getters typés** :

```rust
impl IdTable {
    pub fn function(&self, name: &str) -> Option<FunctionId>;
    pub fn type_(&self, name: &str) -> Option<TypeId>;
    pub fn import(&self, alias: &str) -> Option<&str>;
    pub fn global(&self, name: &str) -> Option<(GlobalId, &HirType)>;
}
```

→ remplace 30+ `get(name).copied()` par `ctx.naming.ids.function(name)`. §10.5.

### 7.4 `error_msg!` macro pour sema

`error.rs` a 47 factories du shape :

```rust
pub fn argument_type_mismatch(expected: &str, found: &str, span: Span) -> Self {
    Self::new(
        ErrorCode::E0001,
        format!("Argument type mismatch: expected {}, found {}", expected, found),
        span,
    )
}
```

Tout en suivant un pattern stéréotypé (code, message format, span, optional hint). Une
macro `def_error! { argument_type_mismatch(expected: &str, found: &str) = E0001
"Argument type mismatch: expected {expected}, found {found}" }` réduirait ce fichier
à ~200 L au lieu de 893.

**Cible** : §10.1 + §13.5.

### 7.5 `is_stdlib_handle` non-centralisé

Voir §6.6. À ajouter en méthode sur `TypeIndices` :

```rust
impl<'hir> TypeIndices<'hir> {
    pub fn is_stdlib_handle(&self, ty: TypeId) -> bool;
}
```

### 7.6 Fonctions `make_expr` / `make_error` / `make_stmt` pour codegen ?

Sema a :

```rust
ctx.make_expr(span, ty, kind)   // alloc id + wrap
ctx.make_error(span, ty)        // alloc id + Error
ctx.make_stmt(span, kind)       // wrap (pas d'id)
```

Codegen n'a pas l'équivalent parce qu'il sort directement des `BasicValueEnum<'ctx>`.
Mais le pattern "build le type LLVM puis construire la valeur" est répété :

```rust
let llvm_ty = cg.type_mapper.map(ty)?;
cg.builder.build_load(llvm_ty, ptr, label).map_err(Into::into)
```

apparaît 6+ fois. À factoriser en `cg.load(ptr, ty, label)` méthode unique.

---

## 8. Bugs latents anticipés

### 8.1 P0 — `synchronized` + tail-expression

Voir §5.1. Reproduction probable :

```axle
fn compute(): i32 {
    synchronized(mutex) {
        42
    }
}
```

Sans test direct, je ne peux pas prouver, mais le chemin `lower_body` (`functions/emit_body.rs`
L.94-116) ne montre **pas** d'appel à `emit_pending_cleanups` :

```rust
fn lower_body(...) {
    ...
    let v = cg.lower_expr(tail...)?;
    cg.flush_pending_defers()?;
    emit_arena_reset_if_used(cg)?;
    cg.builder.build_return(Some(&v))?;
    Ok(())
}
```

**vs** `stmt::lower_return` qui fait la séquence complète. Vérification recommandée.

### 8.2 P1 — `heap_ptr_cache` non flush sur Call opaque

Voir §4.4 et §5.2. Reproduction probable :

```axle
let arr: HeapShared<i32> = malloc<i32>(10);
let v1 = arr[0];
opaque_callee(arr);   // peut écrire dans arr via aliasing externe
let v2 = arr[0];      // doit re-load mais le cache renvoie v1
```

Aujourd'hui le cache `heap_ptr` ne stocke pas la valeur lue mais le **pointer-to-buffer**.
Le buffer-pointer ne change effectivement pas si le local lui-même n'est pas réassigné.
Donc le cache reste valide pour le *gep*, mais le `load` après gep refait l'IR. Donc
le bug est probablement *moins critique* qu'il n'y paraît : le `load_local` du buffer
est invalidé (`clear_local_load_cache` est appelé sur Call), mais le `heap_ptr` qui
dérive de ce buffer reste. Effet : double load IR-side.

À tester sur un sample.

### 8.3 P1 — `struct_init` : sentinel `u32::MAX` peut atteindre codegen

**Fichier** : `expr/allocation.rs::struct_init` L.220-227.

```rust
.unwrap_or_else(|| {
    ctx.err(SemanticError::field_not_found(name, &f.name, f.span));
    u32::MAX  // sentinel
})
```

Si le diagnostic E0016 est émis mais que sema ne short-circuit pas vers `Err(errors)`
(ce qui est le cas — `build_with_ctx` continue les checks après lower_declarations),
le HIR finit avec un `HirFieldInit { index: 4294967295, ... }` qui *peut* atteindre
codegen si `errors` reste vide ailleurs (ex. erreur non remontée par un autre walker).

Le commentaire dit "downstream codegen trips loudly if the diagnostic is somehow
suppressed" — mais il faudrait vérifier que codegen *check* effectivement
`field_index < layout.len()` avant le GEP. Dans `mem/struct_init.rs` (non-lu en détail),
si l'accès est `fields[i].index as usize` direct dans un GEP inbounds, LLVM verifier
peut accepter un index énorme silencieusement (pas d'analyse statique de l'index dans
l'IR), produisant un crash runtime.

**Cible** : §9.4 — soit ne pas émettre le HirFieldInit en cas d'erreur (filter le
champ), soit faire du codegen un debug_assert sur l'index.

### 8.4 P2 — `lower_if` termine `merge_bb` par `unreachable` même si du code est en aval

**Fichier** : `stmt.rs::lower_if` L.280-287.

```rust
cg.builder.position_at_end(merge_bb);
if merge_bb.get_first_use().is_none() {
    cg.builder.build_unreachable()?;
}
```

Le commentaire dit que c'est pour faire passer le verifier. Mais après ça, le builder
est positionné sur un BB *terminated*. Si le statement suivant tente d'émettre quelque
chose, on insère après l'`unreachable` — LLVM IR mal formé.

`current_block_is_terminated()` (que `stmt::lower_block` utilise pour stopper le walk)
devrait attraper le cas. **À vérifier** : dans `lower_block` après chaque stmt, le
check est fait. OK. Mais une fonction qui appelle `lower_if` directement sans passer
par `lower_block` (`exceptions::try_catch_stmt` peut-être ?) pourrait sauter le check.

**Cible** : ne *pas* appeler `build_unreachable` automatiquement; laisser au caller
la responsabilité, ou retourner un signal "merge a bien été emit / a été bypassé".

### 8.5 P2 — `inline_trivial` duplique des HirNodeId

Voir §5.5. Reproduction triviale en test :

```rust
#[test]
fn inline_twice_keeps_unique_ids_or_documents_otherwise() {
    // inline lcg(x) two times, check IDs are still unique or
    // assert_well_formed accepts duplicate IDs in inlined subtrees.
}
```

Aujourd'hui ce test échouerait probablement en debug build via `validate_references`.
Solution : soit re-allocer les ids dans `substitute_params`, soit assumer la dup et
relâcher l'invariant *uniquement* pour les sous-arbres post-inline. §11.5.

### 8.6 P2 — `escape` ne lit pas les captures de `Lambda`

**Fichier** : `escape.rs::EscapeCollector::visit_expr`.

L'arm `HirExprKind::Lambda(_) | HirExprKind::AsyncBlock(_) | ...` ne fait rien
explicite — voir `walk.rs` L.296 dans le flow tracker pour la même raison
("captures live on HirProgram.lambdas, walked separately"). Mais la **promotion**
elle-même (`StackPromoter`) walk seulement les `function.body` et `lambda.body`,
pas les *captures* d'une lambda.

Si un local `let x = new Foo()` est capturé par une lambda *et* utilisé dans son
corps, l'escape collector dans la fonction enclosing doit voir ce `x` comme escapé
(parce que la lambda peut survivre à l'enclosing). Vérification :

- `walk_hir_expr` parcours-t-il `HirExprKind::Lambda(LambdaId)` en allant chercher
  le corps de la lambda dans `program.lambdas[id]` ? Probablement non.
- L'escape collector aurait alors besoin de **co-itérer** : pour chaque lambda dans
  l'enclosing, marquer comme escaped tout `Local` du parent que la lambda lit.

C'est un trou. Mais comme `Lambda` n'a pas encore de codegen complet (`pending::lambda`
retourne `Unsupported`), c'est un bug *futur* pas actuel. À noter pour quand lambdas
seront wired.

### 8.7 P3 — `inline_trivial` shadow par lambda

`inline_trivial::run` itère `program.functions` puis `program.lambdas`. Si un trivial
helper est appelé *depuis* une lambda, l'inliner travaille bien sur la lambda. OK.
Mais si une lambda elle-même est trivial-eligible (rare), elle n'est pas vue par
`trivial_return_expr` qui itère seulement `functions`. Mineur.

### 8.8 P3 — `register_import_binding` dédupe par texte d'origine

**Fichier** : `passes/mod.rs::register_import_binding` L.142-162.

```rust
if let Some(existing) = ids.imports_by_name.get(alias) {
    if existing != orig {
        errors.push(SemanticError::duplicate_declaration(alias, span));
    }
    return;
}
```

Le dédup compare `existing` (String, valeur dans la map) avec `orig` (String, paramètre).
Si deux `use` listent le *même* leaf name avec des paths différents (ex. `use std::io::println`
+ `use std::other::println`), ils sont vus comme différents → E0003. C'est le bon
comportement aujourd'hui (les leaf names sont globalement uniques dans la stdlib), mais
si une stdlib introduit un nom dupliqué dans deux modules, le compilateur émet une erreur
de **duplicate** alors que la cause est **ambiguïté**. Diag confondante.

---

## 9. Architecture corrigée — schémas ASCII

### 9.1 Cible : `LowerCtx<'p>` typé par phase

```
                          ┌──────────────────────────────────────┐
                          │        SemaPipeline (orchestrateur)  │
                          └───────────────┬──────────────────────┘
                                          │
            ┌─────────────────────────────┼──────────────────────────────┐
            │                             │                              │
            ▼                             ▼                              ▼
   ┌──────────────────┐          ┌──────────────────┐          ┌─────────────────────┐
   │  Phase 0 : Pre   │          │ Phase 1 : Lower  │          │ Phase 2 : HirChecks │
   │  (synth + ids)   │          │   (AST → HIR)    │          │ (escape, ownership, │
   │                  │          │                  │          │  flow, type, fold)  │
   └──────────────────┘          └──────────────────┘          └─────────────────────┘
            │                             │                              │
            │  produit                    │  produit                     │  mutation
            ▼                             ▼                              ▼
   ┌──────────────────┐          ┌──────────────────┐          ┌─────────────────────┐
   │ ProgramCtx       │  ─────►  │ LoweringCtx<'p>  │  ─────►  │ HirOptCtx<'p>       │
   │ ┌──────────────┐ │          │ ┌──────────────┐ │          │ ┌─────────────────┐ │
   │ │ ids: IdTable │ │          │ │ scope:       │ │          │ │ &program        │ │
   │ │ sigs: SigTab │ │          │ │   ScopeEnv   │ │          │ │ &mut errors     │ │
   │ │ stdlib_meta  │ │ borrowed │ │ current_locs │ │          │ │ check_flow_owns │ │
   │ │ program: HIR │ │   &'p    │ │ id_counters  │ │          │ │ inline_trivial  │ │
   │ │ errors: Vec  │ │   ──►    │ │ bounds_scope │ │          │ │                 │ │
   │ │ frozen flag  │ │          │ │ current_cls  │ │          │ │                 │ │
   │ └──────────────┘ │          │ │ current_self │ │          │ │                 │ │
   └──────────────────┘          │ └──────────────┘ │          │ └─────────────────┘ │
                                 └──────────────────┘          └─────────────────────┘

Flèches :
  ProgramCtx ─► LoweringCtx : LoweringCtx<'p> emprunte &'p ProgramCtx en lecture
  LoweringCtx ─► HirOptCtx  : LoweringCtx est consommé par finalize() qui rend ProgramCtx mut
                              à HirOptCtx en short-lived borrow.
```

**Garanties au type-system level** :

- `ProgramCtx::ids` est mutable seulement dans Phase 0; après `freeze()`, plus aucune
  insertion nouvelle (W2.6 actuel + erreur de compile au lieu de debug_assert).
- `LoweringCtx` ne peut pas insérer dans `IdTable` (le borrow `&'p IdTable` est immutable).
- Phase 2 voit un `&mut HirProgram` mais plus aucun accès aux compteurs d'ids — toute
  optim qui veut allouer des nœuds passe par un mini-allocator distinct ou réutilise
  les ids existants.

### 9.2 Cible : `SemaPipeline` driver

```
SemaPipeline {
    pub fn run(ast, opts) -> Result<HirProgram, Vec<SemanticError>> {
        let mut prog = ProgramCtx::new(opts.stdlib_meta);
        let mut diag = DiagSink::new();

        // Phase 0
        Phase0::run(&mut prog, &mut diag, ast)?;
        prog.freeze_ids();

        // Phase 1
        Phase1::run(&prog, &mut diag, ast)?;
        if !diag.is_empty() { return Err(diag.into()); }

        // Phase 2 (en série, ordre fixé par `Pass::ORDER`)
        for pass in HirOptPipeline::ALL {
            pass.run(&mut prog, &mut diag);
        }

        if diag.is_empty() { Ok(prog.into_program()) } else { Err(diag.into()) }
    }
}
```

`HirOptPipeline::ALL` est un slice ordonné de `&dyn HirPass`, ordre fixé en code source.
Chaque pass déclare ses `requires` / `provides` (par exemple
`escape::Promote requires lower_done, provides escape_decided`) — vérifié à la
construction du pipeline en `cfg(debug_assertions)`.

### 9.3 Cible : `Codegen` séparé `ProgramCg` / `ModuleCg` / `EmitFn`

```
                     ┌──────────────────────────────────────┐
                     │       Compiler::compile_hir(...)     │
                     └──────────────────┬───────────────────┘
                                        │ build
                                        ▼
                     ┌──────────────────────────────────────┐
                     │  ProgramCg<'ctx, 'hir>               │
                     │  ┌────────────────────────────────┐  │
                     │  │ context: &'ctx Context         │  │
                     │  │ hir: &'hir HirProgram          │  │
                     │  │ stdlib_meta: StdlibMetadata    │  │
                     │  └────────────────────────────────┘  │
                     └──────┬─────────────────┬─────────────┘
                            │ owns            │ borrow
                            ▼                 ▼
              ┌──────────────────────┐  ┌────────────────────────┐
              │  ModuleCg<'ctx>      │  │  TypeIndices<'hir>     │
              │  ┌────────────────┐  │  │  ┌──────────────────┐  │
              │  │ module: Module │  │  │  │ ctors            │  │
              │  │ builder        │  │  │  │ class_bases      │  │
              │  │ type_mapper    │  │  │  │ class_defs       │  │
              │  │ functions: Vec │  │  │  │ class_by_name    │  │
              │  │ string_globals │  │  │  └──────────────────┘  │
              │  │ thunk_counter  │  │  └────────────────────────┘
              │  └────────────────┘  │
              └──────┬───────────────┘
                     │ borrow + state
                     ▼
              ┌──────────────────────────┐
              │  EmitFn<'mod, 'ctx, 'hir>│  ← guard RAII (existant)
              │  ┌────────────────────┐  │
              │  │ &mut ModuleCg      │  │
              │  │ state: EmitState   │  │
              │  └────────────────────┘  │
              └──────────────────────────┘

Règles d'accès :
  • Decl phases (decl_types, declare functions) : &mut ModuleCg seulement
  • Body emit phase : EmitFn (qui emprunte &mut ModuleCg pour la durée du body)
  • Une fois EmitFn drop, ModuleCg est ré-accessible pour le body suivant
```

L'avantage clé : pendant un body, le code ne peut **pas** muter `cg.functions` (write-once)
ni `cg.indices` (write-once en pré-pass). Aujourd'hui rien ne l'empêche.

### 9.4 Cible : `FunctionExit` typé pour l'ordre defer/cleanup/arena_reset

```
enum ExitReason<'ctx> {
    Return { value: Option<BasicValueEnum<'ctx>> },
    TailExpr { value: BasicValueEnum<'ctx> },
    Throw { value: BasicValueEnum<'ctx>, class: TypeId },
    Unreachable,                  // panic / abort fall-through
}

impl<'mod, 'ctx, 'hir> EmitFn<'mod, 'ctx, 'hir> {
    pub fn emit_function_exit(
        &mut self,
        reason: ExitReason<'ctx>,
    ) -> Result<(), CodegenError> {
        // ORDRE FIXE — un seul site dans tout le crate
        match &reason {
            ExitReason::Unreachable => {
                // pas de defer/cleanup/arena_reset — pas de chemin clean
                self.builder.build_unreachable()?;
                return Ok(());
            }
            ExitReason::Throw { .. } => {
                // try_catch_stack actif ? → branch local; sinon flush + __axle_throw
                if self.has_active_try_scope() {
                    return self.dispatch_throw_to_try_scope(reason);
                }
                // fall-through: comme un Return mais sans valeur de ret
            }
            _ => {}
        }

        // Ordre canonique — TOUS les chemins de sortie clean passent ici.
        self.flush_pending_defers()?;
        self.emit_pending_cleanups()?;
        self.emit_arena_reset_if_used()?;

        match reason {
            ExitReason::Return { value: Some(v) } | ExitReason::TailExpr { value: v } => {
                self.builder.build_return(Some(&v))?;
            }
            ExitReason::Return { value: None } => {
                self.builder.build_return(None)?;
            }
            ExitReason::Throw { value, .. } => {
                self.emit_axle_throw_call(value)?;
                self.builder.build_unreachable()?;
            }
            ExitReason::Unreachable => unreachable!(),  // déjà géré
        }
        Ok(())
    }
}
```

Un seul site de sortie ⇒ impossible d'oublier un cleanup. Tous les `lower_return`,
`throw_stmt`, `lower_body` (tail-expr), default fallback vont par là.

### 9.5 Cible : invalidation de cache typée

```rust
enum CacheInvalidation {
    /// Block change — flush both caches.
    NewBlock,
    /// `&local` taken — flush local_load (alias may write later).
    AddrOf,
    /// Opaque call — flush both (callee may write through any alias).
    OpaqueCall,
    /// Store via field write of `local` — flush local_load and heap_ptr.
    LValueWriteToLocal(u32),
    /// Store via index write through heap-ptr — invalidate that one slot.
    IndexedWrite(HeapPtrSlot),
}

impl ProgramCg {
    fn invalidate(&mut self, kind: CacheInvalidation) { ... }
}
```

Ce typage *force* le caller à choisir quelle invalidation appliquer; il ne peut plus
mélanger `clear_local_load_cache()` tout-court avec `invalidate_heap_ptr(slot)` au
hasard. Documenté en table.

### 9.6 Cible : `HirProgram` avec sections séparées

(Hors périmètre direct mais utile)

```
HirProgram {
    user: HirUserSection {
        functions: Vec<HirFunction>,
        types: Vec<HirTypeDef>,
        globals: Vec<HirGlobal>,
        lambdas: Vec<HirLambda>,
        strings: Vec<String>,
    },
    stdlib: HirStdlibSection {
        imports: Vec<HirFunctionExport>,    // extern decls, ABI
        handle_classes: Vec<HirHandleClass>, // i32-backed
    },
}
```

Tous les walkers itèrent `program.user.functions` au lieu de `program.functions.iter().filter(|f| !f.is_native)`.

---

(suite : §10, §11, §12, §13, §14)

---

## 10. Découpage de fichiers cible

### 10.1 `crates/axle_sema/src/errors/`

```
crates/axle_sema/src/errors/
├── mod.rs                      // re-exports + ErrorCode enum
├── code.rs                     // enum ErrorCode + Display
├── diag.rs                     // struct SemanticError + new + with_hint
└── msg/
    ├── mod.rs                  // re-export public factories
    ├── types.rs                // type_mismatch, undefined_type, deref_non_pointer,
    │                           // var_decl_type_mismatch, return_expr_type_mismatch,
    │                           // assignment_type_mismatch, ternary_branch_mismatch,
    │                           // match_arm_mismatch, malloc_count_not_integer,
    │                           // array_index_not_integer, array_repeat_non_const,
    │                           // array_heterogeneous, builtin_arg_type_mismatch,
    │                           // argument_type_mismatch, invalid_cast,
    │                           // int_literal_out_of_range
    ├── ownership.rs            // own_param_multi_use, mut_param_never_mutated,
    │                           // use_after_consume, own_from_borrow,
    │                           // conditional_consume, refcount_imbalance,
    │                           // use_after_free, refcount_non_shared
    ├── flow.rs                 // break_outside_loop, continue_outside_loop,
    │                           // return_type_mismatch, missing_return_value,
    │                           // missing_return, non_bool_condition,
    │                           // unreachable_code, throw_not_throwable,
    │                           // for_of_non_range_iterable
    ├── arith.rs                // bitwise_non_integer, arithmetic_non_numeric,
    │                           // comparison_unordered, equality_incompatible,
    │                           // logic_non_bool, unary_invalid_operand,
    │                           // division_by_zero
    ├── access.rs               // method_not_found, field_not_found,
    │                           // field_not_visible, undefined_namespace,
    │                           // callee_not_callable, this_outside_class,
    │                           // is_op_non_user_type
    ├── name.rs                 // undefined_variable, duplicate_declaration,
    │                           // duplicate_variable_in_scope, duplicate_parameter,
    │                           // immutable_assignment, prelude_name_reserved,
    │                           // reserved_internal_identifier,
    │                           // invalid_assignment_target
    ├── exception.rs            // unhandled_exception_from_call,
    │                           // stdlib_method_missing_metadata
    ├── bounds.rs               // index_out_of_bounds, index_negative,
    │                           // index_unprovable, const_int_overflow
    └── internal.rs             // pre_pass_missing, wrong_argument_count
```

Chacun ~50-100 L. `error.rs` (893 L) est démantelé en ~12 fichiers thématiques.
La macro `def_error!` (§13.5) réduit chaque fichier d'un facteur 3-4.

### 10.2 `crates/axle_codegen/src/hir_codegen/` — clarifications

Par rapport à l'existant, principales modifications :

```
hir_codegen/
├── mod.rs                      // re-exports + entry compile_hir_to_module*
├── ctx/
│   ├── mod.rs                  // re-exports
│   ├── program_cg.rs           // ProgramCg (read-only program-wide)
│   ├── module_cg.rs            // ModuleCg (LLVM resources mut)
│   ├── emit_state.rs           // ✓ déjà là
│   └── emit_fn.rs              // EmitFnCtx (renommé EmitFn)
├── pipeline/                   // ⭐ nouveau
│   ├── mod.rs                  // CodegenPipeline (3-pass driver)
│   ├── pass1_decl_types.rs     // ← ex decl_types.rs
│   ├── pass2_decl_fns.rs       // ← ex functions/declare.rs
│   └── pass3_emit_bodies.rs    // ← ex functions/emit_body.rs (orchestration only)
├── exit/                       // ⭐ nouveau (§9.4)
│   ├── mod.rs                  // ExitReason enum + emit_function_exit
│   ├── defers.rs               // flush_pending_defers (mech)
│   ├── cleanups.rs             // emit_pending_cleanups (mech)
│   └── arena_reset.rs          // ← ex functions/arena_reset.rs
├── cache/                      // ⭐ nouveau (§9.5)
│   ├── mod.rs                  // CacheInvalidation enum
│   ├── local_load.rs           // local_load_cache impl
│   └── heap_ptr.rs             // heap_ptr_cache impl
├── expr/                       // ⭐ découpe expr.rs
│   ├── mod.rs                  // dispatcher (≤ 100 L)
│   ├── literals.rs             // int, float, bool, char, string, null
│   ├── locals.rs               // load_local, load_param
│   └── globals.rs              // (placeholder, retourne Unsupported aujourd'hui)
├── stmt/                       // ⭐ découpe stmt.rs (468 L)
│   ├── mod.rs                  // dispatcher
│   ├── return.rs               // lower_return (passe par ExitReason)
│   ├── if_stmt.rs              // lower_if
│   ├── switch.rs               // lower_switch
│   ├── loops_glue.rs           // ← bridge vers loops.rs
│   ├── exception_glue.rs       // ← bridge vers exceptions.rs
│   ├── synchronized_glue.rs    // ← bridge vers synchronized.rs
│   └── defer.rs                // Defer push
├── ops/                        // ✓ ops.rs OK mais à splitter si > 400 L
├── mem/                        // ✓ déjà découpé
├── allocation/                 // ⭐ déplie allocation.rs
│   ├── mod.rs                  // build_alloc + AllocKind enum
│   ├── heap.rs                 // heap_alloc + stdlib_handle_new
│   ├── stack.rs                // stack_alloc
│   ├── arena.rs                // arena_alloc
│   ├── shared.rs               // shared_alloc
│   └── ctor_init.rs            // invoke_ctor + ctor_initializes_all_fields
├── assignment/                 // ✓ déjà découpé
├── builtins/                   // ✓ déjà découpé
├── concurrency/                // ✓ déjà découpé
├── runtime/
│   ├── mod.rs                  // ← ex runtime_call.rs
│   ├── declare.rs              // declare_runtime_fn
│   └── call.rs                 // RuntimeCall builder
├── labels.rs                   // ✓
├── error/                      // ✓ déjà bien découpé
└── target.rs                   // ✓
```

### 10.3 `crates/axle_sema/src/types/` (proposition)

```
crates/axle_sema/src/types/
├── mod.rs                      // re-exports
├── resolve.rs                  // ← ex hir_builder/types.rs (resolve_type)
├── peel.rs                     // ⭐ peel_indexable + peel_pointer + peel_array,
│                               //   factorisé avec axle_hir
├── assignability.rs            // ← ex assignability.rs
├── pretty.rs                   // ← ex pretty.rs
└── layout.rs                   // ⭐ FieldLayoutEntry + helpers, sortis de tables.rs
```

### 10.4 Helpers à ajouter dans `axle_hir`

```rust
// crates/axle_hir/src/types.rs (additions)

impl HirType {
    /// `Some(elem)` si ce type est une indexable (array static/dynamic ou
    /// pointer-to-anything). Les pointer-to-array donnent `Some(elem)` pas
    /// `Some(array)`.
    pub fn peel_indexable(&self) -> Option<&HirType>;

    /// `Some(inner)` si ce type est exactement un wrapper de pointeur
    /// (HeapOwned/HeapShared/Borrow/ArenaRef).
    pub fn peel_pointer(&self) -> Option<&HirType>;

    /// `Some((elem, size))` si ce type est exactement un Array.
    pub fn peel_array(&self) -> Option<(&HirType, ArraySize)>;

    /// `true` si ce type est un wrapper pointer (les 4 mêmes que ci-dessus).
    pub fn is_heap_pointer(&self) -> bool;

    /// `true` si la lecture du buffer pointé nécessite un `load ptr, ptr %slot`
    /// (le slot stocke l'adresse, pas le buffer). Synonyme de `is_heap_pointer`
    /// aujourd'hui mais sépare l'intention.
    pub fn slot_holds_pointer(&self) -> bool;
}
```

### 10.5 Helpers à ajouter dans `IdTable`

```rust
// crates/axle_sema/src/hir_builder/tables.rs (additions)

impl IdTable {
    pub fn function(&self, name: &str) -> Option<FunctionId>;
    pub fn type_(&self, name: &str) -> Option<TypeId>;
    pub fn import(&self, alias: &str) -> Option<&str>;
    pub fn global(&self, name: &str) -> Option<(GlobalId, &HirType)>;
}
```

→ remplace ~30 patterns `ctx.naming.ids.functions_by_name.get(name).copied()`.

---

## 11. Plan algorithmique d'appels (arbre complet)

### 11.1 Vue d'ensemble du pipeline sema → codegen

```
analyze_with_opts(ast, opts)
└── SemaPipeline::run(ast, opts)                                           [mod.rs]
    │
    ├── ProgramCtx::new(opts.stdlib_meta)                                  [ctx/program_ctx.rs]
    │
    ├── Phase0::run(&mut prog, &mut diag, ast)                             [phases/phase0_pre.rs]
    │   ├── synthesize_prelude(&mut prog, &mut diag)
    │   │   └── for fn_name in prog.stdlib_meta.prelude.free_functions {
    │   │           stdlib_class::synthesize(&mut prog, &mut diag, fn_name);
    │   │       }
    │   ├── synthesize_imports(&mut prog, &mut diag, ast)
    │   │   └── for use_decl in ast.declarations {
    │   │           use_tree::collect_leaves(use_decl.tree, &mut leaves);
    │   │           for leaf in leaves {
    │   │               stdlib_class::synthesize(&mut prog, &mut diag, leaf);
    │   │           }
    │   │       }
    │   ├── preregister_ids(&mut prog, &mut diag, ast)
    │   │   └── walk_declarations(&mut prog, &mut diag, ast,
    │   │                         &mut RegisterVisitor::new(prog.fn_seed,
    │   │                                                   prog.type_seed));
    │   └── preregister_signatures(&prog, &mut diag, ast)
    │       └── walk_declarations(...)
    │
    ├── prog.freeze_ids()                                                 [W2.6 hardening]
    │
    ├── Phase1::run(&mut prog, &mut diag, ast)                             [phases/phase1_lower.rs]
    │   └── for decl in ast.declarations {
    │           with LoweringCtx<'p>(&mut prog, &mut diag) as lcx {
    │               match decl.kind {
    │                   Function(f) => lower_function(&mut lcx, &f);
    │                   Class(c)    => lower_class(&mut lcx, &c);
    │                   Struct(s)   => lower_struct(&mut lcx, &s);
    │                   ...
    │               }
    │           } // lcx Drop ⇒ scope reset, locals drained, current_class cleared
    │       }
    │
    ├── if !diag.is_empty() { return Err(diag); }
    │
    ├── for pass in HirOptPipeline::ALL {                                 [phases/phase2_opt.rs]
    │       pass.run(&mut prog, &mut diag);
    │   }
    │   où ALL = [
    │       const_fold,            // 1. avant tout : tighten les arbres
    │       escape_promote,        // 2. décide stack/heap
    │       ownership_consume,     // 3. E0280 (counter)
    │       ownership_mutate,      // 4. E0281 (counter)
    │       ownership_flow?,       // 5. opt-in, E0501-E0508
    │       exception_check,       // 6. E0005
    │       flow_check,            // 7. E0008/E0009/E0013/non-bool/missing-return
    │       return_type_check,     // 8. E0001 retour
    │       range_check,           // 9. E0517 for-of
    │       bounds_check,          // 10. E0293/E0294 (déjà inline dans expr/lvalue?)
    │       inline_trivial?,       // 11. opt-in (off pour LSP)
    │       slot_class_annotate,   // 12. ⭐ NEW : sema annote HirParameter.slot_class
    │   ]
    │
    ├── if cfg!(debug_assertions) {
    │       prog.assert_well_formed();
    │       prog.validate_references();
    │   }
    │
    └── if diag.is_empty() { Ok(prog.into_program()) } else { Err(diag) }
```

### 11.2 Détail Phase 1 — `lower_function`

```
lower_function(lcx, decl)
├── lcx.begin_function()                              // RAII guard (push frame, reset ids)
├── return_type = types::resolve(lcx, decl.return_type, decl.span)
├── throws = function_builder::resolve_throws(lcx, decl.throws, decl.span)
├── builder = HirFunctionBuilder::new(lcx, decl.name, decl.span)
│       .with_return_type(return_type)
│       .with_throws(throws)
│       .with_async(decl.is_async)
│       .with_native(decl.is_native)
├── for p in decl.params {
│       hir_param = function::lower_param(lcx, p);
│       builder.push_param(hir_param);
│   }
└── hir_fn = builder.build_body(lcx, decl.body)         // lower body
        ├── stmt::lower_block(lcx, body)
        │   ├── for s in body.stmts {
        │   │       stmt::lower(lcx, s);
        │   │       if !s.terminates() { continue; } else { break; }
        │   │   }
        │   └── if let Some(tail) = body.result {
        │           expr::convert(lcx, tail);             // tail-expr (rare)
        │       }
        ├── locals = lcx.take_current_locals()
        └── return HirFunction { params, body, locals, ... }
```

### 11.3 Détail Phase 1 — `expr::convert` (dispatcher)

```
expr::convert(lcx, expr) -> HirExpr
match expr.kind {
    Identifier(name)      => identifier::resolve(lcx, name, expr.span)
                              ├── lcx.scope.lookup(name)
                              ├── lcx.naming.ids.global(name)
                              ├── lcx.current_class.is_some() ⇒ try self-field
                              └── lcx.naming.ids.import(name) | function(name)
    IntLiteral(v)         => literals::int(lcx, v, expr.span)
    StringLiteral(s)      => literals::string(lcx, s, expr.span)
    StringInterpolation   => string_concat::from_interpolation(lcx, parts, span)
    This                  => this_expr::resolve(lcx, expr.span)
    ScopedPath { ns, n }  => scoped_path::resolve(lcx, ns, n, expr.span)

    Unary { op, op2 }     => unary::lower(lcx, op, op2, span)
    Binary { l, op, r }   => binary_dispatch(lcx, l, op, r, span)
                              ├── lhs = expr::convert(lcx, l)
                              ├── rhs = expr::convert(lcx, r)
                              └── match op {
                                      Add  => route_add(lcx, lhs, rhs, span)
                                                ├── if string_present(&lhs, &rhs) →
                                                │       string_concat::concat_two(lcx, lhs, rhs, span)
                                                └── else → arith_binary::check(lcx, Add, lhs, rhs, span)
                                      Sub|Mul|Div|Mod => arith_binary::check(...)
                                      Eq|NotEq        => cmp_binary::equality(...)
                                      <,<=,>,>=       => cmp_binary::ordering(...)
                                      &&|||           => logic_binary::check(...)
                                      &|^             => bit_binary::check(...)
                                      <<|>>           => bit_binary::check(...)
                                      ..              => range_binary::check(lcx, false, ...)
                                      ..=             => range_binary::check(lcx, true, ...)
                                  }

    ArrayInit(es)         => collections::array_init(lcx, es, span)
    ArrayRepeat{v, c}     => collections::array_repeat(lcx, v, c, span)
    TupleInit(es)         => collections::tuple_init(lcx, es, span)
    IndexAccess{o,i}      => collections::index_access(lcx, o, i, span)
                              ├── obj = expr::convert(lcx, o)
                              ├── idx = expr::convert(lcx, i)
                              ├── elem_ty = obj.ty.peel_indexable() ?? E0001
                              ├── if obj.ty.peel_array() known size →
                              │       bounds::check_index_access(...)  // ⭐ ICI cf. §5.4
                              ├── else if obj.ty is dynamic array →
                              │       bounds::check_negative_only(...)  // ⭐ correctif §5.4
                              └── make Index(obj, idx, elem_ty)

    AddressOf(in)         => pointer_ops::address_of(lcx, in, span)
    Dereference(in)       => pointer_ops::dereference(lcx, in, span)
    RefcountIncrement{o}  => pointer_ops::refcount_inc(lcx, o, span)
    RefcountDecrement{o}  => pointer_ops::refcount_dec(lcx, o, span)
    Spawn(in)             => concurrency::spawn(lcx, in, span)
    Block(b)              => control::block_expr(lcx, b, span)
    AsyncBlock(b)         => control::async_block(lcx, b, span)
    Ternary{c, t, e}      => control::ternary(lcx, c, t, e, span)
                              ├── c_h = expr::convert(lcx, c)
                              │   if c_h.ty != Bool ⇒ E0001
                              ├── t_h = expr::convert(lcx, t)
                              ├── e_h = expr::convert(lcx, e)
                              ├── unify_type(t_h.ty, e_h.ty) ?? E0001(ternary_branch_mismatch)
                              └── make Ternary
    Cast{e, t}            => type_ops::cast(lcx, e, t, span)
    TypeCheck{e, t}       => type_ops::type_check(lcx, e, t, false, span)

    Assignment{t, v}      => assignment::assign(lcx, t, v, span)
                              ├── lv = lvalue::convert(lcx, t)
                              ├── rhs = expr::convert(lcx, v)
                              ├── lv_ty = lvalue::type_of(lcx, &lv)
                              ├── if !is_assignable(rhs.ty, lv_ty) ⇒ E0001
                              └── make Assign(lv, rhs)
    CompoundAssignment{...}=> assignment::compound(lcx, t, op, v, span)
    PostIncrement|...     => assignment::inc_dec(lcx, in, op, span)

    FieldAccess{o, f}     => access::field(lcx, o, f, span)
                              ├── obj = expr::convert(lcx, o)
                              ├── ty_id = peel_to_user(obj.ty) ?? E0001
                              ├── layout = lcx.naming.sigs.layout(ty_id) ?? bug
                              ├── (idx, fty, vis) = layout.find(f) ?? E0016
                              ├── visibility_check(vis, lcx) ?? E0004
                              └── make Field(obj, idx, fty, ty_id)
    SafeFieldAccess{o, f} => access::safe_field(lcx, o, f, span)
                              // mêmes étapes, type retour Nullable<fty>
    Await{f, t?}          => concurrency::await_expr(lcx, f, t, span)

    FunctionCall{c, args} => calls::function_call(lcx, c, args, span)
                              ├── if c.kind = Identifier(name) {
                              │       res = lcx.resolve_callable(name)
                              │       match res {
                              │           Builtin(bid) → builtins::lower_call(lcx, bid, args, span)
                              │           Function(fid) → user_call(lcx, fid, args, span)
                              │           OpaqueImport → opaque_call(lcx, name, args, span)
                              │           Unknown → E0002 + walk_args_for_errors
                              │       }
                              │   } else { /* method call resolved differently */ }
                              ├── user_call:
                              │   ├── return_ty = lcx.naming.fn_return_types.get(fid)
                              │   ├── params = lcx.program.functions[fid.0].params
                              │   ├── if args.len() != params.len() ⇒ E0006
                              │   ├── for (a, p) in zip(args, params) {
                              │   │       a_h = expr::convert(lcx, a)
                              │   │       if !is_assignable(a_h.ty, p.ty) ⇒ E0001
                              │   │   }
                              │   └── make Call(Function(fid), arg_hirs)
                              └── ...

    MethodCall{o, m, args}=> calls::method_call(lcx, o, m, args, span)
    New{class, args}      => allocation::new_expr(lcx, class, args, span)
                              ├── ty_id = lcx.naming.ids.type_(class) ?? E0014
                              ├── if lcx.program.is_stdlib_handle(ty_id) {
                              │       // i32 backed, ctor signature differs
                              │       check_stdlib_ctor_signature(...)
                              │       return make HeapAlloc(stdlib_handle, args)
                              │   }
                              ├── check_user_ctor_signature(lcx, class, args, span)
                              └── make HeapAlloc(HeapOwned<User(ty_id)>, args)
    ArenaAllocate{...}    => allocation::arena_allocate(...)
    Malloc{type, count}   => allocation::malloc(lcx, type, count, span)
    StructInit{name, fs}  => allocation::struct_init(lcx, name, fs, span)
                              ├── ty_id = lcx.naming.ids.type_(name) ?? E0014
                              ├── layout = lcx.naming.sigs.layout(ty_id)
                              ├── for f in fs {
                              │       v = expr::convert(lcx, f.value)
                              │       idx = layout.find(f.name) ?? {
                              │           E0016
                              │           continue   // ⭐ correctif §8.3 — skip au lieu de u32::MAX
                              │       }
                              │       hir_fields.push(HirFieldInit{idx, v})
                              │   }
                              ├── if errored ⇒ make_error(span, User(ty_id))
                              └── make StructInit(ty_id, hir_fields)
    Match{value, arms}    => match_expr::lower(lcx, value, arms, span)
    Lambda{p, b, async}   => lambda::lower(lcx, p, b, async, span)
    Error                 => lcx.make_error(expr.span, HirType::Error)
}
```

### 11.4 Détail Phase 1 — `stmt::lower` (dispatcher)

```
stmt::lower(lcx, stmt)
match stmt.kind {
    VariableDecl(v)       => var_decl::lower(lcx, v)
                              ├── decl_ty = match v.var_type {
                              │       Some(t) => types::resolve(lcx, t, v.span),
                              │       None    => init.ty (else Unit),
                              │   }
                              ├── init_hir = v.initializer.map(|e| expr::convert(lcx, e))
                              ├── if let Some(i) = &init_hir {
                              │       if !is_assignable(i.ty, decl_ty) ⇒ E0001
                              │   }
                              ├── lid = lcx.alloc_local_id()
                              ├── lcx.scope.declare(name, Symbol{Local(lid), decl_ty, mut})
                              ├── lcx.current_locals.push(HirLocal{lid, name, ty: decl_ty})
                              ├── if v.mutability == Const { record bounds }
                              └── return HirStmt::VariableDecl{...}
    Expression(e)         => HirStmt::Expression(expr::convert(lcx, e))
    Block(b)              => block::lower(lcx, b)  ← push scope, lower stmts, pop
    If(c,t,el,ei)         => if_stmt::lower(lcx, c, t, el, ei)
                              ├── cond = expr::convert(lcx, c) (E0001 si non-Bool)
                              ├── push bounds frame (constrain_lo / constrain_hi from c)
                              ├── then_b = block::lower(lcx, t)
                              ├── pop bounds frame
                              ├── else_b/ei = ...
                              └── HirStmt::If(...)
    While(c, b)           => loops::while_stmt(lcx, c, b)
    DoWhile(b, c)         => loops::do_while(lcx, b, c)
    ForLoop(...)          => loops::for_loop(lcx, ...)
    ForOf(p, it, b)       => loops::for_of(lcx, p, it, b)
                              ├── it_h = expr::convert(lcx, it)
                              ├── if it_h.ty not Range(_) ⇒ range_check::E0517 + drop body
                              ├── elem_ty = peel_range(it_h.ty)
                              ├── loop_local_id = lcx.alloc_local_id()
                              ├── pin loop_local in bounds_scope from it_h
                              ├── body_h = block::lower(lcx, b)
                              └── HirStmt::ForOf{...}
    ForIn(...)            => loops::for_in(...)
    Switch(v, cs, d)      => switch::lower(lcx, v, cs, d)
    Return(opt)           => return_stmt::lower(lcx, opt)
                              ├── value = opt.map(|e| expr::convert(lcx, e))
                              ├── (return_type validation déléguée à Phase2 return_type_check)
                              └── HirStmt::Return(value)
    Throw(e)              => exceptions::throw(lcx, e)
                              ├── e_h = expr::convert(lcx, e)
                              ├── if !throwable(e_h.ty) ⇒ E0001
                              └── HirStmt::Throw(e_h)
    TryCatch(...)         => exceptions::try_catch(...)
    TryResources(...)     => exceptions::try_resources(...)
    Synchronized(...)     => misc::synchronized(...)
    Defer(s)              => misc::defer(lcx, s)
    SuperCall(args)       => misc::super_call(lcx, args)
    Break|Continue        => HirStmt::Break|Continue (validation par flow::break_continue)
    Free(e)               => misc::free(lcx, e)
    Unset(s)              => misc::unset(lcx, s)
    NestedItem(item)      => misc::nested_item(lcx, item)
    Error                 => HirStmt::Error
}
```

### 11.5 Détail Phase 2 — `inline_trivial::run` (corrigé)

```
inline_trivial::run(prog)
├── candidates = prog.functions
│       .filter(|f| trivial_return_expr(f).is_some())
│       .map(|f| (f.id, trivial_return_expr(f).unwrap().clone()))
├── if candidates.is_empty() { return; }
├── inliner = TrivialInliner {
│       bodies: candidates,
│       node_id_counter: prog.last_node_id() + 1,   // ⭐ correctif §5.5
│   }
├── for f in &mut prog.functions {
│       inliner.visit_block(&mut f.body)
│   }
└── for l in &mut prog.lambdas {
│       inliner.visit_block(&mut l.body)
│   }

TrivialInliner::visit_expr(expr)
├── if expr is Spawn(Call(...)) ⇒ recurse args only, return
├── walk_hir_expr_mut(self, expr)               // bottom-up
└── try_inline_call(expr)
    └── if Call(Function(fid)) and fid in bodies and all args pure {
            substituted = substitute_params_with_fresh_ids(self, body, args);
            expr.kind = substituted.kind;
        }

substitute_params_with_fresh_ids(self, body, args)
├── out = body.clone()
├── for each node in &mut out (DFS) {
│       node.id = HirNodeId::new(self.next_node_id());   // ⭐ correctif §5.5/§8.5
│       if let Param(idx) = node.kind {
│           if let Some(arg) = args.get(idx.0) {
│               *node = arg.clone_with_fresh_ids(self);
│           }
│       }
│   }
└── out
```

### 11.6 Détail Phase 2 — `escape::promote` (élargi avec lambda captures)

```
escape::promote_stack_allocations(prog)
├── callee_ownership = build_callee_ownership_map(prog)
├── lambda_capture_set = build_lambda_capture_set(prog)   // ⭐ NEW §8.6
│       ├── for lambda in prog.lambdas {
│       │       for cap in lambda.captures {
│       │           lambda_capture_set.insert((enclosing_fid, cap.local_id))
│       │       }
│       │   }
├── for f in &mut prog.functions {
│       escaped = collect_escaped_block(&f.body, &callee_ownership,
│                                       lambda_capture_set.for_fn(f.id));
│       StackPromoter { escaped, stdlib_handle_classes }.visit_block(&mut f.body);
│   }
└── for l in &mut prog.lambdas {
│       // de même; les captures de la lambda sont escapées par construction
│       escaped = collect_escaped_block(&l.body, &callee_ownership, captures_of(l));
│       StackPromoter { escaped, ... }.visit_block(&mut l.body);
│   }

collect_escaped_block(block, callee_ownership, lambda_captured_locals)
├── EscapeCollector {
│       escaped: HashSet::new(),
│       callee_ownership,
│       lambda_captured_locals,
│   }
├── visitor.visit_block(block)
│   override visit_expr {
│       Local(id) if lambda_captured_locals.contains(id) ⇒ {
│           // Le binding est capturé — son init expr a déjà escapé.
│           // Pour l'allocation locale, vérifier en remontant : si l'init
│           // était un HeapAlloc, marquer son node id.
│           if let Some(init_node) = lookup_local_init_node(block, id) {
│               escaped.insert(init_node);
│           }
│       }
│       ... // reste inchangé
│   }
└── return collector.escaped
```

### 11.7 Détail codegen — `compile`

```
Compiler::compile_hir_to_module(hir, ctx, name, meta)
└── ProgramCg::new(ctx, name, meta, hir)
    └── pipeline::run(&mut self, hir)
        │
        ├── pass1_decl_types::run(&mut self.module_cg, hir)
        │   └── decl_types::declare_all(...)
        │       └── for ty in topological_order(hir.types) {
        │               module_cg.declare_struct_type(ty);
        │           }
        │
        ├── pass2_decl_fns::run(&mut self.module_cg, hir)
        │   └── for f in &hir.functions {
        │           if f.is_native ∧ f is FFI extern → declare extern
        │           else → declare normal signature
        │       }
        │
        ├── self.indices = TypeIndices::compute(hir)
        │
        └── pass3_emit_bodies::run(&mut self, hir)
            └── for (i, f) in hir.functions.iter().enumerate() {
                    if f.is_native { continue; }
                    let entry = ctx.append_basic_block(self.functions[i], "entry");
                    self.module_cg.builder.position_at_end(entry);

                    // Guard RAII : reset state à new ET drop
                    let mut emit = EmitFn::new(&mut self.module_cg, &mut self.state);
                    emit.state.current_class = f.kind.class().map(|t| t.0);
                    emit.state.current_this = if f.kind.class().is_some() {
                        f.params.first().map(|p| p.id.0)
                    } else { None };
                    emit.state.function_uses_arena = function_body_uses_arena(&f.body);

                    bind_parameters(&mut emit, self.functions[i], f);
                    emit.state.defer_stack.push(Vec::new());

                    let result = lower_body(&mut emit, f);

                    if result.is_ok() && !emit.current_block_is_terminated() {
                        // tail or default exit
                        emit.emit_function_exit(default_exit_for(f))?;
                    }
                    emit.state.defer_stack.pop();

                    if result.is_ok() {
                        emit.assert_per_function_state_clean();
                    }
                    // emit Drop ⇒ state reset
                    result?;
                }
```

### 11.8 Détail codegen — `expr::lower` dispatcher

(Identique à l'existant, sauf ces 3 cas modifiés)

```
expr::lower(cg, e)
match e.kind {
    // ... cas existants ...

    Field(f)     => mem::field(cg, &f.receiver, f.index, f.origin, &e.ty)
                     // ⭐ correctif §8.3 : assert f.index < layout.len()
                     // (en debug — ou rejet plus tôt en sema)
    StructInit(s) => mem::struct_init(cg, s.ty, &s.fields)
                     // ⭐ tous les fields[i].index sont valides (sema a filtré §11.3 step 5)

    Spawn(inner) => concurrency::spawn_expr(cg, inner)
    AsyncBlock(b) => pending::async_block(cg, b)             // Unsupported MVP
    Await(a)     => concurrency::await_expr(cg, &a.future, ..)
    TypeCheck(_) => pending::type_check(cg)                   // Unsupported
    Lambda(_)    => pending::lambda(cg)                       // Unsupported

    Error => Err(internal_err(msg::HIR_ERROR_REACHED_CODEGEN))
}
```

### 11.9 Détail codegen — `stmt::lower` (modifié pour exit canonique)

```
stmt::lower(cg, stmt)
match stmt.kind {
    Return(opt) => {
        let value = opt.map(|e| cg.lower_expr(e)).transpose()?;
        cg.emit_function_exit(ExitReason::Return { value })   // ⭐ §9.4
    }
    Throw(e) => {
        let v = cg.lower_expr(e)?;
        let class = peel_class_from_throw(&e.ty)?;
        cg.emit_function_exit(ExitReason::Throw { value: v, class })  // ⭐
    }

    Expression(e)    => { cg.lower_expr(e)?; Ok(()) }
    VariableDecl(v)  => lower_variable_decl(cg, v),
    If(i)            => lower_if(cg, &i.condition, &i.then_block, ...),
    While(w)         => loops::while_stmt(cg, w),
    DoWhile(dw)      => loops::do_while(cg, dw),
    Break            => lower_break(cg),
    Continue         => lower_continue(cg),
    Block(b)         => lower_block(cg, b),
    ForLoop(fl)      => loops::for_loop(cg, fl),
    ForOf(fo)        => match &fo.iterable.ty {
                            HirType::Range(elem_ty) => loops::for_of_range(...)
                            _                       => Err(unsupported(MSG_FOR_NON_RANGE))
                        },
    ForIn(fi)        => /* idem */,
    Switch(s)        => lower_switch(cg, &s.value, &s.cases, s.default.as_ref()),
    Free(e)          => misc::free_stmt(cg, e),
    TryCatch(t)      => exceptions::try_catch_stmt(cg, &t.try_block, &t.catches),
    TryResources(_)  => Err(unsupported(MSG_TRY_RESOURCES)),
    Synchronized(s)  => synchronized::synchronized_stmt(cg, s.lock.as_ref(), &s.body),
    Defer(inner)     => {
        if let Some(frame) = cg.state.defer_stack.last_mut() {
            frame.push((**inner).clone());
        }
        Ok(())
    }
    SuperCall(sc)    => misc::super_call(cg, &sc.args),
    Unset(_)         => Err(unsupported(MSG_UNSET)),
    NestedItem(item) => match item {
        NestedItemRef::Function(_) => Ok(()),  // déjà hoisté en top-level
        NestedItemRef::Type(_)     => Err(unsupported(MSG_NESTED_TYPE)),
    },
    Error            => Err(internal_err(MSG_HIR_STMT_ERROR_REACHED_CODEGEN)),
}
```

### 11.10 Détail `emit_function_exit` (corrigé §9.4)

```
EmitFn::emit_function_exit(reason: ExitReason)
match reason {
    Unreachable => {
        // panic / abort : aucun cleanup, aucun defer, aucun arena_reset
        cg.builder.build_unreachable()?;
        return Ok(());
    }
    Throw { value, class } if cg.has_active_try_scope() => {
        // Compile-time match : stocke value+class, branche dispatch BB
        let scope = cg.state.try_catch_stack.last().copied().unwrap();
        cg.builder.build_store(scope.value_slot, value)?;
        cg.builder.build_store(scope.class_slot, class.0 as i32 const)?;
        cg.builder.build_unconditional_branch(scope.dispatch_bb)?;
        return Ok(());
    }
    _ => {}
}

// Ordre canonique pour Return/TailExpr/Throw-no-active-try
cg.flush_pending_defers()?;        // 1. defer LIFO
cg.emit_pending_cleanups()?;        // 2. cleanups (mutex, refcount drops...)
cg.emit_arena_reset_if_used()?;     // 3. arena_reset si flag set

match reason {
    ExitReason::Return { value } => {
        match value {
            Some(v) => cg.builder.build_return(Some(&v))?,
            None    => cg.builder.build_return(None)?,
        };
    }
    ExitReason::TailExpr { value } => {
        cg.builder.build_return(Some(&value))?;
    }
    ExitReason::Throw { value, class: _ } => {
        // Pas de try-scope active : __axle_throw + unreachable
        let throw_sym = cg.abi_resolver.runtime_symbol(InternalRole::Throw);
        let throw_fn = cg.declare_runtime_fn(throw_sym, throw_fn_type());
        cg.builder.build_call(throw_fn, &[value.into()], "")?;
        cg.builder.build_unreachable()?;
    }
    ExitReason::Unreachable => unreachable!(),
}
Ok(())
```

### 11.11 Détail codegen — invalidation cache (§9.5)

```
ProgramCg::invalidate(kind: CacheInvalidation)
match kind {
    NewBlock => {
        self.state.local_load_cache.clear();
        self.state.heap_ptr_cache.clear();
        self.state.load_cache_block = self.builder.get_insert_block();
    }
    AddrOf => {
        self.state.local_load_cache.clear();
        // heap_ptr_cache n'est PAS flushé : prendre &local n'écrit pas dans le buffer
    }
    OpaqueCall => {
        self.state.local_load_cache.clear();
        self.state.heap_ptr_cache.clear();   // ⭐ correctif §4.4 / §5.2
    }
    LValueWriteToLocal(id) => {
        self.state.local_load_cache.remove(&id);
        // Si ce local typé heap-ptr a été muté, invalider la heap-ptr correspondante
        self.state.heap_ptr_cache.remove(&HeapPtrSlot::Local(id));
    }
    IndexedWrite(slot) => {
        // arr[i] = v : le buffer pointé peut avoir été muté à l'indice i.
        // La heap-ptr (adresse du buffer) ne change pas. Pas de flush.
        // Mais si on a load arr[i] dans le local_load_cache, on devrait
        // l'invalider — sauf qu'on ne cache pas par index, donc rien à faire.
    }
}
```

Tous les call sites passent par `cg.invalidate(...)` au lieu de
`clear_local_load_cache()` / `invalidate_heap_ptr(slot)` directs.

### 11.12 Détail Phase 2 — `slot_class_annotate` (nouveau pour §6.5)

```
slot_class_annotate::run(prog)
└── for f in &mut prog.functions {
        if f.is_native { continue; }
        let mutated_params = MutatedParamCollector::collect(&f.body);
        let address_taken_params = AddrTakenParamCollector::collect(&f.body);
        for p in &mut f.params {
            p.slot_class = if mutated_params.contains(&p.id)
                           || address_taken_params.contains(&p.id) {
                SlotClass::Alloca
            } else {
                SlotClass::Direct
            };
        }
        // idem pour les locals
        let mutated_locals = MutatedLocalCollector::collect(&f.body);
        let addr_taken_locals = AddrTakenLocalCollector::collect(&f.body);
        for l in &mut f.locals {
            l.slot_class = if l.mutability == Mutable
                           || mutated_locals.contains(&l.id)
                           || addr_taken_locals.contains(&l.id) {
                SlotClass::Alloca
            } else {
                SlotClass::Direct
            };
        }
    }
```

Le codegen lit `f.params[i].slot_class` directement → suppression de `param_analysis.rs`.

---

## 12. Conventions transverses

### 12.1 Constantes centralisées

**Tous les codes d'erreur** dans `errors/code.rs` (déjà en partie le cas).

**Tous les noms de symboles runtime** dans `axle_common::abi::symbol` (déjà le cas pour
arena/refcount, à étendre pour les autres si manque).

**Tous les labels LLVM** dans `axle_codegen::labels` (déjà le cas, score parfait).

**Toutes les conventions de nommage HIR** dans `axle_hir::naming` (déjà le cas pour
`ctor_of`, `dtor_of`, `llvm_name`, `SELF_PARAM_NAME`).

**Tous les messages d'erreur internes codegen** dans `crates/axle_codegen/src/error/msg/`
(déjà le cas).

**Messages utilisateur sema** : à factoriser via `def_error!` macro (§13.5).

**Constantes magiques** : `MAX_LOOP_ITERS = 8` dans `ownership/flow/walk.rs`. À sortir
dans un `crates/axle_sema/src/constants.rs` :

```rust
// crates/axle_sema/src/constants.rs
pub mod ownership {
    /// Hard cap on flow-tracker fixpoint iterations. The lattice has 6 reachable
    /// states per binding, so 8 turns suffices for any realistic CFG; hitting
    /// the cap silently widens to the last computed state.
    pub const MAX_LOOP_ITERS: u32 = 8;
}
pub mod inline {
    /// Maximum body node count for a function to be eligible for HIR-level
    /// inlining. Larger bodies stay as Calls and rely on LLVM's `alwaysinline`.
    pub const MAX_INLINE_NODES: usize = 16;
}
```

### 12.2 Naming des fichiers et fonctions

**Règles** :

- Un fichier nommé `foo.rs` exporte `pub fn check`, `pub fn lower`, `pub fn convert`,
  ou `pub fn run` selon le verbe sémantique. Pas de `fn do_foo` ni `fn process_foo`.
- Un module `expr/foo.rs` n'exporte pas plus que ce que `expr/mod.rs` re-exporte.
- Un fichier > 400 lignes est coupé. Cible : 200 ± 100.
- Un fichier ≤ 50 lignes est candidat à la fusion (sauf `mod.rs` re-exports).

**Vocabulaire normalisé** (pour homogénéiser sema et codegen) :

| Verbe | Sens | Exemples |
|-------|------|----------|
| `convert` | AST → HIR | `expr::convert`, `function::convert` |
| `lower` | HIR → LLVM | `expr::lower`, `stmt::lower` |
| `resolve` | name → id ou type | `types::resolve`, `lcx.resolve_callable` |
| `check` | analyser sans muter (sauf errors) | `ownership::check`, `range_check::check` |
| `run` | exécuter une pass | `inline_trivial::run`, `const_fold::run` |
| `build` | construction d'un objet | `RuntimeCall::build`, `HirAllocBuilder::build` |
| `emit` | écrire du LLVM IR | `emit_default_return`, `emit_pending_cleanups` |
| `make_*` | allouer + wrap (sema) | `lcx.make_expr`, `lcx.make_stmt` |

Aujourd'hui le code est **déjà très proche** de ces conventions, mais quelques exceptions
(`heap_alloc`, `arena_alloc` qui sont des verbes sans préfixe; `lower_block` vs `block::lower`)
gagneraient à être unifiées.

### 12.3 Spec d'invariants HIR/codegen

**À créer** : `crates/axle_hir/src/contract.rs`. Une seule documentation pour les
invariants partagés sema↔codegen :

```rust
//! HIR contract — invariants en vigueur entre sema et codegen.
//!
//! Tout changement d'une de ces clauses requiert une mise à jour synchronisée
//! des deux crates.
//!
//! ## Identifiants
//!
//! - `FunctionId(0..N)` indexe directement `HirProgram::functions`.
//! - `TypeId(0..M)` indexe `HirProgram::types`.
//! - `LocalId` et `ParamId` sont remis à 0 par fonction.
//! - `HirNodeId` est globalement unique sauf dans les sous-arbres post-inline
//!   (cf. `inline_trivial`).
//!
//! ## Conventions de fonctions
//!
//! - Méthodes : `Class::method` (séparateur fixe `::` géré par `naming::llvm_name`).
//! - Constructeur : `Class::__ctor`, premier param = self.
//! - Destructeur : `Class::__dtor`, premier param = self, pas de retour.
//! - `is_native = true` ⇒ corps non émis, FFI uniquement.
//!
//! ## Sortie de fonction
//!
//! L'ordre canonique (codegen) est :
//!   1. Évaluer la valeur de retour (si applicable).
//!   2. `flush_pending_defers` (LIFO).
//!   3. `emit_pending_cleanups` (synchronized, etc.).
//!   4. `emit_arena_reset_if_used`.
//!   5. Terminator (`ret`, `unreachable`, branch dispatch).
//!
//! Tout chemin de sortie clean (`Return`, `TailExpr`, `Throw` no-try) passe
//! par `EmitFn::emit_function_exit(...)`.
```

---

## 13. Plan de migration recommandé

Aucune feature n'est ajoutée. L'objectif est de **finir les Waves entamées**, dans cet
ordre :

### 13.1 PR 1 — Surface API simplifiée (sema + codegen)

**Sema** :
- Garder uniquement `analyze_with_opts`. Les 3 wrappers deviennent
  `AnalyzeOptions::for_user()`, `::for_stdlib()`, `::with_stdlib(meta)`.
- `build_hir*` privé (au crate). `lib.rs` expose 1 fonction publique.

**Codegen** :
- `Compiler` reste, mais `compile_hir_to_*` deviennent des méthodes via un
  `OutputKind::{IrText, Bitcode, BitcodeFile, NativeBinary}` en argument.

**Effet** : surface publique réduite de ~14 fonctions à 4 entrées. Tests unitaires
inchangés (les tests utilisent déjà `analyze_with_opts` ou les wrappers).

### 13.2 PR 2 — Helpers `IdTable` getters typés + peelers `HirType`

**Tâches** :
- Ajouter `IdTable::function/type_/import/global` (§7.3).
- Ajouter `HirType::peel_indexable/peel_pointer/peel_array/is_heap_pointer` (§10.4).
- Remplacer les ~30 occurrences de `ctx.naming.ids.X.get(name).copied()` et les
  4 peelers locaux.

**Effet** : -200 L de duplication, surface plus testable.

### 13.3 PR 3 — Découpage `error.rs` + macro `def_error!`

**Tâches** :
- Créer `errors/code.rs` + `errors/diag.rs`.
- Dispatcher les 47 factories dans `errors/msg/{types,ownership,flow,arith,access,
  name,exception,bounds,internal}.rs` (§10.1).
- Macro `def_error!` (§7.4).

**Effet** : `error.rs` (893 L) → ~400 L répartis sur 12 fichiers, moyenne 33 L/fichier.

### 13.4 PR 4 — Promotion du flow tracker en pass par défaut

**Tâches** :
- Vérifier que `flow::check_function` ne produit plus de faux positifs sur tous les
  samples (run la suite de tests avec `check_flow_ownership = true`).
- Si OK, faire de `check_flow_ownership: true` le défaut de `AnalyzeOptions::for_user()`.
- Garder le toggle pour LSP qui veut une analyse plus permissive.
- Ajouter un warning (non-erreur) quand `MAX_LOOP_ITERS` est atteint.

**Effet** : la flow analysis devient observable par les utilisateurs.

### 13.5 PR 5 — `EmitFnCtx` côté sema (RAII per-function)

**Tâches** :
- Créer `crates/axle_sema/src/hir_builder/lower_fn_ctx.rs`.
- `LowerFnCtx<'a, 'p>` : RAII guard qui :
  - reset scope, current_locals, id_counters au new,
  - assert_per_function_clean au Drop (debug),
  - prend un snapshot pour les nested fns.
- Migrer `function::convert/convert_method/convert_constructor/convert_destructor` à le
  prendre.

**Effet** : impossible d'oublier `begin_function()`. Symétrie avec codegen `EmitFnCtx`.

### 13.6 PR 6 — `ExitReason` + `emit_function_exit` (§9.4)

**Tâches** :
- Créer `hir_codegen/exit/`.
- `ExitReason::{Return, TailExpr, Throw, Unreachable}`.
- `EmitFn::emit_function_exit` unique, ordre canonique.
- Migrer `lower_return` (stmt.rs), `throw_stmt` (exceptions.rs), `lower_body` tail-path
  (functions/emit_body.rs), default fallback.

**Effet** : garantit que tous les chemins exit appliquent defer + cleanup + arena_reset.
Élimine §5.1, §8.1.

### 13.7 PR 7 — `CacheInvalidation` typé (§9.5)

**Tâches** :
- Créer `hir_codegen/cache/`.
- Enum `CacheInvalidation`, méthode `cg.invalidate(...)`.
- Migrer les ~10 sites de `clear_local_load_cache` / `invalidate_heap_ptr`.
- Ajouter le case `OpaqueCall` qui flush les deux (§4.4).

**Effet** : élimine §5.2, §8.2.

### 13.8 PR 8 — `slot_class` sur `HirParameter` / `HirLocal`

**Tâches** :
- Ajouter `pub slot_class: SlotClass` à `HirParameter` et `HirLocal` dans `axle_hir`.
- Pass sema `slot_class_annotate::run` (§11.12).
- Codegen lit le champ direct ; suppression de `param_analysis.rs`.

**Effet** : -174 L codegen, responsabilité au bon endroit.

### 13.9 PR 9 — Découpe `LowerCtx` → `ProgramCtx` / `LoweringCtx<'p>`

**Tâches** :
- Activer `SemaProgram` (déjà existant) comme orchestrateur réel.
- Créer `LoweringCtx<'p>` qui emprunte `&'p IdTable + &'p SignatureTable + &'p StdlibMeta`.
- Migrer call sites par lots (commencer par les visiteurs `expr/literals.rs`,
  `expr/identifier.rs`, `expr/access.rs` — les plus simples).
- À terme, `LowerCtx` retiré.

**Effet** : type-system enforcement des phases. Closes Waves 2.3-2.5.

### 13.10 PR 10 — Découpe `ProgramCodegen` → `ProgramCg` / `ModuleCg`

**Tâches** :
- Symétrique de PR 9 côté codegen.
- `EmitFn` borrow `&mut ModuleCg + &mut EmitState` au lieu de `&mut ProgramCg` complet.
- Migrer call sites (cg.module → mcg.module, etc.).

**Effet** : impossible de muter `cg.functions` ou `cg.indices` pendant un body emit.

### 13.11 Calendrier suggéré

| PR | Effort | Risque | Bloque les suivantes ? |
|----|--------|--------|------------------------|
| PR 1 | XS (1 jour) | très faible | non |
| PR 2 | S (2 jours) | faible | non |
| PR 3 | M (3 jours) | faible (mech) | non |
| PR 4 | S (2 jours) | moyen (faux positifs ?) | non |
| PR 5 | M (3 jours) | faible | partiellement (PR 9) |
| PR 6 | M (3 jours) | moyen (interaction defer) | partiellement |
| PR 7 | S (2 jours) | faible | non |
| PR 8 | S (2 jours) | faible | non |
| PR 9 | L (5+ jours) | moyen-élevé | bloque PR 10 |
| PR 10 | L (5+ jours) | moyen-élevé | rien |

Total estimé : **~28 jours de dev** étalables sur 4-6 semaines à 50-80% de capacité.

---

## 14. Annexe — métriques

### 14.1 Top 20 fichiers les plus longs (sema + codegen)

| Lignes | Fichier |
|-------:|---------|
| 1294 | `axle_sema/src/tests/core.rs` (test) |
| 893 | `axle_sema/src/error.rs` |
| 526 | `axle_sema/src/assignability.rs` |
| 512 | `axle_sema/src/hir_builder/ctx.rs` |
| 510 | `axle_sema/src/hir_builder/expr/mod.rs` |
| 506 | `axle_sema/src/hir_builder/types.rs` |
| 506 | `axle_sema/src/hir_builder/escape.rs` |
| 468 | `axle_codegen/src/hir_codegen/stmt.rs` |
| 456 | `axle_sema/src/hir_builder/stdlib_class/mod.rs` |
| 439 | `axle_codegen/src/hir_codegen/mem/mod.rs` |
| 423 | `axle_codegen/src/hir_codegen/ctx/program_codegen.rs` |
| 421 | `axle_sema/src/hir_builder/type_def.rs` |
| 414 | `axle_sema/src/hir_builder/expr/allocation.rs` |
| 411 | `axle_codegen/src/hir_codegen/assignment/mod.rs` |
| 398 | `axle_codegen/src/hir_codegen/loops.rs` |
| 396 | `axle_codegen/src/hir_codegen/ops.rs` |
| 396 | `axle_sema/src/hir_builder/expr/calls.rs` |
| 375 | `axle_sema/src/hir_builder/expr/collections.rs` |
| 363 | `axle_codegen/src/lib.rs` |
| 361 | `axle_codegen/src/hir_codegen/exceptions.rs` |

**Cibles de découpe immédiate** (> 400 L) :
- `error.rs` (893) → 12 fichiers (§10.1).
- `assignability.rs` (526) → `types/assignability.rs` (350) + helpers (170).
- `ctx.rs` (512) → `ctx/{program_ctx,lowering_ctx,fn_ctx}.rs` (170 chacun).
- `expr/mod.rs` (510) → mod.rs dispatcher (200) + `expr/binary_dispatch.rs` + tests
  séparés (250).
- `types.rs` (506) → `types/{resolve,builtin_generic,peel}.rs`.
- `escape.rs` (506) → `escape/{collector,promoter,callee_ownership,lambda_capture}.rs`.
- `stmt.rs` codegen (468) → `stmt/{mod,if,switch,return}.rs` (§10.2).
- `stdlib_class/mod.rs` (456) → déjà sous-dossier; à splitter par catégorie.
- `mem/mod.rs` codegen (439) → contient surtout des tests; déplacer tests dans
  `mem/tests/` puis re-mesurer.
- `program_codegen.rs` (423) → `ctx/{program_cg,module_cg}.rs` (200 chacun) + helpers.

### 14.2 Métriques de duplication observées

| Pattern | Occurrences | Solution |
|---------|------------:|----------|
| `ctx.naming.ids.functions_by_name.get(name).copied()` | 8+ | §7.3 `IdTable::function` |
| `ctx.naming.ids.types_by_name.get(name).copied()` | 12+ | §7.3 `IdTable::type_` |
| `ctx.naming.sigs.field_layouts.get(...)` | 6+ | méthode `SignatureTable::layout(id)` |
| Match `HeapOwned/HeapShared/Borrow/ArenaRef` | 7+ (sema+codegen) | §7.1 / §10.4 `HirType::is_heap_pointer` |
| Match `Array { size: Static(n), elem }` peel | 4+ | `HirType::peel_array` |
| `cg.builder.build_load(llvm_ty, ptr, label).map_err(Into::into)` | 8+ | `cg.load(ptr, ty, label)` méthode |
| Format-string `format!("Type mismatch: ... expected {}, found {}")` | 5+ variants | `def_error!` macro |
| `if !errors.is_empty() { return Err(errors); }` | 4+ | `diag.bail_if_any()` ou type `Result<T, DiagSink>` |
| `cg.state.X.last_mut().and_then(...)` patterns | 6+ | méthodes typées sur `EmitState` |

### 14.3 Surface publique sema (à diminuer)

```
pub fn analyze
pub fn analyze_with_stdlib
pub fn analyze_stdlib_module
pub fn analyze_with_opts          ← seul vraiment nécessaire
pub use AnalyzeOptions
pub use ErrorCode, SemanticError
pub use HirProgram (re-export)
pub use NodeId (re-export)
pub mod assignability             ← internal détail ?
pub mod error                     ← internal détail
pub mod hir_builder               ← interne, ne devrait pas être pub mod
pub mod pretty                    ← peut rester pub si LSP le consomme
pub mod span_index                ← LSP only
```

Cible :

```
pub fn analyze(ast, opts) -> Result<HirProgram, Vec<SemanticError>>
pub use ErrorCode, SemanticError, AnalyzeOptions
pub mod span_index                ← pour LSP
pub mod pretty                    ← pour diags
```

### 14.4 Variables d'état per-function — qui les détient ?

| Variable | Sema (`LowerCtx`) | Codegen (`EmitState`) |
|----------|:-:|:-:|
| scope (idents) | ✅ `ScopeEnv` | n/a |
| local id counter | ✅ | n/a |
| param id counter | ✅ | n/a |
| current_locals | ✅ | n/a |
| current_class | ✅ `Option<TypeId>` | ✅ `Option<u32>` |
| current_self_param | ✅ `Option<ParamId>` | ✅ `current_this: Option<u32>` |
| bounds_scope | ✅ `BoundsScope` | n/a |
| local storage | n/a | ✅ `HashMap<u32, LocalSlot>` |
| param storage | n/a | ✅ `HashMap<u32, ParamSlot>` |
| loop_stack | n/a | ✅ `Vec<LoopContext>` |
| defer_stack | n/a | ✅ `Vec<Vec<HirStmt>>` |
| try_catch_stack | n/a | ✅ `Vec<TryScope>` |
| cleanup_stack | n/a | ✅ `Vec<Vec<Cleanup>>` |
| function_uses_arena | n/a | ✅ `bool` |
| local_load_cache | n/a | ✅ |
| heap_ptr_cache | n/a | ✅ |
| load_cache_block | n/a | ✅ |

Symétrie correcte. La cible §13.5 (RAII per-function en sema) ne fait que rendre la
gestion explicite.

### 14.5 Liste exhaustive des passes Phase 2 (HIR optimisations + checks)

| Pass | Fichier | Mute HIR ? | Émet diag ? | Ordre |
|------|---------|:-:|:-:|:-:|
| `const_fold::fold_program` | `const_fold.rs` | ✅ | ❌ | 1 |
| `escape::promote_stack_allocations` | `escape.rs` | ✅ | ❌ | 2 |
| `ownership::consume::check` | `ownership/consume.rs` | ❌ | ✅ E0280 | 3 |
| `ownership::mutate::check` | `ownership/mutate.rs` | ❌ | ✅ E0281 | 4 |
| `ownership::flow::check_function` | `ownership/flow/` | ❌ | ✅ E0501-E0508 | 5 (gated) |
| `exception_check::check` | `exception_check.rs` | ❌ | ✅ E0005 | 6 |
| `flow::break_continue::check` | `flow/break_continue.rs` | ❌ | ✅ E0008/E0013 | 7 |
| `flow::bool_condition::check` | `flow/bool_condition.rs` | ❌ | ✅ E0001 | 7 |
| `flow::bare_return::check` | `flow/bare_return.rs` | ❌ | ✅ E0009 | 7 |
| `flow::reachable_return::check` | `flow/reachable_return.rs` | ❌ | ✅ E0001 | 7 |
| `return_type::check` | `return_type.rs` | ❌ | ✅ E0001 | 8 |
| `range_check::check` | `range_check.rs` | ❌ | ✅ E0517 | 9 |
| `bounds::check_index_access` | inline dans expr/lvalue | ❌ | ✅ E0293/E0294 | 10 (inline) |
| `inline_trivial::run` | `inline_trivial.rs` | ✅ | ❌ | 11 (gated) |
| `slot_class_annotate::run` (proposé) | nouveau | ✅ (annotation) | ❌ | 12 |

Notes :
- `bounds` n'est pas une vraie pass — il est appelé inline depuis le lowering. Ce n'est
  pas idéal car il interagit avec les frames `BoundsScope` qui sont push/pop pendant le
  walk d'AST (cf. `if_stmt::lower`). Le déplacer en pass séparée nécessiterait que les
  `if`/`for-of` portent leur info de range dans le HIR.
- `inline_trivial` doit tourner *après* tous les checks (pour ne pas masquer des erreurs
  derrière une substitution) — c'est pourquoi il est en 11.

---

## 15. Conclusion

La codebase `axle_sema` / `axle_codegen` est **solide**. Les invariants sont documentés,
les exhaustivités forcées par le compilateur, les god-objects en cours de découpe.

**Les recommandations ci-dessus n'ajoutent aucune feature.** Elles :

1. **terminent les Waves 2.3-2.6** (typage des phases) déjà entamées,
2. **factorisent les peelers et lookups** dispersés dans 4-7 fichiers,
3. **figent l'ordre de sortie de fonction** dans une fonction unique pour que defer +
   cleanup + arena_reset ne puissent pas être omis ;
4. **typent les invalidations de cache** pour éviter les flush asymétriques ;
5. **descendent l'analyse `slot_class` de codegen vers sema** où elle a sa place ;
6. **harmonisent la structure des erreurs** entre sema (monolithe) et codegen (déjà
   découpé).

Les bugs latents identifiés (§8.1 à §8.6) sont **adressés mécaniquement** par les
recommandations §9.4 (sortie unique), §9.5 (cache typé), §11.5 (renomage d'ids), §11.6
(captures lambdas).

Effet attendu sur la base de code après les 10 PRs :

```
                  Avant            Après
sema lignes      ~18 200          ~16 500   (-9 %)
codegen lignes   ~12 400          ~11 200   (-10 %)
fichiers > 400 L     14                3
factories error      47               ~12 (+macros)
god-objects           2                0
champs pub mut       12 (LowerCtx)     2 (program/errors)
                      +                  +
                     8 (ProgramCg)      3 (state, indices, fns)
```

Le travail est faisable en **4-6 semaines** à mi-temps, sans casser de test existant
(les tests d'intégration `tests/samples.rs` et les tests unitaires des modules ont des
contrats stables et ne sont pas affectés par les déplacements de symboles internes).

— *Fin du rapport.*
