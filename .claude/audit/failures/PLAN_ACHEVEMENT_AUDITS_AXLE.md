# PLAN D'ACHÈVEMENT DES AUDITS AXLE — RESTE À FAIRE

**Contexte** : Trois audits ont été menés (audit1 structurel ~2500 lignes, audit2 complémentaire ~1170 lignes, audit_notation chiffré). ~75% du contenu critique a déjà été appliqué dans la codebase. Ce document liste **uniquement ce qui reste à faire**, avec tous les détails nécessaires pour exécution autonome (Claude Code n'a pas accès aux 3 audits sources).

**Objectif** : Passer la note globale de ~78-82/100 actuelle à **85+/100** en finalisant les bugs résiduels et les dettes architecturales restantes.

**Contraintes** :
- Aucune nouvelle feature — uniquement consolidation et fix de bugs latents
- Tous les tests existants doivent continuer à passer
- Les fix marqués 🟢 (choix design assumés dans le code actuel) peuvent rester en l'état si justifiés ; le reste doit être attaqué
- Pas de breaking change pour les utilisateurs Axle existants
- Comportement observable du compilateur préservé sauf pour les fix de bugs documentés

**Convention de commit** : `[audit-residuel-XX] description courte` où XX est l'ID du fix (B-SEMA-02, B-CG-15, etc.)

---

## 🗂️ INDEX DES PRIORITÉS

| Priorité | Description | Effort total | Impact note |
|----------|-------------|--------------|-------------|
| **P1** | Vrais bugs latents non fixés | 1-2 jours | ~+3 points |
| **P2** | Doublons non factorisés | ~1 jour | ~+2 points |
| **P3** | Dettes architecturales | 2-3 jours | ~+3 points |
| **P4** | Robustesse runtime / UB / portabilité | 2-3 jours | ~+2 points |
| **P5** | Visibilité / encapsulation | 1-2 jours | ~+2 points |

**Total** : 7-11 jours pour passer à 85-88/100. **Avec ton rythme habituel : 4-6 soirées.**

---

# 🔴 PRIORITÉ 1 — VRAIS BUGS LATENTS NON FIXÉS

Ces 3 points sont des **bugs effectifs** documentés dans les audits qui n'ont pas été corrigés. À traiter en premier.

---

## **TÂCHE P1.1 — B-SEMA-02 : `consume::check` est branch-blind**

### Problème
La pass E0280 (`own<T>` consommé plus d'une fois) compte les sites de consommation linéairement, sans tenir compte du flow de contrôle.

```axle
fn f(own<Box> b) {
    if (cond) { consume(b); }
    else      { consume(b); }
}
```

`b` est consommé **exactement une fois** sur tout chemin (chaque branche fait une consommation). Mais `consume::check` voit deux occurrences syntaxiques de `consume(b)` et fire un **faux-positif E0280**.

Le tracker flow-sensitive (`ownership/flow/*.rs`) couvre ce cas correctement, mais il est gated derrière le flag `--check-flow-ownership` (dans `AnalyzeOptions`) qui est par défaut `false`. Le check par défaut reste `consume::check` qui produit le faux-positif.

### Localisation
- `crates/axle_sema/src/hir_builder/checks/ownership/consume.rs` (le check branch-blind)
- `crates/axle_sema/src/hir_builder/checks/ownership/flow/` (le tracker correct, mais gated)
- `crates/axle_sema/src/hir_builder/mod.rs` lignes ~104, 126, 139 où `check_flow_ownership: false` par défaut
- `crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs` ligne ~111 : `check_flow_ownership: false`

### Solution recommandée (option a de l'audit)
**Faire de `flow` le check par défaut, et retirer `consume::check` (ou le réduire au cas trivial)**.

Étapes :
1. Passer `check_flow_ownership` à `true` par défaut dans tous les call sites
2. Retirer `consume::check` du pipeline OU le restreindre uniquement aux cas "trivialement linéaires" (no branching) avec un message d'erreur qui dit "use flow-sensitive check for branchy code"
3. Vérifier que les tests existants `tests/samples/compile_fail/ownership/*` continuent à fire les bons E0280

### Solution alternative (option b)
Garder les deux checks, mais détecter le pattern if/else avant `consume::check` et le déléguer au flow tracker. Plus complexe.

### Tests à ajouter
- `tests/samples/compile_pass/ownership/own_in_if_else.axle` :
  ```axle
  fn drop_one_branch(own<Box> b, cond: bool) : void {
      if (cond) { drop(b); }
      else      { drop(b); }
  }
  ```
  Doit compiler sans E0280.

- `tests/samples/compile_fail/ownership/double_consume_linear.axle` :
  ```axle
  fn double_drop(own<Box> b) : void {
      drop(b);
      drop(b); // EXPECT_ERROR: E0280
  }
  ```
  Doit toujours fire E0280.

### Validation
```bash
cargo test --workspace
cargo run -p axle_cli -- build tests/samples/compile_pass/ownership/own_in_if_else.axle
# Doit compiler sans erreur
```

### Pièges
- Le flow tracker peut produire des faux-positifs dans d'autres cas (cf. P1.2 / B-SEMA-06). Bien vérifier que ces cas ne font pas régresser les tests.
- Si on retire `consume::check` complètement, vérifier que le numéro E0280 reste émis par le flow tracker avec le même message utilisateur.

---

## **TÂCHE P1.2 — B-SEMA-06 : Loop fixpoint faux-positifs sur rebind**

### Problème
Le fixpoint du flow tracker itère 8 fois max, dédupe les errors par `(code, span)`, et `meet` la state à chaque tour. Le `meet` est conservatif : si une iteration consume une variable et la suivante la lit, l'état devient `MaybeConsumed`.

Sur une boucle qui consume + rebind sur chaque iteration :
```axle
while (cond) {
    let new_b = make_box();  // Nouveau binding à chaque iter
    consume(new_b);
}
```

Le fixpoint peut converger sur `MaybeConsumed` pour `new_b` parce que la rebind ne réinitialise pas la state d'un *binding différent à chaque iteration*. Faux-positif E0505.

C'est un cas connu (commentaire dans `walk.rs` mentionne "le binding du body ne survit pas entre iterations") mais le code actuel ne distingue pas un rebind vs. une mutation.

### Localisation
- `crates/axle_sema/src/hir_builder/checks/ownership/flow/walk.rs::walk_loop_body_fixpoint`
- `crates/axle_sema/src/hir_builder/checks/ownership/flow/state.rs` (BindingState, meet)

### Solution recommandée
Lors du `meet` au sortir d'une iteration, **traiter les `LocalId` introduits par un `VariableDecl` à l'intérieur du body comme "scope-local"** et les retirer de l'état avant de meeter.

Implémentation conceptuelle :
1. Avant chaque iteration du fixpoint, collecter les `LocalId` qui sont introduits par un `VariableDecl` dans le body de la boucle
2. À la fin de l'iteration, avant de `meet` avec l'état précédent, **retirer** ces `LocalId` de l'état (ils sont scope-local)
3. Cela demande une analyse de scope locale dans le walker, mais c'est sound

### Tests à ajouter
- `tests/samples/compile_pass/ownership/loop_rebind_consume.axle` :
  ```axle
  fn process_each(items: Array<own<Box>>) : void {
      let i = 0;
      while (i < items.length()) {
          let b = items[i];  // rebind à chaque iter
          drop(b);            // consume
          i = i + 1;
      }
  }
  ```
  Doit compiler.

- `tests/samples/compile_fail/ownership/loop_consume_outer.axle` :
  ```axle
  fn double_outer(own<Box> b) : void {
      while (cond) {
          drop(b);  // EXPECT_ERROR: E0505 — b consumed in loop
      }
  }
  ```
  Doit fire E0505.

### Pièges
- Il faut **vraiment** différencier un binding qui est une declaration locale au body vs. un binding qui est passé en argument à la loop. La position du `VariableDecl` dans l'AST/HIR donne l'info.
- Attention au cas où le `VariableDecl` est dans un `if` à l'intérieur du body — il reste scope-local au point de vue ownership.
- Les tests doivent couvrir au minimum 3 cas : (1) rebind interne pur, (2) consume d'une variable externe sans rebind, (3) imbrication if + while.

---

## **TÂCHE P1.3 — B-CG-03 : `flush_pending_defers` ne nettoie pas son state sur Err**

### Problème
La fonction `flush_pending_defers` itère sur `defer_stack.last_mut()`, pop chaque entry et la lower. Si le lowering d'un defer retourne `Err`, le pattern actuel re-push l'entry pour ne pas perdre le state. **Mais d'autres entries déjà pop ne sont pas remises**, et le `pending_cleanups` adjacent (qui a déjà été partiellement consommé) reste dans un état mi-consommé.

Sur la fonction suivante, `assert_per_function_state_clean` panique avec un message qui ne pointe pas vers la cause racine.

### Localisation
- `crates/axle_codegen/src/hir_codegen/exit.rs::flush_pending_defers`
- `crates/axle_codegen/src/hir_codegen/exceptions/throw.rs::emit_unwind_propagation` (cherchait avant dans `exceptions.rs::emit_unwind_propagation`)

### Solution recommandée
Adopter une discipline transactionnelle :
1. Snapshotter l'état avant le flush (longueur des stacks + caches)
2. Si une étape `?`-fail, restaurer l'état au snapshot avant de propager l'erreur
3. Comportement utilisateur identique mais state cohérent pour `assert_per_function_state_clean`

Implémenter `EmitState::snapshot() -> EmitSnapshot` et `EmitState::restore(snap)` :
- `EmitSnapshot` capture les longueurs (et pas les contenus) de : `defer_stack`, `cleanup_stack`, `arena_stack`, `loop_stack`, plus les caches LLVM (`local_load_cache`, `heap_ptr_cache`, etc.)
- `restore` truncate les stacks aux longueurs snapshot et clear les caches

### Tests à ajouter
- Test unitaire qui force un `flush_pending_defers` avec une cleanup chain partielle :
  - Arrange : push 3 defers, dont le 2e est conçu pour fail (par exemple un HIR malformé)
  - Act : appeler `flush_pending_defers`, capturer l'`Err`
  - Assert : `defer_stack` est dans le même état qu'avant le flush

### Pièges
- Le snapshot ne doit pas cloner les valeurs LLVM (`PointerValue`, etc.), juste capturer les longueurs. Restore = truncate, pas restore-by-value.
- Tester aussi avec `cleanup_stack` partiellement consommé.
- Vérifier l'interaction avec `B-CG-21` (`function_uses_arena`) — voir P3.4.

---

# 🟡 PRIORITÉ 2 — DOUBLONS NON FACTORISÉS

3 patterns dupliqués qui n'ont pas été factorisés. ~1 jour de travail mécanique.

---

## **TÂCHE P2.1 — D-01 : `resolve_local` / `resolve_param` helper**

### Problème
Le pattern de lookup d'un local par `LocalId` est répété sur 4+ sites :
```rust
cg.state.locals.get(&local_id.0)
    .ok_or_else(|| internal_err(msg::local_not_bound("ctx", local_id.0)))?
```

Sites identifiés :
- `expr.rs::load_local` (probablement dans `expr/leaves/identifier.rs` ou similaire)
- `mem/index.rs`
- `assignment/lvalue.rs`
- `aggregates/this_expr.rs`
- `loops/range.rs`
- `match_expr.rs`

### Localisation
- À ajouter : `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs` ou un nouveau fichier `crates/axle_codegen/src/hir_codegen/ctx/resolve.rs` (ce fichier existe déjà — l'étendre)
- À modifier : tous les call sites listés ci-dessus

### Solution recommandée
Ajouter deux méthodes sur `ProgramCodegen` :

```rust
impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Lookup a local slot by `LocalId`. Returns `Err` with a
    /// pointed message if the local was never bound — typically
    /// indicates a sema bug or HIR corruption.
    pub(crate) fn resolve_local(
        &self,
        id: LocalId,
        ctx: &str, // contextual hint for the error message
    ) -> Result<LocalSlot<'ctx>, CodegenError> { ... }
    
    pub(crate) fn resolve_param(
        &self,
        id: ParamId,
        ctx: &str,
    ) -> Result<ParamSlot<'ctx>, CodegenError> { ... }
}
```

Migrer les 6+ call sites pour utiliser `cg.resolve_local(id, "expr context")?` au lieu du pattern manuel.

### Validation
- `cargo test --workspace`
- Recherche regex : aucune occurrence de `cg.state.locals.get(&` ne doit subsister hors du module qui définit `resolve_local`
- Recherche : aucune occurrence de `cg.state.params.get(&` ne doit subsister hors du module

### Pièges
- Si le module `resolve.rs` existe déjà avec une autre fonction du même nom, attention au conflit
- Bien préserver le contexte d'erreur (chaque call site avait son propre string "ctx") — passer le string en argument

---

## **TÂCHE P2.2 — D-03 : `peel_to_addressable_root` helper**

### Problème
Le pattern de receiver peeling (`peel_pointer / peel_array / peel_indexable / receiver_type_id`) apparaît dans plusieurs sites avec des variantes mineures :
- `expr/access.rs` (probablement dans `expr/access_grp/*`)
- `mem/field.rs`
- `mem/index.rs`

### Localisation
- À ajouter : `crates/axle_hir/src/ty.rs` (ou équivalent — fichier qui définit `HirType`)
- À modifier : les call sites dans `axle_codegen` et probablement `axle_sema`

### Solution recommandée
Ajouter une méthode sur `HirType` :

```rust
impl HirType {
    /// Peel pointer-like wrappers (`HeapOwned`, `HeapShared`,
    /// `Borrow`, `ArenaRef`) until reaching an addressable root :
    /// `User`, `Array`, `Tuple`, or a primitive.
    pub fn peel_to_addressable_root(&self) -> &HirType {
        match self {
            HirType::HeapOwned(inner)
            | HirType::HeapShared(inner)
            | HirType::Borrow(inner)
            | HirType::ArenaRef(inner) => inner.peel_to_addressable_root(),
            _ => self,
        }
    }
}
```

Adapter selon les variantes exactes de `HirType` dans la codebase actuelle.

Migrer les 3+ call sites pour utiliser `ty.peel_to_addressable_root()` au lieu de leurs implémentations locales.

### Validation
- `cargo test --workspace`
- Vérifier que le comportement est strictement identique (le peeling ne doit rien manquer)

### Pièges
- Si Axle a ajouté de nouveaux variantes de pointeurs (Nullable, autre), bien les inclure dans le peeling
- Attention aux receivers qui sont déjà des primitives — ne pas les modifier

---

## **TÂCHE P2.3 — D-05 : Renommer les 3 variantes `is_assignable*`**

### Problème
Trois entrées API pour la même question "is X assignable to Y" :
- `LowerCtx::is_assignable_in(from, to, ctx)` — façade méthode
- `assignability::is_assignable_with_class_base(from, to, ctx, class_base)` — function libre
- `assignability::walk_class_base(types, sub, sup)` — pour le cas spécifique des classes

Le fichier `assignability.rs` documente déjà la rationale de chaque API, mais le nommage prête à confusion.

### Localisation
- `crates/axle_sema/src/assignability.rs`
- `crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs`
- Tous les call sites consommateurs

### Solution recommandée
Renommer en :
- `is_assignable_in_ctx(from, to, ctx)` (méthode sur `LowerCtx`) — pour le call site qui a un `LowerCtx`
- `is_assignable_with_classes(from, to, ctx, &[(TypeId, HirTypeDef)])` — pour les late passes
- `is_subclass_of(types, sub, sup)` — primitive de hiérarchie de classes

### Validation
- `cargo test --workspace`
- Recherche regex : aucune occurrence de `is_assignable_in` ou `walk_class_base` ne doit subsister
- Le comportement est strictement identique, c'est un renommage

### Pièges
- Bien renommer toutes les occurrences (incluant les appels via `self.foo`, les imports `use`, et les `pub use`)
- Si certaines APIs sont exportées hors du crate, marquer les anciennes comme `#[deprecated]` une release avant suppression

---

# 🟠 PRIORITÉ 3 — DETTES ARCHITECTURALES

Améliorations structurelles qui ne sont pas des bugs mais facilitent la maintenance.

---

## **TÂCHE P3.1 — S-03 : Éclater `EmitState` (280 → 321 lignes, a grossi !)**

### Problème
`EmitState` à 321 lignes (a augmenté depuis l'audit !) avec 4+ caches à invariants subtils. Aucun de ces invariants n'est testé directement.

Caches portés :
- `local_load_cache`, `heap_ptr_cache`, `heap_ptr_cache_fn`
- `gep_cache`, `gep_value_cache`, `arith_cache`
- `load_cache_block` (marqueur du BB courant)

Stacks :
- `defer_stack`, `cleanup_stack`, `arena_stack`, `loop_stack`

Long-lived :
- `locals`, `params`, `current_class`, `current_this`, `local_slot_classes`, `entry_block`

### Localisation
- `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs`

### Solution recommandée
1. **Diviser** `EmitState` en deux structs :
   - `EmitStateLong` : `locals`, `params`, `current_class`, `current_this`, `local_slot_classes`, `entry_block`, `function_uses_arena`, `heap_ptr_cache_fn` — survivent toute la fonction
   - `EmitStateScoped` : les 4 stacks (`defer_stack`, `cleanup_stack`, `arena_stack`, `loop_stack`) + les 5 caches scoped (`local_load_cache`, `heap_ptr_cache`, `gep_cache`, `gep_value_cache`, `arith_cache`)

2. **Ajouter des debug_asserts** d'invariants à chaque entrée/sortie de bloc :
   ```rust
   // Invariants documentés dans S-03 du second audit
   debug_assert!(self.cleanup_stack.len() == self.defer_stack_frame_count());
   ```

3. **Implémenter `snapshot()` et `restore(snap)`** sur `EmitStateScoped` (cf. P1.3 / B-CG-03 — c'est la même infrastructure)

### Validation
- `cargo test --workspace`
- Mesurer le LoC après refactor : `EmitStateLong` doit être < 150 lignes, `EmitStateScoped` < 200 lignes
- Tous les tests passent

### Pièges
- Cette refacto touche **beaucoup** de call sites. Faire en plusieurs commits :
  1. Introduire les deux nouvelles structs (sans les utiliser)
  2. Migrer les champs un par un avec des wrapper functions sur `EmitState`
  3. Une fois tout migré, supprimer la struct `EmitState` originale
- Attention aux invariants de cache ! Le `local_load_cache` doit être clear à chaque `position_at_end(new_bb)`. Cet invariant doit être préservé exactement.

---

## **TÂCHE P3.2 — S-01 : Éclater `LowerCtx` (33 champs publics)**

### Problème
`LowerCtx` a 33 champs publics, mélangeant :
- État per-programme : `program`, `naming` (ids+sigs), `errors`, `stdlib_meta`, `is_stdlib_module`, `analyze_opts`, `simd_capabilities`
- État per-fonction : `current_function_name` (peut-être renommé), `current_class`, `current_self_param`, `current_locals`, `scope`, `bounds_scope`, `null_scope`, `next_local_id`, `next_param_id`
- État per-expression : `next_hir_node_id`

Les RAII guards `LowerFnCtx::new(ctx)` font la save/restore manuel — propice aux bugs si un nouveau champ est ajouté sans être inclus dans le save/restore.

### Localisation
- `crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs` (33 champs)

### Solution recommandée
Extraire trois structs avec borrow hierarchy stricte :

```rust
/// Survives the entire sema run.
pub struct ProgramCtx {
    pub program: HirProgram,
    pub naming: NamingCache,
    pub errors: Vec<SemanticError>,
    pub stdlib_meta: StdlibMetadata,
    pub is_stdlib_module: bool,
    pub check_flow_ownership: bool,
    pub inline_trivial: bool,
    pub simd_capabilities: Option<axle_common::SimdCapabilities>,
}

/// Per-function context. Holds a `&mut ProgramCtx` plus the
/// per-function state. Constructed at the start of `convert_function`,
/// dropped at the end.
pub struct FunctionCtx<'p> {
    pub program: &'p mut ProgramCtx,
    pub current_class: Option<TypeId>,
    pub current_self_param: Option<ParamId>,
    pub current_locals: Vec<HirLocal>,
    pub scope: ScopeEnv,
    pub bounds_scope: BoundsScope,
    pub null_scope: NullScope,
}

/// Per-expression context for HIR-id allocation.
pub struct ExprCtx<'f, 'p> {
    pub func: &'f mut FunctionCtx<'p>,
    pub next_hir_node_id: NodeId,
}
```

Avec cette structure, le borrow checker enforce l'isolation : impossible d'accéder à un état per-fonction depuis un contexte per-programme.

### Validation
- `cargo test --workspace`
- Tous les call sites doivent compiler avec le nouveau découpage
- Aucun champ "fuyant" entre les niveaux

### Pièges
- C'est une refacto **très lourde** qui peut toucher 50+ fichiers
- Faire en plusieurs commits, par catégorie de champ (program → function → expr)
- Si trop intrusif, **se contenter de marquer les champs en `pub(super)` ou `pub(crate)`** plutôt qu'éclater complètement. Le bénéfice ergonomique est moindre mais le risque aussi.

### Alternative plus légère
Si l'éclatement complet est trop lourd, **se limiter à** :
1. Passer tous les champs publics à `pub(crate)` ou `pub(super)`
2. Ajouter des méthodes `program()`, `function()`, `expr()` qui retournent des références aux groupes logiques
3. Documenter dans le top du fichier les 3 niveaux de scope

---

## **TÂCHE P3.3 — S-08 : `callee_keeps_arg` trop conservateur**

### Problème
`callee_keeps_arg` retourne `true` (= "le callee keep le pointer, donc l'arg doit être heap") pour tout callee dont la signature n'est pas connue (import, lambda). C'est sound mais empêche la promotion stack pour beaucoup de cas légitimes.

### Localisation
- `crates/axle_sema/src/hir_builder/transforms/escape/collector.rs::callee_keeps_arg`

### Solution recommandée
Raffiner — par défaut `true` (sound), mais distinguer les cas :
- **Constructor** → toujours `true` (le `this` lui-même garde l'arg)
- **Method** sur class où la signature est connue → consulter `OwnershipKind` du param correspondant
- **Free function** où la signature est connue → idem
- **Import / Lambda** → `true` (no info)
- **Builtin** → consulter une table (par ex. `print` keep ses args parce que printf, mais `exit` n'en keep aucun)

Pour le mapping `OwnershipKind` → keeps_arg :
- `Borrowed` → `false` (caller retient ownership)
- `Mutable` → `false` (caller retient ownership)
- `Owned` → `true` (transferred)
- `Shared` → `true` (refcount augmenté)

### Tests à ajouter
- Un test qui crée une struct, l'affine via `&local`, et vérifie qu'elle est bien stack-promote dans le HIR final
- Test négatif : un cas avec lambda où on doit rester heap

### Pièges
- L'amélioration peut révéler des bugs latents dans le codegen si certains chemins supposaient implicitement heap. Tester soigneusement.

---

## **TÂCHE P3.4 — B-CG-21 : `function_uses_arena` ne se reset jamais**

### Problème
Le bool est set à `true` à la première rencontre d'un `HirExprKind::ArenaAlloc` dans le body. Jamais reset jusqu'à `emit_function_exit`. Si une refacto sema introduit du DCE qui retire toutes les arena_allocs, le flag reste `true` et `emit_arena_reset_if_used` émet un `axle_arena_reset` inutile.

Aujourd'hui pas un bug observé, mais fragilité.

### Localisation
- `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs::function_uses_arena`
- `crates/axle_codegen/src/hir_codegen/functions/emit_arena_reset_if_used`

### Solution recommandée
**Option 1 (recommandée)** : Recalculer le flag à partir du HIR avant `emit_arena_reset_if_used`. Walker simple sur le body qui cherche un `ArenaAlloc`.

**Option 2** : Retirer le flag complètement et toujours émettre `arena_reset`, en laissant LLVM DCE le call mort si l'arena n'a jamais été touchée. Plus simple, mais émet du IR mort à -O0.

Recommandation : Option 1 si impact perf à -O0 important, sinon Option 2.

### Validation
- Tests d'IR-output : vérifier que `arena_reset` est émis ssi le HIR contient au moins un `ArenaAlloc`

---

## **TÂCHE P3.5 — Rendre `may_throw` un champ par fonction (étape 8 du plan)**

### Problème
Le plan original prévoyait : `axle_hir::HirFunction.may_throw: bool` au lieu de `program.may_throw_set: HashSet<FunctionId>`. Le choix actuel (HashSet global) fonctionne, mais les optimisations HIR-mut futures auront besoin de cette info localement.

### Localisation
- `crates/axle_hir/src/program.rs` — `pub may_throw: HashSet<FunctionId>`
- `crates/axle_sema/src/hir_builder/analysis/may_throw.rs::compute`

### Solution recommandée
1. Ajouter `pub may_throw: bool` à `HirFunction`
2. Adapter `may_throw::compute` pour set ce flag au lieu d'ajouter à un `HashSet`
3. Garder le `HashSet` comme cache de lookup rapide si nécessaire (deux représentations de la même info)
4. Migrer les call sites `program.may_throw.contains(&fid)` vers `program.functions[fid].may_throw`

### Pièges
- Si le `HashSet` est déjà consulté par codegen, vérifier le coût de la migration
- Cette refacto débloque des passes HIR-mut futures (DCE, inlining cross-function avec info de pureté)

---

# 🔧 PRIORITÉ 4 — ROBUSTESSE RUNTIME, UB ET PORTABILITÉ

Bugs qui ne se manifestent pas en pratique aujourd'hui mais sont des dettes à payer.

---

## **TÂCHE P4.1 — B-CG-15 : `malloc_array` ne vérifie pas `count` négatif/nul**

### Problème
`build_array_malloc(elem_ty, count_v, label)` lower vers `@malloc(sizeof(elem_ty) * count_v)`. Si `count_v` est négatif (signed → unsigned conversion produit un énorme nombre), `malloc` retourne soit `NULL` (échec), soit un pointer vers une zone de plusieurs Go (succès) → crash au premier accès ou usage massif de RAM.

Si `count_v == 0`, `malloc(0)` est platform-dependent (libc-spec autorise NULL ou un pointer unique non-dereferenceable). Aucun check.

Sema fait une partie du travail (`array_repeat_non_const`, `bounds::infer::infer_range`) mais pour les counts dynamiques, aucun check runtime.

### Localisation
- `crates/axle_codegen/src/hir_codegen/mem/malloc_array.rs`

### Solution recommandée
Émettre un check runtime conditionnel quand sema ne peut pas prouver `count > 0` :
```
if (count <= 0) {
    panic_runtime("array allocation: invalid size");
}
ptr = malloc(sizeof(elem) * count);
```

Trade-off coût vs sûreté. Possible flag `--unsafe-no-array-checks` pour omettre le check si profilé.

### Pièges
- Vérifier que `bounds::infer` ne peut pas garantir le count > 0 dans tous les cas — sinon le check est mort code après opt
- Le panic doit utiliser le mécanisme d'exception/abort existant, pas `abort()` brut

---

## **TÂCHE P4.2 — B-CG-16 : `inc_dec` ne propage pas les flags d'overflow**

### Problème
`x++` sur un `i32` à `i32::MAX` produit un overflow silencieux (UB en Axle, défini comme wrap sur les CPU x86 mais qui peut différer ailleurs). `apply_arith_op` est appelé avec `ArithOp::Add` sans flag overflow, donc `add nsw` n'est pas émis. LLVM est libre d'optimiser sur l'hypothèse "no signed wrap" ou pas — comportement inconsistant.

### Localisation
- `crates/axle_codegen/src/hir_codegen/assignment/inc_dec.rs`

### Solution recommandée
**Décider d'abord la spec Axle** sur l'overflow :
- **Wrap** (défini) : émettre `add` plain (LLVM semantics : 2-complement wrap)
- **Saturation** : utiliser `@llvm.sadd.sat.iN`
- **UB** (allow optims agressives) : émettre `add nsw`

Recommandation : **Wrap par défaut** (cohérent avec la majorité des langages systèmes "non-Rust"), avec un flag `--checked-arith` pour saturation/panic.

Une fois décidée, propager dans `inc_dec.rs` ET `arith_binary.rs` (cohérence).

### Pièges
- La décision impacte la spec du langage. À ne pas prendre seul.
- Si Wrap, vérifier que LLVM ne fait pas de "magic" : `add` sans flag = wrap garanti.

---

## **TÂCHE P4.3 — Sécurité numérique runtime (N-01, N-02, N-03)**

### N-01 : `srem` (signed remainder) avec `INT_MIN % -1`
LLVM `srem` sur `INT_MIN % -1` est UB (poison value). Codegen Axle émet `srem` directement.

Le peephole `srem_abs_peephole` reconnaît `let v = e % c; if (v < 0) v = -v` et émet `@llvm.abs.iN(@srem)` — invariant correct **uniquement si `c > 0`**. Le peephole ne vérifie pas que `c > 0` à compile time.

**Localisation** : `crates/axle_codegen/src/hir_codegen/ops/mod.rs`, `srem_abs_peephole.rs`.

**Fix** :
- (a) la peephole doit checker que `c` est un littéral positif
- (b) sema doit émettre un E-code (similaire à E0019 pour div) pour `% 0`
- (c) ajouter une note dans la spec Axle sur `INT_MIN % -1`

### N-02 : `sdiv` avec `INT_MIN / -1`
Même cas que N-01 mais sur `sdiv`. UB en LLVM. Codegen Axle ne le protège pas. Sema rejette `/ 0` littéral mais pas `INT_MIN / -1`.

**Fix** : émettre un check runtime conditionnel quand les opérands ne sont pas des littéraux prouvés safe :
```
if (b == -1 && a == INT_MIN) panic_runtime("INT_MIN / -1 overflow");
result = a / b;
```

### N-03 : Shifts `>= width`
LLVM `shl`, `lshr`, `ashr` avec un shift count >= la width du type produit une `poison value`. Sema doit rejeter les shifts littéraux `1 << 32` quand le type est i32.

**Localisation** : `crates/axle_sema/src/hir_builder/expr/binary/bit.rs` ou similaire.

**Fix** : dans le `bit_binary::check`, ajouter :
```rust
if shift_amount >= type_width {
    ctx.err(SemanticError::shift_too_large(...));
}
```

### Pièges (transverse)
- Ces fixes peuvent émettre du code mort si sema/bounds peut prouver safe → vérifier que LLVM DCE bien
- Si Axle vise du code performance-critical, prévoir un flag `--unsafe-arith` pour omettre les checks

---

## **TÂCHE P4.4 — N-05 : Spec décision sur integer overflow (lié à P4.2)**

### Problème
Pour les expressions runtime (`a + b` où `a` et `b` sont des locals), l'overflow n'est pas diagnostiqué — comportement = wrap silencieux à -O0, possiblement optimisé (assumed no-wrap) à -O1+ avec `nsw`.

Le code émet `add` sans le flag `nsw`. C'est conservateur mais empêche certaines optims.

### Localisation
- `crates/axle_codegen/src/hir_codegen/ops/mod.rs::apply_arith_op`

### Solution
1. Décider la spec Axle (lié à P4.2)
2. Selon décision, ajouter un flag CLI `-fno-wrap-int` qui émet `add nsw` partout, ou `--saturating-arith` pour les intrinsics, ou rester en wrap (default).

---

## **TÂCHE P4.5 — Concurrency / spawn (T-01, T-02, T-03, T-04)**

### T-01 : `spawn` peut capturer un pointer vers un local du caller
**Problème** : Les args sont eagerly évalués dans le contexte du caller. Si un argument est `&local` (AddressOf), la valeur produite est une `PointerValue` qui pointe vers le stack frame du caller. Quand le caller return, son stack frame est libéré → use-after-free.

**Localisation** : `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs::lower_spawn_args`

**Fix** :
- (Option 1) Sema rejette les args `spawn fn(&local, ...)` — émettre un E0509 « cannot spawn with a borrow of a caller-local variable ; clone it onto the heap first »
- (Option 2) Auto-promote — si un arg est `&local`, sema le wrap dans un `clone` qui copie sur le heap. Sound mais coûteux.

Recommandation : **Option 1** (diag clair) en premier, Option 2 plus tard.

### T-02 : `spawn` sur une fonction `is_native` accepté silencieusement
**Problème** : Le code accepte `HirCallTarget::Function(fid)` sans checker si `fid.is_native`. Une fonction native a une ABI Rust-side qui peut différer.

**Localisation** : `crates/axle_codegen/src/hir_codegen/concurrency/spawn.rs::resolve_target`

**Fix** : ajouter un check
```rust
if cg.hir.functions[fid.0].is_native {
    return Err(unsupported("cannot spawn native functions"));
}
```

### T-03 : Pas de barrière mémoire avant `spawn`
**Problème** : Le compilateur peut réordonner les writes du caller avant le spawn.

**Fix** : émettre `fence acq_rel` avant l'appel à `axle_spawn_i64`. Coût négligeable, soundness garantie.

### T-04 : `await` sur une future déjà await'd
**Problème** : Si le même handle est await deux fois, comportement runtime imprévisible.

**Fix** : sema ajoute une analyse linéaire sur les `Future` — chaque future est consommée exactement une fois par await. E-code dédié (E0508-style).

### Pièges
- Concurrency est noté **45/100** dans l'audit_notation — c'est le sous-système le plus fragile. Prévoir des tests adversaires (programmes qui essayent de provoquer le UB).

---

## **TÂCHE P4.6 — Portabilité (B-CG-18, B-CG-22, P-01, P-05)**

### B-CG-18 : `LD_LLD_CANDIDATES` hardcoded versions 14-20
Quand LLVM 21 sort, le compilateur fail.

**Localisation** : `crates/axle_codegen/src/binary/linker.rs:49-58`

**Fix** : utiliser `glob` ou scan dynamique de `$PATH` pour matcher `ld.lld*`. Ou élargir la liste à 25.

### B-CG-22 : Caches sur `usize` non portable 32-bit
**Localisation** : `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs::gep_value_cache`, `gep_cache::GepCacheKey`, `arith_cache::ArithCacheKey`

**Fix** : utiliser `u64` directement (`value_ref as u64`) pour garantir 64 bits sur tous les targets.

### P-01 : Cross-compile Linux → Windows non documenté
**Fix** : doc explicite sur la cross-compilation, ou accepter `clang -target x86_64-pc-windows-msvc -fuse-ld=lld-link` comme fallback.

### P-05 : Hardcoded glibc-style libs `-lpthread -ldl -lm -lrt -lutil`
**Localisation** : `crates/axle_codegen/src/binary/linker.rs::configure_unix_linker:226-230`

**Fix** : tenter chaque lib individuellement avec fallback. Ou doc "Axle suppose glibc".

### Pièges
- Toutes ces tâches sont des "polish" plus que des bugs. Faire en bloc en fin de cycle.

---

# 📦 PRIORITÉ 5 — VISIBILITÉ ET ENCAPSULATION

Refacto de surface API pour réduire la fragilité.

---

## **TÂCHE P5.1 — V-01, V-02 : Encapsuler `EmitState`**

### Problème
`EmitState::locals`, `params`, `defer_stack`, `cleanup_stack` etc. sont tous `pub(crate)`. Pas d'encapsulation : n'importe quel module peut muter ces champs. Une refacto qui change la representation interne casse 30+ call sites.

### Localisation
- `crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs`
- `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs` (`state` field)

### Solution recommandée
1. Passer en `pub(super)` (visible seulement dans `hir_codegen/`)
2. Exposer une API typée :
   ```rust
   impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
       pub fn bind_local(&mut self, id: LocalId, slot: LocalSlot<'ctx>) { ... }
       pub fn lookup_local(&self, id: LocalId) -> Option<&LocalSlot<'ctx>> { ... }
       pub fn push_defer(&mut self, stmt: HirStmt) { ... }
       pub fn pop_defer(&mut self) -> Option<Vec<HirStmt>> { ... }
       // ...
   }
   ```
3. Migration progressive : ajouter les methods, migrer les call sites un par un, finalement passer les champs en privé.

### Validation
- `cargo test --workspace`
- Aucun call site externe au module ne doit accéder directement à `cg.state.locals`

### Pièges
- Très lourd (30+ call sites). À faire si P3.1 (S-03 / éclater EmitState) est fait, sinon les 2 refactos sont redondantes.

---

## **TÂCHE P5.2 — V-04, V-05 : Encapsuler `HirProgram`**

### Problème
`HirProgram::types: Vec<(TypeId, HirTypeDef)>` est public. Un consommateur externe peut faire `program.types.push(...)` et casser l'invariant `id == index`. Pareil pour `stdlib_handle_classes: HashSet<TypeId>`.

### Localisation
- `crates/axle_hir/src/program.rs`

### Solution recommandée
1. Passer `types` et `stdlib_handle_classes` en private
2. Exposer `add_type(def) -> TypeId` (qui maintient l'invariant) et `add_stdlib_handle_class(id)`
3. La méthode `push_type` existe peut-être déjà — l'utiliser et marquer le champ direct comme `pub(crate)`

### Pièges
- Si `HirProgram` est consommé hors du crate `axle_hir` (par sema, codegen), bien tracer toutes les modifications directes
- Migration peut être faite en 2 passes : d'abord `pub(crate)`, puis private avec wrapper API

---

## **TÂCHE P5.3 — Tests d'intégration end-to-end et invariants cross-pass**

### Problème
- Tests d'intégration end-to-end : **35/100**
- Tests d'invariants cross-pass : **20/100**

### Solution recommandée

#### Tests d'intégration end-to-end
Créer `tests/binary_emit/` avec ≥ 5 fixtures qui :
1. Compilent un `.axle` source
2. Lancent le binaire produit
3. Vérifient l'exit code et stdout

Exemples de fixtures :
- `hello_world.axle` → exit 0, stdout `Hello, World!\n`
- `arithmetic_chain.axle` → exit avec un nombre calculé
- `class_method.axle` → exit avec valeur d'une method
- `try_catch.axle` → exit selon le path (avec/sans throw)
- `synchronized.axle` → exit selon le lock

#### Tests d'invariants cross-pass
Étendre `crates/axle_sema/tests/invariants.rs` avec :
- Tests d'ordre des passes (tous les checks après tous les transforms HIR-mut)
- Tests de balance des stacks (cleanup_stack, defer_stack toujours équilibrés)
- Tests d'invalidation des caches LLVM (`local_load_cache` clear après chaque `position_at_end`)
- Tests d'idempotence (`const_fold(const_fold(p)) == const_fold(p)`)

### Validation
Ces tests sont la condition nécessaire pour passer la note "Tests d'intégration end-to-end" de 35 à 75+.

---

## **TÂCHE P5.4 — Property-based testing pour les passes HIR-mut (P-03)**

### Problème
Les passes HIR-mut (`const_fold`, `escape::promote`, `inline_trivial`) sont des transformations qui doivent préserver la sémantique. Aucun test ne vérifie cette propriété.

### Solution recommandée
Ajouter un crate ou module `tests/property_tests.rs` avec `proptest` :

```rust
#[proptest]
fn const_fold_is_idempotent(prog: HirProgram) {
    let folded_once = const_fold::run(prog.clone());
    let folded_twice = const_fold::run(folded_once.clone());
    prop_assert_eq!(folded_once, folded_twice);
}

#[proptest]
fn const_fold_preserves_types(prog: HirProgram) {
    let folded = const_fold::run(prog.clone());
    for (orig_fn, folded_fn) in prog.functions.iter().zip(&folded.functions) {
        for (orig_expr, folded_expr) in walk_exprs(orig_fn).zip(walk_exprs(folded_fn)) {
            prop_assert_eq!(orig_expr.ty, folded_expr.ty);
        }
    }
}
```

### Pièges
- Construire un générateur `Arbitrary for HirProgram` est non-trivial. Peut commencer par des programmes simples (juste arith + let).
- `proptest` n'est pas dans les deps actuelles — l'ajouter en `dev-dependency`.

---

# 📋 RÈGLES D'EXÉCUTION POUR CLAUDE CODE

1. **Une tâche = un commit atomique** avec message `[audit-residuel-XX] description`
2. **Validation après chaque tâche** : `cargo test --workspace` doit passer
3. **Pas de mélange de priorités** : finir P1 entièrement avant P2, etc.
4. **En cas de doute** : s'arrêter et demander confirmation
5. **Tests** : ajouter les tests recommandés DANS le même commit que le fix
6. **Documentation** : mettre à jour `.claude/docs/` si applicable

---

# 🎯 ORDRE D'EXÉCUTION RECOMMANDÉ

### Sprint 1 — Bugs vrais (1-2 jours)
1. P1.1 — B-SEMA-02 (consume::check branch-blind)
2. P1.2 — B-SEMA-06 (loop fixpoint rebind)
3. P1.3 — B-CG-03 (flush_pending_defers transactionnel)

### Sprint 2 — Doublons (1 jour)
4. P2.1 — D-01 resolve_local helper
5. P2.2 — D-03 peel_to_addressable_root
6. P2.3 — D-05 renommage is_assignable

### Sprint 3 — Architecture (2-3 jours)
7. P3.4 — B-CG-21 function_uses_arena recompute (rapide)
8. P3.3 — S-08 callee_keeps_arg
9. P3.5 — may_throw en champ HirFunction
10. P3.1 — S-03 éclater EmitState (gros)
11. P3.2 — S-01 éclater LowerCtx (très gros, optionnel)

### Sprint 4 — Robustesse (2-3 jours)
12. P4.1 — B-CG-15 malloc_array count check
13. P4.2 — B-CG-16 inc_dec overflow flags (décision spec)
14. P4.3 — N-01, N-02, N-03 sécurité numérique
15. P4.5 — T-01, T-02, T-03, T-04 concurrency
16. P4.6 — B-CG-18, P-01, P-05 portabilité

### Sprint 5 — Surface API + Tests (1-2 jours)
17. P5.1 — V-01, V-02 encapsuler EmitState
18. P5.2 — V-04, V-05 encapsuler HirProgram
19. P5.3 — Tests d'intégration end-to-end
20. P5.4 — Property-based testing

---

# ✅ CRITÈRES DE SUCCÈS

À la fin de l'exécution :

- ✅ Tous les tests existants passent
- ✅ Note attendue : **85-88/100** (vs 78-82 actuel)
- ✅ Aucun faux-positif E0280/E0505 sur les patterns documentés
- ✅ Tests d'invariants cross-pass étendus avec ≥ 10 tests
- ✅ Tests d'intégration end-to-end avec ≥ 5 fixtures `tests/binary_emit/`
- ✅ Aucune occurrence direct de `cg.state.locals.get(&` hors du module helper
- ✅ Documentation à jour dans `.claude/docs/` pour les changements

---

# 🚫 CE QU'IL NE FAUT **PAS** TOUCHER

Les points suivants sont des **choix design assumés** (commentaires explicatifs déjà dans le code). Ne pas les modifier sauf si on souhaite consciemment changer la décision :

| Point | Justification dans le code |
|---|---|
| **B-SEMA-04** `ImportId(0)` sentinel | `calls.rs:44-52` — pas alloué tant que Import lowering n'est pas livré |
| **B-SEMA-05** `assert!` au lieu de `Result` pour `IdTable::freeze` | `tables.rs` — internal callers, structural violation |
| **B-CG-01** Pop manuel au lieu de RAII guard | `synchronized.rs` — commentaire explique pourquoi RAII guard ne peut pas appeler du code user |
| **B-CG-02** Throw chemin séparé du canonical exit | `exit.rs:22-32` — ordering différent justifié pour try-scope dispatch |
| **B-CG-19** Pas de timeout linker | "vanishingly rare in practice" |
| **W-04** Tests inline `mod tests {}` | choix de discipline, pas un bug |

---

# 📚 RÉFÉRENCES

Ce document agrège les recommandations non-appliquées des 3 audits :
- **audit1** (rapport-audit-axle-sema-codegen.md) — 2488 lignes, structurel
- **audit2** (rapport-audit-axle-sema-codegen-2.md) — 1171 lignes, complémentaire  
- **audit_notation** (notation-audit-axle.md) — 253 lignes, chiffré

Les audits sources ne sont **pas** nécessaires pour exécuter ce plan — toutes les informations critiques sont reprises ici.

---

**Fin du document.** Bonne chance ! 🚀
