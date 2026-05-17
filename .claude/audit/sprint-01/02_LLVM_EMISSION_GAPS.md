# LLVM_EMISSION_GAPS.md (v2 — code-read)

> **Closed in dev sprint** :
> - **E-4** (`Linkage::Internal` par défaut sur user fns) — `12d2dfe7`
> - **F-3** (`private unnamed_addr constant` sur globals strings) — `12d2dfe7`
> - **A-7** (`!range` metadata sur loads de `Char` depuis arrays) — `1caa9816`
> - **A-8** (`!nonnull` sur loads de locales pointeurs heap) — `1f9e2949`
> - **A-22** (`!prof` cold branch_weights sur les runtime guards) — `f044c456`
>
> Les sections détaillées restent pour traçabilité ; les fixes sont en `main` via `dev`.

> **Périmètre** : ce que `axle_codegen` **doit encore émettre** pour débloquer les passes LLVM `-O1` → `-O3`, au-delà de l'audit existant (`.claude/audit/AXLE_AUDIT_OPTIMISATION_COMPLET.md`). Inventaire orienté **site codegen précis × annotation manquante**, avec pseudocode inkwell actionnable.
>
> **Contrat préservé** : *codegen lit, sema décide*. Toute décision dépendant d'une analyse sémantique est listée comme dépendance (`HirProgram.<champ>`), pas comme travail codegen. Les analyses elles-mêmes relèvent du document `HIR_OPTIMIZATIONS_GAPS`.
>
> **Version 2** : audit v1 + 15 items supplémentaires (catégorie A-29 à A-33, B-15 à B-18, C-14 à C-15, D-17 à D-19, E-8, F-11 à F-14), corrections compteurs, tableau dépendances sema étendu, 8 patterns AVANT/APRÈS (vs 5 en v1).
>
> **Convention statut** :
> - 🟥 **PAS ÉMIS** — aucun call site dans `hir_codegen/`.
> - 🟧 **PARTIEL** — émis sur N sites, manquant sur M.
> - 🟨 **MAL PLACÉ** — émis mais pas au bon endroit (ou avec la mauvaise valeur).
> - 🟩 **DÉJÀ FAIT** — landed, ne pas refaire.
>
> **Convention impact** : 🔴 critique (>5 %), 🟠 important (1–5 %), 🟡 modéré (<1 %), ⚪ mineur (cosmétique / forward-compat).

---

## 1. Résumé exécutif

### 1.1 Compteur par catégorie (v2 final)

| Cat. | Item-type                            | Items v1 | + v2-new | Total | Sites |
|------|--------------------------------------|---------:|---------:|------:|------:|
| A    | Metadata LLVM (inst-level)           | 28       | 5        | 33    | 26    |
| B    | Attributs de fonction                | 14       | 4        | 18    | 10    |
| C    | Attributs de paramètre / retour      | 13       | 2        | 15    | 6     |
| D    | Intrinsics LLVM                      | 16       | 3        | 19    | 22    |
| E    | Calling conventions / tail / module  | 7        | 1        | 8     | 7     |
| F    | Structure IR au-delà des metadata    | 10       | 4        | 14    | 14    |
| **Total** | —                               | **88**   | **+19**  | **107** | **~60 fichiers** |

### 1.2 Gain perf cumulé estimé (chiffres roadmap + corroboré par audit V2)

- À **-O0** : +5 à +15 % runtime (lifetime scope-précis, intrinsics ctlz/fma, !range sur tags, prune redondances).
- À **-O2** : +8 à +20 % runtime (TBAA struct hierarchy, alias.scope, invariant.load sur vtables + chunk_base, allocsize sur arena/shared, nocapture/readonly params, callees devirt).
- À **-O3** : +6 à +18 % runtime (loop.parallel_accesses, loop.distribute, unroll.count, prefetch, fma, vectorize.width).
- **Effet structurel** : débloque la vectorisation sur 5 patterns aujourd'hui scalarisés par défaut — struct-of-arrays, dispatch virt dans une loop, arena fast-path dans une loop, stride-store, reduction sum/max/min.
- **Binaire** : F-3 (`private unnamed_addr`) + E-4 (`Linkage::Internal` par défaut) débloquent linker fold → -10 à -20 % de taille binaire sur LTO.

### 1.3 Top-10 leviers individuels (v2 — étendu)

1. **A-1** TBAA struct hierarchy — débloque CSE/LICM/vectorize cross-array. ≈ 4–8 %.
2. **D-1** lifetime.start/end scope-précis (pas function-scope). Stack-coloring. 1–3 %. Implem cheap.
3. **C-7 / C-8** allocsize / alloc_family sur arena_alloc_slow + shared_alloc + huge_alloc. LLVM traite alors comme malloc-like → CSE/DCE/hoist gratuits. 1–3 %.
4. **A-12** invariant.load sur `@axle_arena_chunk_base` + `@.str.N` + vtable. Hoist hors loops. 2–5 % sur arena-heavy.
5. **F-3 / F-4** `private unnamed_addr constant` + `set_constant(true)` sur globals strings. Permet linker-fold + unblocks A-12. Trivial, ~6 lignes.
6. **A-22** !prof étendu (branch_weights) — partout où sema connaît une heuristique (RuntimeErrorGuard, NullCheckCold, ExceptionUnwind, LoopContinuation). 1-3 %.
7. **D-3** @llvm.assume sur arena fast-path + post-bounds-check. Débloque CSE de `if (ptr != null)`. 1-2 %.
8. **C-4** readonly / writeonly per-param. Débloque memory effect inference. 1-2 %.
9. **E-4** Linkage::Internal par défaut sur user fns. Permet IPA. 0.5-1 % runtime + -10 % bin size.
10. **D-17 (v2-new)** `@llvm.global_ctors`/`global_dtors` pour `axle_runtime_init` / `axle_runtime_shutdown`. Permet cleanup propre (lié MEMORY G-04, G-10).

### 1.4 Hot-paths à instrumenter en priorité

```
crates/axle_codegen/src/hir_codegen/
├── mem/field.rs                   — TBAA struct, !align, !dereferenceable
├── mem/index.rs                   — TBAA struct, !align, !nonnull sur HeapPtr load
├── alloc/arena_inline.rs          — !invariant.load chunk_base, @llvm.assume
├── alloc/heap.rs                  — allocsize, alloc_family, noalias call-site
├── alloc/shared.rs                — allocsize, header-aware annotations
├── functions/declare.rs           — Linkage::Internal default, target-features
├── exceptions/throw.rs            — cold attr
├── exceptions/post_call_check.rs  — !invariant.load axle_has_exception (readonly memory)
├── loops/range.rs                 — !range sur phi indvar, mustprogress, parallel_accesses
├── expr/leaves/string_literal.rs  — set_constant + Linkage::Private
└── ctx/cleanup/                   — lifetime intrinsics scope-precis
```

---

## 2. Matrice de synthèse étendue `file × annotation`

Légende : `✓` = appliqué aujourd'hui · `✗` = manquant · `~` = manquant mais décision sema-dépendante · `—` = non pertinent · `🆕` = nouvel item v2.

### 2.1 Fichiers vs metadata loads/stores

| Fichier codegen                          | tbaa-struct | nonnull-md | range | invariant.load | align-md | dereferenceable | !prof | !alias.scope | !callees | !llvm.loop.* | lifetime | !nontemporal | !annotation 🆕 |
|------------------------------------------|:-----------:|:----------:|:-----:|:--------------:|:--------:|:---------------:|:-----:|:------------:|:--------:|:------------:|:--------:|:------------:|:--------------:|
| `mem/field.rs` (struct field load)       | ✗ (flat)    | ✓          | ~     | ~              | ✗        | ✗               | —     | ~            | —        | —            | —        | —            | ✗              |
| `mem/index.rs` (array elem)              | ✓ (prim)    | ✗          | ✓ bool| ✗              | ✗        | ✗               | —     | ~            | —        | —            | —        | ✗            | ✗              |
| `mem/index.rs::cached_heap_ptr_payload`  | ✗           | ✗          | —     | ~              | ✗        | ✗               | —     | —            | —        | —            | —        | —            | —              |
| `mem/struct_init.rs` (literal init)      | ✗           | —          | —     | —              | ✗        | —               | —     | —            | —        | —            | ✗        | —            | —              |
| `mem/malloc_array.rs`                    | —           | —          | —     | —              | ✗        | —               | ✗ rt-guard | —      | —        | —            | —        | —            | —              |
| `alloc/arena_inline.rs` (cursor/end ld)  | ✗           | —          | ✗     | ✗ chunk_base   | ✗        | —               | ✗ fits  | —          | —        | —            | —        | —            | —              |
| `alloc/arena_inline.rs` (slow-fn decl)   | —           | —          | —     | —              | —        | ~               | —     | —            | —        | —            | —        | —            | —              |
| `alloc/heap.rs` (malloc/calloc decl)     | —           | —          | —     | —              | —        | —               | —     | —            | —        | —            | —        | —            | —              |
| `alloc/refcount.rs`                      | —           | —          | —     | —              | —        | —               | —     | —            | —        | —            | —        | —            | —              |
| `alloc/stack.rs::build_entry_alloca`     | —           | —          | —     | —              | —        | —               | —     | —            | —        | —            | ✓ fn     | —            | —              |
| `alloc/stack.rs::emit_memset_zero`       | ✗           | —          | —     | —              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |
| `aggregates/array/fill.rs::build_memset` | ✗           | —          | —     | —              | ✗ al=1   | —               | —     | —            | —        | —            | —        | ✗            | —              |
| `assignment/assign.rs`                   | ✓           | ✗          | ✗     | —              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |
| `assignment/inc_dec.rs`                  | ✗           | —          | ~     | —              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |
| `expr/calls.rs::lower_llvm_call`         | —           | —          | —     | —              | —        | —               | —     | —            | ✗ virt   | —            | —        | —            | —              |
| `expr/leaves/locals.rs::load_local`      | ✗           | ✗          | ~     | —              | ✗        | ✗               | —     | —            | —        | —            | —        | —            | —              |
| `expr/leaves/locals.rs::load_param`      | ✗           | ✗          | ~     | —              | ✗        | ✗               | —     | —            | —        | —            | —        | —            | —              |
| `expr/leaves/string_literal.rs`          | —           | —          | —     | ✗ deref-load   | —        | ✗               | —     | —            | —        | —            | —        | —            | —              |
| `expr/rtti.rs`                           | ✓           | —          | ✓     | ✓              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |
| `expr/match_expr.rs`                     | ✗           | —          | —     | —              | —        | —               | ✗     | —            | —        | —            | —        | —            | —              |
| `exceptions/post_call_check.rs`          | —           | —          | —     | ~ has_exc      | —        | —               | ✓     | —            | —        | —            | —        | —            | —              |
| `exceptions/throw.rs`                    | —           | —          | —     | —              | —        | —               | —     | —            | —        | —            | —        | —            | —              |
| `exceptions/dispatch.rs`                 | ✗           | ✗          | —     | —              | —        | —               | ✗ catch  | —          | —        | —            | —        | —            | —              |
| `loops/range.rs` (latch branch)          | —           | —          | —     | —              | —        | —               | ✗ back-edge | —     | —        | ✓ vec hint   | —        | —            | —              |
| `loops/idiom.rs` (loop-form rewrites)    | ✗           | —          | —     | —              | ✗        | —               | —     | —            | —        | ✗ parallel   | —        | ✗            | —              |
| `loops/auto_hint/*`                      | —           | —          | —     | —              | —        | —               | —     | —            | —        | ✓            | —        | —            | —              |
| `functions/declare.rs`                   | —           | —          | —     | —              | —        | —               | —     | —            | —        | —            | —        | —            | —              |
| `concurrency/spawn.rs` / `thunk.rs`      | ✗           | ✗          | —     | —              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |
| `expr/range_value.rs`                    | ✗           | —          | —     | —              | —        | —               | —     | —            | —        | —            | —        | —            | —              |
| `aggregates/tuple.rs`                    | ✗           | —          | —     | ✗              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |
| `aggregates/array/init.rs`               | ✗           | —          | —     | —              | ✗        | —               | —     | —            | —        | —            | —        | —            | —              |

**Lecture rapide** : 16 fichiers émettent au moins une load/store, **6** seulement portent du TBAA (et `mem/field.rs` n'a même que le TBAA primitif aplati). Aucun ne porte `!align` ou `!dereferenceable`. La diagonale principale est largement vide.

### 2.2 Fichiers vs function attributes

| Fichier                       | nounwind | willreturn | mustprogress | memory() | cold | nofree | nosync | alwaysinline | norecurse 🆕 | target-features 🆕 |
|-------------------------------|:--------:|:----------:|:------------:|:--------:|:----:|:------:|:------:|:------------:|:------------:|:------------------:|
| `functions/declare.rs`        | ✓ (some) | ✓ (some)   | ✗            | ~ proxy  | ~ throw | ✓    | ✓     | ~            | ✗            | ✗                  |
| `optimization/runtime_attrs.rs` | ✓ rt   | ✓ rt       | ✗            | ✓ rt     | ✓ unhand | ✓   | ✓     | —            | —            | —                  |
| `optimization/fn_attrs.rs`    | —        | —          | —            | —        | —    | —      | —      | ✓ trivial    | —            | —                  |
| `optimization/inline_hint.rs` | —        | —          | —            | —        | —    | —      | —      | ✓            | —            | —                  |

### 2.3 Allocateurs vs alloc-family attributes (NOUVEAU)

| Symbole runtime                | allocsize | allockind | alloc_family | noalias ret | nounwind | willreturn | nofree |
|--------------------------------|:---------:|:---------:|:------------:|:-----------:|:--------:|:----------:|:------:|
| `axle_arena_alloc_slow`        | ✗ (1)     | ✗ "alloc,uninit" | ✗ "axle_arena" | ✗  | ✓        | ✓          | ✓      |
| `axle_arena_allocate` (legacy) | ✗ (0)     | ✗ "alloc,uninit" | ✗ "axle_arena" | ✗  | ✓        | ✓          | ✓      |
| `axle_shared_alloc`            | ✗ (0)     | ✗ "alloc,uninit" | ✗ "axle_shared" | ✗ | ✓        | ✓          | ✓      |
| `__axle_runtime_huge_alloc`    | ✗ (0)     | ✗ "alloc,uninit" | ✗ "axle_huge"   | ✗ | ✓        | ✓          | ✓      |
| `__axle_runtime_huge_calloc`   | ✗ (0,1)   | ✗ "alloc,zeroed" | ✗ "axle_huge"   | ✗ | ✓        | ✓          | ✓      |
| `axle_refcount_increment`      | —         | —         | —            | —           | ✓        | ✓          | ✗ (1)  |
| `axle_refcount_decrement`      | —         | —         | —            | —           | ✓        | ✓          | ✗ (2)  |
| `axle_shared_free`             | —         | ✗ "free"  | ✗ "axle_shared" | —        | ✓        | ✓          | —      |

(1) Réservé pour P3.1.<br>
(2) Nope — `axle_refcount_decrement` peut décider de free (cf BUGS G-02). `nofree` serait incorrect.

---

## 3. Inventaire détaillé

### A. Metadata LLVM

#### A-1 — 🟥 🟠 `!tbaa` sur loads/stores de structures (struct hierarchy)

- **Niveau** : -O2+.
- **Sites** : `mem/struct_init.rs:30, 35, 38` (stores des fields, load final du struct), `mem/field.rs` (déjà OK mais aplati : TBAA classe `Ptr` collapse tout pointeur).
- **HIR data** : `TypeId` de l'origine + index du champ (déjà passé à `cached_struct_field_gep`). Sema doit fournir `HirProgram.layouts: HashMap<TypeId, StructLayout>` (offset + align par champ) — pas encore présent.
- **Cause aujourd'hui** : `tbaa.rs` n'a que `TbaaLeafKey` (primitives + Ptr générique). Le commentaire ligne 26-29 dit explicitement « struct hierarchical TBAA deferred ».
- **Pseudocode** :
  ```rust
  // optimization/tbaa.rs — nouveau StructTbaaTree
  pub(crate) struct StructTbaaNode<'ctx> {
      type_node: MetadataValue<'ctx>,
      // !{ !"<TypeName>", !field0_leaf, i64 off0, !field1_leaf, i64 off1, ... }
      access_tags: HashMap<u32 /*field_idx*/, MetadataValue<'ctx>>,
  }
  pub(crate) fn struct_node<'ctx>(
      &mut self, ctx: &'ctx Context, ty_id: TypeId, layout: &StructLayout,
  ) -> StructTbaaNode<'ctx>;

  // mem/field.rs::field() — replace flat attach_load
  let tag = cg.mcg.tbaa.struct_access_tag(cg.context, origin, index);
  loaded.as_instruction().set_metadata(tag, kind_tbaa);
  ```
- **Impact** : critique pour OOP-heavy code ; un GVN qui voit `obj.x = …; obj.y = …; obj.x` reload `x` au lieu de CSE faute de preuve « x et y ne se recouvrent pas ».
- **Test à ajouter** : `tests/samples/compile_pass/perf/struct_field_cse.axle` + grep IR pour TBAA struct nodes.

#### A-2 — 🟥 🟠 `!alias.scope` + `!noalias` scoped (intra-function)

- **Niveau** : -O2+.
- **Sites** : tous les loads/stores dans une boucle qui touche plusieurs buffers `HeapOwned<T>` distincts. Aujourd'hui zéro émission, même quand sema *pourrait* prouver la disjonction (chaque `malloc` est `returns_noalias` au niveau fonction, mais pas au niveau site).
- **HIR data** : `HirProgram.aliasing: AliasingMap` (déjà placeholder vide — analyse à venir dans HIR_OPT).
- **Cause** : analyse pas câblée; aucun call site dans codegen.
- **Pseudocode** :
  ```rust
  // optimization/alias_scope.rs (NEW)
  pub(crate) struct AliasScopes<'ctx> {
      domain: MetadataValue<'ctx>, // distinct !{}
      scope_by_class: HashMap<AliasClass, MetadataValue<'ctx>>,
  }
  pub(crate) fn attach<'ctx>(
      &mut self, ctx: &'ctx Context, inst: InstructionValue<'ctx>,
      this: AliasClass, noalias: &[AliasClass],
  ) {
      let this_md = self.scope(ctx, this);
      let scope_node = ctx.metadata_node(&[this_md.into()]);
      inst.set_metadata(scope_node, ctx.get_kind_id("alias.scope")).ok();
      let n: Vec<_> = noalias.iter().map(|c| self.scope(ctx, *c).into()).collect();
      let noalias_node = ctx.metadata_node(&n);
      inst.set_metadata(noalias_node, ctx.get_kind_id("noalias")).ok();
  }
  ```
- **AliasClass** : `Heap`, `Shared`, `Stack`, `Arena`, `Param`, `Global`. Sema infère par site.

#### A-3 — 🟧 🟠 `!noalias` au retour des allocateurs runtime (call-site)

- **Niveau** : -O2+.
- **Status** : `runtime_attrs.rs` pose `RET_NOALIAS` sur la **déclaration** de `malloc`/`calloc`/`huge_alloc`. ✅ Mais **pas** sur les call-sites `axle_arena_alloc_slow` ni `axle_shared_alloc`.
- **Sites** : `alloc/arena_inline.rs:272-281` (call slow_fn), `alloc/heap.rs:159-167` (shared_alloc).
- **HIR data** : aucune — pure transformation codegen.
- **Pseudocode** :
  ```rust
  // alloc/heap.rs::emit_shared_alloc, après build:
  use inkwell::attributes::AttributeLoc;
  let kind = Attribute::get_named_enum_kind_id("noalias");
  let attr = cg.context.create_enum_attribute(kind, 0);
  site.add_attribute(AttributeLoc::Return, attr);
  ```

#### A-4 — 🟥 🟠 `!invariant.load` sur chargements de globals constants

- **Niveau** : -O1+.
- **Sites** :
  - `expr/leaves/string_literal.rs` — chaque load depuis `@.str.N`.
  - `expr/rtti.rs` — vtable lookup (déjà partiel — vérifier).
  - **PAS** sur `@axle_arena_chunk_base` (mutable, voir A-12).
- **HIR data** : pas nécessaire — sema-statique.
- **Cause** : helper `invariant_md::attach_to_load_value` existe (déjà utilisé en `expr/rtti.rs`) — il manque les call sites.
- **Pseudocode** :
  ```rust
  // expr/leaves/string_literal.rs — globals constant
  let global = cg.mcg.builder.build_global_string_ptr(…)?;
  global.set_constant(true);
  global.set_unnamed_addr(true);
  global.set_linkage(Linkage::Private);
  ```

#### A-5 — 🟧 🟠 `!range` sur tags d'enum (non-RTTI)

- **Niveau** : -O1+.
- **Status** : `range_md::attach_tag_range` existe + utilisé en `expr/rtti.rs:59` pour le RTTI-tag. **Non utilisé** sur les enum-tags utilisateur (le `discriminant: i32` d'un `HirTypeDef::Enum`).
- **Sites** : tout load de discriminant d'un sum-type.
- **HIR data** : `HirTypeDef::Enum { variants, … }` (déjà OK).
- **Pseudocode** :
  ```rust
  // mem/field.rs::field() — après loaded :
  if is_enum_tag(cg, origin, index) {
      let n_variants = enum_variant_count(cg, origin);
      range_md::attach_tag_range(cg.context, loaded, n_variants);
  }
  ```

#### A-6 — 🟥 🟠 `!range` sur loads d'inductions de boucle (depuis alloca)

- **Niveau** : -O1+.
- **Sites** : tous les `load i32, %loop.i` quand la boucle est `for i of (lo..hi)` avec `lo`, `hi` connus statiquement.
- **HIR data** : `HirProgram.loop_shape` carry `const_count: Option<u64>` (déjà placeholder), à étendre avec `(lo, hi)`.
- **Cause** : range_md a la mécanique générale (`attach_int_range`) mais pas de call site sur les loads d'induction.
- **Subtilité** : LLVM accepte `!range` uniquement sur **loads et call results**, **pas sur PHI**. Donc le bénéfice n'existe que si l'induction est alloca-backed.

#### A-7 — 🟥 🟡 `!range` sur `Char` (i32 codepoint, [0, 0x110000))

- **Niveau** : -O1+.
- **Sites** : toute load de `HirType::Char` (= i32 stocké).
- **HIR data** : aucune — borne statique du langage.
- **Pseudocode** :
  ```rust
  if matches!(result_ty, HirType::Char) {
      if let Some(inst) = raw.as_instruction() {
          range_md::attach_int_range(cg.context, inst, 32, 0, 0x110000);
      }
  }
  ```

#### A-8 — 🟥 🟠 `!nonnull` sur loads de **locals/params pointeurs**

- **Niveau** : -O1+.
- **Sites** : `expr/leaves/locals.rs::load_local` et `load_param` pour `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>` types (jamais null par invariant).
- **HIR data** : `HirParameter.abi_attrs.nonnull` existe ; `HirLocal` n'a pas encore l'équivalent.
- **Pseudocode** :
  ```rust
  // expr/leaves/locals.rs::load_local
  let loaded = builder.build_load(...)?;
  if owner_type_is_nonnull(&local.ty) {
      nonnull_md::attach_to_load_value(ctx, loaded, &local.ty);
  }
  ```

#### A-9 — 🟥 🟠 `!align` sur loads/stores

- **Niveau** : -O2+.
- **Sites** : tous les `build_load` / `build_store`. Aujourd'hui aucun alignment metadata explicite (LLVM utilise le default = type alignment).
- **HIR data** : `StructLayout.align` (lié A-1).
- **Pseudocode** :
  ```rust
  // optimization/align_md.rs — déjà esquissé (DEAD CODE actuellement)
  pub(crate) fn attach<'ctx>(ctx: &'ctx Context, inst: InstructionValue<'ctx>, bytes: u32) {
      let md = ctx.metadata_node(&[ctx.i64_type().const_int(bytes as u64, false).into()]);
      let kind = ctx.get_kind_id("align");
      inst.set_metadata(md, kind).ok();
  }
  ```
- **Câbler dans** : `mem/field.rs`, `mem/index.rs`, `assignment/assign.rs`, `expr/leaves/locals.rs`, etc.

#### A-10 — 🟥 🟠 `!dereferenceable` / `!dereferenceable_or_null` sur loads pointer

- **Niveau** : -O2+.
- **Sites** : load d'un pointer de field qui pointe vers un type connu de taille `N`.
- **HIR data** : `HirTypeMapper::static_size_of(&HirType) -> Option<u64>` à exposer.
- **Pseudocode** :
  ```rust
  // optimization/deref_md.rs (NEW)
  pub(crate) fn attach<'ctx>(ctx: &'ctx Context, inst: InstructionValue<'ctx>, bytes: u64, nullable: bool) {
      let kind_name = if nullable { "dereferenceable_or_null" } else { "dereferenceable" };
      let md = ctx.metadata_node(&[ctx.i64_type().const_int(bytes, false).into()]);
      inst.set_metadata(md, ctx.get_kind_id(kind_name)).ok();
  }
  ```

#### A-11 — 🟥 🟡 `!noundef` sur loads

- **Niveau** : -O2+.
- **Sites** : loads de locals déjà init (politique Axle : tout `let` requiert initialiser).
- **HIR data** : aucune — invariant Axle.
- **Action** : trivial après A-10 / A-9 (même mécanique attach).

#### A-12 — 🟧 🔴 `!invariant.load` étendu sur `@axle_arena_chunk_base`

- **Niveau** : -O1+.
- **Status** : `axle_arena_chunk_base` est mutable (slow-path l'écrit) mais **invariant pour la durée d'un basic block sans alloc-slow call** intercalé. Aujourd'hui LLVM ne le sait pas → reload à chaque accès.
- **Subtilité** : `!invariant.load` n'est pas approprié strictement (la valeur change globalement). **Solution** : `!invariant.group` pour le sous-graphe + `@llvm.assume(ne null)` pour le local hoist.
- **HIR data** : tracking sema des allocations dans la même BB.
- **Pseudocode** :
  ```rust
  // alloc/arena_inline.rs — après le load chunk_base
  let loaded = ...;
  let nn_check = builder.build_int_compare(...);
  builder.build_call(assume_intrinsic, &[nn_check.into()], "");
  ```

#### A-13 — 🟥 🟠 `!llvm.loop.parallel_accesses` + `!llvm.access.group`

- **Niveau** : -O2+.
- **Sites** : `loops/range.rs` (latch metadata) + per-access dans le body.
- **HIR data** : `HirProgram.loop_shape[id].parallel: bool` (placeholder).
- **Subtilité** : nécessite **distinct MD nodes** car les access groups sont identifiables par identity. inkwell 0.6 ne expose pas `metadata_node_distinct`. Workaround `LLVMReplaceMDNodeOperandWith` via llvm-sys (déjà utilisé dans `loops/metadata.rs`).

#### A-14 — 🟥 🟡 `!llvm.loop.unroll.count(N)` sur petites loops constantes

- **Niveau** : -O2+.
- **Sites** : `loops/range.rs` quand `hi - lo` constant ≤ 16.
- **HIR data** : `loop_shape.const_count: Option<u64>` (placeholder).

#### A-15 — 🟥 🟡 `!llvm.loop.unroll.enable` / `!llvm.loop.unroll.disable`

- **Niveau** : -O2+.
- **Sites** : `loops/auto_hint/*` quand sema détecte un body trop gros (disable) ou trivial (enable).

#### A-16 — 🟥 🟡 `!llvm.loop.distribute.enable`

- **Niveau** : -O3.
- **Sites** : loops avec patterns mixed-load-store qui pourraient bénéficier de distribution.

#### A-17 — 🟥 🟡 `!llvm.loop.vectorize.width(N)` standalone

- **Niveau** : -O3.
- **Sites** : étendre `loops/auto_hint/` pour émettre `vectorize.width` séparé de `vectorize.enable`.

#### A-18 — 🟥 🟡 `!llvm.loop.vectorize.predicate.enable`

- **Niveau** : -O3.
- **Sites** : loops avec early-exit (`break` sur condition).

#### A-19 — 🟥 🟡 `!llvm.loop.interleave.count(N)`

- **Niveau** : -O3.
- **Sites** : loops avec independence cross-iteration prouvée.

#### A-20 — 🟥 🟠 `!llvm.loop.mustprogress`

- **Niveau** : -O2+.
- **Sites** : `loops/range.rs` (latch) quand la loop a une condition de terminaison statique.
- **HIR data** : per-loop variant à ajouter (`HirForLoop.terminates: bool`).

#### A-21 — 🟥 🟡 `!llvm.loop.isvectorized`

- **Niveau** : -O3.
- **Cause** : aujourd'hui les loops émises avec `vectorize.enable` mais sans le bit qui dit "déjà fait" → LLVM peut re-tenter.

#### A-22 — 🟥 🟠 `!prof` (branch_weights) **étendu**

- **Niveau** : -O1+.
- **Status** : déjà émis sur `exceptions/post_call_check.rs:67` via `branch_weights::ExceptionUnwind`. Étendre aux autres patterns :
  - `LoopContinuation` (back-edge weight = N-1 vs 1)
  - `RuntimeErrorGuard` (cold path)
  - `NullCheckCold` (assume non-null après check)
  - `RangeBoundsCheck` (assume in-range)
- **Cause** : enum `BranchWeight` à étendre dans `optimization/branch_weights.rs`.

#### A-23 — 🟥 🟡 `!unpredictable` sur branches data-dépendantes

- **Niveau** : -O2+.
- **Sites** : branches sur loads de Local/Param dans des loops chaudes.
- **HIR data** : `HirIf.branch_classification` (à ajouter).

#### A-24 — 🟥 🟠 `!callees` pour devirt narrowing

- **Niveau** : -O2+.
- **Sites** : `expr/calls.rs::lower_llvm_call` pour les dispatches virtuels.
- **HIR data** : `HirProgram.devirtualize: HashMap<HirNodeId, Vec<FunctionId>>` (placeholder).

#### A-25 — 🟥 ⚪ `!annotation` (HirNodeId → IR site)

- **Niveau** : forward-compat.
- **Use case** : profiling PGO source-mapping. Aujourd'hui les profilers ne peuvent pas remonter une instruction LLVM à un HirNodeId axle.

#### A-26 — 🟥 🟡 `!fpmath` (precision metadata) — distinct des fast-math flags

- **Niveau** : -O3.
- **Use case** : sema laisse l'utilisateur préciser un `fpmath` tolerance pour des ops FP non-déterministes.

#### A-27 — 🟥 🟡 `!nontemporal` sur stores stream

- **Niveau** : -O2+.
- **Sites** : output buffers détectables par escape analysis (résultat sort de la fonction sans être lu).
- **HIR data** : `HirProgram.escape_params` peut indiquer un store-only param.

#### A-28 — 🟥 🟡 `!nosanitize` (forward-compat)

- **Niveau** : forward.
- **Use case** : si on enable un sanitizer un jour, certains sites doivent être marqués pour bypass.

#### A-29 (v2-new) — 🟥 🟡 `!llvm.access.group` factorized pour reduction loops

- **Niveau** : -O3.
- **Sites** : detection de `for i in 0..N: sum += arr[i]` → access.group distinct du parent loop pour permettre vectorization indépendante.
- **HIR data** : `HirProgram.reductions` (à ajouter, lié HIR_OPT B.15).

#### A-30 (v2-new) — 🟥 🟡 `!mem_parallel_loop_access`

- **Niveau** : -O3.
- **Cause** : alternative legacy à `!llvm.access.group` pour memory dependence analysis. LLVM préfère access.group mais maintenir support legacy permet de cibler des versions LLVM plus anciennes.

#### A-31 (v2-new) — 🟥 🟡 `!type` pour CFI

- **Niveau** : forward-compat (CFI = Control Flow Integrity).
- **Use case** : émettre `!type` sur les indirect call sites pour permettre CFI checks. Gated sur `-fsanitize=cfi`.

#### A-32 (v2-new) — 🟥 ⚪ `!associated` pour const globals

- **Niveau** : -O3 / linker.
- **Use case** : globals avec dépendance d'init explicite.

#### A-33 (v2-new) — 🟥 🟡 `!DIVariable` / `!DILocation` — debug info module

- **Niveau** : developer-experience.
- **Status** : gated `-g` flag (pas encore implémenté).
- **Sites** : tous les loads/stores devraient porter une !DILocation pour permettre breakpoints fonctionnels.


### B. Attributs de fonction

#### B-1 — 🟧 🟠 `nounwind` étendu

- **Niveau** : -O1+.
- **Status** : déjà appliqué à `functions/declare.rs:111` quand `HirFunction.may_throw == false`. ✅ Mais :
  - **Pas** appliqué sur les helper-fns codegen-générés (thunks Spawn, dtors auto-générés).
  - **Pas** appliqué sur les runtime helpers manquants (`axle_panic_msg` est `noreturn` mais pas explicitement `nounwind` ; cohérence à vérifier).

#### B-2 — 🟧 🟠 `willreturn`

- **Niveau** : -O2+.
- **Status** : appliqué via `HirProgram.termination` à `functions/declare.rs:81-88`. ✅
- **Gap** : sema-side `analysis::termination::compute` rate les self-calls dans Index/Field (BUGS D-07) → flag posé à tort sur fns récursives.
- **Action** : fix termination::compute en priorité avant d'étendre.

#### B-3 — 🟧 🟠 `mustprogress`

- **Niveau** : -O2+.
- **Status** : pareil que B-2.
- **Gap** : à différencier de `willreturn` :
  - `willreturn` : la fn finit toujours.
  - `mustprogress` : la fn progresse — pas de loop infini sans side-effect observable.
  - Une fn pure qui boucle est `willreturn=false` mais pas forcément `mustprogress=false` (LLVM peut quand même optimiser).

#### B-4 — 🟥 🔴 `memory(none/read/write/argmem/inaccessiblemem)` typé

- **Niveau** : -O2+.
- **Status** : inkwell 0.6 n'expose pas l'attribut `memory(...)` typé. **Workaround** : proxies legacy `readonly`, `readnone`, `writeonly`, `argmemonly`, `inaccessiblememonly`.
- **Sites** : `functions/declare.rs:76-78` (déjà pose `readnone` quand purity=`Pure`). Étendre aux autres niveaux.
- **HIR data** : `HirProgram.purity[fid].memory_effect: MemoryEffect` (placeholder à étendre).

#### B-5 — 🟥 🟠 `cold` sur exception-ctor / throw paths

- **Niveau** : -O2+.
- **Sites** :
  - Toute fn qui throw inconditionnellement (raise IOException, etc.) → `cold`.
  - `__axle_throw`, `axle_unhandled_exception` runtime helpers.
- **HIR data** : `HirProgram.cold_functions: HashSet<FunctionId>` (à ajouter, sema détecte via "fn body = throw").

#### B-6 — 🟥 🟡 `hot` sur fns marquées `@hot` ou détectées PGO

- **Niveau** : -O3.
- **Status** : pas de syntaxe `@hot` aujourd'hui. PGO non implémenté.

#### B-7 — 🟥 🟠 `nofree` user-fns

- **Niveau** : -O2+.
- **Status** : appliqué sur runtime helpers via `runtime_attrs.rs`. ✅ Non appliqué sur user fns.
- **HIR data** : sema détecte "fn body ne contient pas free/arena_reset/shared_free" → `nofree`.

#### B-8 — 🟥 🟡 `nosync` user-fns

- **Niveau** : -O2+.
- **Sites** : appliqué sur runtime helpers. Pour user fns, sema doit détecter pas de mutex/synchronized.

#### B-9 — 🟧 🟡 `inlinehint`

- **Niveau** : -O2+.
- **Status** : appliqué via `optimization/fn_attrs.rs` sur fns à stmt count faible. ✅

#### B-10 — 🟥 🟡 `noinline` (anti-inline)

- **Niveau** : -O3.
- **Sites** : fns marquées `cold` ou très grosses où inlining nuit.

#### B-11 — 🟥 ⚪ `speculatable`

- **Niveau** : -O3.
- **Use case** : marker pour fns pures + nounwind + willreturn dont LLVM peut spéculativement exécuter.

#### B-12 — 🟥 ⚪ `norecurse`

- **Niveau** : -O2+.
- **HIR data** : `HirProgram.recursive_set: HashSet<FunctionId>` (sema graph analysis, à ajouter).

#### B-13 — 🟥 ⚪ `sanitize_address` / `sanitize_thread`

- **Niveau** : sanitizer-gated.
- **Use case** : `--sanitize=address` CLI flag (pas implémenté, roadmap §9).

#### B-14 — 🟥 ⚪ `convergent` / `returns_twice` / `safestack` / `naked` / `null_pointer_is_valid`

- **Niveau** : forward-compat ou special-case.
- **Status** : non applicable à Axle dans son design actuel.

#### B-15 (v2-new) — 🟥 🟡 `optnone` / `optsize`

- **Niveau** : -Os flag (pas implémenté).
- **Use case** : compiler avec différent niveaux d'optimisation per-fn. Permettrait à user de marquer une fn `@no_opt` pour debug.

#### B-16 (v2-new) — 🟥 🟡 `frame-pointer`/`frame-pointer-omit`

- **Niveau** : -O2+ (binary size).
- **Use case** : forcer la conservation des frame pointers pour profiling. Stack walks plus rapides.

#### B-17 (v2-new) — 🟥 🟡 `disable-tail-calls`/`disable-tail-merge`

- **Niveau** : debug.
- **Use case** : debug-build préserver stack frames pour stack walks.

#### B-18 (v2-new) — 🟥 ⚪ `dontcall-warn`/`dontcall-error` (deprecation)

- **Niveau** : developer-experience.
- **Use case** : marquer une fn deprecated → warn/error si callée. Aujourd'hui Axle n'a pas de `@deprecated` syntaxe.

---

### C. Attributs de paramètre / retour

#### C-1 — 🟧 🟠 `nonnull` (param)

- **Niveau** : -O1+.
- **Status** : appliqué via `HirParameter.abi_attrs.nonnull` à `optimization/param_attrs/nullness.rs`. ✅

#### C-2 — 🟧 🟠 `noundef` (param)

- **Niveau** : -O2+.
- **Status** : appliqué via `HirParameter.abi_attrs.noundef`. ✅

#### C-3 — 🟧 🟠 `noalias` (param)

- **Niveau** : -O2+.
- **Status** : appliqué via `HirParameter.noalias` (déjà OK).

#### C-4 — 🟥 🟠 `readonly` / `readnone` (param)

- **Niveau** : -O2+.
- **Sites** : `optimization/param_attrs/safety.rs` (stub vide).
- **HIR data** : `HirProgram.param_mutation: ParamMutationMask` (placeholder).
- **Action** : sema détecte qu'un param n'est jamais écrit → `readonly`. Trivial.

#### C-5 — 🟥 🟠 `nocapture` (param)

- **Niveau** : -O2+.
- **HIR data** : `HirProgram.escape_params: ParamEscapeMask` (placeholder).

#### C-6 — 🟥 🟠 `dereferenceable(N)` (param)

- **Niveau** : -O2+.
- **HIR data** : `static_size_of(&HirType)` exposable.

#### C-7 — 🟥 🔴 `allocsize(...)` sur allocateurs

- **Niveau** : -O2+ (le levier le plus payant).
- **Sites** : déclarations runtime helpers : `axle_arena_alloc_slow`, `axle_arena_allocate`, `axle_shared_alloc`, `__axle_runtime_huge_alloc`, `__axle_runtime_huge_calloc`, `malloc`, `calloc`.
- **HIR data** : aucune — pure codegen.
- **Pseudocode** :
  ```rust
  // optimization/runtime_attrs.rs — étendre RuntimeAttrSet
  pub fn add_alloc_size(fn_val: FunctionValue<'ctx>, size_arg: u32, count_arg: Option<u32>) {
      let attr = if let Some(c) = count_arg {
          Attribute::AllocSize { size_arg, count_arg: Some(c) }
      } else {
          Attribute::AllocSize { size_arg, count_arg: None }
      };
      fn_val.add_attribute(AttributeLoc::Function, attr);
  }
  ```

#### C-8 — 🟥 🟠 `allockind("alloc")` + `alloc_family("axle_arena" / "axle_shared")`

- **Niveau** : -O2+.
- **Sites** : mêmes que C-7.
- **HIR data** : aucune.
- **Pseudocode** :
  ```rust
  fn_val.add_string_attribute("allockind", "alloc,uninitialized");
  fn_val.add_string_attribute("alloc-family", "axle_arena");
  ```

#### C-9 — 🟥 🟠 `byval(T)` / `byref(T)` (param ABI)

- **Niveau** : -O2+ ABI correctness.
- **Bloqué** : `create_type_attribute` inkwell pas validé en 0.6.

#### C-10 — 🟥 🟠 `sret(T)` (return via out-param)

- **Niveau** : ABI correctness.
- **Sites** : fns retournant un struct > 16 bytes.
- **HIR data** : `HirFunction.return_passes_sret: bool` (à ajouter).
- **Bloqué** : idem C-9.

#### C-11 — 🟥 🟡 `signext` / `zeroext` (ABI)

- **Niveau** : ABI correctness sur Win64 / ARM.
- **Sites** : params i8/i16/i32 dans des slots d'i64.

#### C-12 — 🟥 🟡 `inreg` (ABI Win64 / fastcall)

- **Niveau** : Windows-specific.
- **Action** : laisser à l'optimizer pour l'instant.

#### C-13 — 🟥 🟡 `returned` (param identité)

- **Niveau** : -O2+.
- **Use case** : `fn foo(x: T) -> T { return x; }` → marquer le param `returned`, débloque CSE.

#### C-14 (v2-new) — 🟥 🟡 `volatile` qualifier sur loads/stores

- **Niveau** : forward-compat.
- **Use case** : si Axle adopte `@volatile` un jour pour memory-mapped I/O.

#### C-15 (v2-new) — 🟥 🟡 `atomic` ordering sur params/returns

- **Niveau** : -O3.
- **Use case** : Axle a refcount AcqRel mais n'expose pas d'API user-facing atomics. Si futur, ces attrs deviennent pertinents.

---

### D. Intrinsics LLVM

#### D-1 — 🟧 🔴 `@llvm.lifetime.start` / `.end` **scope-précis** (pas function-scope)

- **Niveau** : -O1+.
- **Status** : `alloc/stack.rs:62` émet `lifetime.start` à l'alloca, `exit.rs:71-74` émet `lifetime.end` à function-exit. Donc tous les locals sont "live" pour toute la fn → **pas de stack-coloring**.
- **Sites à fixer** : `dispatch_stmt::lower_block` à la fin de chaque scope ; tracking per-local scope.
- **HIR data** : `HirLocal.scope_id: u32` (à ajouter).
- **Bénéfice** : LLVM peut réutiliser des slots stack → stack frame plus petit, cache footprint réduit.

#### D-2 — 🟥 🟡 `@llvm.invariant.start.p0` / `.end.p0` (pour `let const`)

- **Niveau** : -O1+.
- **Sites** : après le store init d'un `let const x = ...`.
- **HIR data** : `HirLocal.constness: Const | Mut` (à vérifier si existe).

#### D-3 — 🟥 🔴 `@llvm.assume(i1)` pour invariants ownership

- **Niveau** : -O1+.
- **Sites** : 
  - Après chaque arena_alloc fast-path : `assume(ptr != null)`.
  - Après chaque bounds-check passé : `assume(i < len)`.
  - Après chaque is-T check : `assume(rtti_tag == T)`.
- **HIR data** : `HirProgram.assume_sites: HashMap<HirNodeId, Predicate>` (à ajouter).

#### D-4 — 🟥 🟠 `@llvm.expect.i1` (alternative à !prof)

- **Niveau** : -O2+.
- **Use case** : forme alternative de `!prof` pour les branches user-marked. Aujourd'hui Axle n'a pas de `@likely`/`@unlikely`.

#### D-5 — 🟧 🟠 `@llvm.memcpy` / `@llvm.memset` **avec alignement correct**

- **Niveau** : -O2+.
- **Status** : émis via `aggregates/array/fill.rs::build_memset` et `alloc/stack.rs::emit_memset_zero` mais avec `align=1` par défaut → LLVM ne peut pas vectoriser.
- **Fix** : passer l'alignment effective (4 pour i32 array, 8 pour i64, etc.).

#### D-6 — 🟥 🟠 `@llvm.memcpy.inline` pour petits copies struct

- **Niveau** : -O2+.
- **Use case** : copies de struct <= 64 bytes peuvent être inlinées comme load+store séquence sans appel libc.

#### D-7 — 🟥 🟠 `@llvm.objectsize` pour bounds-check elim

- **Niveau** : -O2+.
- **Use case** : couplé avec `!dereferenceable` (A-10), permet bounds-check elimination LLVM-side.

#### D-8 — 🟥 🟠 `@llvm.fma.f32/f64` + `@llvm.fmuladd.*`

- **Niveau** : -O3.
- **Sites** : peephole codegen `a * b + c` → `fma`.
- **HIR data** : `HirProgram.fma_sites: HashSet<HirNodeId>` (sema détecte le pattern).

#### D-9 — 🟥 🟡 `@llvm.fabs.f*`

- **Niveau** : -O2+.
- **Sites** : abs() builtin pour FP. Aujourd'hui : bitwise mask manuel.

#### D-10 — 🟥 🟡 `@llvm.ctlz` / `.cttz` / `.ctpop`

- **Niveau** : -O3.
- **Sites** : stdlib `std/core/bits` (gated migration native → axle).

#### D-11 — 🟥 🟠 `@llvm.{s,u}add.with.overflow.*` / `.smul.*`

- **Niveau** : -O2+.
- **Sites** : arithmetic guards quand sema détermine que checked ops sont nécessaires (overflow user-visible).

#### D-12 — 🟥 🟡 `@llvm.prefetch` sur loops avec stride connu

- **Niveau** : -O3.
- **Sites** : `loops/range.rs` quand stride détecté par sema.

#### D-13 — 🟥 🔴 `@llvm.dbg.declare` / `.value` (debug-info)

- **Niveau** : developer-experience.
- **Status** : gated `-g` flag.

#### D-14 — 🟥 ⚪ `@llvm.invariant.group.barrier`

- **Niveau** : forward-compat (CFI).

#### D-15 — 🟥 ⚪ `@llvm.is.constant.i1`

- **Niveau** : -O3.
- **Use case** : peephole eval — LLVM peut compile-time-determinate si un input est constant.

#### D-16 — 🟥 ⚪ `@llvm.coro.*` (coroutines, future)

- **Niveau** : gated sur async runtime overhaul.

#### D-17 (v2-new) — 🟥 🟠 `@llvm.global_ctors` / `@llvm.global_dtors`

- **Niveau** : -O0+.
- **Use case** : runtime init/shutdown automatique. Aujourd'hui codegen émet appels explicites en prologue/épilogue de main (cf MEMORY G-10). Avec `@llvm.global_ctors`, LLVM gère.
- **Pseudocode** :
  ```llvm
  @llvm.global_ctors = appending global [1 x { i32, ptr, ptr }]
      [{ i32 65535, ptr @axle_runtime_init, ptr null }]
  @llvm.global_dtors = appending global [1 x { i32, ptr, ptr }]
      [{ i32 65535, ptr @axle_runtime_shutdown, ptr null }]
  ```
- **Subtilité** : `global_dtors` n'est PAS appelé sur `std::process::exit(1)` → pas de remplacement pour MEMORY G-04 (cleanup arena post-throw).

#### D-18 (v2-new) — 🟥 ⚪ `@llvm.coro.id` / `.coro.alloc` / `.coro.frame`

- **Niveau** : gated async.
- **Use case** : si Axle adopte une coroutine-based async runtime un jour (vs polling-based today).

#### D-19 (v2-new) — 🟥 ⚪ `@llvm.experimental.constrained.*`

- **Niveau** : strict-FP.
- **Use case** : si Axle adopte un mode strict-FP (no fast-math), ces intrinsics permettent contrôle exception FP exact.

---

### E. Calling conventions / tail / module-level

#### E-1 — 🟧 🟠 `tail` qualifier sur tail-calls

- **Niveau** : -O1+.
- **Status** : émis via `HirProgram.tail_call_sites` à `expr/calls.rs:165-167`. ✅
- **Gap** : distinguer `tail` vs `musttail` (forced TCO).

#### E-2 — 🟥 🟡 `fastcc` calling convention

- **Niveau** : -O3.
- **Use case** : user fns non-publiques peuvent utiliser fastcc (registres custom, pas conforme C ABI). Trade-off : interop FFI cassé.

#### E-3 — 🟥 🟡 `coldcc` calling convention

- **Niveau** : -O2+.
- **Use case** : throw paths, panic helpers.

#### E-4 — 🟥 🟠 `Linkage::Internal` par défaut sur user fns

- **Niveau** : -O1+ + binary size.
- **Sites** : `functions/declare.rs`.
- **Cause** : aujourd'hui toutes les user fns sont `External`, ce qui empêche IPA + interprocedural opts.
- **Fix** : `Internal` par défaut, `External` seulement pour `main` + fns explicitement marquées `pub` (futur).

#### E-5 — 🟥 🟠 `section(.hot)` / `.cold` pour partitionnement

- **Niveau** : -O3.
- **Sites** : fns marquées `cold` via B-5.

#### E-6 — 🟥 🟡 `target-features` + `target-cpu` per-fn

- **Niveau** : -O3.
- **Sites** : `functions/declare.rs`. Permettre des fns marquées AVX2 / AVX512 avec features locales.

#### E-7 — 🟥 🟡 `preserve_mostcc` / `preserve_allcc`

- **Niveau** : -O3 special.
- **Use case** : wrappers FFI.

#### E-8 (v2-new) — 🟥 🟡 `nofpu` sur fns sans FP

- **Niveau** : embedded / no-FP targets.
- **Use case** : si Axle cible des MCU sans FPU.

---

### F. Structure IR au-delà des metadata

#### F-1 — 🟥 🔴 SSA construction côté sema (mem2reg-lite)

- **Niveau** : -O0 fundamental.
- **Cause** : codegen émet alloca + load/store pour TOUS les locals, comptant sur mem2reg LLVM-side. À -O0 mem2reg ne tourne pas → IR énorme et lent.
- **Fix** : sema fait SSA construction pour les locals simples (pas de `&local`, pas de mutation cross-scope). Codegen émet directement phi-node.
- **HIR data** : `HirLocal.slot_class` déjà OK (Direct vs Alloca).

#### F-2 — 🟥 🟠 String interning par contenu (`StringId` dédupé)

- **Niveau** : -O1+ + binary size.
- **Status** : `expr/leaves/string_literal.rs::intern_cstring` dédup par pointer comparison, pas par content. 2 mêmes string literals dans 2 modules → 2 globals.
- **Fix** : HashMap<String content, GlobalValue> pour dedup.

#### F-3 — 🟥 🟠 `private unnamed_addr constant` sur globals strings

- **Niveau** : -O1+ + binary size.
- **Sites** : `expr/leaves/string_literal.rs`.
- **Fix** : 6 lignes.
  ```rust
  global.set_constant(true);
  global.set_unnamed_addr(true);
  global.set_linkage(Linkage::Private);
  ```

#### F-4 — 🟥 🟡 aliases LLVM globaux pour const-refs

- **Niveau** : -O3.
- **Use case** : 2 globals identiques → un alias l'autre. Linker fold automatique.

#### F-5 — 🟥 🟠 Section pour hot/cold partitioning

- **Niveau** : -O3.
- **Voir E-5**.

#### F-6 — 🟥 🟠 `distinct !{}` MD nodes pour scopes/groups

- **Niveau** : prérequis pour A-2, A-13.
- **Sites** : factoriser dans `optimization/distinct_md.rs`.
- **Status** : `LLVMReplaceMDNodeOperandWith` via llvm-sys déjà utilisé sporadiquement (`loops/metadata.rs:86-91`).

#### F-7 — 🟥 🟡 `llvm.module.flags` — Dwarf Version, PIC Level

- **Niveau** : binary correctness.
- **Use case** : PIE binaries, debug info versions. Gated sur `-g` ou `-fPIC`.

#### F-8 — 🟥 🟡 `llvm.ident` / `llvm.module.flags` axle-version

- **Niveau** : cosmétique.
- **Use case** : embed axle compiler version in object files. Permet `axle version` à introspecter un binaire.

#### F-9 — 🟥 🟠 `private linkage` sur strings + module-internal helpers

- **Niveau** : -O1+ + binary size.
- **Voir F-3**.

#### F-10 — 🟥 🟡 Const folding des sizeof via `ConstantExpr` plutôt que numérique pre-computed

- **Niveau** : -O1+.
- **Use case** : `sizeof(T)` aujourd'hui résolu côté codegen à un `i64 const`. Si on émet `ptrtoint (getelementptr (T, null, i32 1))`, LLVM peut le const-fold après LTO.

#### F-11 (v2-new) — 🟥 🟡 `llvm.module.flags` pour Branch Target Identification (BTI ARM)

- **Niveau** : security forward.
- **Use case** : ARMv8.5+ ARM BTI. Émis comme module flag.

#### F-12 (v2-new) — 🟥 ⚪ Sanitizer plumbing module-level

- **Niveau** : gated `--sanitize=*`.
- **Use case** : ASAN / TSAN / MSAN / UBSAN. Métadonnées module + per-fn attribute + per-load metadata.

#### F-13 (v2-new) — 🟥 🟡 Stack protector module attrs

- **Niveau** : security.
- **Use case** : `-fstack-protector` style. Module flag + per-fn attribute.

#### F-14 (v2-new) — 🟥 ⚪ PE/ELF GOT/PLT visibility annotations

- **Niveau** : binary size + linker behavior.
- **Use case** : marquer les globals comme `hidden` ou `protected` pour empêcher l'export.

---

## 4. Top-10 leviers — détail des 5 manquants vs v1

(Top 1-5 = voir §1.3. Détail Top 6-10 ci-dessous, ce qui étend v1.)

### Top-6 — D-3 : @llvm.assume sur arena fast-path

- **Localisation** : `alloc/arena_inline.rs:236-242` (load chunk_base).
- **Émission** :
  ```llvm
  %base = load ptr, ptr @axle_arena_chunk_base, align 8
  %bnn = icmp ne ptr %base, null
  call void @llvm.assume(i1 %bnn)
  ```
- **Gain** : ~1-2 % sur arena-heavy code. Débloque CSE de "post-alloc null checks".

### Top-7 — C-4 : readonly / writeonly per-param

- **Localisation** : `optimization/param_attrs/safety.rs` (stub).
- **Sema dep** : `HirProgram.param_mutation` (placeholder).
- **Gain** : 1-2 %. Permet memory effect inference per-call.

### Top-8 — E-4 : Internal linkage par défaut

- **Localisation** : `functions/declare.rs`.
- **Émission** : 4 lignes.
- **Gain** : -10 à -20 % binary size + IPA débloqué.

### Top-9 — D-8 : @llvm.fmuladd pour FMA

- **Localisation** : codegen peephole sur `Add(Mul(a, b), c)`.
- **Gain** : 3-5 % sur FP-heavy avec AVX/NEON.

### Top-10 — D-5 : memset/memcpy alignment

- **Localisation** : `aggregates/array/fill.rs`, `alloc/stack.rs::emit_memset_zero`.
- **Émission** : 15 lignes — passer alignment effective.
- **Gain** : 1-3 % sur array init.

---

## 5. Patterns codegen — AVANT/APRÈS (8 patterns)

### 5.1 — Load de champ `obj.x` où `obj: HeapOwned<Foo>`, `Foo.x: i32`

**Avant** :
```llvm
%addr = getelementptr inbounds %Foo, ptr %obj, i32 0, i32 0
%x = load i32, ptr %addr, align 4, !tbaa !{!"i32 (primitif)"}
```

**Après** (avec A-1 struct TBAA + A-9 align + A-10 deref) :
```llvm
%addr = getelementptr inbounds %Foo, ptr %obj, i32 0, i32 0
%x = load i32, ptr %addr, align 4,
     !tbaa !{!"Foo.x", !"i32", i64 0},
     !range !{i32 0, i32 1024},          ; if sema knows bounds
     !invariant.load !{}                   ; if Foo.x is `const`
; obj has !dereferenceable(sizeof Foo) attribute
```
**Gain** : ~6-12 % sur OOP-heavy.

### 5.2 — Store array `arr[i] = v`

**Avant** :
```llvm
%addr = getelementptr inbounds i32, ptr %arr, i64 %i
store i32 %v, ptr %addr, align 4, !tbaa !{!"i32"}
```

**Après** (avec A-1 + A-9 + A-2 alias scope) :
```llvm
%addr = getelementptr inbounds i32, ptr %arr, i64 %i
store i32 %v, ptr %addr, align 4,
      !tbaa !{!"i32"},
      !alias.scope !{!"arr (HeapOwned<i32>)"},
      !noalias !{!"other-buf (HeapOwned<f64>)"},
      !nontemporal !{}     ; if escape says write-only
```
**Gain** : ~4-8 % sur loops cross-array.

### 5.3 — Dispatch virtuel `obj.method()` (futur)

**Avant** (aucun dispatch virt impl aujourd'hui) :
```llvm
%vtbl = load ptr, ptr %obj
%fn = load ptr, ptr %vtbl
%result = call i32 %fn(ptr %obj)
```

**Après** (A-4 invariant.load vtable + A-24 callees) :
```llvm
%vtbl = load ptr, ptr %obj, !invariant.load !{}
%fn = load ptr, ptr %vtbl, !invariant.load !{}, !callees !{@Foo::method, @Bar::method}
%result = call i32 %fn(ptr %obj)
```
**Gain** : 3-8 % sur OOP virt.

### 5.4 — Throw path

**Avant** :
```llvm
%exc = call ptr @axle_native_throw(ptr %class, ptr %msg)
call void @__axle_throw(ptr %exc, i32 7)
call void @axle_unhandled_exception()
unreachable
```

**Après** (avec B-5 cold + B-1 nounwind du throw, déjà OK) :
```llvm
call void @__axle_throw(ptr %exc, i32 7) #cold_attr
call void @axle_unhandled_exception() #{cold, noreturn, nounwind}
unreachable
; Function attributes : __axle_throw → #{nounwind, cold}, willreturn
```
**Gain** : la trampoline `throw` est placée hors hot section par le CFG layout pass.

### 5.5 — Arena alloc fast-path

**Avant** :
```llvm
arena.fast:
  %base = load ptr, ptr @axle_arena_chunk_base, align 8
  store i64 %new_cur, ptr @axle_arena_cursor, align 8
  %ptr = getelementptr inbounds i8, ptr %base, i64 %aligned
  br label %arena.done
```

**Après** (avec D-3 assume + A-9 align) :
```llvm
arena.fast:
  %base = load ptr, ptr @axle_arena_chunk_base, align 8, !nonnull !{}
  %bnn = icmp ne ptr %base, null
  call void @llvm.assume(i1 %bnn)
  store i64 %new_cur, ptr @axle_arena_cursor, align 8
  %ptr = getelementptr inbounds i8, ptr %base, i64 %aligned
  br label %arena.done

; Declarations:
declare nonnull noalias ptr @axle_arena_alloc_slow(i64, ptr, ptr, ptr) #{
  nounwind, nofree, willreturn,
  allocsize(0), "alloc-family"="axle_arena", "allockind"="alloc,uninitialized"
}
```
**Gain** : LLVM dérive que tous les pointeurs `gep i8, base, X` sont non-null, débloque CSE.

### 5.6 (v2-new) — Loop range avec induction var

**Avant** :
```llvm
loop.header:
  %i = phi i32 [%lo, %entry], [%i.next, %loop.body]
  %cond = icmp slt i32 %i, %hi
  br i1 %cond, label %loop.body, label %loop.exit

loop.body:
  ; body
  %i.next = add nsw i32 %i, 1
  br label %loop.header
```

**Après** (avec A-22 prof + A-20 mustprogress + A-14 unroll + A-13 access.group) :
```llvm
loop.header:
  %i = phi i32 [%lo, %entry], [%i.next, %loop.body]
  %cond = icmp slt i32 %i, %hi
  br i1 %cond, label %loop.body, label %loop.exit, !prof !{!"branch_weights", i32 100, i32 1}

loop.body:
  ; body — each load/store carries !llvm.access.group !2
  %i.next = add nsw i32 %i, 1
  br label %loop.header, !llvm.loop !1

!1 = distinct !{!1, !{!"llvm.loop.mustprogress"}, !{!"llvm.loop.unroll.count", i32 4},
                !{!"llvm.loop.parallel_accesses", !2}}
!2 = distinct !{}
```
**Gain** : 5-15 % sur loops vectorisables.

### 5.7 (v2-new) — Shared<T> drop (post BUGS G-02 fix)

**Avant** (avec BUGS G-02 — return ignored) :
```llvm
%rc = call i32 @axle_refcount_decrement(ptr %p)
; %rc ignored → no drop emitted → LEAK
br label %scope.end
```

**Après** (avec drop chain + B-5 cold) :
```llvm
%rc = call i32 @axle_refcount_decrement(ptr %p)
%is_zero = icmp eq i32 %rc, 1
br i1 %is_zero, label %drop, label %scope.end, !prof !{!"branch_weights", i32 1, i32 100}

drop:                                              ; cold path
  call void @MyClass::__dtor(ptr %p)
  call void @axle_shared_free(ptr %p, i64 24)
  br label %scope.end

scope.end:
```
**Gain** : fix correctness BUG G-02 + perf via cold attribution.

### 5.8 (v2-new) — String literal load (avec F-3 fix)

**Avant** :
```llvm
@.str.42 = private constant [13 x i8] c"hello world\0A\00"
; user: let s = "hello world\n"
%s = getelementptr inbounds [13 x i8], ptr @.str.42, i64 0, i64 0
```

**Après** (avec F-3 `unnamed_addr` + A-4 invariant) :
```llvm
@.str.42 = private unnamed_addr constant [13 x i8] c"hello world\0A\00"
%s = getelementptr inbounds [13 x i8], ptr @.str.42, i64 0, i64 0
; (les loads via %s portent !invariant.load !{} si lus en deref)
```
**Gain** : linker peut dedup les strings identiques cross-module + LTO fold.

---

## 6. Blockers

### 6.1 — Inkwell 0.6 — manques

- **`memory(...)` typé** : non exposé. **Mitigation** : utiliser les proxies legacy `readnone` (déjà fait), `readonly`, `writeonly`, `argmemonly`, `inaccessiblememonly`. → B-4.
- **`create_type_attribute`** : nécessaire pour `byval(T)` / `sret(T)`. Vérifier dispo en 0.6. → C-9, C-10.
- **Calling conventions numériques** : `set_call_conventions` prend un `u32`. Fonctionne, juste cosmétique. → E-2.
- **EH funclets (Windows MSVC)** : `build_catch_pad`/`build_catch_switch`/`build_cleanup_pad` non exposés → bloque la passe "LLVM-EH stricte" (roadmap §6.1). *Hors scope ici*.
- **`metadata_node_distinct`** : non exposé → workaround llvm-sys nécessaire pour A-2, A-13.

### 6.2 — llvm-sys utilisé directement (à factoriser)

- `LLVMReplaceMDNodeOperandWith` pour distinct MD nodes (`loops/metadata.rs:86-91`). Factoriser dans `optimization/distinct_md.rs`.
- `LLVMSetNUW` (`loops/range.rs:38-41`). Idem.
- Pour A-13 access.group il faudra aussi distinct.

### 6.3 — Décisions sema en attente — tableau de dépendances

| Item codegen | Champ HIR attendu                                       | Statut sema |
|--------------|---------------------------------------------------------|-------------|
| A-1 (struct TBAA) | `HirTypeMapper::struct_layout(TypeId) -> StructLayout` | À ajouter   |
| A-2 (alias.scope) | `HirProgram.aliasing: AliasingMap`                  | Placeholder vide |
| A-5 (enum tag range) | `HirTypeDef::Enum.variant_count`                 | Déjà OK     |
| A-9 (align) | `StructLayout.align: u32`                                  | Lié à A-1   |
| A-10 (dereferenceable) | `HirTypeMapper::static_size_of(&HirType) -> Option<u64>` | À exposer |
| A-13 (access.group) | `HirProgram.loop_shape[id].parallel: bool`        | Placeholder |
| A-14 (unroll.count) | `HirProgram.loop_shape[id].const_count: Option<u64>` | Placeholder |
| A-20 (loop.mustprogress) | per-loop variant                            | À ajouter   |
| A-22 (more !prof) | rien — codegen-side                                  | ✓           |
| A-23 (unpredictable) | `HirIf.branch_classification`                     | À ajouter   |
| A-24 (!callees) | `HirProgram.devirtualize`                              | Placeholder |
| A-29 (access.group reductions) | `HirProgram.reductions`                  | À ajouter (HIR_OPT B.15) |
| B-4 (memory()) | `HirProgram.purity[fid].memory_effect`                  | Placeholder |
| B-5 (cold) | `HirProgram.cold_functions`                                 | À ajouter   |
| B-12 (norecurse) | `HirProgram.recursive_set`                            | À ajouter   |
| C-4 (readonly/writeonly param) | `HirProgram.param_mutation`               | Placeholder |
| C-5 (nocapture) | `HirProgram.escape_params`                             | Placeholder |
| C-9 (byval) | `HirParameter.abi_attrs.byval_bytes: Option<u64>`           | À ajouter à `ParamAbiAttrs` |
| C-10 (sret) | `HirFunction.return_passes_sret: bool`                      | À ajouter   |
| C-13 (returned) | `HirFunction.returned_param: Option<ParamId>`           | À ajouter   |
| D-1 (lifetime scope-precis) | `HirLocal.scope_id: u32`                    | À ajouter   |
| D-2 (invariant.start/end) | `HirLocal.constness: Const \| Mut`            | À vérifier  |
| D-3 (@llvm.assume) | `HirProgram.assume_sites: HashMap<HirNodeId, Predicate>` | À ajouter |
| D-8 (fmuladd)  | `HirProgram.fma_sites: HashSet<HirNodeId>`              | À ajouter   |
| D-17 (global_ctors) | aucun                                              | Codegen-only |

### 6.4 — Manques LLVM (pas inkwell)

- **`distinct` MD nodes** sans `LLVMReplaceMDNodeOperandWith` : inkwell 0.6 n'expose pas `metadata_node_distinct`. La factorisation `optimization/distinct_md.rs` reste obligatoire.
- **`!callees` semantics** : LLVM lit ce nœud comme un *whitelist* conservateur. Émettre un set incomplet est un bug.

---

## 7. Déjà fait — ne pas re-faire

### 7.1 — Émis aujourd'hui sur les bons sites

| Item | Module | Constat |
|------|--------|---------|
| `!tbaa` par primitive | `optimization/tbaa.rs` | Câblé en `mem/field.rs`, `mem/index.rs`, `assignment/assign.rs`, `stmt/var_decl.rs`, `expr/rtti.rs`. ✓ |
| `!range` sur bool (i8) | `optimization/range_md.rs` | `mem/index.rs:57`. ✓ |
| `!range` sur RTTI tag | idem | `expr/rtti.rs:59`. ✓ |
| `!invariant.load` | `optimization/invariant_md.rs` | `expr/rtti.rs:60`. ✓ |
| `!nonnull` sur loads de field | `optimization/nonnull_md.rs` | `mem/field.rs:39, 133`. ✓ |
| `!prof ExceptionUnwind` | `optimization/branch_weights.rs` | `exceptions/post_call_check.rs:67`. ✓ |
| `!llvm.loop.vectorize.enable/disable/width` | `loops/metadata.rs` | + `unroll.count`, `unroll.disable`. ✓ |
| `tail` qualifier | `expr/calls.rs:165-167` | Via `HirProgram.tail_call_sites`. ✓ |
| `!llvm.lifetime.start/end` function-scope | `optimization/lifetime.rs` | `alloc/stack.rs:62`, `exit.rs:71-74`. ✓ |
| `alwaysinline` | `optimization/inline_hint.rs` | Via `HirFunction.inline_hint`. ✓ |
| `inlinehint` (small stmt count) | `optimization/fn_attrs.rs` | ✓ |
| `nonnull` param | `optimization/param_attrs/nullness.rs` | ✓ |
| `noundef` param | idem | ✓ |
| `noalias` param (legacy + own) | `param_attrs/{legacy,aliasing}.rs` | ✓ |
| `nounwind` (user-fn quand `!may_throw`) | `functions/declare.rs:111` | ✓ |
| `noreturn` sur runtime helpers | `optimization/runtime_attrs.rs` | `UNHANDLED_EXCEPTION`. ✓ |
| `nofree`/`nosync` user-fn via purity | `functions/declare.rs:65-70` | Lit `HirProgram.purity`. ✓ |
| `willreturn`/`mustprogress` user-fn | `functions/declare.rs:81-88` | Lit `HirProgram.termination`. ✓ |
| `readnone` (proxy `memory(none)`) | `functions/declare.rs:76-78` | ✓ |
| `returns noalias` sur libc allocateurs | `runtime_attrs.rs` MALLOC, CALLOC, HUGE_ALLOC | ✓ |
| Fast-math flags | `optimization/fast_math.rs` | `ops/mod.rs:227, 278, 376`. ✓ |
| String literal dedup pointer-based | `expr/leaves/string_literal.rs::intern_cstring` | ✓ (pas content-based, voir F-2) |
| Per-block GEP CSE | `mem/index.rs` (caches) | ✓ |
| Cast cache | `mem/index.rs:117` | ✓ |
| `nsw nuw` sur loop-induction inc | `loops/range.rs:24-43` | Via llvm-sys patch. ✓ |
| `ZeroInit` skip via `ctor_inits_all` | `alloc/heap.rs:189-197` | Lit `HirFunction.ctor_inits_all`. ✓ |
| `inbounds` GEP | `mem/index.rs:191, 200` | ✓ |
| Distinct loop MD via llvm-sys | `loops/metadata.rs:86-91` | ✓ |

### 7.2 — Modules d'optim existants mais sans appelant

| Module | Public API | Appelants | Action |
|--------|------------|-----------|--------|
| `optimization/align_md.rs` | `attach(ctx, inst, bytes)` | 0 (allow dead_code) | Câbler — voir A-9. |
| `optimization/tail_call.rs` | (vide — placeholder) | 0 | Code de `expr/calls.rs:165` à déplacer si on suit la convention modulaire. |
| `optimization/param_attrs/safety.rs` | (3 lignes) | 0 | Stub — implem `noundef` déjà dans `nullness.rs`. À remplir avec C-4 (mutation). |

### 7.3 — Sema (hors scope codegen) déjà OK

- `HirParameter.abi_attrs.nonnull`, `noundef` : posés par `analysis::param_abi_attrs::run`. ✓
- `HirFunction.may_throw` : posé par `analysis::may_throw::compute`. ✓
- `HirFunction.purity` / `termination` / `arena_uses` / `ctor_inits_all` / `tail_call_sites` / `inline_hint` : tous posés. ✓
- `HirProgram.loop_shape` : posé partiellement par `analysis::loop_shape::run`. Reste à étendre. ⚠️

---

## 8. Plan de migration en phases

Priorité par : (1) impact perf attendu, (2) absence de blocker sema, (3) facilité de bench.

### P1 — Quick wins, zéro dépendance sema (≤ 1 jour chacun)

Tous **pure codegen**, peuvent landed avant toute analyse sema.

1. **F-3** — `set_constant`/`set_unnamed_addr`/`Linkage::Private` sur string globals. **6 lignes**. → `expr/leaves/string_literal.rs`.
2. **E-4** — `Linkage::Internal` sur fns non-publiques. **4 lignes**. → `functions/declare.rs`.
3. **D-5** — `build_memset` avec alignment réel. **15 lignes**. → `aggregates/array/fill.rs`, `alloc/stack.rs::emit_memset_zero`.
4. **A-7** — `!range` sur `Char`. **8 lignes**. → `mem/index.rs`, `mem/field.rs`, `expr/leaves/locals.rs`.
5. **A-8** — `!nonnull` sur load_local/load_param (Alloca case). **6 lignes**. → `expr/leaves/locals.rs`.
6. **A-22** — Étendre `branch_weights` aux 3 sites manquants. + 1 variante `NullCheckCold`. **25 lignes**.
7. **E-6** — `target-features` + `target-cpu` per-fn string attrs. **8 lignes**. → `functions/declare.rs`.
8. **F-6** — Factoriser distinct MD via `optimization/distinct_md.rs`. **~30 lignes**, neutre côté IR (prérequis P2).
9. **D-17 (v2-new)** — `@llvm.global_ctors` / `global_dtors` pour init/shutdown runtime. **~25 lignes**. Lié MEMORY G-10.
10. **F-2** — String interning par contenu. **~40 lignes**.

**Gain perf P1 attendu** : +2 à +5 % runtime sur loops chaudes, +10 à +20 % sur la dedup linker.

### P2 — Métadonnées sema-light (≤ 3 jours)

Dépendances analyses sema **simples** (heuristics, pas data-flow lourd).

1. **A-1** — TBAA struct hierarchy. Dépend de `HirTypeMapper::struct_layout()`. ~150 lignes codegen + sema.
2. **A-9** — `!align` sur loads/stores. Câble `align_md::attach` sur les 8 sites. ~50 lignes.
3. **A-10** — `!dereferenceable` / `!dereferenceable_or_null`. ~80 lignes.
4. **A-11** — `!noundef` sur loads de locals déjà init. ~10 lignes.
5. **A-5** — `!range` sur enum-tag. ~20 lignes.
6. **A-13** — `!llvm.access.group` (préparé par F-6) + `!llvm.loop.parallel_accesses`. ~80 lignes.
7. **C-6** — `dereferenceable(N)` param. ~40 lignes.

**Gain perf P2 attendu** : +5 à +10 % à -O2.

### P3 — Allocateurs et runtime helpers (≤ 2 jours)

Pure codegen, pas de dépendance sema.

1. **C-7** — `allocsize` sur arena/shared/huge/malloc/calloc. ~40 lignes.
2. **C-8** — `alloc-family` + `allockind` string attrs. ~25 lignes.
3. **A-3 bis** — `noalias` sur call-site retours allocateurs. ~10 lignes.
4. **B-4** — Memory-effect proxies legacy ajoutés au `RuntimeAttrSet`. ~50 lignes.
5. **B-5** — `cold` sur `UNHANDLED_EXCEPTION` et `THROW`. ~10 lignes.

**Gain perf P3 attendu** : +2 à +5 % sur arena-heavy workloads.

### P4 — Lifetime scope-précis + assume (≤ 1 semaine)

1. **D-1** — Lifetime frames scope-précis. Refactor `ScopeStacks`. ~120 lignes, touche beaucoup de sites.
2. **D-3** — `@llvm.assume` sur arena fast-path + post-bounds-check. ~60 lignes.
3. **A-12 bis** — Hoist du `load chunk_base` hors loop. Trivial une fois mem2reg-lite sema dispo (cf F-1).

**Gain perf P4 attendu** : +1 à +3 % à -O0, mieux exposé stack-coloring.

### P5 — Param attrs avancés (dépend sema)

1. **C-4** — `readonly` / `writeonly` per-param. Dépend de `HirProgram.param_mutation`.
2. **C-5** — `nocapture`. Dépend de `HirProgram.escape_params`.
3. **C-13** — `returned`. Heuristique simple.
4. **C-9 / C-10** — `byval(T)` / `sret(T)`. Bloqué inkwell.

### P6 — Loop metadata avancée (dépend sema P4.7 loop_shape)

1. **A-14** — `unroll.count` constant.
2. **A-20** — `loop.mustprogress`.
3. **A-16** — `loop.distribute.enable`.
4. **A-19** — `loop.interleave.count`.
5. **A-23** — `!unpredictable`.
6. **A-29 (v2-new)** — `access.group` pour reductions.

### P7 — Devirt + fma (dépend HIR_OPT)

1. **A-24** — `!callees`. Dépend de `HirProgram.devirtualize`.
2. **D-8** — `@llvm.fmuladd`. Peephole.

### P8 — Hors scope intentionnel

- D-13 (`@llvm.dbg.*`) — DWARF complet.
- F-7 (`llvm.module.flags`) — sauf `wchar_size`, `PIC Level` à ajouter pour PIE.
- A-25 (`!annotation`) — outillage PGO futur.
- B-13 (sanitize_*).
- B-14 (convergent, returns_twice, naked, …).
- C-12 (inreg / Win64-specific).
- D-13 à D-19 (sauf D-17).
- F-11 à F-14 (forward security).

---

## 9. Vérifications croisées avec `AXLE_OPT_GAPS_INTENSIVE_PASS2.md`

Pour assurer la non-redondance avec l'audit pass2 :

| Item pass2 | Statut ici | Catégorie |
|------------|------------|-----------|
| N2-CRIT-01 (trunc orphelin) | Hors scope — sema-side fix | — |
| N2-CRIT-02 (DSE intra-BB) | Hors scope — sema/codegen peephole | — |
| N2-CRIT-03 (mem2reg-lite) | Hors scope — F-1 sema-side | F-1 |
| N2-HIGH-01 (inline_trivial 2-param) | Hors scope — sema-side | — |
| N2-HIGH-02 (`x + x*c`) | Hors scope — sema peephole | — |
| N2-HIGH-03 (zext nneg) | **Lié à A-6** — sema-side stamping | A-6 |
| N2-MED-01 (LICM %si) | Hors scope — sema-side LICM | — |
| N2-MED-02 (srem→urem range) | Hors scope — sema range prop | — |
| N2-MED-03 (icmp slt→ult) | **Lié à A-6** | A-6 |
| N2-MED-04 (lifetime.start prune) | **Couvert P4 / D-1** | D-1 |
| N2-MED-05 (bool[i] sans trunc) | Hors scope — codegen peephole | — |
| N2-MED-06 (phi compteur mort) | Hors scope — sema dead-induction | — |

L'audit pass2 est **complémentaire** : il traite des **émissions sous-optimales** tandis que ce présent document traite des **émissions manquantes**. Aucun item ici ne re-fait pass2.

### 9.1 Détails fusionnés depuis `AXLE_OPT_GAPS_INTENSIVE_PASS2.md`

> **Source bench** : `tests/debug/intensive.axle` (113 L). **Date listing** : 2026-05-09.
> Pass 1 du listing appliquée (commit `c3a06ef`). Items ci-dessous = follow-ups détectés en re-comparant l'IR `-O0`/`-O2` après pass 1.

#### N2-CRIT-03 — Cross-BB store-forwarding (mem2reg-lite) toujours absent

**Pattern récurrent** (lignes 198, 210, 224, 239, 246, 252, 258, 259, 277, 306, 313, 357, 368 du dump IR) :

```llvm
for.body47:
  %load.local.11 = load i32, ptr %sumSink, align 4   ; reload chaque iter
  %sext51 = sext i32 %loop.i.load49 to i64
  %idx52  = ...
  ...
  store i32 %add54, ptr %sumSink, align 4
  ; chemin if-then puis if.merge57 :
  br ... if.merge57
if.merge57:
  %loop.i.inc60 = add nuw nsw i32 %loop.i.load49, 1
  br label %for.header46
```

La rotation des caches sur transition de BB efface le `local_load_cache`, ce qui force un nouveau `load` à chaque entrée de `for.body47`.

**8 locals scalars** restent en alloca + reload-par-iter : `state`, `sumSink`, `h`, `pos`, `primeCount`, `primeSinkHash`, `crossSink`, `histSink`.

**Fix** : passe mem2reg-lite côté codegen ou côté sema. Côté sema c'est plus naturel car la passe a accès au CFG HIR (if/while/for) et peut décider :
- Pour chaque local scalaire `Alloca` mutated : reconstruire les writes comme un graph SSA-phi sur les BB de jointure.
- Marquer comme `SlotClass::PhiDriven` (nouvelle variante) ou remplacer par un AST de `phi` explicites au niveau HIR.
- Codegen voit ces phi-driven et émet directement un `phi` LLVM en tête de chaque BB de jointure.

**Coût d'implémentation** : élevé (≈ 500 LOC + tests + audit semantic). C'est le travail le plus lourd mais aussi le plus impactant : équivaut à `-O0 → -O1` pour les scalaires.

**Gain** : -8 reload-par-iter sur 5 boucles principales (10M iter). Élimine ≈ 80M load/store. Le coût principal restant pour fermer l'écart -O0/-O1.

#### N2-MED-01 — Reload de `%si` dans la boucle interne du sieve (LICM)

**Ligne 115 (while.body5, fill du sieve)** :
```llvm
while.body5:
  %load.local.48 = load i32, ptr %sj, align 4
  %sext9 = sext i32 %load.local.48 to i64
  %lv.idx = getelementptr inbounds [10000000 x i8], ptr %malloc.arr, i32 0, i64 %sext9
  store i8 1, ptr %lv.idx, align 1, !tbaa !3
  %load.local.310 = load i32, ptr %si, align 4   ; ← LICM : si invariant dans cette boucle
  %add = add i32 %load.local.48, %load.local.310
  store i32 %add, ptr %sj, align 4, !tbaa !0
  br label %while.header4, !llvm.loop !6
```

`%si` est le compteur de la boucle externe ; il est constant dans la boucle interne. Pourtant rechargé à chaque iter. Loop-Invariant Code Motion absent à -O0.

**Fix structurel** : sous-cas de N2-CRIT-03 (cross-BB store forwarding). Une fois mem2reg-lite en place, `%si` devient un phi/SSA disponible directement.

**Fix tactique** : si on détecte qu'un local n'est *jamais* écrit dans la boucle interne courante (signal côté HIR), faire un load unique en préheader et le réutiliser. Demande une analyse de mutation par sous-boucle.

#### N2-MED-02 — `srem i32 …, 100` quand le dividende est connu non-négatif

**Ligne 304 (boucle E, cross-correlation)** :
```llvm
%idx.load107 = load i32, ptr %idx106, align 4, !tbaa !0  ; bigArr2[i]
%srem108     = srem i32 %idx.load107, 100
```

`bigArr2` a été rempli plus haut avec `abs(state % 1000000)` : tous les éléments sont dans `[0, 1000000)`. Donc `bigArr2[i] >= 0`, et `srem ≥ 0` ; un `urem` produit le même résultat. Mais sans propagation de range entre boucles (du fill au use), codegen n'a pas l'info.

**Fix** : sema doit propager le range de la valeur stockée dans le buffer. Type-level info : `let bigArr2 : i32[N](0..1000000)` syntax-sugared, ou inférence backward depuis le pattern `abs(_ % 1000000)`. Audit MED-05 de la passe 1, toujours pertinent.

#### N2-MED-04 — Lifetime.start/end pour 10 allocas, redondant avec `alloca` à l'entrée

**Lignes 49-67 et 371-380** : 10 paires de `lifetime.start.p0` / `lifetime.end.p0` avec `i64 -1` (taille inconnue). L'IR -O2 les strippe.

À -O0 ces calls servent au stack coloring du backend. Pour des allocas en entry block dont la liveness s'étend sur toute la fonction (cas de tous les locals top-level), le bénéfice est nul : aucun overlap possible avec d'autres allocas, donc rien à colorier.

**Fix** : ne pas émettre `lifetime.{start,end}` pour les allocas de top-level locals (ceux dont la liveness est full-function). Ne les garder que pour les allocas créées dans des scopes plus étroits (ex : variables de boucle promues à scope plus petit, futures locals liées à un `if`/`match` arm).

**Gain** : -20 calls à -O0 sur `intensive`. Cosmétique, mais simplifie l'IR pour le lecteur humain.

#### N2-MED-06 — Phi de boucle de `pass of 0..5` jamais utilisé

**Lignes 189-195** :
```llvm
for.header41:
  %loop.i.load44 = phi i32 [ 0, %for.exit32 ], [ %loop.i.inc61, %for.exit48 ]
  %loop.i.cmp45  = icmp slt i32 %loop.i.load44, 5
  br i1 %loop.i.cmp45, label %for.body42, label %for.exit43

for.body42:                                       ; preds = %for.header41
  br label %for.header46
```

`pass` est l'index de la boucle externe sumSink (5 passes). Le corps *n'utilise jamais `pass`*, juste comme drapeau de répétition. LLVM unrolle complètement à -O2 (5 copies du sumSink loop). À -O0 c'est un phi inutile.

**Fix** : sema détecte les for-loops dont le compteur est **dead** dans le corps (jamais lu) et émet une boucle simplifiée : `i = 0; while (i < N) { …; i = i + 1; }` sans phi pour `i` (une simple alloca i32 que mem2reg promouvra). Ou directement un `repeat N times { … }` (unroll par sema si `N` constant petit).

**Gain** : peephole côté HIR. Sur cette boucle, sauve 1 phi + 1 incrément + 1 cmp → trivial mais nettoie le pattern.

#### N2-INFO-06 — Le pattern `if (x > C) x -= C` reste structuré comme `if-then` au lieu d'un `select`

À -O2 LLVM convertit (`%spec.select = select i1 %icmp22, i32 %sub, i32 %add21`, line 97). À -O0 axle garde la structure if-then-merge avec phis sur le merge. Convertir à `select` au niveau HIR est risqué (changement sémantique sur fonctions impures dans la branche, ce qui n'est pas le cas ici — `x -= C` est pur — mais nécessite l'analyse).

**Fix optionnel** : peephole HIR : `if (cond) { x = pure_expr; }` → `x = if cond then pure_expr else x;` quand `pure_expr` est sans effet de bord. Sema convertit en `select` côté codegen.

#### Items déjà fermés (historique)

- **N2-HIGH-03** (sext→zext sur inductions for-of `lo` ≥ 0) — **clos**. `compute_index_gep` consulte `BindingState::nonneg_locals` (peuplé par `for_of_range` quand `range.lo` est `IntLiteral(v)` avec `v >= 0`) et émet `zext` au lieu de `sext`. Cache CSE keyé sur l'opcode.
- **N2-MED-03** (icmp slt → ult quand bornes nonneg) — **clos**. `emit_range_compare` flip vers `ULT`/`ULE` quand `range.lo` ET `range.hi` sont tous deux `IntLiteral(v)` avec `v >= 0`.
- **N2-CRIT-01** (trunc erase), **N2-HIGH-01** (hashStep — multi-param déjà inliné), **N2-HIGH-02** (`x+x*c → x*(c+1)`), **N2-MED-05** (redondant CRIT-01) — traités dans le commit `1b75db39`.
- **N2-CRIT-02** (DSE intra-BB) — traité via le tracker `pending_local_stores` côté codegen.

#### Synthèse pass2

| #            | Catégorie          | Gain estimé | Coût impl |
|--------------|---------------------|-------------|-----------|
| N2-CRIT-03   | mem2reg-lite        | -80M load/store | élevé (500 LOC) |
| N2-MED-01    | LICM `%si` reload   | -1 load/iter | sous-cas N2-CRIT-03 |
| N2-MED-02    | srem → urem range   | -1 srem (cycle) | élevé |
| N2-MED-04    | lifetime.start prune| 20 calls    | bas |
| N2-MED-06    | phi sur counter mort| 1 phi+inc+cmp | bas |

**Top action différée volontairement** : N2-CRIT-03 (mem2reg-lite). C'est *la* feature qui ferme l'écart -O0/-O1 mais c'est un projet en soi (~500 LOC + audit semantic + tests). À planifier comme un « lot mem2reg » dédié.

---

## 10. Note finale sur le contrat « codegen lit, sema décide »

La règle architecturale audit-V2 phase 4 est respectée dans ce plan : **aucun module codegen proposé** n'inspecte `HirType` pour dériver une nouvelle annotation. Toutes les décisions sont stampées par sema sur les structures `HirProgram` / `HirFunction` / `HirParameter` / `HirAccess` puis lues mécaniquement par codegen.

Les rares exceptions actuelles (`nonnull_md::pointer_is_nonnull` qui re-matche `HirType::HeapOwned`/etc en codegen) sont déjà notées dans `.claude/roadmap/remaining.md §6.2` comme « leaks à corriger ». Ce plan ne les aggrave pas — il code la lecture de stamps sema et ne re-dérive jamais.

**Compteur final v2** : **107 items concrets** (88 v1 + 19 v2-new), **~60 fichiers touchés**, plan en **8 phases**, gain perf cumulé estimé **+15 à +35 %** runtime agrégé sur `-O0` → `-O3` selon le mix workload.

---

## Annexe — Nouveaux items v2 (récap)

```
A-29 (NEW)  !llvm.access.group factorized pour reduction loops
A-30 (NEW)  !mem_parallel_loop_access (legacy)
A-31 (NEW)  !type pour CFI
A-32 (NEW)  !associated pour const globals
A-33 (NEW)  !DIVariable / !DILocation (debug info)

B-15 (NEW)  optnone / optsize
B-16 (NEW)  frame-pointer / frame-pointer-omit
B-17 (NEW)  disable-tail-calls / disable-tail-merge
B-18 (NEW)  dontcall-warn / dontcall-error

C-14 (NEW)  volatile qualifier
C-15 (NEW)  atomic ordering attrs

D-17 (NEW)  @llvm.global_ctors / global_dtors  ← lié MEMORY G-10
D-18 (NEW)  @llvm.coro.* (forward async)
D-19 (NEW)  @llvm.experimental.constrained.* (strict-FP)

E-8 (NEW)   nofpu (embedded targets)

F-11 (NEW)  llvm.module.flags Branch Target Identification
F-12 (NEW)  Sanitizer plumbing module-level
F-13 (NEW)  Stack protector module attrs
F-14 (NEW)  PE/ELF GOT/PLT visibility annotations
```

**Total v2 nouveaux** : 19 items (manquants en v1).

---

## 11. Référence — Pattern `OptimizationDriver` côté codegen

> Importé depuis `AXLE_AUDIT_OPTIMISATION_COMPLET.md` §7.3. Voir aussi `sprint-01/05_ARCHITECTURE_AUDIT.md §12.4` pour la version complète.

Le `OptimizationDriver` est le pattern proposé pour **centraliser tous les attachements de metadata/attributs** côté codegen. Une instance par fonction, construite en `EmitFnCtx::new`, consultée par chaque emit-helper (mem/field, mem/index, ops/float, calls/dispatch, …).

Surface API :
- `finish_load(inst, LoadInfo)` → TBAA + range + invariant + nonnull + dereferenceable + align
- `finish_store(inst, StoreInfo)` → TBAA + nontemporal + align
- `finish_fp(inst)` → fast-math flags depuis `HirFunction.fp_mode`
- `finish_branch(inst, BranchProfile)` → !prof
- `finish_call(site, CallInfo)` → tail-call + cold attributes
- `finish_function()` → emit tous les `@llvm.lifetime.end` trackés

L'`OptimizationDriver` est paramétré par les `MetadataFlags` issus de `OptLevel.metadata_flags()` :

```rust
pub struct MetadataFlags {
    pub tbaa: bool, pub range: bool, pub invariant_load: bool,
    pub nonnull: bool, pub dereferenceable: bool, pub align: bool,
    pub branch_weights: bool, pub fast_math: bool, pub lifetime: bool,
    pub tail_call: bool, pub nontemporal: bool, pub annotation: bool,
}

impl OptLevel {
    pub fn metadata_flags(self) -> MetadataFlags {
        match self {
            Self::O0 => MetadataFlags {
                tbaa: true,             // ← activé même -O0 (informe LLVM si LTO ensuite)
                range: true, invariant_load: true, nonnull: true,
                dereferenceable: true, align: true,
                branch_weights: false,  // pas crucial -O0
                fast_math: true, lifetime: true, tail_call: true,
                nontemporal: false,     // -O2+ only
                annotation: cfg!(debug_assertions),
            },
            _ => MetadataFlags::all_on(),
        }
    }
}
```

## 12. Référence — sketch `TbaaTree<'ctx>` (TBAA hiérarchique)

```rust
// crates/axle_codegen/src/hir_codegen/optimization/tbaa/tree.rs

use axle_hir::{HirType, TypeId};
use inkwell::context::Context;
use inkwell::values::{InstructionValue, MetadataValue};
use std::collections::HashMap;

const KIND_TBAA: u32 = inkwell::module::MetadataKind::TBAA as u32;

pub(crate) struct TbaaTree<'ctx> {
    ctx: &'ctx Context,
    root: MetadataValue<'ctx>,                                  // "Axle TBAA root"
    primitive_cache: HashMap<TbaaPrimKey, MetadataValue<'ctx>>, // leaves par type primitif
    struct_cache: HashMap<u32, StructTbaa<'ctx>>,               // struct nodes par TypeId
    path_cache: HashMap<(usize, u32, usize), MetadataValue<'ctx>>, // (parent, field_offset, field_node)
}

#[derive(PartialEq, Eq, Hash)]
enum TbaaPrimKey {
    Int(u32),    // bit width
    Float(u32),
    Bool, Char,
    Pointer,     // tous pointeurs Axle (HeapOwned, Borrow, etc.) partagent ce leaf
}

pub(crate) struct StructTbaa<'ctx> {
    pub struct_node: MetadataValue<'ctx>,
    pub field_nodes: Vec<MetadataValue<'ctx>>,
}

impl<'ctx> TbaaTree<'ctx> {
    pub fn new(ctx: &'ctx Context) -> Self {
        let root_str = ctx.metadata_string("Axle TBAA root");
        let root = ctx.metadata_node(&[root_str.into()]);
        Self { ctx, root,
               primitive_cache: HashMap::new(),
               struct_cache: HashMap::new(),
               path_cache: HashMap::new() }
    }

    fn primitive_node(&mut self, key: TbaaPrimKey) -> MetadataValue<'ctx> {
        if let Some(node) = self.primitive_cache.get(&key) { return *node; }
        let name = match key {
            TbaaPrimKey::Int(w)   => format!("axle.int.{}", w),
            TbaaPrimKey::Float(w) => format!("axle.float.{}", w),
            TbaaPrimKey::Bool     => "axle.bool".to_string(),
            TbaaPrimKey::Char     => "axle.char".to_string(),
            TbaaPrimKey::Pointer  => "axle.ptr".to_string(),
        };
        let name_md = self.ctx.metadata_string(&name);
        let node = self.ctx.metadata_node(&[name_md.into(), self.root.into()]);
        self.primitive_cache.insert(key, node);
        node
    }

    pub fn register_struct(&mut self, type_id: u32, name: &str,
                           fields: &[(String, MetadataValue<'ctx>)]) {
        let name_md = self.ctx.metadata_string(name);
        let mut operands = vec![name_md.into(), self.root.into()];
        for (fname, fnode) in fields {
            operands.push(self.ctx.metadata_string(fname).into());
            operands.push((*fnode).into());
        }
        let struct_node = self.ctx.metadata_node(&operands);
        let field_nodes = fields.iter().map(|(_, n)| *n).collect();
        self.struct_cache.insert(type_id, StructTbaa { struct_node, field_nodes });
    }

    pub fn attach_load(&mut self, inst: InstructionValue<'ctx>, ty: &HirType) {
        let access_node = self.access_tag_for(ty);
        let _ = inst.set_metadata(access_node, KIND_TBAA);
    }
    pub fn attach_store(&mut self, inst: InstructionValue<'ctx>, ty: &HirType) {
        let access_node = self.access_tag_for(ty);
        let _ = inst.set_metadata(access_node, KIND_TBAA);
    }

    fn access_tag_for(&mut self, ty: &HirType) -> MetadataValue<'ctx> {
        let key = match ty {
            HirType::I8  => TbaaPrimKey::Int(8),
            HirType::I16 => TbaaPrimKey::Int(16),
            HirType::I32 => TbaaPrimKey::Int(32),
            HirType::I64 => TbaaPrimKey::Int(64),
            HirType::F32 => TbaaPrimKey::Float(32),
            HirType::F64 => TbaaPrimKey::Float(64),
            HirType::Bool => TbaaPrimKey::Bool,
            HirType::Char => TbaaPrimKey::Char,
            HirType::HeapOwned(_) | HirType::HeapShared(_) | HirType::Borrow(_)
                | HirType::ArenaRef(_, _) | HirType::Nullable(_) | HirType::String
                => TbaaPrimKey::Pointer,
            // User/Array/Tuple : utiliser struct_cache avec path-aware tag —
            // fallback sur Pointer si pas enregistré.
            _ => TbaaPrimKey::Pointer,
        };
        let leaf = self.primitive_node(key);
        // Access tag : !{ base_ty, access_ty, offset }
        let zero = self.ctx.i64_type().const_int(0, false);
        self.ctx.metadata_node(&[leaf.into(), leaf.into(), zero.into()])
    }
}
```

**Gain estimé TBAA** : 5–10% sur code array-heavy ; jusqu'à 30% sur code SIMD-able.
