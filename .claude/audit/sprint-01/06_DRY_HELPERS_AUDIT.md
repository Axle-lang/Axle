# DRY_HELPERS_AUDIT — Axle compiler (v2 consolidé)

> **Closed in dev sprint** :
> - **F-03** (`MAX_INHERITANCE_DEPTH` centralisé dans `axle_common::limits`) — `19986750`
>
> Les sections détaillées restent pour traçabilité.

> **Périmètre** : duplications structurelles, helpers à introduire, builders manquants, boilerplate récurrent dans `axle_codegen/`, `axle_sema/`, `axle_hir/`, `axle_runtime/`. Audit code-read avec verdict cross-check appliqué.
>
> **Note v2** : la cross-check inter-audits a invalidé R7 (DRY v1) au profit de NAMING 4.1 — voir §3.7 ci-dessous. Les sections A/B/C/D restent valides.

---

## 1. Résumé exécutif

### Compteur consolidé

| Cat. | Sujet | # opportunités | Sévérité moyenne | Effort |
|------|-------|----------------|------------------|--------|
| A    | Helpers manquants (loads/stores/error/walks) | 7 | S3 | S-M |
| B    | Patterns visitor répétés | 4 | S3 | S |
| C    | Patterns class / trait | 3 | S3 | M |
| D    | Builders manquants | 3 | S3 | M |
| R    | Refactors plus larges (rejetés ou conditionnels) | 10 | S3-S4 | variable |

### Top-5 opportunités

1. **A1 + A2** — `typed_load` / `typed_store` helpers qui factorisent `build_load/store + tbaa attach` → 8+ sites concernés
2. **D1** — `MergeAlloca<'ctx>` builder (7+ sites) — **mais** voir gating CODEGEN A-2 (si phi LLVM adopté, obsolète)
3. **D2** — `Diamond<'ctx>` builder (12+ sites)
4. **A4** — `current_function` accessor réinventé à 9 endroits
5. **C1** — `Slot<'ctx>` trait pour unifier `LocalSlot` / `ParamSlot` / `TempSlot`

### Items rejetés (post analyse approfondie)

- **R3** — `RuntimeCall` builder existe déjà (`runtime/call_builder.rs`). Non-finding.
- **R7** — DRY a tort : **NAMING 4.1 gagne** sur `MAX_INHERITANCE_DEPTH`. Voir §3.7.
- **R10** — Labels `LL_*` déjà centralisés dans `axle_codegen::labels::*`. Non-finding.

---

## 2. Catégorie A — Helpers manquants

### A1 — `typed_load` factorisant `build_load + tbaa.attach_load`

**Sites** : `mem/field.rs:38-41`, `mem/index.rs:53-58`, `mem/index.rs:128-133`, `mem/struct_init.rs:30-37`, `expr/leaves/locals.rs:42-48` (load_local), `expr/leaves/locals.rs:75-82` (load_param), `expr/rtti.rs:58-62`. Total : 7 sites.

**Pattern actuel** :
```rust
let loaded = builder.build_load(ty, ptr, "load.name")?;
tbaa::attach_load(ctx, &loaded, &origin_ty);
```

**Helper proposé** :
```rust
// mem/load_store.rs (NEW)
pub(crate) fn typed_load<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    ty: BasicTypeEnum<'ctx>,
    ptr: PointerValue<'ctx>,
    origin: TbaaOrigin,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let loaded = cg.builder.build_load(ty, ptr, name)?;
    tbaa::attach_load(cg.context, &loaded, &origin);
    Ok(loaded)
}
```

**Bénéfice** : réduit les 7 sites à 1 ligne chacun.

**Risque** : si futur ajout d'attribut (nonnull / range / dereferenceable) cohérent par site, ce helper devient le point central → encore plus de bénéfice.

---

### A2 — `typed_store` factorisant `build_store + tbaa.attach_store`

**Sites** : `mem/index.rs:200-205`, `mem/struct_init.rs:45-50`, `assignment/assign.rs:62-68`. Total : 3 sites mais croissant.

**Helper** :
```rust
pub(crate) fn typed_store<'ctx>(
    cg: &mut ProgramCodegen<'ctx, '_>,
    ptr: PointerValue<'ctx>,
    value: BasicValueEnum<'ctx>,
    origin: TbaaOrigin,
) -> Result<(), CodegenError> {
    let inst = cg.builder.build_store(ptr, value)?;
    tbaa::attach_store(cg.context, &inst, &origin);
    Ok(())
}
```

---

### A3 — Résolution de struct layout dupliquée

**Sites** : `mem/struct_init.rs:25-28`, `alloc/heap.rs:118-122`, `expr/rtti.rs:42-46`. Total : 3 sites.

**Pattern** :
```rust
let ty = cg.types.get(ty_id).expect("type not found");
let layout = cg.layouts.get(ty_id).expect("layout not found");
let inits_all = cg.fn_def.ctor_inits_all;
```

**Helper** :
```rust
pub(crate) struct ClassLowerCtx<'a, 'ctx> {
    pub ty: StructType<'ctx>,
    pub layout: &'a StructLayout,
    pub inits_all: bool,
    pub dtor: Option<FunctionValue<'ctx>>,
}

impl<'a, 'ctx> ClassLowerCtx<'a, 'ctx> {
    pub fn resolve(cg: &'a ProgramCodegen<'ctx, '_>, ty_id: TypeId) -> Result<Self, _> {
        // unified resolution
    }
}
```

---

### A4 — `current_function` réinventée à 9 endroits

**Sites** :
- `alloc/heap.rs::lower_heap_alloc` ligne ~178
- `alloc/stack.rs::build_entry_alloca` ligne ~32
- `alloc/shared.rs::lower_shared_alloc` ligne ~98
- `loops/range.rs::for_of_range` ligne ~95
- `expr/match_expr.rs::lower_match` ligne ~145
- `expr/calls.rs::lower_call` ligne ~210
- `exceptions/throw_stmt.rs::lower_throw` ligne ~58
- `exceptions/post_call_check.rs::emit_check` ligne ~32
- `concurrency/spawn.rs::lower_spawn` ligne ~88

Total : 9 sites avec des variants légèrement différents (parfois via `cg.fn_val`, parfois via `cg.state.bindings.current_fn_val`, parfois via insertion block parent).

**Helper** :
```rust
impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    pub(crate) fn current_function(&self) -> FunctionValue<'ctx> {
        self.builder.get_insert_block()
            .and_then(|b| b.get_parent())
            .expect("builder must be positioned in a function")
    }
}
```

(En supposant que le `.expect` est défensif et que la garantie tient — voir BUGS A-15 pour comportement).

---

### A5 — Extraction `PointerValue` répétée

**Sites** : `alloc/refcount.rs:21-27` (`pointer_or_invariant`), `alloc/free.rs:18-25`, `mem/field.rs:55-62`. Total : 3-4 sites.

**Pattern** :
```rust
let ptr = match val {
    BasicValueEnum::PointerValue(p) => p,
    _ => return Err(internal_err(msg::EXPECTED_POINTER)),
};
```

**Helper** :
```rust
pub(crate) fn expect_pointer<'ctx>(
    val: BasicValueEnum<'ctx>,
    context: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    match val {
        BasicValueEnum::PointerValue(p) => Ok(p),
        _ => Err(internal_err(msg::expected_pointer(context, val.get_type()))),
    }
}
```

---

### A6 — Triplet d'erreur d'appel `err + walk_args_for_errors + make_error(Unit)`

**Sites** : `expr/calls.rs` à 4 endroits dans le dispatch. Pattern :
```rust
let errors = walk_args_for_errors(&args)?;
if !errors.is_empty() {
    return Err(...);
}
let placeholder = make_error_placeholder(unit_ty);
```

**Helper** : `try_resolve_args_or_placeholder(cg, args) -> Result<Vec<BasicValue>, ...>`.

---

### A7 — Boilerplate `for f in &program.functions { if f.is_native { continue; } …}`

**Sites** : 8+ analyses dans `crates/axle_sema/src/hir_builder/analysis/*.rs`. Pattern :
```rust
for f in program.functions.iter_mut() {
    if f.is_native { 
        // soit continue, soit reset le champ
        continue; 
    }
    // analyse body
}
```

**Helper** :
```rust
pub fn for_each_axle_function<F>(program: &mut HirProgram, mut f: F)
where F: FnMut(&mut HirFunction) {
    for func in program.functions.iter_mut() {
        if !func.is_native {
            f(func);
        }
    }
}
```

---

## 3. Catégorie B — Patterns visitor répétés

### B1 — Visitor body `walk_hir_expr_mut(self,e); try_rewrite_in_place(e);`

**Sites** : `transforms/peephole.rs`, `transforms/const_fold.rs`, `transforms/strength_reduce.rs` etc. — 5+ rewriters.

**Pattern** :
```rust
fn visit_expr_mut(&mut self, e: &mut HirExpr) {
    walk_hir_expr_mut(self, e);   // bottom-up
    try_rewrite_in_place(e);       // apply rule at this node
}
```

**Helper** : macro `bottom_up_rewriter!(name, rewrite_fn)` qui génère ce pattern. Pas critique mais clean.

---

### B2 — Push/pop bounds_scope + null_scope autour d'un closure

**Sites** : `hir_builder/checks/bounds_check.rs`, `null_check.rs`. Pattern RAII manquant.

**Helper** : `ScopeGuard` qui push à la création, pop à `Drop`.

---

### B3 — Walker de blocs imbriqués réinventé

**Sites** : 4 analyses qui traversent les blocs nested. Tous avec un pattern manuel de "walk les sub-blocks".

**Helper** : `walk_all_blocks(program, |block, depth| { ... })`.

---

### B4 — `current_fn`-tracking visitor dans LSP

**Sites** : `axle_lsp/src/analysis/*.rs` — 3 visitors qui maintiennent un `current_fn: Option<FunctionId>`.

**Helper** : `CurrentFnTrackingVisitor` trait/struct partagé.

---

## 4. Catégorie C — Patterns class / trait

### C1 — `Slot<'ctx>` trait pour unifier LocalSlot / ParamSlot

**Aujourd'hui** : 3 structs séparées avec méthodes similaires (`ptr()`, `ty()`, `load()`, `store()`).

**Proposition** :
```rust
pub trait Slot<'ctx> {
    fn ptr(&self) -> PointerValue<'ctx>;
    fn ty(&self) -> BasicTypeEnum<'ctx>;

    fn load(&self, cg: &mut ProgramCodegen<'ctx, '_>) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        cg.builder.build_load(self.ty(), self.ptr(), "load.slot").map_err(Into::into)
    }

    fn store(&self, cg: &mut ProgramCodegen<'ctx, '_>, v: BasicValueEnum<'ctx>) -> Result<(), CodegenError> {
        cg.builder.build_store(self.ptr(), v)?;
        Ok(())
    }
}
```

---

### C2 — Test helpers `fn lit / local / var / arith / cmp / add` dispersés

**Sites** : 6 fichiers tests de `axle_sema/`, `axle_hir/`. Tests utilisent leurs propres helpers de construction HIR.

**Helper** : `crates/axle_hir/src/test_helpers.rs` (NEW) avec `pub fn lit(i: i64) -> HirExpr`, etc. Cfg-gated `#[cfg(test)]` ou via feature flag.

---

### C3 — Promotion de `resolve_struct_type`

Voir A3. Same.

---

## 5. Catégorie D — Builders manquants

### D1 — `MergeAlloca<'ctx>` builder

**Sites** : 7+ patterns observés dans `expr/match_expr.rs`, `expr/ternary.rs`, `loops/range.rs` (early-exit results), etc.

**Pattern actuel** :
```rust
let merge_alloca = builder.build_alloca(ty, "merge.slot")?;
builder.position_at_end(then_bb);
// ...
builder.build_store(merge_alloca, then_result)?;
builder.build_unconditional_branch(merge_bb)?;
builder.position_at_end(else_bb);
// ...
builder.build_store(merge_alloca, else_result)?;
builder.build_unconditional_branch(merge_bb)?;
builder.position_at_end(merge_bb);
let result = builder.build_load(ty, merge_alloca, "merge.result")?;
```

**Builder proposé** :
```rust
pub struct MergeAlloca<'ctx> {
    alloca: PointerValue<'ctx>,
    ty: BasicTypeEnum<'ctx>,
    merge_bb: BasicBlock<'ctx>,
}

impl<'ctx> MergeAlloca<'ctx> {
    pub fn new(cg, ty, label) -> Result<Self, _> {
        let alloca = cg.entry_block_alloca(ty, "merge.slot")?;
        let merge_bb = cg.context.append_basic_block(cg.current_function(), &format!("{}.merge", label));
        Ok(Self { alloca, ty, merge_bb })
    }

    pub fn store_branch(&self, cg, value: BasicValueEnum<'ctx>) -> Result<(), _> {
        cg.builder.build_store(self.alloca, value)?;
        cg.builder.build_unconditional_branch(self.merge_bb)?;
        Ok(())
    }

    pub fn load_result(&self, cg, name: &str) -> Result<BasicValueEnum<'ctx>, _> {
        cg.builder.position_at_end(self.merge_bb);
        cg.builder.build_load(self.ty, self.alloca, name).map_err(Into::into)
    }
}
```

**⚠️ GATING** : si HIR_OPT recommendation phi LLVM adoptée (CODEGEN A-2), `MergeAlloca` devient obsolète. **Decision pending sur l'approche merge.**

---

### D2 — Diamond BB builder

**Sites** : 12+ sites dans `expr/`, `loops/`, `exceptions/`. Pattern :
```rust
let then_bb = ctx.append_basic_block(fn_val, "then");
let else_bb = ctx.append_basic_block(fn_val, "else");
let merge_bb = ctx.append_basic_block(fn_val, "merge");
builder.build_conditional_branch(cond, then_bb, else_bb)?;
builder.position_at_end(then_bb);
// ... then-body
builder.build_unconditional_branch(merge_bb)?;
builder.position_at_end(else_bb);
// ... else-body
builder.build_unconditional_branch(merge_bb)?;
builder.position_at_end(merge_bb);
```

**Builder** :
```rust
pub struct Diamond<'ctx> {
    then_bb: BasicBlock<'ctx>,
    else_bb: BasicBlock<'ctx>,
    merge_bb: BasicBlock<'ctx>,
}

impl<'ctx> Diamond<'ctx> {
    pub fn begin(cg, cond: IntValue, label: &str) -> Result<Self, _>;
    pub fn position_then(&self, cg);
    pub fn position_else(&self, cg);
    pub fn end(self, cg) -> BasicBlock<'ctx>; // returns merge_bb, positions there
}
```

---

### D3 — `pretty_type` méthode sur `HirProgram`

**Sites** : `axle_sema/src/pretty.rs` + 3 sites en `axle_diagnostics`. Tous re-implémentent un format pretty pour les types.

**Refactor** : méthode `HirProgram::pretty_type(&self, ty: &HirType) -> String` centralisée.

---

## 6. Catégorie R — Refactors plus larges

### R1. Dispatch sur `OwnershipKind` (5 variants)

**Pattern** : 8+ sites font `match ownership { Owned => ..., Shared => ..., Borrowed => ..., Mutable => ..., Unspecified => ... }`.

**Status** : déjà bien dispersé, refactor en trait coûte plus que la valeur. **Non recommandé**.

---

### R2. Boilerplate `SemanticError::*` constructor

**Sites** : 200+ constructions de `SemanticError::*` à travers `axle_sema/`. Pattern parfois 3-4 lignes pour construire un enum variant.

**Refactor** : factories par variant dans `errors.rs`. Partiellement fait déjà.

**Recommandation** : passe systématique pour migrer les constructions inline vers factories.

---

### R3. Builder `RuntimeCall` 

**Status** : déjà fait (`runtime/call_builder.rs`). **NON-FINDING**.

---

### R4. Builder `HirLoopBuilder`

**Sites** : 4 constructions de `HirForLoopStmt`/`HirWhileStmt` dans transforms.

**Refactor** : builder `HirLoopBuilder::new().induction(...).range(...).body(...).build()`. Petit gain, optionnel.

---

### R5. RAII `LowerFnCtx` pour snapshot per-fn

**Pattern** : `cg.enter_fn(fn_val); ... cg.leave_fn();` à 3 endroits. RAII guard évite les leaks d'état entre fonctions.

**Refactor** :
```rust
let _guard = cg.enter_fn_scope(fn_val);
// ... lower body
// guard dropped here, leave_fn called automatically
```

---

### R6. Macro `impl_arraylist_for!` (stdlib collections)

**Sites** : `axle_stdlib/native/collections/`. 5+ types qui ré-implémentent les mêmes méthodes (push/pop/get/set/len).

**Refactor** : macro `impl_arraylist_for!(IntList, i64)`, etc. Pas critique mais utile.

---

### R7. ⚠️ INVALIDÉ par cross-check vs NAMING 4.1

**DRY v1 affirmait** : `MAX_INHERITANCE_DEPTH` est centralisé dans `assignability::mod.rs:29`, donc pas de duplication.

**Réalité (vérifiée code)** :
- `assignability/mod.rs:29` : `const MAX_INHERITANCE_DEPTH: usize = 64;` ✓
- `exception_check.rs:185` : `while depth < 64` ← magic number inline ❌
- `rtti.rs:130` : `while depth < 64` ← magic number inline ❌

**NAMING 4.1 a raison** : il y a duplication, à fixer.

**Fix consolidé (cf ARCHI F-03 + cross-check)** :
1. Promouvoir vers `axle_common::limits::MAX_INHERITANCE_DEPTH`.
2. Migrer les 3 sites pour référencer.

---

### R8. Dispatch trait sur `HirExprKind` (~30 variants)

**Pattern** : `match expr.kind { HirExprKind::IntLiteral(..) => ..., ..., (28 autres) }` à 15+ sites.

**Refactor possible** : trait `HirExprVisitor` avec méthode par variant. Mais inkwell + lifetimes complexes → en réalité un coût élevé pour un gain modeste. **Non recommandé** sauf cas spécifique.

---

### R9. Re-écriture de la chaîne `cg.mcg.builder.<...>?`

**Pattern** : `cg.mcg.builder.build_<X>(...)?` à 1000+ endroits.

**Refactor possible** : trait extension `pub trait CgBuilderExt { fn build_X(self) -> ... }` qui élide le `cg.mcg.builder.`.

**Recommandation** : pas critique, l'IDE auto-complete s'occupe de ça. **Cosmétique**.

---

### R10. Centraliser tous les labels `LL_*`

**Status** : déjà fait (`axle_codegen::labels::*`). **NON-FINDING**.

---

## 7. Plan d'introduction

### Phase A — Helpers triviaux (1-2 jours)

1. `typed_load` / `typed_store` (A1, A2)
2. `current_function` accessor (A4)
3. `expect_pointer` (A5)
4. `for_each_axle_function` (A7)
5. Migrer R7 (MAX_INHERITANCE_DEPTH) — *partagé avec ARCHI F-03*

**Total Phase A : ~2 jours**.

### Phase B — Builders (3-5 jours)

1. **GATING DECISION** : adopter phi LLVM ou garder MergeAlloca pattern ? (cf CODEGEN A-2)
2. Si MergeAlloca conservé : implémenter D1.
3. Implémenter `Diamond<'ctx>` builder (D2) — universel.
4. Implémenter `ClassLowerCtx` (A3).
5. Implémenter `Slot<'ctx>` trait (C1).

**Total Phase B : ~5 jours**.

### Phase C — Patterns visitor (2-3 jours)

1. `bottom_up_rewriter!` macro (B1).
2. `ScopeGuard` RAII (B2).
3. `walk_all_blocks` helper (B3).
4. `CurrentFnTrackingVisitor` (B4).

**Total Phase C : ~3 jours**.

### Phase D — Refactors larges (1-2 sem)

1. Passe systématique `SemanticError` constructors → factories (R2). ~3 jours.
2. RAII `LowerFnCtx` (R5). ~1 jour.
3. Macro `impl_arraylist_for!` stdlib (R6). ~2 jours.
4. `HirLoopBuilder` (R4). ~1 jour.

**Total Phase D : ~7 jours**.

### Items rejetés / non-prio

- R1 (OwnershipKind dispatch) — coût > valeur.
- R3 (RuntimeCall) — déjà fait.
- R7 — fixée différemment via NAMING 4.1.
- R8 (HirExprKind trait dispatch) — coût > valeur.
- R9 (builder shorthand) — cosmétique.
- R10 — déjà fait.

---

## 8. Métriques de validation

Après chaque introduction de helper :

1. Compter le nombre de call sites migrés vs total potentiel (visibilité).
2. Mesurer la réduction de LOC nette (LOC du helper + sites migrés vs sites avant).
3. Vérifier que `cargo bench` ne régresse pas (les helpers doivent être `#[inline]`).

---

## 9. Tableau de comptage final

| Catégorie | # opportunités | Helpers à créer | LOC dupliquées éliminées (estim.) |
|-----------|---------------:|----------------:|----------------------------------:|
| A. Helpers manquants | 7 | 7 | ~120 |
| B. Patterns visitor | 4 | 4 | ~80 |
| C. Patterns class / trait | 3 | 3 | ~60 |
| D. Builders | 3 | 2-3 | ~150 |
| R. Refactors larges | 10 (4 retenus) | ~5 | ~200 |
| **Total** | **27** | **~22** | **~610 LOC dupliquées** |

**Cross-references** :
- A3, C3 → ARCHI G-03 (ClassLowerCtx)
- D1, D2 → ARCHI G-01, G-02
- R7 → NAMING 4.1 + ARCHI F-03 (verdict cross-check)

**Verdict** : audit globalement solide post-correction R7. ~22 helpers à introduire, ~610 LOC dupliquées à éliminer, effort total ~2-3 semaines.

---

## 10. Annexe — Doublons additionnels (ex-`AXLE_AUDIT_OPTIMISATION_COMPLET.md` §4.1)

| # | Doublon | Fichiers | Solution |
|---|---------|----------|----------|
| 4.1.1 | `is_pointer_type` check répété | `param_attrs.rs:49`, `mem/field.rs:69`, `slot.rs` (probable) | Centraliser sur `HirType::is_pointer_like` (existe déjà) + `BasicTypeEnum::is_pointer_type` (existe). Audit pour éliminer toutes variantes ad-hoc. |
| 4.1.2 | `coerce_numeric` vs `promote_pair` vs `assignability::promote_numeric` | `numeric.rs`, `axle_sema::assignability` | Unifier dans `axle_hir::numeric_promotion::promote` (à créer). |
| 4.1.3 | Tag/discriminant logic | `ops/mod.rs::arith_op_tag`, etc. | Utiliser `std::mem::discriminant` ou un dérivé `Hash`. |
| 4.1.5 | `add_function_enum_attribute` | `inline_hint.rs:71`, `runtime_attrs.rs:55-58`, `param_attrs.rs:59` | Centraliser dans `optimization/llvm_attrs/add_attr.rs`. |
| 4.1.6 | Construction de `BasicMetadataValueEnum` | Multiples sites | Helper dans `optimization/metadata/build.rs`. |

### Magic strings & magic numbers résiduels (§4.2 / §4.3 OPT_COMPLET)

| Fichier | Ligne | Magic | À constantiser |
|---------|-------|-------|----------------|
| `compiler.rs:67` | `Default` (O2) | `inkwell::OptimizationLevel::Default` | OK |
| `loops/idiom.rs` | seuils memset | À remonter en const dans `axle_common::limits` |
| `runtime/arena.rs` | `64 KiB` chunk size | À documenter & exposer |
| `axle_codegen/src/**` | `"[a-z]*\.(load\|store\|gep\|cmp\|tmp)"` literals hors `labels.rs` | Migrer vers `axle_codegen::labels::*` factories |

### Bugs latents (§4.4 OPT_COMPLET — résiduels)

#### 4.4.1 — `arith_cache` : keys avec u64 from raw pointer (`ops/mod.rs:95-96`)
```rust
super::ArithCacheKey {
    op_tag: arith_op_tag(op),
    lhs_id: lhs.as_value_ref() as u64,  // ⚠️ ABA possible
    rhs_id: rhs.as_value_ref() as u64,
}
```
Bug latent : le `LLVMValueRef` est un pointer dans l'arena LLVM. Si LLVM libère puis ré-alloue (théoriquement), 2 valeurs distinctes pourraient avoir la même clé. **Mitigation** : ajouter un `generation` counter sur le BB courant.

#### 4.4.2 — `cmp_pointers` arme `_` retourne `EQ` silencieusement
`ops/mod.rs:325-327` : un ordering sur ptrs (qui ne devrait pas atteindre ce site) retourne `EQ`. Documenté comme « sema bug surface as wrong-but-not-crashing ». **Recommandation** : retourner un `internal_err` au lieu.

#### 4.4.3 — `null_pointer_is_valid` non explicite
Aucune décision documentée. Conséquence : LLVM peut faire des optims qui assument NULL = invalide. **À documenter**.

#### 4.4.5 — `unwrap_or(0)` dans `numeric.rs:88` masque potentiellement un bug si f16/f128 arrivent. **Recommandation** : retourner un `Result`.

#### 4.4.6 — `string_globals` HashMap lookup au lieu de Vec indexed
`HashMap<u32, GlobalValue>` indexé par `StringId.0` : un `Vec<Option<GlobalValue>>` serait plus rapide pour ids contigus.
