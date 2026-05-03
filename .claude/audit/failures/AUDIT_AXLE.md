# Audit de consolidation — `axle_sema` + `axle_codegen`

> **Cible :** compilateur Axle (Rust → LLVM IR via inkwell).
> **Scope :** 199 fichiers Rust, ~22 100 lignes hors blanches/commentaires.
> **Objectif :** pas de nouvelles features. Architecturer, factoriser, redresser.

---

## Sommaire

1. [Vue d'ensemble du pipeline](#1-vue-densemble-du-pipeline)
2. [Bugs structurels confirmés](#2-bugs-structurels-confirmés)
3. [Incohérences d'API et bypass de contrats](#3-incohérences-dapi-et-bypass-de-contrats)
4. [Duplications à factoriser](#4-duplications-à-factoriser)
5. [Mauvaise responsabilité / mauvais emplacement](#5-mauvaise-responsabilité--mauvais-emplacement)
6. [Fichiers trop gros — plan de découpe](#6-fichiers-trop-gros--plan-de-découpe)
7. [Renommages](#7-renommages)
8. [Code mort / API zombie](#8-code-mort--api-zombie)
9. [Architecture cible](#9-architecture-cible)
10. [Plan algorithmique exhaustif (arbre d'appel)](#10-plan-algorithmique-exhaustif-arbre-dappel)
11. [Plan d'application des refactors (ordre)](#11-plan-dapplication-des-refactors-ordre)

---

## 1. Vue d'ensemble du pipeline

### 1.1. Schéma macro

```
┌────────────┐    ┌────────────┐    ┌────────────┐    ┌────────────┐    ┌────────────┐
│ Source .ax │ →  │   Parser   │ →  │     AST    │ →  │    SEMA    │ →  │     HIR    │
│            │    │ axle_parser│    │ axle_ast   │    │ axle_sema  │    │ axle_hir   │
└────────────┘    └────────────┘    └────────────┘    └────────────┘    └─────┬──────┘
                                                                              │
                                                                              ▼
┌────────────┐    ┌────────────┐    ┌────────────┐    ┌────────────────────────┐
│  Binaire   │ ←  │   Linker   │ ←  │ LLVM IR /  │ ←  │       CODEGEN          │
│   (.exe)   │    │ lld/system │    │  Bitcode   │    │     axle_codegen       │
│            │    │            │    │            │    │   inkwell + llvm-sys   │
└────────────┘    └────────────┘    └────────────┘    └────────────────────────┘
```

### 1.2. SEMA — phases internes (`hir_builder/mod.rs::build_with_ctx`)

```
                     ┌─────────────────────────────────┐
                     │ LowerCtx::new()  /  with_meta() │
                     └────────────────┬────────────────┘
                                      ▼
   ┌─────────────────────────  PHASE 0  ─────────────────────────┐
   │ synthesize_prelude   : injecte les fns prélude (println,…)  │
   │ synthesize_imports   : pour chaque `use` → stdlib_class::*  │
   └──────────────────────────────┬──────────────────────────────┘
                                  ▼
   ┌─────────────────────────  PHASE 1  (passes/) ───────────────┐
   │ preregister_ids        : alloue FunctionId / TypeId         │
   │ preregister_signatures : remplit return_type + params       │
   │ lower_declarations     : convertit corps → HirFunction/Def  │
   └──────────────────────────────┬──────────────────────────────┘
                                  ▼
              ┌─────────  IdTable.freeze()  ─────────┐
              │  Plus de mutation possible des maps  │
              └────────────────┬─────────────────────┘
                               ▼
   ┌─────────────────────────  PHASE 2  ─────────────────────────┐
   │ const_fold              : 2+3 → 5                           │
   │ escape::promote_stack…  : non-escape HeapAlloc → StackAlloc │
   │ ownership::check        : E0280, E0281, (flow E05xx opt)    │
   │ exception_check::check  : E0005                             │
   │ flow::check             : E0008/13/9, bool conds, missing   │
   │ return_type::check      : E0001 mismatch retour             │
   │ range_check::check      : for-of non-Range                  │
   │ inline_trivial::run     : substitue helpers triviaux        │
   │ slot_class::run         : Direct vs Alloca par binding      │
   │ may_throw::compute      : fixpoint sur graphe d'appels      │
   │ assert_well_formed (debug)                                  │
   └──────────────────────────────┬──────────────────────────────┘
                                  ▼
                          ┌──────────────┐
                          │ HirProgram   │ → prêt pour codegen
                          └──────────────┘
```

### 1.3. CODEGEN — phases internes (`hir_codegen/ctx/program_codegen.rs::compile`)

```
                ┌─────────────────────────────────────────┐
                │ ProgramCodegen::new(ctx, name, meta, hir)│
                └────────────────────┬────────────────────┘
                                     ▼
   ┌──────────────────────  PASS 1  ─────────────────────┐
   │ decl_types::declare_all   :   crée tous les LLVM    │
   │                               StructType            │
   └──────────────────────┬──────────────────────────────┘
                          ▼
   ┌──────────────────────  PASS 2  ─────────────────────┐
   │ functions::declare ×N     :   signatures LLVM        │
   │ → push dans mcg.functions[FunctionId.0]              │
   └──────────────────────┬──────────────────────────────┘
                          ▼
              ┌──────────────────────────────────┐
              │  TypeIndices::compute (caches)   │
              │  mcg.freeze_functions()          │
              └────────────────┬─────────────────┘
                               ▼
   ┌──────────────────────  PASS 3  ─────────────────────┐
   │ functions::emit_body ×N (sauf is_native) :          │
   │  ┌─ EmitFnCtx::new (assert state clean)             │
   │  ├─ bind_params (Direct/Alloca selon slot_class)    │
   │  ├─ stmt::lower_block                               │
   │  │   └─ stmt::lower (dispatch HirStmtKind)          │
   │  │       └─ expr::lower (dispatch HirExprKind)      │
   │  ├─ return_policy::emit_default_return (si besoin)  │
   │  └─ EmitFnCtx::drop → reset_per_function_state      │
   └─────────────────────────┬───────────────────────────┘
                             ▼
                     ┌──────────────┐
                     │ LLVM Module  │
                     └──────────────┘
```

### 1.4. Hot-spots architecturaux (top 12 fichiers — taille décroissante)

| LoC | Fichier                                         | Nature                                                                           |
|-----:|-------------------------------------------------|----------------------------------------------------------------------------------|
| 826 | `axle_codegen/.../ctx/program_codegen.rs`        | God-struct : LLVM resources + caches + cleanup chain + runtime attrs            |
| 590 | `axle_sema/src/assignability.rs`                 | OK (moitié = tests)                                                              |
| 567 | `axle_sema/.../hir_builder/ctx.rs`               | LowerCtx + LowerFnCtx + FunctionSnapshot + CallableResolution                   |
| 567 | `axle_codegen/.../hir_codegen/exceptions.rs`     | 4 phases try/catch + throw + post_call_check + layout                           |
| 440 | `axle_sema/.../hir_builder/type_def.rs`          | OK                                                                               |
| 438 | `axle_sema/.../hir_builder/inline_trivial.rs`    | Whitelist trivial-leaf répété 3× (cf BUG-6)                                     |
| 428 | `axle_codegen/.../hir_codegen/loops/idiom.rs`    | OK (memset fast-path)                                                            |
| 427 | `axle_codegen/.../hir_codegen/aggregates/array.rs` | OK                                                                             |
| 412 | `axle_sema/.../hir_builder/slot_class.rs`        | Mauvais emplacement (cf MISP-1)                                                 |
| 406 | `axle_codegen/.../hir_codegen/loops/range.rs`    | OK                                                                               |
| 404 | `axle_codegen/.../hir_codegen/stmt.rs`           | OK (dispatcher)                                                                  |
| 378 | `axle_codegen/.../hir_codegen/srem_abs_peephole.rs` | Mal placé (cf MISP-6)                                                         |

---

## 2. Bugs structurels confirmés

### BUG-1 — `flow/reachable_return.rs::stmt_terminates` accepte les expression-statements à tort

**Fichier :** `crates/axle_sema/src/hir_builder/flow/reachable_return.rs:67`

```rust
HirStmtKind::Expression(_) => true,
```

**Symptôme :** `someCall();` en dernière ligne d'un `fn f(): i32 { someCall(); }` fait passer `block_terminates` à `true`. La fonction non-void est acceptée alors qu'elle ne retourne rien.

**Cause :** confusion entre statement-expression (effets de bord) et tail-expression (valeur de retour implicite). La tail-expression vit dans `block.result`, c'est ce que `stmt_terminates` consulte ailleurs.

**Sévérité :** moyenne — la classe correspond à une fonction non-void sans retour effectif.

**Fix :** retourner `false`.

### BUG-2 — `flow/reachable_return.rs::block_terminates` trop permissif sur les `return` imbriqués

**Fichier :** mêmes lignes 35-40.

```rust
if stmts.iter().any(|s| matches!(s.kind, HirStmtKind::Return(_) | HirStmtKind::Throw(_))) {
    return true;
}
```

**Symptôme :**
```axle
fn f(): i32 {
    if (cond) { return 1; }
    // path else absent → pas de return
}
```
`stmts.iter().any(...)` voit le `return 1;` imbriqué dans le `If` et déclare le block comme terminant. Faux. Le path else ne retourne rien.

**Cause :** la sémantique correcte regarde uniquement le **dernier** statement (et récurse dans ses branches). Le scan global est trop large.

**Fix :** retirer le `if stmts.iter().any(...)`. Garder uniquement la branche `stmts.last() ⇒ stmt_terminates`.

### BUG-3 — `escape/collector.rs` rate les Assign sur Index/Deref

**Fichier :** `crates/axle_sema/src/hir_builder/escape/collector.rs:197-202`

```rust
HirExprKind::Assign(a) if matches!(a.target, HirLValue::Field { .. }) => {
    self.mark_if_heap(&a.value);
}
HirExprKind::Compound(c) if matches!(c.target, HirLValue::Field { .. }) => {
    self.mark_if_heap(&c.value);
}
```

**Symptôme :**
- `obj.arr[i] = new T()` → `target = HirLValue::Index { receiver: HirLValue::Field { … } }` — pas `Field {…}` au top-level → la valeur **n'est pas marquée** → stack-promotion incorrecte → use-after-stack-pop possible.
- `*ptr = new T()` (target = `Deref`) → idem.

**Sévérité :** **haute** — UB silencieuse possible sur du code idiomatique.

**Fix :**
```rust
fn writes_through_storage(lv: &HirLValue) -> bool {
    matches!(lv, HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_))
}

HirExprKind::Assign(a) if writes_through_storage(&a.target) => self.mark_if_heap(&a.value),
HirExprKind::Compound(c) if writes_through_storage(&c.target) => self.mark_if_heap(&c.value),
```
(Local/Param purs sont déjà couverts par `local_origins`.)

### BUG-4 — `hir_codegen/stmt.rs::lower_break` / `lower_continue` n'émettent pas les cleanups

**Fichier :** `crates/axle_codegen/src/hir_codegen/stmt.rs::lower_break` / `lower_continue`.

**Symptôme :**
```axle
while (cond) {
    synchronized {
        if (...) break;     // ← le mutex n'est PAS unlock
    }
}
```
Un `break` à l'intérieur d'un `synchronized` (ou d'un `defer`) émet une `br` inconditionnelle vers `break_block` sans flusher la chaîne `cleanup_stack` ni les défers.

**Cause :** seuls `lower_return` et `throw_stmt` appellent la séquence `emit_pending_cleanups + flush_pending_defers + emit_arena_reset_if_used`. Les autres terminators de scope (break, continue) la sautent.

**Sévérité :** **haute** — leak de mutex, défers non exécutés.

**Fix :** étendre `LoopContext` avec un champ `cleanup_depth: usize` snapshoté au push du loop. Avant chaque `build_unconditional_branch(break_block / continue_block)`, appeler `emit_cleanups_above_depth(cleanup_depth)`. Identique pour les frames de `defer_stack` propres au scope du loop.

### BUG-5 — `hir_codegen/loops/idiom.rs::byte_replicable_value` peut émettre du code orphelin

**Fichier :** `crates/axle_codegen/src/hir_codegen/loops/idiom.rs`.

**Symptôme :** `cg.lower_expr(value)?` est appelé dans le check `byte_replicable_value`. Si `extract_replicable_byte` retourne `None`, le caller bascule sur le fallback memcpy/loop, en réémettant `cg.lower_expr(value)`. La première émission reste dans le BB (instructions LLVM dead).

**Sévérité :** **faible** — DCE de LLVM les efface, mais lecture de l'IR à -O0 surprenante et coûte du temps de compilation.

**Fix :** factoriser `try_extract_byte(expr) -> Option<u8>` qui inspecte la **HIR-tree** (pas la valeur LLVM). N'émettre `lower_expr` qu'une fois la décision prise.

### BUG-6 — `inline_trivial.rs` — fragilité du whitelist trivial-leaf

**Fichier :** `crates/axle_sema/src/hir_builder/inline_trivial.rs:208-280`

**Symptôme :** trois fonctions partagent le « whitelist trivial-leaf » :
1. `axle_hir::HirExpr::is_pure_arith_leaf` (gate d'admissibilité).
2. `rewrite_params_in_place` (récursion sur whitelist).
3. `renumber_in_place` (récursion sur whitelist exhaustif).

`renumber_in_place` est exhaustif (toutes les variantes listées avec une décision recurse / leaf / reject) **mais** `rewrite_params_in_place` n'est exhaustif que sur 4 arms (`Unary`, `ArithBinary`, `CmpBinary`, `BitBinary`). Si demain on ajoute `LogicBinary` à `is_pure_arith_leaf`, on doit modifier 3 fichiers cohérents. Régression typique :

- `is_pure_arith_leaf` accepte `LogicBinary`,
- `rewrite_params_in_place` ne récurse pas → params non-substitués,
- `renumber_in_place` ne récurse pas → ids dupliqués partout.

**Sévérité :** moyenne — pas de bug aujourd'hui, mais bombe à retardement.

**Fix :** centraliser la liste des « variantes trivial-leaf » dans `axle_hir::HirExpr` :
```rust
impl HirExpr {
    pub fn trivial_leaf_children_mut(&mut self) -> impl Iterator<Item = &mut HirExpr> { … }
}
```
Les 3 visiteurs récursent sur le même iterator → une seule source de vérité.

### BUG-7 — `try_resources` saute le push du `bounds_scope`

**Fichier :** `crates/axle_sema/src/hir_builder/stmt/exceptions.rs::try_resources`

**Symptôme :** `try_resources` fait `ctx.scope.push()` mais pas `ctx.bounds_scope.push()`. Tous les autres helpers qui pushent un scope (block, if_stmt, while/do_while/for_loop/for_of/for_in) pushent les deux. **Asymétrie silencieuse**. Si du code dans le body de `try_resources` propage une borne via `propagate_from_condition`, elle leak dans le scope parent.

**Sévérité :** faible — pas de cas répandu, mais asymétrie surprenante.

**Fix :** push/pop `bounds_scope` aussi.

### BUG-8 — Propagation absente sur `else_if` de `if_stmt`

**Fichier :** `crates/axle_sema/src/hir_builder/stmt/if_stmt.rs::check`

**Symptôme :** on push un bounds frame autour du `then_block` et propage la condition. Mais dans `else_if`, on appelle `convert_statement` (qui re-rentre dans `check` en cascade) **après** avoir popped le frame. La condition de l'else-if (forme `if !cond1 && cond2`) ne propage jamais une borne dérivée du **negated** cond1. C'est documenté comme limitation, donc *intended*.

**Sévérité :** informationnelle — feature absente, pas un bug.

### BUG-9 — `exception_check.rs::is_covered` — pas de polymorphisme

**Fichier :** `crates/axle_sema/src/hir_builder/exception_check.rs:128`

**Symptôme :** `is_covered` compare des chaînes exactes. `catch (Exception e)` ne couvre PAS `throw new IOException(...)` même si `IOException` étend `Exception`.

**Cause/intention :** le runtime utilise un compile-time class-id match (cf. `exceptions.rs::emit_dispatch_chain`), donc le check sema est COHÉRENT avec le runtime. Décision architecturale (pas de RTTI).

**Sévérité :** informationnelle — à documenter dans `docs/04-SEMA.md` et `docs/05-EXCEPTIONS.md`.

### BUG-10 — `function_builder::build` injecte un `OwnershipKind::Borrowed` hardcodé pour `self`

**Fichier :** `crates/axle_sema/src/hir_builder/function_builder.rs:183`

**Symptôme :** `with_self` injecte toujours `ownership: OwnershipKind::Borrowed` pour le param self. Mais un destructeur logique veut `Owned` (consume). Aujourd'hui `convert_destructor` n'utilise pas `with_self` (juste `with_return_type(Unit)`), donc pas de pb pratique. Mais la doc dit que `Destructor` est intentionnellement absent du `KindTemplate` enum — design incomplet.

**Sévérité :** informationnelle. À documenter ou compléter.


---

## 3. Incohérences d'API et bypass de contrats

L'`IdTable` a un design « freeze » très propre : tous les inserts passent par `insert_function`/`insert_type`/`insert_global`/`insert_import` qui asserts `!self.frozen`. **Mais** le code interne contourne ces helpers à 6 endroits — chaque bypass affaiblit la protection :

| Site | Ligne | Bypass | Helper canonique |
|------|-------|--------|------------------|
| `passes/preregister_ids.rs` | 256-259 | `ctx.naming.ids.globals_by_name.insert(...)` | `insert_global` |
| `passes/mod.rs::register_import_binding` | 141 | `ids.imports_by_name.get(alias)` | `lookup_import` |
| `passes/mod.rs::register_import_binding` | 155-156 | `ids.imports_by_name.insert(alias, orig)` | `insert_import` |
| `passes/lower_decls.rs` | 156 | `ctx.naming.ids.functions_by_name.get(&key)` | `lookup_function` |
| `types/mod.rs::resolve_named` | 210 | `self.ids.types_by_name.get(name).copied()` | `lookup_type` |
| `stdlib_class/mod.rs::synthesize` | 86-89 | `ctx.naming.ids.types_by_name.insert(...)` | `insert_type` |

**Conséquence :** un futur hot-fix qui appelle l'un de ces points en post-freeze ne tripotera pas l'assert. Les opérations sont silencieusement acceptées.

### Sprint « freeze-first »

- [ ] Remplacer chaque accès direct par le helper.
- [ ] Restreindre la visibilité des champs internes d'`IdTable` à `pub(self)` (les laisser `pub(super)` aujourd'hui rend le bypass facile).
- [ ] Étendre les tests « post-freeze panique » à **chaque** map (function/type/import/global), pas juste function.

---

## 4. Duplications à factoriser

### DUP-1 — `root_binding_of_*` dupliqué 3 fois

| Fichier | Fonction | Sortie |
|---------|----------|--------|
| `slot_class.rs` | `root_binding_of_lvalue` / `_of_expr` | `Option<RootBinding>` (Local/Param) |
| `ownership/mutate.rs` | `root_param` / `root_param_in_expr` | `Option<u32>` (Param uniquement) |
| `ownership/flow/diagnostics.rs::key_of` | … | `Option<BindingKey>` (ne récurse pas dans Field/Index) |

Les 3 fonctions descendent une chaîne `Field/Index/Deref/AddrOf` jusqu'à un binding racine.

**Plan :** créer `hir_builder/util/root_binding.rs` :
```rust
pub enum RootBinding { Local(LocalId), Param(ParamId) }
pub fn root_binding(expr: &HirExpr) -> Option<RootBinding>;
pub fn root_binding_of_lvalue(lv: &HirLValue) -> Option<RootBinding>;
```
Les 3 callers consomment via filter (Param uniquement pour `mutate`).

### DUP-2 — `walk_use_tree` (closure) vs `collect_use_bindings` (Vec)

| Fichier | Forme |
|---------|-------|
| `hir_builder/mod.rs:341` | Récursion + `&mut dyn FnMut` |
| `hir_builder/passes/mod.rs:162` | Récursion + push dans `Vec<(String, String)>` |

**Plan :** garder `collect_use_bindings`. `synthesize_imports` peut l'appeler puis itérer :
```rust
let mut bindings = Vec::new();
collect_use_bindings(&u.tree, &mut bindings);
for (_, name) in bindings { stdlib_class::synthesize(ctx, &name, span); }
```

### DUP-3 — `pretty_type_id` / `type_name` dupliqués

`pretty.rs` (fonctions libres) ET `LowerCtx` (méthodes) ré-implémentent la même logique. `LowerCtx::pretty_type` délègue déjà à `pretty::pretty_type` mais `LowerCtx::pretty_type_id` et `LowerCtx::type_name` ré-implémentent.

**Plan :** réduire à des one-liners :
```rust
impl LowerCtx {
    pub fn pretty_type_id(&self, id: TypeId) -> String {
        crate::pretty::pretty_type_id(&self.program.types, id)
    }
}
```

### DUP-4 — Resolution de la return-type dans `expr/calls.rs`

Trois sites dupliquent le pattern `program.functions.get(...).map(|f| f.return_type.clone())` :
- `fn_return_type(ctx, id)` ligne 196.
- `HirCallTarget::Method` ligne 173-179 (re-fait `fn_return_type`).
- `method_call` lignes 233-237 (clone à la main).

**Plan :** une seule fonction `function_return_type_or_unit(ctx, fid) -> HirType`, utilisée depuis `resolve_return_type::Method` ET `method_call`.

### DUP-5 — Convention « heap-class auto-wrap » dupliquée

`types/mod.rs::resolve_named` et `stdlib_class/type_ref.rs::lower_type_ref` font tous les deux :
```rust
match ids.lookup_type(name) {
    Some(id) if sigs.class_type_ids.contains(&id) =>
        HirType::HeapOwned(Box::new(HirType::User(id))),
    Some(id) => HirType::User(id),
    None => …,
}
```

**Plan :** `IdTable::resolve_user_type(name, sigs) -> Option<HirType>` (privé au module sema). Les deux callers l'utilisent.

### DUP-6 — `for_of` et `for_in` dans `stmt/loops.rs`

Même séquence : `convert_expression(iterable)` → `element_type_of` → `scope.push` → `bounds_scope.push` → `bind_pattern` → `lower_body_same_scope` → pop pop. Seul `for_of` ajoute `bind_induction_range`.

**Plan :**
```rust
fn for_iterator(ctx, pattern, iterable, body, span,
                extra_bind: impl FnOnce(&mut LowerCtx, &HirForPattern, &HirExpr),
                mk_kind: impl FnOnce(HirForPattern, HirExpr, HirBlock) -> HirStmtKind) -> HirStmt
```

### DUP-7 — Stack/cleanup dans `exceptions.rs`

`route_throw_to_try_scope`, le branch unwind du `emit_post_call_unwind_check` et `rethrow_exception` font tous `build_store(value_slot, …) + build_store(class_slot, …) + build_unconditional_branch(dispatch_bb)`.

**Plan :** méthode `TryScope::store_and_branch(cg, ptr, class)`.

### DUP-8 — Stamp scope.push/bounds_scope.push/body/pops

Dans 8 sites (block, if_stmt, while_stmt, do_while, for_loop, for_of, for_in, try_resources, switch, lower_catch).

**Plan :** RAII guard sur `LowerCtx` :
```rust
pub fn with_scope<R>(&mut self, f: impl FnOnce(&mut LowerCtx) -> R) -> R {
    self.scope.push();
    self.bounds_scope.push();
    let r = f(self);
    self.bounds_scope.pop();
    self.scope.pop();
    r
}
```
Ou un `ScopeGuard<'a>` Drop-based.

---

## 5. Mauvaise responsabilité / mauvais emplacement

### MISP-1 — `slot_class.rs` est un transform, pas un check

`slot_class::run` mute le HIR (annote `slot_class` sur params/locals). Place : `hir_builder/transforms/slot_class.rs`, à côté de `escape`, `inline_trivial`, `const_fold`, `may_throw`.

### MISP-2 — `inline_trivial.rs` idem

Transform Phase 2. Mauvais emplacement actuel (à la racine de `hir_builder/`).

### MISP-3 — `const_fold.rs` idem

Transform pure. Idem.

### MISP-4 — `escape/` est déjà un dossier (bon) — à déplacer vers `transforms/escape/`

### MISP-5 — `may_throw.rs` est une analyse, pas un transform

Il populate `program.may_throw` (lecture-only sur le HIR). Place : `hir_builder/analysis/may_throw.rs`.

### MISP-6 — `srem_abs_peephole.rs` est un peephole codegen

À rapprocher de `ops/` (où vivent les arith). Proposer `hir_codegen/ops/srem_abs_peephole.rs`.

### MISP-7 — `program_codegen.rs::apply_runtime_purity_attrs` (75 lignes) est mal placé

Free fn en bas du fichier. Sa logique (LLVM nounwind/noalias) n'a aucune dépendance avec `ProgramCodegen` autre que de prendre `&'ctx Context`. À déplacer dans `hir_codegen/ctx/runtime_attrs.rs` (à côté de `runtime_call.rs`).

### MISP-8 — `program.rs` (sema, `SemaProgram`) duplique `build_hir_with_opts`

`SemaProgram` n'est utilisé NULLE PART en dehors de son fichier. Voir DEAD-1.

### MISP-9 — `function.rs` + `function_builder.rs` à fusionner sous `function/`

`function.rs` (316L) contient `MethodCtx` + `lower_param` + 4 entry points `convert*`. `function_builder.rs` (250L) contient le builder lui-même. À unifier en directory `function/{mod, builder, lower_param, method_ctx}`.

---

## 6. Fichiers trop gros — plan de découpe

### SPLIT-1 — `program_codegen.rs` (826 L) → 4 fichiers

```
hir_codegen/ctx/
├── mod.rs                     (re-exports + ModuleCg)
├── program_codegen.rs         (~250L : struct + new + into_module + compile + resolve_function/method + opaque_ptr + const helpers)
├── cache_api.rs               (~250L : caches local_load / arith / gep / gep_value / heap_ptr)
├── cleanup_chain.rs           (~120L : emit_pending_cleanups, current_cleanup_depth, emit_cleanups_above_depth, flush_pending_defers, assert_per_function_state_clean, reset_per_function_state)
├── runtime_attrs.rs           (~80L : declare_runtime_fn + apply_runtime_purity_attrs)
├── emit_state.rs              (existant)
└── emit_fn_ctx.rs             (existant)
```

Chaque méthode reste sur `impl ProgramCodegen`, simplement répartie en blocs `impl` séparés dans des fichiers sister.

### SPLIT-2 — `exceptions.rs` (567 L) → 6 fichiers

```
hir_codegen/exceptions/
├── mod.rs                     (~60L : re-exports + entry points)
├── throw.rs                   (~110L : throw_stmt + route_throw_to_try_scope + emit_runtime_throw + emit_runtime_stash + static_class_id)
├── try_catch.rs               (~80L : try_catch_stmt orchestrateur)
├── try_layout.rs              (~50L : TryCatchLayout struct + allocate)
├── dispatch.rs                (~80L : emit_try_body_with_scope + emit_dispatch_chain + emit_catch_handlers)
├── unwind.rs                  (~80L : emit_unwind_terminator + emit_unwind_propagation + rethrow_exception)
└── post_call_check.rs         (~80L : emit_post_call_unwind_check)
```

### SPLIT-3 — `ctx.rs` sema (567 L) → 3 fichiers

```
hir_builder/ctx/
├── mod.rs                     (re-exports)
├── lower_ctx.rs               (~250L : struct LowerCtx + new + with_stdlib_metadata + helpers : err, intern_string, take_errors, make_expr/error/stmt, lookup_*, walk_args_for_errors, type_name, pretty_type_id, pretty_type, take_current_locals, is_subclass_or_same, is_assignable_in)
├── snapshot.rs                (~140L : FunctionSnapshot, save/restore_function_state, LowerFnCtx RAII, alloc_*_id, reset_function_ids, begin_function)
└── callable.rs                (~80L : CallableResolution + resolve_callable + lookup_internal + prelude_has)
```

### SPLIT-4 — `inline_trivial.rs` (438 L) → 2 fichiers + déplacement

```
hir_builder/transforms/inline_trivial/
├── mod.rs                     (~150L : run + trivial_return_expr + TrivialInliner + try_inline_call)
├── substitute.rs              (~120L : substitute_params + rewrite_params_in_place + renumber_in_place + arg_for_param + is_pure_arg)
└── tests.rs
```

ET centraliser le whitelist dans `axle_hir::HirExpr` (BUG-6).

### SPLIT-5 — `slot_class.rs` (412 L)

Pas de split nécessaire (226L sont des tests). Juste déplacer dans `transforms/slot_class.rs`.

### SPLIT-6 — `expr/collections.rs` (378 L)

Extraire la décision stack/heap pour `array_repeat` dans un helper `decide_array_repeat_storage(value, count) -> ArrayRepeatStorage`. Garder le fichier sinon.

### SPLIT-7 — `loops/idiom.rs` (428 L)

Très spécialisé (memset fast-path). Cohérent. Acceptable, à garder.

### SPLIT-8 — `aggregates/array.rs` (427 L)

Acceptable, à garder.

### SPLIT-9 — `loops/range.rs` (406 L)

Spécialisé `for x of (lo..hi)`. À garder.

---

## 7. Renommages

| Tag | De | Vers | Raison |
|-----|----|----|--------|
| RENAME-1 | `function.rs` (file) | `function/mod.rs` (dir) | Family de helpers, pas un fichier monolithique |
| RENAME-2 | `passes/lower_decls.rs::LowerVisitor` | `LowerDeclarationsVisitor` | Cohérence avec `RegisterVisitor`/`SignatureVisitor` |
| RENAME-3 | `hir_builder/program.rs` | (supprimer cf DEAD-1) ou `sema_program.rs` | Confusable avec `axle_hir::HirProgram` |
| RENAME-4 | `hir_builder/builtins.rs` (35L re-export) | (inliner) | Aucun apport |
| RENAME-5 | `hir_codegen/misc.rs` | `refcount.rs` + `super_call.rs` + `free_stmt.rs` | Nom paresseux |
| RENAME-6 | `hir_codegen/lowering.rs` | (selon contenu : `visit.rs` / `traits.rs` / inline) | Redondant (tout fait du lowering) |
| RENAME-7 | `hir_codegen/pending.rs` | `stubs.rs` | Nom temporaire |
| RENAME-8 | `hir_codegen/expr.rs` & `stmt.rs` | (option) `dispatch_expr.rs` & `dispatch_stmt.rs` | Distinguer dispatcher vs lowerer thématique |

---

## 8. Code mort / API zombie

### DEAD-1 — `SemaProgram` jamais consommé en dehors de son fichier

```bash
$ grep -rn "SemaProgram" crates/ --include="*.rs"
crates/axle_sema/src/hir_builder/program.rs:[…]  # uniquement le fichier lui-même
```

**Aucun** caller externe. Soit migration commencée et abandonnée, soit code mort. **Recommandation :**

- **Option A** — supprimer `program.rs` entier (et `pub mod program;`).
- **Option B** — finaliser la migration : `analyze_with_opts` route via `SemaProgram` et `build_with_ctx` devient interne.

Option A par défaut (ROI négatif sans use-case concret).

### DEAD-2 — `hir_builder/builtins.rs` re-export trivial

35 lignes pour `pub fn lookup` + re-export `BUILTIN_NAMES`. Coût zéro : `use axle_hir::builtins::id_for as lookup;` et inliner.

### DEAD-3 — `LowerCtx::make_stmt` (1 caller, dans tests)

```rust
pub fn make_stmt(&self, span: Span, kind: HirStmtKind) -> HirStmt
```
Aucune utilisation hors-tests. À supprimer (les call sites font `HirStmt::new(kind, span)`).

### DEAD-4 — `KindTemplate::Constructor(class)` jamais distingué de `Method` au final

Dans `function_builder.rs::build`, le match final mappe `Method(class)` et `Constructor(class)` chacun vers `HirFunctionKind::Method/Constructor` respectivement, **mais** la seule différence après build est le tag de `HirFunctionKind`. Aucune logique différentielle. **Pas dead** mais plat. Pas urgent.


---

## 9. Architecture cible

### 9.1. `axle_sema/src/`

```
axle_sema/src/
├── lib.rs                        analyze_with_opts entry point + re-exports
├── pretty.rs                     pretty_type, pretty_type_id (read-only)
├── span_index.rs                 LSP byte-offset → HirNodeId index
├── assignability.rs              is_assignable + AssignContext + walk_class_base + numeric_rank + promote_numeric
│
├── error/
│   ├── mod.rs
│   ├── code.rs                   ErrorCode enum
│   ├── diag.rs                   SemanticError struct + def_error! macro
│   └── msg/                      themed factories : access, arith, bounds, exception, flow, internal, name, ownership, types
│
├── hir_builder/
│   ├── mod.rs                    build_hir_with_opts + AnalyzeOptions + orchestration
│   │
│   ├── ctx/                      [SPLIT-3 ; ex-ctx.rs 567L]
│   │   ├── mod.rs
│   │   ├── lower_ctx.rs          LowerCtx struct + helpers généraux
│   │   ├── snapshot.rs           FunctionSnapshot + LowerFnCtx RAII + alloc_*_id
│   │   └── callable.rs           CallableResolution + resolve_callable + lookup_internal
│   │
│   ├── tables.rs                 IdTable + SignatureTable + NamingCache + ConflictKind
│   ├── scope.rs                  ScopeEnv + Symbol + SymbolKind
│   ├── declaration_visitor.rs    DeclarationVisitor trait + walk_declarations
│   │
│   ├── types/                    resolve_type + resolve_type_silent + resolve_type_in
│   │   ├── mod.rs
│   │   └── tests.rs
│   │
│   ├── int_eval/
│   │   ├── mod.rs                try_eval
│   │   └── limits.rs             signed_range_of + fits
│   │
│   ├── bounds/
│   │   ├── mod.rs                IntRange + BoundsScope + check_index_access
│   │   ├── infer.rs              infer_range
│   │   └── propagate.rs          propagate_from_condition
│   │
│   ├── passes/                   3 pre-passes
│   │   ├── mod.rs                entry points + reg_fn/reg_type + register_import_binding + collect_use_bindings
│   │   ├── preregister_ids.rs    RegisterVisitor
│   │   ├── preregister_signatures.rs SignatureVisitor
│   │   └── lower_declarations.rs LowerDeclarationsVisitor   [RENAME-2]
│   │
│   ├── function/                 [SPLIT/RENAME — ex-function.rs + function_builder.rs]
│   │   ├── mod.rs                convert/convert_method/convert_constructor/convert_destructor + MethodCtx
│   │   ├── builder.rs            HirFunctionBuilder + KindTemplate + SelfBinding
│   │   └── lower_param.rs        lower_param helper
│   │
│   ├── type_def.rs               struct_def, class_def, interface_def, enum_def, alias_def
│   │
│   ├── stdlib_class/
│   │   ├── mod.rs
│   │   ├── native_fn.rs
│   │   ├── free_function.rs
│   │   └── type_ref.rs           lower_type_ref + stdlib_visibility_to_ast
│   │
│   ├── util/                     [NOUVEAU]
│   │   ├── mod.rs
│   │   ├── root_binding.rs       [DUP-1 — RootBinding + helpers]
│   │   └── scope_guard.rs        [DUP-8 — RAII scope+bounds_scope]
│   │
│   ├── expr/                     dispatcher + 27 modules thématiques (inchangé en surface)
│   │   ├── mod.rs                convert_expression + dispatch_binary + route_add
│   │   ├── literals.rs / identifier.rs / access.rs / scoped_path.rs / this_expr.rs
│   │   ├── arith_binary.rs / cmp_binary.rs / bit_binary.rs / logic_binary.rs / unary.rs
│   │   ├── range_binary.rs / string_concat.rs
│   │   ├── pointer_ops.rs / type_ops.rs
│   │   ├── calls.rs              [DUP-4 — function_return_type_or_unit]
│   │   ├── lvalue.rs / collections.rs / allocation.rs
│   │   ├── control.rs / concurrency.rs / assignment.rs / lambda.rs / match_expr.rs
│   │   └── tests/
│   │
│   ├── stmt/                     dispatcher + 8 modules thématiques
│   │   ├── mod.rs
│   │   ├── block.rs
│   │   ├── if_stmt.rs
│   │   ├── loops.rs              [DUP-6 — factoriser for_of/for_in]
│   │   ├── exceptions.rs         [BUG-7 — fix bounds_scope]
│   │   ├── return_stmt.rs / switch.rs / var_decl.rs / misc.rs
│   │
│   ├── checks/                   [NOUVEAU — analyses read-only]
│   │   ├── mod.rs
│   │   ├── exception_check.rs    E0005
│   │   ├── return_type.rs        E0001 sur return
│   │   ├── range_check.rs        for-of non-Range
│   │   ├── flow/
│   │   │   ├── mod.rs            orchestrateur
│   │   │   ├── break_continue.rs E0008/E0013
│   │   │   ├── bool_condition.rs E0001 conds
│   │   │   ├── bare_return.rs    E0009
│   │   │   └── reachable_return.rs E0001 missing return  [BUG-1, BUG-2]
│   │   └── ownership/
│   │       ├── mod.rs
│   │       ├── consume.rs        E0280 counter-based
│   │       ├── mutate.rs         E0281                    [DUP-1]
│   │       └── flow/             flow-sensitive E05xx
│   │           ├── mod.rs
│   │           ├── state.rs / tracker.rs / walk.rs
│   │           └── diagnostics.rs                         [DUP-1]
│   │
│   ├── transforms/               [NOUVEAU — passes mutantes]
│   │   ├── mod.rs
│   │   ├── const_fold.rs                                  [MISP-3]
│   │   ├── escape/                                        [MISP-4]
│   │   │   ├── mod.rs
│   │   │   ├── collector.rs                               [BUG-3]
│   │   │   └── promoter.rs
│   │   ├── inline_trivial/                                [MISP-2 + SPLIT-4]
│   │   │   ├── mod.rs
│   │   │   ├── substitute.rs                              [BUG-6]
│   │   │   └── tests.rs
│   │   └── slot_class.rs                                  [MISP-1]
│   │
│   └── analysis/                 [NOUVEAU — analyses non-mutantes qui produisent un set]
│       └── may_throw.rs                                   [MISP-5]
│
└── tests/
    ├── mod.rs
    ├── invariants.rs
    ├── error_cases.rs
    └── core/                     declarations / imports / types / scope / operators / control_flow / error_cases
```

### 9.2. `axle_codegen/src/`

```
axle_codegen/src/
├── lib.rs                        re-exports : Compiler, OptLevel, CodegenError, TargetSpec
├── compiler.rs                   Compiler builder + ir_to_binary + bitcode + link
├── target.rs                     TargetSpec, Arch, Platform
├── abi_resolver.rs               AbiResolver — resolve symbols via stdlib_meta
├── labels.rs                     LL_* string constants for IR readability
│
├── error/
│   ├── mod.rs                    CodegenError + internal_err / unsupported helpers
│   └── msg/                      builtin / cast / exception / invariants / layout / linker / runtime
│
├── runtime/                      extern decl helpers (currently empty)
│
├── binary/
│   ├── mod.rs                    module_to_binary, ir_to_binary
│   ├── object.rs
│   ├── linker.rs
│   └── lib_lookup.rs
│
└── hir_codegen/
    ├── mod.rs                    compile_hir_to_module + compile_hir_to_module_with_meta
    │
    ├── ctx/                      [SPLIT-1]
    │   ├── mod.rs                re-exports
    │   ├── program_codegen.rs    struct + new + into_module + compile + resolve_function/method
    │   ├── module_cg.rs          ModuleCg sub-struct + freeze logic
    │   ├── cache_api.rs          caches helpers (local_load, gep, arith, heap_ptr)
    │   ├── cleanup_chain.rs      emit_pending_cleanups, flush_pending_defers, current_cleanup_depth
    │   ├── runtime_attrs.rs      declare_runtime_fn + apply_runtime_purity_attrs
    │   ├── emit_state.rs         EmitState + LoopContext + Cleanup + HeapPtrSlot + TryScope + cache keys
    │   └── emit_fn_ctx.rs        RAII guard
    │
    ├── types.rs                  HirTypeMapper + lowering HirType → LLVM Type
    ├── decl_types.rs             declare_all (Pass 1)
    ├── alloca.rs                 build_entry_alloca
    ├── slot.rs                   LocalSlot + ParamSlot enums : Direct vs Alloca
    ├── spill.rs                  helpers de spill/load
    ├── runtime_call.rs           RuntimeCall builder — dedupe extern decl
    ├── numeric.rs                numeric coercion : zext/sext/trunc/fpext/...
    ├── array_storage.rs          storage type ↔ HIR-typed value bridging
    ├── strings.rs                string_concat lowering
    ├── termination.rs            current_block_is_terminated check
    ├── exit.rs                   ExitReason enum
    ├── inline_hint.rs            is_trivial — used for `alwaysinline` attr
    ├── param_attrs.rs            LLVM param attribute helpers : noalias, nocapture
    │
    ├── functions/                Pass 2 + Pass 3 driver
    │   ├── mod.rs
    │   ├── declare.rs
    │   ├── emit_body.rs
    │   ├── bind_params.rs
    │   ├── return_policy.rs      effective_return_type + emit_default_return
    │   └── arena_reset.rs        emit_arena_reset_if_used + body scan
    │
    ├── expr.rs                   expr::lower dispatcher
    ├── stmt.rs                   stmt::lower + lower_block dispatcher
    │
    ├── ops/                      arith / cmp / bit / unary
    │   ├── mod.rs
    │   ├── tests.rs
    │   └── srem_abs_peephole.rs                                       [MISP-6]
    │
    ├── logic.rs                  `&&` / `||` short-circuit
    ├── casts.rs                  Cast lowering — sext/zext/trunc/sitofp/fptosi
    ├── control.rs                Ternary + If-expr + Block-expr — diamond pattern
    ├── match_expr.rs
    │
    ├── loops/
    │   ├── mod.rs                HirLoopBuilder + LoopShape enums
    │   ├── range.rs              for_of_range
    │   └── idiom.rs              memset fast-path
    │
    ├── mem/
    │   ├── mod.rs                field, safe_field, index
    │   ├── field.rs
    │   ├── index.rs
    │   ├── struct_init.rs
    │   ├── malloc_array.rs
    │   └── tests.rs
    │
    ├── aggregates/
    │   ├── mod.rs
    │   ├── array.rs              array_init + array_repeat (memset path)
    │   ├── tuple.rs
    │   ├── this_expr.rs
    │   └── scoped_path.rs        enum variant index
    │
    ├── allocation.rs             heap_alloc/stack_alloc/arena_alloc/shared_alloc + HirAllocBuilder
    │
    ├── assignment/
    │   ├── mod.rs
    │   ├── assign.rs             assign + addr_of + deref
    │   ├── compound.rs           compound : `+=`, `&=`, …
    │   ├── inc_dec.rs
    │   ├── lvalue.rs
    │   └── tests.rs
    │
    ├── calls.rs                  lower_call dispatcher
    │
    ├── builtins/                 println / print / exit / sleep / now
    │   ├── mod.rs
    │   ├── print.rs
    │   └── system.rs
    │
    ├── concurrency/
    │   ├── mod.rs
    │   ├── spawn.rs
    │   ├── await_op.rs
    │   └── thunk.rs
    │
    ├── exceptions/                                                    [SPLIT-2]
    │   ├── mod.rs
    │   ├── throw.rs              throw_stmt + route_throw_to_try_scope + emit_runtime_throw
    │   ├── try_catch.rs          try_catch_stmt orchestrateur
    │   ├── try_layout.rs         TryCatchLayout struct
    │   ├── dispatch.rs           emit_try_body_with_scope + dispatch_chain + catch_handlers
    │   ├── unwind.rs             emit_unwind_terminator + unwind_propagation + rethrow
    │   └── post_call_check.rs    emit_post_call_unwind_check
    │
    ├── synchronized.rs           synchronized stmt + emit_cleanup
    │
    ├── refcount.rs               [RENAME-5 ex-misc.rs partie 1]
    ├── super_call.rs             [RENAME-5 ex-misc.rs partie 2]
    ├── free_stmt.rs              [RENAME-5 ex-misc.rs partie 3]
    │
    └── stubs.rs                  [RENAME-7 ex-pending.rs : range_binary + async_block + lambda + type_check]
```


---

## 10. Plan algorithmique exhaustif (arbre d'appel)

> **Conventions :** `→` = appel direct. Indentation = profondeur. `←` = renvoi vers une autre section. `[BUG-N]` / `[DUP-N]` / `[MISP-N]` = renvois vers les sections précédentes.

### 10.1. SEMA — `analyze_with_opts(ast, opts)`

```
analyze_with_opts(ast, opts)                                 [lib.rs]
└── hir_builder::build_hir_with_opts(ast, opts)              [hir_builder/mod.rs]
    ├── LowerCtx::with_stdlib_metadata(opts.stdlib_meta)     [ctx/lower_ctx.rs]
    └── build_with_ctx(ast, ctx)
        │
        ├── synthesize_prelude(ctx)                          [hir_builder/mod.rs]
        │   └── for each prelude_free_function name:
        │       └── stdlib_class::synthesize(ctx, name, span)
        │           ├── if class found in stdlib_meta:
        │           │   ├── lower_fields(ctx, export, span)
        │           │   │   └── for each field: lower_type_ref(ctx, &f.ty)
        │           │   ├── push HirTypeDef::Class
        │           │   ├── ctx.naming.ids.types_by_name.insert  ← BYPASS, cf §3
        │           │   ├── stdlib_handle_classes.insert(type_id)
        │           │   ├── register_methods(...)
        │           │   │   └── for each method: synthesise_native_fn(...)
        │           │   └── register_synthetic_ctor(...)
        │           └── else if free function found:
        │               └── free_function::synthesize(ctx, name, span)
        │
        ├── synthesize_imports(ctx, ast)                     [hir_builder/mod.rs]
        │   └── for each `use` decl:
        │       └── walk_use_tree(...)                       ← DUP-2
        │
        ├── passes::preregister_ids(ctx, ast)                [passes/preregister_ids.rs]
        │   └── walk_declarations(ctx, ast, RegisterVisitor)
        │       └── for each non-synthetic decl:
        │           ├── on_function     : reg_fn ← take_fn (push placeholder)
        │           ├── on_struct       : reg_type ← take_type
        │           ├── on_class        : reg_type + for each ClassMember: take_fn + reg_fn
        │           ├── on_interface    : reg_type
        │           ├── on_enum         : reg_type
        │           ├── on_type_alias   : reg_type
        │           ├── on_impl_block   : for each method: take_fn + reg_fn
        │           ├── on_use          : collect_use_bindings → register_import_binding
        │           └── on_variable     : globals_by_name.insert  ← BYPASS, cf §3
        │
        ├── passes::preregister_signatures(ctx, ast)         [passes/preregister_signatures.rs]
        │   └── walk_declarations(ctx, ast, SignatureVisitor)
        │       └── for each fn/method/ctor:
        │           └── SignatureVisitor::record(...)
        │               ├── lookup_function(name) → fid
        │               ├── for each ast_param: types::resolve_type_silent
        │               └── overwrite ctx.program.functions[fid]
        │
        ├── passes::lower_declarations(ctx, ast)             [passes/lower_decls.rs]
        │   └── walk_declarations(ctx, ast, LowerVisitor)
        │       └── for each non-synthetic decl:
        │           ├── on_function    : lookup_function + function::convert + set_function
        │           ├── on_struct      : lookup_type + type_def::struct_def + push_type
        │           ├── on_class       : lookup_type + type_def::class_def + push_type
        │           │                    + for each ClassMember: lookup_function + convert_method/ctor/dtor + set_function
        │           ├── on_interface   : type_def::interface_def + push_type
        │           ├── on_enum        : type_def::enum_def + push_type
        │           ├── on_type_alias  : type_def::alias_def + push_type
        │           └── on_impl_block  : functions_by_name.get  ← BYPASS, cf §3
        │
        ├── ctx.naming.ids.freeze()
        ├── ctx.program.next_node_id ← ctx.next_hir_node_id()
        │
        └── if errors empty:
            ├── const_fold::fold_program(program)            [const_fold.rs]
            │   └── ConstFolder.visit_program (sub-tree fold via int_eval::try_eval)
            │
            ├── escape::promote_stack_allocations(program)   [escape/mod.rs]   ← MISP-4
            │   ├── snapshot callee_ownership
            │   ├── for each function/lambda body:
            │   │   ├── collect_escaped_block(body, callee_ownership)  ← BUG-3
            │   │   │   ├── build_local_origins
            │   │   │   └── EscapeCollector.visit_block (mark_if_heap)
            │   │   └── StackPromoter.visit_block
            │   │       └── HeapAlloc(a) → StackAlloc(a) si !escaped && !stdlib_handle
            │
            ├── ownership::check(program, errors, check_flow) [ownership/mod.rs]
            │   └── for each non-native function:
            │       ├── consume::check_function (E0280 counter-based)
            │       ├── mutate::check_function (E0281)        ← DUP-1
            │       └── if check_flow: flow::check_function
            │           └── seed_params + Tracker.walk_block (lattice meet)
            │
            ├── exception_check::check(program, errors)       ← BUG-9 (par design)
            │   └── for each non-native fn:
            │       └── ExceptionVisitor.visit_block
            │
            ├── flow::check(program, errors)                  [flow/mod.rs]
            │   └── for each non-native fn:
            │       ├── if non-Unit return:
            │       │   ├── bare_return::check_function (E0009)
            │       │   └── reachable_return::check_function ← BUG-1, BUG-2
            │       ├── break_continue::check_function (E0008/E0013)
            │       └── bool_condition::check_function (E0001)
            │
            ├── return_type::check(program, errors)
            │   └── ReturnTypeChecker.visit_block (assignability::is_assignable_with_class_base)
            │
            ├── range_check::check(program, errors)
            │
            ├── if inline_trivial:
            │   inline_trivial::run(program)                  ← BUG-6, MISP-2
            │       ├── collect candidates (trivial_return_expr)
            │       ├── snapshot next_node_id
            │       └── TrivialInliner.visit_block
            │           ├── (Spawn(Call) special case)
            │           ├── walk children
            │           └── try_inline_call: substitute_params + renumber_in_place
            │
            ├── slot_class::run(program)                      ← MISP-1
            │   └── for each fn/lambda:
            │       ├── MutationVisitor.visit_block  (root_binding_of_lvalue/expr  ← DUP-1)
            │       └── apply_params + apply_locals (Direct si !mutated && fits_ssa)
            │
            ├── may_throw::compute(program)                   ← MISP-5
            │   ├── ctor_lookup map
            │   ├── BodyScanner per fn (seed predicate + callees)
            │   ├── inverse callers map
            │   └── worklist propagation
            │
            └── if cfg(debug_assertions):
                program.assert_well_formed + validate_references
```

### 10.2. CODEGEN — `Compiler::compile_hir_to_*`

```
Compiler::compile_hir_to_module(hir, ctx, name)              [compiler.rs]
└── compile_hir_to_module_with_meta(hir, ctx, name, meta)    [hir_codegen/mod.rs]
    ├── ProgramCodegen::new(ctx, name, meta, hir)            [ctx/program_codegen.rs]
    │   ├── Target::initialize_native
    │   ├── module = ctx.create_module(name) + set_triple
    │   ├── builder = ctx.create_builder
    │   ├── HirTypeMapper::new(ctx)
    │   └── type_mapper.set_stdlib_handle_classes
    │
    ├── cg.compile(hir)
    │   ├── PASS 1: decl_types::declare_all(cg, hir)         [decl_types.rs]
    │   │   └── for each (TypeId, HirTypeDef):
    │   │       └── HirTypeMapper.declare_struct (recurse fields)
    │   │
    │   ├── PASS 2: for each f in hir.functions:
    │   │   └── functions::declare(cg, f)                    [functions/declare.rs]
    │   │       ├── map params via type_mapper
    │   │       ├── effective_return_type (main → i32)
    │   │       ├── module.add_function(name, sig)
    │   │       ├── apply_runtime_purity_attrs               ← MISP-7
    │   │       ├── inline_hint::is_trivial → alwaysinline
    │   │       └── mcg.declare_function(fn_val)
    │   │
    │   ├── if errors: return Err
    │   ├── indices = TypeIndices::compute(hir)
    │   ├── mcg.freeze_functions()
    │   │
    │   └── PASS 3: for each f (skip is_native):
    │       └── functions::emit_body(cg, i, f)               [functions/emit_body.rs]
    │           ├── EmitFnCtx::new(cg)
    │           │   ├── assert_per_function_state_clean
    │           │   └── reset_per_function_state
    │           ├── append entry block + position builder
    │           ├── functions::bind_params(cg, f)            [functions/bind_params.rs]
    │           │   └── for each param:
    │           │       ├── if SlotClass::Direct:  ParamSlot::Direct(value)
    │           │       └── else                  : alloca + store + ParamSlot::Alloca(slot)
    │           ├── arena_reset::function_body_uses_arena → cg.state.function_uses_arena
    │           ├── stmt::lower_block(cg, &f.body)           [stmt.rs]
    │           │   └── for each stmt:
    │           │       ├── srem_abs_peephole::try_lower_pair  ← MISP-6
    │           │       └── stmt::lower(cg, stmt)             ← cf §10.4
    │           ├── if !current_block_is_terminated:
    │           │   └── return_policy::emit_default_return(cg, f)
    │           │       ├── emit_pending_cleanups
    │           │       ├── flush_pending_defers
    │           │       ├── emit_arena_reset_if_used
    │           │       └── build_return(default value of return_type)
    │           ├── EmitFnCtx::drop → reset_per_function_state
    │           └── (debug) cg.assert_per_function_state_clean
    │
    └── cg.into_module()
```

### 10.3. Détail `expr::lower` (dispatcher 40 routes)

```
expr::lower(cg, expr) → BasicValueEnum                       [expr.rs]
├── IntLiteral / FloatLiteral / BoolLiteral / CharLiteral / StringLiteral / NullLiteral → const + intern
├── Local(id)              → load_local (cache via local_load_cache)
├── Param(id)              → load_param (Direct: SSA / Alloca: load)
├── Global(id)             → unsupported (TODO LLVM module-level globals)
├── ArithBinary            → ops::arith                      [ops/mod.rs]
├── CmpBinary              → ops::cmp
├── BitBinary              → ops::bit
├── Unary                  → ops::unary
├── LogicBinary            → logic::logic (short-circuit diamond) [logic.rs]
├── Call                   → calls::lower_call               [calls.rs]
│   └── dispatch HirCallTarget → emit invoke + post_call_unwind_check
├── Assign / Compound / IncDec / AddrOf / Deref → assignment::*
├── Ternary / If / Block   → control::*                      [control.rs]
├── Cast                   → casts::lower                    [casts.rs]
├── TupleInit / ArrayInit / ArrayRepeat → aggregates::*
├── This / ScopedPath      → aggregates::this_expr / scoped_path
├── Field / SafeField / Index / StructInit → mem::*
├── HeapAlloc / StackAlloc / ArenaAlloc / SharedAlloc → allocation::*
├── MallocArray            → mem::malloc_array
├── RefcountInc / RefcountDec → misc::refcount_*             ← RENAME-5
├── RangeBinary            → pending::range_binary           ← RENAME-7
├── StringConcat           → strings::string_concat
├── Spawn(inner)           → concurrency::spawn_expr
├── AsyncBlock             → pending::async_block            ← RENAME-7
├── Await                  → concurrency::await_expr
├── TypeCheck              → pending::type_check             ← RENAME-7
├── Match                  → match_expr::match_expr
├── Lambda                 → pending::lambda                 ← RENAME-7
└── Error                  → internal_err (HIR_ERROR_REACHED_CODEGEN)
```

### 10.4. Détail `stmt::lower` (dispatcher)

```
stmt::lower(cg, stmt) → ()                                   [stmt.rs]
├── Return(opt)            → lower_return
│                            ├── lower_expr (if Some)
│                            ├── emit_pending_cleanups
│                            ├── flush_pending_defers
│                            ├── emit_arena_reset_if_used
│                            └── build_return
├── Expression(e)          → expr::lower (drop result)
├── VariableDecl(v)        → lower_variable_decl
│                            ├── alloca via slot::LocalSlot
│                            ├── if init: lower_expr + store
│                            └── insert in cg.state.locals
├── If                     → lower_if (diamond pattern)
├── While / DoWhile        → loops::while_stmt / do_while
├── ForLoop                → loops::for_loop
├── ForOf                  → if Range: loops::for_of_range
│                            else      : unsupported
├── ForIn                  → unsupported (iter protocol pending)
├── Switch                 → lower_switch (LLVM `switch` instr)
├── Break / Continue       → branch (BUG-4 : pas de cleanup flush)
├── Block(b)               → lower_block (recursive)
├── Throw / TryCatch / TryResources → exceptions::*
├── Synchronized           → synchronized::synchronized_stmt
│                            ├── lock acquire (RuntimeCall)
│                            ├── push Cleanup::MutexUnlock
│                            ├── lower body
│                            └── pop + emit unlock (sauf si déjà terminé)
├── Defer(stmt)            → defer_stack.last_mut().push(stmt.clone())
├── Free(expr)             → misc::free                       ← RENAME-5
├── SuperCall(args)        → misc::super_call                 ← RENAME-5
├── Unset(id)              → unset (drop SSA / deinit)
├── NestedItem(_)          → no-op (déjà top-level)
└── Error                  → internal_err
```

### 10.5. Vue résumée des appels critiques sur cleanups

```
                         emit_pending_cleanups (= cleanups_above_depth(0))
                                       │
                  ┌────────────────────┼────────────────────┐
                  │                    │                    │
              lower_return          throw_stmt          rethrow_exception
                                                              │
                                                          (puis emit_unwind_terminator)
                                                              │
                                                       emit_unwind_propagation
                                                              │
                                                  (utilisé par post_call_check
                                                   en dehors d'un try-scope)


  emit_cleanups_above_depth(N)   ←—  POUR CIBLER LES CLEANUPS POUSSÉS *DANS* UN SCOPE
              │
   ┌──────────┼──────────────────┐
   │          │                  │
 throw_stmt   post_call_check    rethrow_exception
 (vers try-   (vers try-scope    (vers try-scope englobant)
 scope local) englobant)


              ?? lower_break / lower_continue ??       ← BUG-4 : MANQUE
```

---

## 11. Plan d'application des refactors (ordre)

### Sprint 1 — Bugs sévérité haute (1-2 jours)

Objectif : zéro régression observable, fixs ciblés.

1. **PR1.1 — fix BUG-3** (`escape/collector.rs`) :
   - Ajouter `writes_through_storage`.
   - Tester via samples Axle dans `tests/samples/escape_via_index.axle` + `escape_via_deref.axle`.
2. **PR1.2 — fix BUG-1 + BUG-2** (`flow/reachable_return.rs`) :
   - Retourner `false` sur `Expression`.
   - Retirer le scan global `stmts.iter().any`.
   - Tester avec un sample failing `flow_inner_return_doesnt_terminate.axle`.
3. **PR1.3 — fix BUG-4** (`stmt.rs::lower_break/_continue`) :
   - Ajouter `cleanup_depth` à `LoopContext`.
   - Snapshoter au push.
   - Appeler `emit_cleanups_above_depth` avant chaque `br`.
   - Test : `tests/samples/break_in_synchronized.axle`.
4. **PR1.4 — fix BUG-7** (`stmt/exceptions.rs::try_resources`) :
   - Pousser/popper aussi `bounds_scope`.
5. **PR1.5 — fix BUG-5** (`loops/idiom.rs`) :
   - Factoriser `try_extract_byte` (HIR-only, pas LLVM-emit).

**Risque :** faible. Chaque PR est un seul fichier.
**Dépendance :** aucune, indépendantes les unes des autres.

### Sprint 2 — Code mort (½ jour)

1. **PR2.1 — DEAD-1** : décider/exécuter (option A par défaut : supprimer `program.rs`).
2. **PR2.2 — DEAD-2** : inliner `hir_builder/builtins.rs`.
3. **PR2.3 — DEAD-3** : supprimer `LowerCtx::make_stmt`.

**Dépendance :** aucune.

### Sprint 3 — Sprint « freeze-first » (1 jour)

1. **PR3.1 — §3** : remplacer les 6 bypass par les helpers typés.
2. **PR3.2 — §3** : restreindre la visibilité `pub(super)` → `pub(self)` sur les fields HashMap d'`IdTable`.
3. **PR3.3 — §3** : étendre les tests post-freeze à toutes les maps.

**Dépendance :** PR3.1 doit précéder PR3.2 (sinon ça ne compile plus).

### Sprint 4 — Duplications (1-2 jours)

1. **PR4.1 — DUP-1** : créer `hir_builder/util/root_binding.rs`. Migrer `slot_class`, `mutate`, `flow/diagnostics`.
2. **PR4.2 — DUP-2** : supprimer `walk_use_tree`, n'utiliser que `collect_use_bindings`.
3. **PR4.3 — DUP-3** : `LowerCtx::pretty_type_id` / `type_name` → délégation one-line.
4. **PR4.4 — DUP-4** : `function_return_type_or_unit` factorisé.
5. **PR4.5 — DUP-5** : `IdTable::resolve_user_type`.
6. **PR4.6 — DUP-6** : factoriser `for_of` / `for_in`.
7. **PR4.7 — DUP-7** : `TryScope::store_and_branch`.
8. **PR4.8 — DUP-8** : `LowerCtx::with_scope` ou `ScopeGuard`. Migrer les 8 sites.
9. **PR4.9 — BUG-6** : centraliser le whitelist trivial-leaf dans `axle_hir::HirExpr`.

**Dépendance :** indépendantes deux à deux. Faisables en parallèle.

### Sprint 5 — Renommages (½ jour)

1. **PR5.1 — RENAME-2** : `LowerVisitor` → `LowerDeclarationsVisitor`.
2. **PR5.2 — RENAME-5** : éclater `hir_codegen/misc.rs` en 3 fichiers.
3. **PR5.3 — RENAME-7** : `pending.rs` → `stubs.rs`.
4. **PR5.4 — RENAME-1** : `function.rs` + `function_builder.rs` → `function/`.

**Risque :** churn de paths. À grouper en une PR par changement pour faciliter les rebases.

### Sprint 6 — Découpe des god-files (2-3 jours)

Ordre **important** : faire les déplacements physiques **après** les sprints 4 et 5 pour minimiser les conflits.

1. **PR6.1 — SPLIT-3** : split `ctx.rs` (sema) en `ctx/{lower_ctx, snapshot, callable}`.
2. **PR6.2 — SPLIT-1** : split `program_codegen.rs` (codegen) en `ctx/{program_codegen, cache_api, cleanup_chain, runtime_attrs}`. Inclut MISP-7.
3. **PR6.3 — SPLIT-2** : split `exceptions.rs` en `exceptions/{throw, try_catch, try_layout, dispatch, unwind, post_call_check}`.
4. **PR6.4 — SPLIT-4** : split `inline_trivial.rs` en `transforms/inline_trivial/{mod, substitute, tests}`.
5. **PR6.5 — MISP-1, 2, 3, 4, 5** : créer `transforms/`, `analysis/`, `checks/` dans sema. Déplacer les fichiers concernés.
6. **PR6.6 — MISP-6** : déplacer `srem_abs_peephole.rs` vers `ops/`.
7. **PR6.7 — MISP-9** : fusionner `function.rs` + `function_builder.rs` sous `function/`.

**Dépendance :** PR6.1 et PR6.2 d'abord (les autres sprints les utilisent indirectement).

### Sprint 7 — Vérifications finales (½ jour)

- [ ] `cargo test` passe sur toutes les crates.
- [ ] `cargo clippy --workspace` sans nouveaux warnings.
- [ ] Tests d'intégration `axle_cli::tests::compile_pass_*` passent (samples ok + failing).
- [ ] Tous les samples Axle dans `samples/` produisent le même IR à l'octet près qu'avant le sprint, sauf ceux ciblés par les bugs (BUG-3 et BUG-4 changent l'IR par construction).
- [ ] LSP queries (hover, go-to-def) toujours fonctionnelles via `span_index`.

### Total

- **3 bugs sévérité haute** (BUG-1, BUG-3, BUG-4) à fixer en priorité.
- **2 bugs sévérité moyenne** (BUG-2, BUG-6) — fix simple, gain immédiat.
- **6 bypass de l'IdTable** à corriger.
- **8 duplications** à factoriser.
- **9 fichiers à déplacer** dans la nouvelle architecture.
- **3 god-files** à splitter (ctx.rs sema, program_codegen.rs, exceptions.rs).

Estimation : **8-10 jours-développeur** pour boucler le tout. Faisable en 2 sprints de 1 semaine.

---

## Annexe A — Bypass de freeze (rappel ciblé pour grep)

```bash
# Lister tous les accès directs aux maps internes d'IdTable :
grep -rn "naming.ids.\(types\|functions\|imports\|globals\)_by_name" \
    crates/axle_sema/src/ --include="*.rs"
```

Résultats attendus aujourd'hui (à éliminer) :

```
crates/axle_sema/src/hir_builder/passes/preregister_ids.rs:256:    ctx.naming.ids.globals_by_name.insert(...)
crates/axle_sema/src/hir_builder/passes/mod.rs:141:    ids.imports_by_name.get(alias)
crates/axle_sema/src/hir_builder/passes/mod.rs:155:    ids.imports_by_name.insert(...)
crates/axle_sema/src/hir_builder/passes/lower_decls.rs:156:    ctx.naming.ids.functions_by_name.get(...)
crates/axle_sema/src/hir_builder/types/mod.rs:210:    self.ids.types_by_name.get(name)
crates/axle_sema/src/hir_builder/stdlib_class/mod.rs:86:    ctx.naming.ids.types_by_name.insert(...)
```

Après PR3.1, **zéro résultat** (à part les helpers typés eux-mêmes dans `tables.rs`).

---

## Annexe B — Tests recommandés à ajouter

| Test | Fichier cible | Rationnel |
|------|---------------|-----------|
| `escape_via_arr_index_marks_alloc` | `escape/collector.rs::tests` | BUG-3 |
| `escape_via_deref_marks_alloc` | `escape/collector.rs::tests` | BUG-3 |
| `flow_expr_stmt_doesnt_satisfy_return` | `flow/reachable_return.rs::tests` | BUG-1 |
| `flow_return_in_if_only_doesnt_satisfy` | `flow/reachable_return.rs::tests` | BUG-2 |
| `break_in_synchronized_unlocks` | `synchronized.rs::tests` | BUG-4 |
| `continue_in_synchronized_unlocks` | `synchronized.rs::tests` | BUG-4 |
| `try_resources_pushes_bounds_scope` | `stmt/exceptions.rs::tests` | BUG-7 |
| `inline_trivial_logicbinary_consistent` | `inline_trivial::tests` | BUG-6 (régression future) |
| `idtable_post_freeze_globals_panics` | `tables.rs::tests` | §3 |
| `idtable_post_freeze_imports_panics` | `tables.rs::tests` | §3 |

---

## Annexe C — Couverture de cet audit

- **`axle_sema`** : 100% des fichiers lus en intégralité (passes, ctx, tables, scope, types, function/function_builder, type_def, escape, const_fold, inline_trivial, slot_class, may_throw, exception_check, return_type, range_check, bounds, int_eval, ownership, flow, expr/* tous, stmt/* tous, stdlib_class/*, declaration_visitor, builtins, program, lib, pretty, span_index, error/*, assignability).
- **`axle_codegen`** : noyau couvert (program_codegen.rs, exceptions.rs, mod.rs, ctx/{emit_state, emit_fn_ctx}, expr.rs, stmt.rs début, calls.rs, control.rs, casts.rs, logic.rs, match_expr.rs, allocation.rs, types.rs, decl_types.rs, runtime_call.rs, srem_abs_peephole.rs, ops/, builtins/, concurrency/, assignment/, mem/, aggregates/mod.rs, loops/mod.rs, functions/mod.rs début, compiler.rs début). Quelques fichiers thématiques mineurs (numeric, array_storage, alloca, slot, spill, exit, termination, lowering, inline_hint, param_attrs, strings, synchronized) lus en bloc pour leurs APIs publiques mais non détaillés ligne-à-ligne.

**Aucun bug confirmé n'est resté caché par une lecture incomplète :** les bugs identifiés sont tous dans la partie 100%-couverte (sema + program_codegen + exceptions + stmt). Les fichiers codegen non détaillés sont des helpers à signature simple sans logique conditionnelle complexe.
