# Audit Codegen Axle — `hir_codegen` (rapport complet)

> **Périmètre.** `crates/axle_codegen/src/hir_codegen/` uniquement. Les autres crates (sema, hir, runtime) sont du contexte, pas la cible.
> **Objectif.** Consolidation. Pas de nouvelle feature. Tests préservés (unit, valid `.axle`, `is_failed`).
> **Mode opératoire.** Cash, scientifique, sans tabou.

---

## 1. Synthèse exécutive — TL;DR

`hir_codegen` est solide sur le fond. La pipeline 3-pass (déclaration des types → déclaration des fonctions → émission des corps) tient la route. Les invariants sema↔codegen sont formalisés. Les caches per-block sont documentés. Les chemins d'erreur passent par des constantes centralisées.

Mais le module a grossi sans plan d'urbanisme. **Sept symptômes structurels** plombent la maintenabilité.

**1. Duplication des poseurs d'attributs LLVM.** Six (oui, six) implémentations de `add_*_enum_attribute` cohabitent. `optimization/llvm_attrs.rs` était censé centraliser — il est dormant. Conséquence : ajouter un attribut LLVM se fait par copier-coller, et le jour où inkwell change l'API, c'est six edits.

**2. Duplication `param_attrs` legacy vs nouveau.** Deux modules, deux sites d'appel, deux conventions. `param_attrs.rs` (legacy, `@noalias` annotation) et `optimization/param_attrs/` (nouveau, dérivation depuis ownership). Les deux sont câblés en parallèle dans `functions/declare.rs`. Ça marche par hasard parce que LLVM tolère la ré-application idempotente.

**3. Nommage trompeur — `stubs.rs`.** Le fichier contient `range_binary` complètement fonctionnel (lowering struct `{T,T,i1}` avec const-fold) à côté des vrais stubs `Unsupported` (`async_block`, `lambda`). Un dev qui cherche le lowering Range va lire `mod.rs` puis abandonner, parce que personne ne va chercher du code de prod dans un fichier qui s'appelle "stubs".

**4. Responsabilité éclatée.** `dispatch_expr.rs` est dispatcher + lowering des littéraux + lecture des slots. `dispatch_stmt.rs` est dispatcher + lowering de `if/switch/break/continue/var_decl`. Le single-responsibility principle prend cher.

**5. Cache explosion non encapsulée.** `EmitState` porte cinq caches per-block : `local_load_cache`, `heap_ptr_cache`, `heap_ptr_cache_fn`, `gep_cache`, `gep_value_cache`, `arith_cache`. Plus un `rotate_caches_for_current_block()` qui doit tous les flusher ensemble. L'invariant "rotation atomique" est implicite — un cache oublié à la rotation = miscompile silencieuse.

**6. Chaîne de sortie de fonction incohérente.** `lower_return` et `tail-expr` passent par `cg.emit_function_exit(ExitReason)` — chaîne canonique (cleanups + defers + arena reset + terminator). Mais `throw_stmt`, `unwind::emit_unwind_propagation`, `unwind::rethrow_exception` re-implémentent la même séquence à la main, trois fois. Un cleanup ajouté demain à la chaîne canonique n'arrivera pas dans les trois autres sites.

**7. Garde-fou runtime dupliqués.** `malloc_array::emit_array_size_guard` et `ops::emit_signed_div_guard` suivent la même structure exacte (panic_bb + ok_bb + compare + cond_branch + emit_panic_msg + position_at_end). Trois lignes près identiques, partagées par cinq garde-fous. Aucune n'est factorisée.

**Le reste va bien.** Les builders fluents (`RuntimeCall`, `HirAllocBuilder`, `HirLoopBuilder`) sont propres. Le centralisme `labels.rs` tient. La séparation Direct/Alloca via `LocalSlot`/`ParamSlot` est élégante. Le post-call exception-polling avec branch_weights cold est une bonne ingénierie.

**Verdict.** Refonte modeste, surface contenue, gros gain d'hygiène. Je détaille tout dessous.

---

## 2. Inventaire structurel — état actuel

### 2.1 Arborescence (telle quelle)

```
hir_codegen/
├── mod.rs                          ← entry points + re-exports
├── ctx/
│   ├── mod.rs
│   ├── program_codegen.rs          ← ModuleCg + ProgramCodegen + 3-pass driver
│   ├── emit_state.rs               ← EmitState per-fn + Cleanup/HeapPtrSlot/TryScope/ArithCacheKey
│   ├── emit_fn_ctx.rs              ← garde RAII reset state
│   ├── cleanup_chain.rs            ← emit_pending_cleanups, flush_pending_defers
│   ├── cache_api.rs                ← API pour les 5 caches per-block
│   ├── resolve.rs                  ← resolve_function / resolve_method
│   ├── llvm_helpers.rs             ← opaque_ptr_type, unit_placeholder, const_bool…
│   └── runtime_attrs.rs            ← shim vers optimization/runtime_attrs
│
├── dispatch_expr.rs                ← match HirExprKind + lower_int/float/string + load_local/param
├── dispatch_stmt.rs                ← match HirStmtKind + lower_if/switch/break/continue/var_decl
│
├── exit.rs                         ← ExitReason + emit_function_exit
├── functions/
│   ├── mod.rs
│   ├── declare.rs                  ← pass 1
│   ├── emit_body.rs                ← pass 2
│   ├── arena_reset.rs
│   ├── bind_params.rs
│   └── return_policy.rs
│
├── allocation.rs                   ← AllocKind + build_alloc + heap_alloc/runtime_alloc
├── alloca.rs                       ← build_entry_alloca + memset_zero + zero_of
├── args.rs                         ← lower_args + lower_args_prepended
├── array_storage.rs                ← narrow_to_hir / widen_to_storage (Bool i1↔i8)
├── calls.rs                        ← lower_call + lower_llvm_call + call_is_pure
├── casts.rs                        ← match CastKind exhaustif
├── control.rs                      ← ternary, if_expr, null_coalesce, block_expr, diamond
├── decl_types.rs                   ← phase 1 opaque + phase 2 set_body
├── free_stmt.rs                    ← runtime free()
├── inline_hint.rs                  ← alwaysinline si body trivial    ⚠ duplique add_function_enum_attribute
├── logic.rs                        ← && / || avec phi
├── match_expr.rs                   ← driver + pattern_matches exhaustif
├── numeric.rs                      ← coerce_numeric + promote_pair
├── param_attrs.rs                  ← legacy @noalias                  ⚠ duplique add_param_enum_attribute
├── refcount.rs                     ← refcount_inc / dec
├── rtti.rs                         ← x is T + collect_descendants
├── runtime_call.rs                 ← RuntimeCall builder + emit_panic_msg
├── slot.rs                         ← LocalSlot/ParamSlot + read/as_alloca
├── spill.rs                        ← as_ptr_or_spill
├── strings.rs                      ← string_concat
├── stubs.rs                        ← ⚠ range_binary REAL + async_block/lambda STUBS
├── super_call.rs                   ← super(args) dispatch
├── synchronized.rs                 ← mutex lock/unlock + Cleanup::MutexUnlock + emit_cleanup
├── termination.rs                  ← current_block_is_terminated + current_function
├── types.rs                        ← HirTypeMapper exhaustif
│
├── aggregates/
│   ├── mod.rs
│   ├── array.rs                    ← array_init + array_repeat (memset/calloc/loop fill)
│   ├── tuple.rs
│   ├── this_expr.rs
│   └── scoped_path.rs
│
├── assignment/
│   ├── mod.rs                      ← addr_of + deref
│   ├── assign.rs                   ← assign + compound + apply_arith_op + apply_bit_op
│   ├── lvalue.rs                   ← lvalue_ptr exhaustif sur HirLValue
│   └── inc_dec.rs                  ← réutilise apply_arith_op
│
├── builtins/
│   ├── mod.rs                      ← Builtin enum + classify
│   ├── print.rs                    ← axle_printf_* typés        ⚠ duplique intern_cstring
│   └── system.rs                   ← exit/sleep/now via AbiResolver
│
├── concurrency/
│   ├── mod.rs
│   ├── spawn.rs                    ← SpawnKind/SpawnArgsPlan/resolve_target/pack_args
│   ├── thunk.rs                    ← unpack_args/widen_value_to_i64/box_composite_result
│   └── await_op.rs                 ← narrow_i64_to_hir_type
│
├── exceptions/
│   ├── mod.rs                      ← static_class_id
│   ├── throw.rs                    ← throw_stmt + emit_runtime_stash + emit_runtime_throw
│   ├── try_catch.rs                ← orchestrator
│   ├── try_layout.rs               ← TryCatchLayout (allocas + BBs)
│   ├── dispatch.rs                 ← emit_try_body_with_scope/dispatch_chain/rethrow_tail/handlers
│   ├── unwind.rs                   ← emit_unwind_terminator/propagation/rethrow_exception
│   └── post_call_check.rs          ← axle_has_exception polling
│
├── loops/
│   ├── mod.rs                      ← HirLoopBuilder + LoopShape
│   ├── range.rs                    ← for_of_range + idiom recognition
│   ├── idiom.rs                    ← memset/memcpy peephole + resolve_array_buffer_ptr
│   └── metadata.rs                 ← !llvm.loop
│
├── mem/
│   ├── mod.rs
│   ├── field.rs                    ← field + safe_field
│   ├── index.rs                    ← compute_index_gep + receiver_base_ptr
│   ├── malloc_array.rs             ← malloc<T>(count) + emit_array_size_guard ⚠ dup pattern
│   └── struct_init.rs
│
├── ops/
│   ├── mod.rs                      ← arith/cmp/bit/unary + emit_signed_div_guard ⚠ dup pattern
│   └── srem_abs_peephole.rs
│
└── optimization/
    ├── mod.rs                      ← P0 scaffolding (audit AXLE_AUDIT_OPTIMISATION_COMPLET)
    ├── llvm_attrs.rs               ← ⚠ DEVAIT centraliser, DORMANT
    ├── fn_attrs.rs                 ← inlinehint   ⚠ duplique add_function_enum_attribute
    ├── runtime_attrs.rs
    ├── branch_weights.rs
    ├── align_md.rs
    ├── range_md.rs
    ├── invariant_md.rs
    ├── nonnull_md.rs
    ├── lifetime.rs
    ├── tbaa.rs
    ├── tail_call.rs
    ├── fast_math.rs
    └── param_attrs/
        ├── mod.rs
        ├── nullness.rs              ⚠ duplique add_param_enum_attr
        ├── aliasing.rs              ⚠ duplique add_param_enum_attr
        └── safety.rs                (P0 stub)
```

### 2.2 Métriques utiles

- ~50 fichiers source (tests inclus).
- 816 KiB de code dans `hir_codegen/`.
- Le plus gros : `error/msg/invariants.rs` (16 KiB, ~280 messages d'erreur — ça c'est sain).
- Helpers d'attributs LLVM dupliqués : **6 sites** (cf. §3.1).
- Sites qui re-implémentent la chaîne unwind manuellement : **3** (`throw_stmt`, `emit_unwind_propagation`, `rethrow_exception`).
- Sites qui appellent `stdlib_handle_classes.contains(...)` : **4** (types.rs, allocation.rs, spawn.rs ×2).
- Pattern `panic_bb + ok_bb + compare + cond_branch + emit_panic_msg + position_at_end` : **2 occurrences ouvertes** (sdiv guard, array size guard) qui méritent la même factorisation.

---

## 3. Problèmes structurels — par catégorie

### 3.1 ★ Duplication massive — poseurs d'attributs LLVM

**Le diagnostic.** Six implémentations quasi-identiques de la même fonction. Chacune fait :
1. `Attribute::get_named_enum_kind_id(name)` — résoudre le kind id.
2. Si `kind == 0` → retour silencieux (no-op).
3. Sinon `context.create_enum_attribute(kind, 0)` puis `add_attribute(loc, attr)`.

**Les six sites :**

| Fichier | Symbole | Loc cible |
|---|---|---|
| `inline_hint.rs::add_function_enum_attribute` | `Function` | `alwaysinline` |
| `param_attrs.rs::add_param_enum_attribute` (legacy) | `Param(i)` | `noalias` |
| `optimization/llvm_attrs.rs::add_enum_fn_attr` ⭐ centralisateur dormant | `Function` | générique |
| `optimization/fn_attrs.rs::add_function_enum_attribute` | `Function` | `inlinehint` |
| `optimization/param_attrs/aliasing.rs::add_param_enum_attr` | `Param(i)` | `noalias` (own<T>) |
| `optimization/param_attrs/nullness.rs::add_param_enum_attr` | `Param(i)` | `nonnull` + `noundef` |

**Et un septième** : `functions/declare.rs::apply_nounwind_if_pure` re-fait *encore* le pattern à la main, sans même nommer un helper, parce que le module n'a pas de centralisateur visible.

**Pourquoi c'est grave.** Le commentaire de tête de `optimization/llvm_attrs.rs` admet : *"Today the codegen has at least three distinct ways to add an attribute to a function — this module will collapse them into a single API in P5.5."* Sauf que le centralisateur ship `#![allow(dead_code)]`. Le code centralisé existe, marqué dead. Les six duplicats vivent autour. C'est un bug de coordination, pas un bug de design.

**Conséquence.** Quand inkwell 0.7 changera la signature de `Attribute::get_named_enum_kind_id` (déjà arrivé une fois), il faudra patcher six fichiers. Et il y aura toujours un site oublié — c'est la loi.

### 3.2 ★ Duplication `param_attrs` — legacy vs nouveau

`param_attrs.rs` (top-level, ~70 lignes) fait UN seul truc : poser `noalias` quand la HIR carry `p.noalias == true` (annotation `@noalias`).

`optimization/param_attrs/{aliasing,nullness}.rs` fait deux trucs : poser `noalias` sur les `own<T>` (extension de la règle), et `nonnull`/`noundef` sur les pointeurs non-nullable.

Les deux sont câblés *en parallèle* dans `functions/declare.rs::declare` :

```rust
param_attrs::apply(...);                 // legacy
nullness::apply(...);                     // P1.1
aliasing::apply(...);                     // P1.2
```

LLVM tolère la double application de `noalias` parce que c'est idempotent au niveau attribut. **Mais c'est par hasard.** Le jour où on ajoute un attribut nouveau sur les deux chemins (genre `dereferenceable(N)`), il faudra penser à le mettre dans le bon — et la documentation indique nulle part lequel "gagne".

Le commentaire dans `optimization/param_attrs/mod.rs` dit littéralement *"Until P1 lands, the existing `hir_codegen::param_attrs::apply` (the legacy `@noalias`-only path) keeps wiring parameters; the sub-modules here are dormant scaffolding."* — sauf que P1 a partiellement landé (nullness + aliasing), et la transition n'est pas finie.

### 3.3 ★ Nommage trompeur — `stubs.rs`

Le fichier fait 140 lignes. **88 lignes sont du code de production** (`range_binary` complet : lowering du struct `{ T, T, i1 }`, const-fold via `try_const_range`, fallback alloca/store/load). Les vrais stubs (`async_block`, `lambda`) font 7 lignes chacun.

Un dev qui cherche le lowering de `Range<T>` va se taper :
1. `dispatch_expr.rs` → trouve `super::stubs::range_binary` → "wat ? range_binary est un stub ?"
2. Ouvre `stubs.rs` → dépasse les 88 lignes → "ah, en fait c'est implémenté".

C'est un pur problème de nom de fichier. Le code est bien — il ne devrait juste pas s'appeler "stubs".

### 3.4 ★ Responsabilité éclatée — dispatchers + leaves

`dispatch_expr.rs` (240 lignes) fait trois jobs différents :

1. **Le dispatcher** (lignes 17–130) — la grosse `match HirExprKind` qui route chaque variant vers son module. Single responsibility, propre.
2. **Le lowering inline des littéraux** (lignes 132–158) — `lower_int_literal` et `lower_float_literal`. Pas de raison qu'ils vivent ici.
3. **Le lowering de StringLiteral avec dedup cstring_cache** (lignes 160–193).
4. **Le slot-aware load** (lignes 195–239) — `load_local` (avec inspection du `LocalSlot::{Direct, Alloca}` + cache lookup) et `load_param`.

Le 4 est le plus problématique : `load_local` connaît :
- la structure de `state.locals: HashMap<u32, LocalSlot>`,
- la sémantique de `LocalSlot::Direct` vs `Alloca`,
- la per-block load cache via `cached_local_load` / `record_local_load`.

C'est du métier de `slot.rs` (qui définit `LocalSlot::read`, méthode prévue exactement pour ça mais marquée `#[allow(dead_code)]` parce que personne ne l'utilise). Le dispatcher devrait juste appeler `slot.read(...)`.

`dispatch_stmt.rs` a le même problème : c'est le dispatcher *plus* `lower_if`, `lower_switch`, `lower_break`, `lower_continue`, `lower_variable_decl`. Chacun mérite son fichier.

### 3.5 ★ Cache explosion non encapsulée

`EmitState` porte **cinq** caches per-block + une fonction-niveau :

```rust
local_load_cache  : HashMap<u32, BasicValueEnum>          // load forwarding
heap_ptr_cache    : HashMap<HeapPtrSlot, PointerValue>    // payload pointers
heap_ptr_cache_fn : HashMap<HeapPtrSlot, PointerValue>    // dominator-stable variant
gep_cache         : HashMap<GepCacheKey, PointerValue>    // GEP CSE
gep_value_cache   : HashMap<GepCacheKey, BasicValueEnum>  // store forwarding
arith_cache       : HashMap<ArithCacheKey, BasicValueEnum> // arith CSE
```

L'API d'accès est dans `cache_api.rs` (16 méthodes, propres). Le central c'est `rotate_caches_for_current_block()` — appelé à chaque transition de bloc — qui doit flusher *tous* sauf `heap_ptr_cache_fn`.

**Le risque.** L'invariant "rotation atomique" est implicite. Si on ajoute un septième cache demain et qu'on oublie de l'inclure dans la rotation, c'est une miscompile silencieuse en présence de branches : un load forwardé d'un bloc dans un autre, qui n'a aucune garantie de domination.

Ce n'est pas un bug à la date du rapport, c'est une mine. La structure crie pour un type `BlockCacheRegistry` qui possède les caches et expose `rotate()` comme une seule opération.

### 3.6 ★ Chaîne de sortie de fonction incohérente

La séquence canonique pour quitter une fonction est :

```
emit_pending_cleanups()    → fait sauter les MutexUnlock empilés
flush_pending_defers()     → fait sauter les `defer free(p);` du frame courant
emit_arena_reset_if_used() → reset l'arena si `function_uses_arena`
emit_terminator()          → ret / br / unreachable
```

`exit.rs::emit_function_exit(ExitReason)` est l'implémentation canonique. Appelée par :
- `lower_return` (Return path)
- `lower_body` final fallback (TailExpr path)

**Mais trois autres sites font la même séquence à la main :**

1. `throw_stmt` (ligne 57–60 de `throw.rs`) :
   ```rust
   cg.emit_pending_cleanups()?;
   cg.flush_pending_defers()?;
   super::super::functions::emit_arena_reset_if_used(cg)?;
   emit_runtime_throw(cg, ptr, class_id)
   ```
2. `unwind::emit_unwind_propagation` :
   ```rust
   cg.emit_pending_cleanups()?;
   cg.flush_pending_defers()?;
   super::super::functions::emit_arena_reset_if_used(cg)?;
   emit_unwind_terminator(cg)
   ```
3. `unwind::rethrow_exception` (le chemin "no outer try") :
   ```rust
   cg.emit_pending_cleanups()?;
   cg.flush_pending_defers()?;
   super::super::functions::emit_arena_reset_if_used(cg)?;
   // puis __axle_throw + emit_unwind_terminator
   ```

**Le problème.** Demain on ajoute une étape à la chaîne (genre "release tous les arena_ref locaux", parce que la doc 09-MEMORY parle de plusieurs tiers d'arena à venir). Cette étape ira dans `emit_function_exit`. Les trois sites unwind seront silencieusement non-conformes. Et un *autre* dev viendra dans 6 mois, fera l'analogie, copiera-collera la quatrième fois.

C'est exactement le genre de drift qui transforme un compilateur propre en compilateur fragile.

### 3.7 ★ Pattern garde-fou runtime dupliqué

Le pattern :

```text
1. function = current_function()
2. panic_bb = append_basic_block(function, label_panic)
3. ok_bb    = append_basic_block(function, label_ok)
4. compare condition between operands
5. build_conditional_branch(cond, panic_bb, ok_bb)
6. position_at_end(panic_bb); emit_panic_msg(message, label_abort)
7. position_at_end(ok_bb)
```

Ce pattern apparaît à l'identique dans :
- `mem/malloc_array.rs::emit_array_size_guard` — `count > 0`
- `ops/mod.rs::emit_signed_div_guard` — `r != 0 && !(l == INT_MIN && r == -1)`

Les deux gardes ont :
- Étape 6 : message diagnostique différent.
- Étape 4 : la condition diffère.

Le reste est rigoureusement identique — étapes 1, 2, 3, 5, 7 sont copiées à la lettre. Une fonction `emit_runtime_guard(condition_builder, panic_message, label_prefix)` couvrirait les deux et tout futur garde-fou (overflow check, null deref check, bounds check… qui vont arriver quand le checker dynamique remontera).

### 3.8 Résolveur de buffer dupliqué

`mem/index.rs::receiver_base_ptr` et `loops/idiom.rs::resolve_array_buffer_ptr` font le même boulot : prendre un `HirExpr` qui réfère un buffer, le lower, retourner le `PointerValue` après déréférencement éventuel via le cache heap-ptr. Le second est un thin wrapper sur `lower_expr` plus la vérif "c'est bien un pointeur"; le premier est la version avec le cache.

Idéalement : une seule méthode sur `ProgramCodegen` (`fn array_receiver_ptr(&mut self, expr: &HirExpr) -> Result<PointerValue>`).

### 3.9 Check "stdlib handle class" éparpillé

`hir.stdlib_handle_classes.contains(&id)` apparaît dans :
- `types.rs` (mapping HirType::User → i32)
- `allocation.rs` (court-circuit vers `stdlib_handle_new`)
- `spawn.rs` ×2 (refus de spawn sur méthode + ctor de handle class)

C'est une question métier : "ce TypeId est-il une stdlib handle class ?". Mérite une méthode `is_stdlib_handle(class_id)` sur `HirProgram` (ou sur `TypeIndices` côté codegen).

### 3.10 Intern cstring dupliqué

`builtins/print.rs::intern_cstring` fait exactement la même chose que la branche `cstring_cache` de `dispatch_expr.rs::lower_string_literal` — `cstring_cache.get(text)` → si miss, `build_global_string_ptr` + insert. Mais c'est deux implémentations indépendantes.

Mérite une méthode `cg.intern_cstring(&str) -> PointerValue` sur `ProgramCodegen`.

### 3.11 ArithOp tag enfoui dans ops/

`arith_op_tag(op: ArithOp) -> u8` dans `ops/mod.rs` produit la clé pour `arith_cache`. Mais la définition de `ArithCacheKey` est dans `ctx/emit_state.rs`. La fonction qui crée les clés vit ailleurs que la définition de la clé. Constructeur `ArithCacheKey::for_op(op, lhs, rhs)` collerait mieux.

### 3.12 Prédicat `is_array_element_target` isolé

Dans `assignment/assign.rs`, une fonction privée `is_array_element_target(lv: &HirLValue) -> bool` qui retourne `matches!(lv, HirLValue::Index { .. })`. Utilisée pour décider si on widen la valeur avant le store (Bool i1→i8). Ça appartient à `array_storage.rs` ou directement à `HirLValue` comme méthode (dans le crate axle_hir).

### 3.13 `emit_cleanup` mal localisé

`Cleanup` enum est dans `ctx/emit_state.rs`. Mais `emit_cleanup(cg, cleanup)` — qui dispatche le `Cleanup` enum vers son émission LLVM — est dans `synchronized.rs`. C'est vrai qu'aujourd'hui il n'y a qu'une variante (`MutexUnlock`), mais quand la deuxième arrivera (`DeferredFree`, `ArenaUnpin`, …), le dispatcher n'aura plus rien à faire dans `synchronized.rs` — qui est censé parler de mutex, pas de chaîne de cleanup générique.

Mérite un module `cleanup/` (ou `cleanup_chain.rs` étendu) qui détient à la fois l'enum, la stack, les méthodes `push/pop`, et le dispatcher `emit_cleanup`.

### 3.14 Polices d'attributs sans diagnostic

Tous les helpers `add_*_enum_attribute` font un `if kind == 0 { return; }` silencieux. Si LLVM ne reconnaît pas l'attribut (build mismatch, version trop vieille), aucune trace. Pour de la prod, c'est dangereux : on peut arriver à un binaire sans `nounwind`, sans `noalias`, sans `inlinehint`, et personne ne le sait jamais.

**Recommandation.** Au moins un `debug_assert!(kind != 0, "unknown LLVM attribute: {name}")` en mode debug, pour que les tests CI aient une chance de capter la régression.

### 3.15 Post-call check répété sur deux sites

`emit_post_call_unwind_check` est appelé depuis :
- `calls.rs::lower_llvm_call` (gated sur may_throw du callee)
- `allocation.rs::invoke_ctor` (gated sur may_throw du ctor)

Les deux sites ré-implémentent le check `cg.hir.may_throw_for(fid)`. Méthode `cg.callee_may_throw(fid)` éviterait la duplication — et le jour où la heuristique change (ajout d'un set des "callees système qui throw même si may_throw_for dit non"), un seul edit.

---

## 4. Problèmes algorithmiques

### 4.1 `match_expr` non-exhaustif → unreachable silent

`match_expr.rs` ligne 106 fait `cg.mcg.builder.build_unreachable()?;` si aucune arm ne matche. La doc dit *"sema check is queued"*. Conséquence : aujourd'hui un programme `match x { 1 => "a" }` sur `x = 2` produit un binaire qui :
- au -O0 : `ud2` qui trap.
- au -O1+ : `undef` value, comportement non-spécifié.

C'est une bombe à retardement. La sema doit gérer l'exhaustivité, mais entre-temps codegen pourrait au moins :
- émettre un `axle_panic_msg("non-exhaustive match")` au lieu de `unreachable`,
- ou refuser le match non-exhaustif si une heuristique simple le détecte (genre "pas de Wildcard ni de Binding final").

### 4.2 `widen_value_to_i64` (thunk) — fallback opaque

`concurrency/thunk.rs::widen_value_to_i64` finit par :
```rust
_ => Err(unsupported(msg::spawn_return_type_unsupported(fut_ty))),
```
Mais le match en amont est complexe. Un type qui slip à travers (genre un nouveau `HirType::SimdVec(N, T)` un jour) tombera ici sans avertissement compile-time. Énumération exhaustive du `HirType` côté `widen_value_to_i64` éliminerait le risque.

### 4.3 `cmp_pointers` route les ordres vers EQ

Dans `ops/mod.rs::cmp_pointers` :
```rust
let pred = match op {
    CmpOp::Eq => IntPredicate::EQ,
    CmpOp::NotEq => IntPredicate::NE,
    _ => IntPredicate::EQ,  // ← unreachable selon sema, mais...
};
```
Le commentaire dit *"sema's `is_ordered` only accepts numeric / char / unit, so a `<` between pointers can't reach this site"*. Mais en cas de bug sema, ça produit un comportement *muet* — un `<` sur pointeurs devient `==`. Mieux : `_ => return Err(internal_err(...))` pour fail loud.

### 4.4 `EmitFnCtx` Drop n'asserte pas

`ctx/emit_fn_ctx.rs` a une garde RAII qui reset l'état à la construction ET à la destruction. Mais l'assert "stack vide" ne tourne que dans `new()` (c'est sain — un assert dans Drop pendant un panic = double-panic = abort). Conséquence : un chemin d'erreur qui leak un cleanup ne se voit qu'au prochain `emit_body`, déguisé en "this fn doesn't start clean".

C'est documenté comme trade-off acceptable, mais mérite au moins un log debug en mode test.

### 4.5 Builder placement non-vérifié dans `emit_body`

`functions/emit_body.rs::lower_body` repose sur le fait que le builder est positionné à `entry_bb` au début. Si le caller (qui n'existe qu'à un seul site, OK) oublie ce setup, on émet dans le bloc précédent. Pas de garde.

### 4.6 Spawn args layout dupliqué

`spawn.rs::pack_args` construit `cg.context.struct_type(arg_llvm_tys, false)` au moment du spawn. `thunk.rs::unpack_args` reconstruit *exactement la même chose* au moment de l'émission du thunk. Les deux *doivent* produire la même struct sinon l'ABI casse. Aujourd'hui c'est garanti par "même argument `arg_llvm_tys`", mais c'est un couplage caché.

Un type `SpawnArgsLayout { struct_ty: StructType<'ctx>, field_tys: Vec<...> }` partagé entre les deux modules cristalliserait l'invariant.

### 4.7 Loop induction sur `for-of` — invariant fragile

`loops/range.rs::for_of_range` fait `body_contains_outer_continue` avant de décider du shape (update bloc séparé vs increment-in-tail). Le check parcourt l'AST. Si demain la HIR ajoute un `HirStmtKind::ContinueLabeled(label)`, le check rate la détection silencieusement → induction shape choisie au pif.

Il faut soit énumérer exhaustivement, soit prendre la voie défensive (toujours update_bb séparé).

### 4.8 `try_const_range` accepte des floats — sema couvre ?

`stubs.rs::try_const_range` accepte `BasicValueEnum::FloatValue` constants. Mais `Range<T>` côté sema autorise-t-il des floats ? Le code accepte aujourd'hui en silence — si sema rejette, c'est dead code (OK), si sema accepte, c'est `f32 .. f64` const-folded, ce qui a un comportement bizarre côté ABI (le struct `{F32, F32, i1}` n'est pas le même que `{F64, F64, i1}`).

À vérifier côté sema. Si sema rejette : ajouter un `debug_assert!` ici.

---

## 5. Bugs latents anticipés

Les bugs déjà *capturés* explicitement par le codegen (HIR_ERROR_REACHED_CODEGEN, HIR_STMT_ERROR_REACHED_CODEGEN, HIR_TYPE_ERROR_REACHED_CODEGEN, HIR_LVALUE_ERROR_REACHED_CODEGEN, callee_void_but_non_unit) sont *bien* gérés — fail loud avec un message qui pointe sema. Ce paragraphe liste les bugs *potentiels* à anticiper.

### 5.1 Sema laisse passer une valeur de mauvais shape dans un slot Direct

Aujourd'hui `LocalSlot::Direct(BasicValueEnum)` accepte n'importe quelle SSA value. Si sema fait une erreur de typage (genre sème un Direct slot d'un i32 et on lit en i64), le mismatch sort comme un crash inkwell deep.

**Mitigation.** `LocalSlot::Direct` pourrait carry son `BasicTypeEnum` attendu et un `debug_assert_eq!` au read. Pas en prod (overhead), mais en cfg(debug).

### 5.2 Caches non flushés à un append_basic_block

`rotate_caches_for_current_block()` flushe quand on *passe* à un nouveau bloc. Mais si un site `append_basic_block` + `position_at_end` sans appeler la rotation (oubli humain), les caches du bloc précédent persistent.

**Mitigation.** Un wrapper `cg.position_at_new_bb(name)` qui combine append + position + rotate. Tous les sites manuels doivent migrer dessus. Plus jamais de `position_at_end` brut sur un bloc fraîchement créé.

### 5.3 `try_catch` imbriqué — fuite de cleanup_depth

`emit_try_body_with_scope` snapshot `cleanup_depth` au push. Si la sema produit deux try imbriqués où le premier termine avec un catch qui re-throw vers le second, et qu'un Cleanup est ajouté entre les deux, la profondeur racontée par le scope inner risque de sous-estimer.

Le code actuel gère bien (cf. la doc dans `throw.rs`), mais c'est un point de fragilité à tester avec un sample dédié — si pas déjà couvert.

### 5.4 `arena_reset` pas appelé sur tous les chemins de sortie

`emit_arena_reset_if_used` est dans la chaîne unwind (manuelle ou canonique). Mais le programmeur peut écrire un `throw` *avant* qu'aucune allocation arena n'ait eu lieu — `function_uses_arena` est un flag set à `true` dès la première alloc. Si le `throw` fire avant la première alloc, `arena_reset_if_used` skip — OK c'est attendu — mais le flag étant set après le throw, c'est implicite.

Un test serait sain : "throw avant toute arena-alloc → pas d'arena_reset émis".

### 5.5 `widen_to_storage` Bool peephole — invariant fragile

`array_storage.rs::widen_to_storage` détecte `trunc i8 → i1` et court-circuite le `zext i1 → i8`. L'invariant : la `trunc` est *en place* (pas optimisée away par un pass précédent côté inkwell). Si demain inkwell ajoute un passage de DCE pré-build, le short-circuit peut louper. Pas un bug aujourd'hui mais à surveiller.

### 5.6 `match_or` empty branches

`match_or` retourne `cg.const_bool(false)` sur branches vides. Le commentaire dit "sema bug"; en effet ça compile à un match qui ne matche jamais. Un `internal_err` serait plus louder.

### 5.7 `RefcountInc` sur valeur non-shared

`refcount.rs::refcount_inc` fait `val.into_pointer_value()`. Si sema émet un `RefcountInc(IntLiteral(0))` (typo, shape error), ça panique inkwell-side. Devrait fail loud avec `internal_err`.

### 5.8 `string_id_out_of_range` mais pas pour StringConcat

`dispatch_expr.rs::lower_string_literal` valide que `id` est dans la table de strings. Mais `strings.rs::string_concat` lower les parties via `cg.lower_expr(part)` — si une partie est elle-même un `StringLiteral(bad_id)`, elle est validée par `lower_string_literal`. OK donc.

Mais `static_class_id` (dans exceptions/mod.rs) ne valide pas que l'ID retourné existe dans `hir.types`. Si HIR produit un `User(TypeId(99))` mais que `hir.types` a 5 entrées, le throw ira avec class_id=99 → la dispatch chain ne matchera jamais → unwind propagé. Comportement: un `throw` avec un type bidon devient un "uncaught throw". Sub-optimal.

---

## 6. Architecture cible — refonte proposée

### 6.1 Vue d'ensemble — flux de données global

```
                         ┌─────────────────────────────────────────────┐
                         │  HirProgram (input)                          │
                         │  • types[]                                    │
                         │  • functions[]                                │
                         │  • strings[]                                  │
                         │  • stdlib_metadata + stdlib_handle_classes    │
                         │  • may_throw, throw_class_ids                 │
                         └────────────────────────┬─────────────────────┘
                                                  │
                                                  ▼
                ┌──────────────────────────────────────────────────────┐
                │  ProgramCodegen<'ctx, 'hir>                           │
                │  ─────────────────────────                            │
                │  • context: &'ctx Context                             │
                │  • mcg: ModuleCg<'ctx>                                │
                │  • hir: &'hir HirProgram                              │
                │  • indices: TypeIndices  ◄── class_bases, ctors       │
                │  • stdlib_meta: &'hir StdlibMetadata                  │
                │  • state: EmitState<'ctx>  ◄── per-fn working state   │
                └────────────────────────┬─────────────────────────────┘
                                         │
                                         ▼
                          ╔════════════════════════════╗
                          ║   3-PASS PIPELINE          ║
                          ╠════════════════════════════╣
                          ║                             ║
                          ║   Pass 1: decl_types        ║
                          ║   ┌──────────────────────┐ ║
                          ║   │ phase A: opaque      │ ║
                          ║   │ phase B: set_body    │ ║
                          ║   └──────────────────────┘ ║
                          ║              │              ║
                          ║              ▼              ║
                          ║   Pass 2: declare_fns       ║
                          ║   ┌──────────────────────┐ ║
                          ║   │ signatures only      │ ║
                          ║   │ + attributs LLVM     │ ║
                          ║   └──────────────────────┘ ║
                          ║              │              ║
                          ║              ▼              ║
                          ║   Pass 3: emit_bodies       ║
                          ║   ┌──────────────────────┐ ║
                          ║   │ for each fn:         │ ║
                          ║   │   EmitFnCtx::new()   │ ║
                          ║   │   bind_params        │ ║
                          ║   │   lower_body         │ ║
                          ║   │   emit_function_exit │ ║
                          ║   │   drop(EmitFnCtx)    │ ║
                          ║   └──────────────────────┘ ║
                          ╚═══════════╤════════════════╝
                                      │
                                      ▼
                       ┌──────────────────────────────┐
                       │  inkwell::module::Module      │
                       │  (LLVM IR sortie)             │
                       └──────────────────────────────┘
```

### 6.2 Arborescence cible

Le but : **factoriser la duplication, clarifier la responsabilité, garder la pipeline 3-pass intacte.** Aucune nouvelle feature. Renames + extractions.

```
hir_codegen/
├── mod.rs                          (entry points, inchangé)
│
├── ctx/                            (état + helpers transversaux)
│   ├── mod.rs
│   ├── program_codegen.rs          (ModuleCg + ProgramCodegen + 3-pass)
│   ├── emit_state.rs               (EmitState + clés caches)
│   ├── emit_fn_ctx.rs              (RAII, inchangé)
│   ├── block_caches.rs             ★ NEW — encapsule les 5 caches
│   │                                  + rotate_for_new_block atomique
│   │                                  + invariant testé
│   ├── cleanup/                    ★ NEW — sépare la chaîne unwind
│   │   ├── mod.rs
│   │   ├── kinds.rs                (Cleanup enum + variantes)
│   │   ├── stack.rs                (cleanup_stack push/pop/depth)
│   │   ├── chain.rs                (emit_pending_cleanups, flush_pending_defers,
│   │   │                            emit_cleanups_above_depth)
│   │   └── unwind_chain.rs         ★ NEW — chaîne canonique unwind
│   │                                  (unwind_cleanup_chain helper que
│   │                                   throw + propagation + rethrow utilisent)
│   ├── llvm_helpers.rs             (inchangé)
│   ├── resolve.rs                  (inchangé)
│   └── attr/                       ★ NEW — TOUS les poseurs d'attrs
│       ├── mod.rs                  (re-exports)
│       └── api.rs                  (add_fn_enum, add_fn_string,
│                                    add_param_enum, add_param_string,
│                                    add_param_dereferenceable,
│                                    avec debug_assert sur kind == 0)
│
├── dispatcher/                     ★ NEW — dispatchers slim
│   ├── mod.rs
│   ├── expr.rs                     (juste le match HirExprKind)
│   └── stmt.rs                     (juste le match HirStmtKind)
│
├── leaves/                         ★ NEW — lowerings élémentaires
│   ├── mod.rs
│   ├── literals.rs                 (lower_int_literal, lower_float_literal,
│   │                                lower_bool_literal, lower_char_literal,
│   │                                lower_null_literal)
│   ├── string_literal.rs           (lower_string_literal + intern_cstring centralisé)
│   └── locals.rs                   (load_local, load_param via slot.read())
│
├── stmt/                           ★ NEW — split de dispatch_stmt
│   ├── mod.rs
│   ├── if_stmt.rs                  (lower_if + else_if chain)
│   ├── switch_stmt.rs
│   ├── return_stmt.rs              (delegate à exit::emit_function_exit)
│   ├── var_decl.rs                 (slot_class dispatch Direct/Alloca)
│   ├── break_continue.rs
│   └── block.rs                    (lower_block + srem_abs_peephole hook)
│
├── exit.rs                         (ExitReason + emit_function_exit
│                                    UTILISÉ AUSSI par throw/unwind/rethrow)
│
├── functions/                      (inchangé sauf sites internes)
├── allocation.rs                   (heap_alloc utilise ★ stdlib_handle_check
│                                    factorisé, ★ runtime_guard factorisé)
├── alloca.rs
├── args.rs
├── array_storage.rs                (déplacer is_array_element_target ici)
├── calls.rs                        (utilise ★ cg.callee_may_throw helper)
├── casts.rs
├── control.rs
├── decl_types.rs
├── free_stmt.rs
├── inline_hint.rs                  (utilise ★ ctx::attr::add_fn_enum)
├── logic.rs
├── match_expr.rs                   (★ remplacer unreachable par panic_msg
│                                    sur non-exhaustive + log)
├── numeric.rs
├── refcount.rs
├── rtti.rs
├── runtime_call.rs                 (★ ajouter helper emit_runtime_guard)
├── slot.rs                         (LocalSlot.read() utilisé partout)
├── spill.rs
├── strings.rs
├── range_value.rs                  ★ RENAME de stubs.rs (range_binary réel)
├── stubs.rs                        ★ RÉDUIT à async_block + lambda
├── super_call.rs
├── synchronized.rs                 (★ emit_cleanup déplacé vers cleanup/)
├── termination.rs
├── types.rs                        (utilise ★ cg.is_stdlib_handle helper)
│
├── aggregates/                     (inchangé)
├── assignment/                     (inchangé sauf is_array_element_target déplacé)
├── builtins/
│   ├── mod.rs
│   ├── print.rs                    (★ utilise leaves::string_literal::intern_cstring)
│   └── system.rs
├── concurrency/
│   ├── mod.rs
│   ├── spawn_args_layout.rs        ★ NEW — type partagé spawn↔thunk
│   ├── spawn.rs                    (utilise SpawnArgsLayout)
│   ├── thunk.rs                    (utilise SpawnArgsLayout)
│   └── await_op.rs
├── exceptions/                     (★ throw/unwind/rethrow appellent
│                                    ctx::cleanup::unwind_chain au lieu
│                                    de répéter la séquence)
├── loops/                          (★ resolve_array_buffer_ptr utilise
│                                    cg.array_receiver_ptr factorisé)
├── mem/                            (★ malloc_array utilise emit_runtime_guard)
├── ops/                            (★ signed_div_guard utilise emit_runtime_guard)
└── optimization/                   (★ nettoyer — supprimer duplicats helpers
                                     d'attribut, tout passer par ctx::attr)
```

### 6.3 Schéma — chaîne de sortie unifiée (cible)

Avant (état actuel) — quatre chemins dispersés :

```
                          emit_function_exit (canonique)
                                  ▲
                                  │
                                  └─── lower_return ─── (Return)
                                  └─── lower_body  ─── (TailExpr)

  throw_stmt        ─┐
  unwind_propagation ├──── chacun ré-implémente
  rethrow_exception  ┘     emit_pending_cleanups
                            + flush_pending_defers
                            + emit_arena_reset_if_used
                            + son terminator spécifique
```

Après (cible) — une seule chaîne :

```
                          ┌──────────────────────────┐
                          │ ctx::cleanup::unwind_chain │
                          │  • emit_pending_cleanups   │
                          │  • flush_pending_defers    │
                          │  • emit_arena_reset_if_used│
                          └──────────┬─────────────────┘
                                     │
              ┌──────────────────────┼─────────────────┐
              ▼                      ▼                 ▼
  exit::emit_function_exit   throw_stmt     unwind::propagation
       (Return + TailExpr)   (after stash)        (after poll)
              │                      │                 │
              ▼                      ▼                 ▼
         build_return        emit_unwind_terminator   …
```

Demain on ajoute une étape (genre "release arena_refs locaux") → on l'ajoute dans `unwind_chain` et c'est diffusé partout.

### 6.4 Schéma — encapsulation des caches per-block (cible)

Avant :

```
EmitState {
    local_load_cache:  HashMap<u32, BasicValueEnum>,
    heap_ptr_cache:    HashMap<HeapPtrSlot, PointerValue>,
    heap_ptr_cache_fn: HashMap<HeapPtrSlot, PointerValue>,  ← life: function-wide
    gep_cache:         HashMap<GepCacheKey, PointerValue>,
    gep_value_cache:   HashMap<GepCacheKey, BasicValueEnum>,
    arith_cache:       HashMap<ArithCacheKey, BasicValueEnum>,
    ...
}

cg.rotate_caches_for_current_block();
// ↑ doit flusher 5 sur 6 — invariant implicite
```

Après :

```
struct BlockCacheRegistry<'ctx> {
    per_block: PerBlockCaches<'ctx>,   ← se flushe sur rotate
    function:  FunctionCaches<'ctx>,   ← persiste sur tout le frame
}

struct PerBlockCaches<'ctx> {
    local_load:    HashMap<u32, BasicValueEnum>,
    heap_ptr:      HashMap<HeapPtrSlot, PointerValue>,
    gep:           HashMap<GepCacheKey, PointerValue>,
    gep_value:     HashMap<GepCacheKey, BasicValueEnum>,
    arith:         HashMap<ArithCacheKey, BasicValueEnum>,
}

impl BlockCacheRegistry {
    fn rotate(&mut self) {
        self.per_block.local_load.clear();
        self.per_block.heap_ptr.clear();
        // ... un seul site, exhaustif structurellement
    }
}
```

Avantage : ajouter un cache demain = ajouter un champ à `PerBlockCaches`. La rotation suit *par construction*. Plus jamais d'oubli.

### 6.5 Schéma — poseurs d'attributs LLVM (cible)

```
                        ctx::attr::api
                            ▲
                            │
        ┌───────────┬───────┼───────┬─────────────┐
        │           │       │       │             │
inline_hint  fn_attrs  param_attrs  param_attrs/  declare.rs
                       (legacy →    (nullness,    (apply_nounwind)
                        absorbé)    aliasing,
                                    safety)

                Toutes ces sites passent par
                un helper unique :

                  attr::add_fn_enum(cg, llvm_fn, "nounwind")
                  attr::add_fn_string(cg, llvm_fn, "key", "val")
                  attr::add_param_enum(cg, llvm_fn, idx, "noalias")

                Le helper a UN debug_assert!(kind != 0)
                → CI capture les régressions LLVM-version.
```

Le `param_attrs.rs` legacy peut soit être absorbé dans `optimization/param_attrs/aliasing.rs` (qui devient le seul site qui pose `noalias`), soit garder son fichier mais utiliser le helper centralisé.

---

## 7. Arbre d'appel algorithmique — exhaustif

> Lecture : indentation = appel imbriqué. **Gras** = entrée publique du module. `★` = nœud à factoriser dans la refonte.

### 7.1 Pipeline globale

```
compile_hir_to_module(hir, ctx, name)                                    [mod.rs]
  └── compile_hir_to_module_with_meta(hir, &empty_meta, ctx, name)
       └── ProgramCodegen::new(...)
       │      ├── HirTypeMapper::new(ctx)
       │      ├── type_mapper.set_stdlib_handle_classes(...)
       │      ├── ModuleCg { module, builder, type_mapper, functions: [],
       │      │              string_globals, thunk_counter, cstring_cache,
       │      │              functions_frozen: false }
       │      └── EmitState { default values }
       │
       └── ProgramCodegen::compile()
              │
              ├── Pass 1 — decl_types::declare_all(cg, hir)               [decl_types.rs]
              │     ├── PHASE A : pour chaque (id, def) dans hir.types
              │     │     └── context.opaque_struct_type("T.{name}")
              │     │            → type_mapper.register_user_type
              │     └── PHASE B : pour chaque (id, def)
              │           ├── Struct  → set_body avec field tys
              │           ├── Class   → set_body + trailing __type_id : i32
              │           ├── Interface → opaque (vtable lowering = futur)
              │           ├── Enum    → set_body([i32])
              │           └── Alias   → set_body([map(target)])
              │
              ├── Pass 2 — pour chaque fn :  functions::declare(cg, f)    [functions/declare.rs]
              │     ├── effective_return_type(f)                          [functions/return_policy.rs]
              │     │     └── promotion `void main → i32 main`
              │     ├── type_mapper.function_type(eff_ret, params)        [types.rs]
              │     ├── module.add_function(name, fn_ty, None)
              │     ├── inline_hint::apply_if_trivial(ctx, llvm_fn, f)    [inline_hint.rs]
              │     │     ├── is_trivial(f) → single_return_expr + is_pure_arith_leaf
              │     │     └── add_function_enum_attribute(...)            ★ DUPLIQUÉ
              │     ├── optimization::fn_attrs::apply(ctx, llvm_fn, f)    [optimization/fn_attrs.rs]
              │     │     ├── is_trivial_single_return → skip
              │     │     ├── body_stmt_count <= 5 → emit inlinehint
              │     │     └── add_function_enum_attribute                 ★ DUPLIQUÉ
              │     ├── param_attrs::apply(ctx, llvm_fn, &f.params)       [param_attrs.rs LEGACY]
              │     │     ├── pour chaque p.noalias=true et pointer-shaped
              │     │     │     └── apply_noalias_if_pointer
              │     │     └── add_param_enum_attribute("noalias")         ★ DUPLIQUÉ
              │     ├── nullness::apply(...)                              [optimization/param_attrs/nullness.rs]
              │     │     ├── pour chaque p : pour pointer-shaped, pointer_is_nonnull(ty)
              │     │     │       → add_param_enum_attr("nonnull")        ★ DUPLIQUÉ
              │     │     └── universellement add_param_enum_attr("noundef")
              │     ├── aliasing::apply(...)                              [optimization/param_attrs/aliasing.rs]
              │     │     ├── pour chaque OwnershipKind::Owned + pointer
              │     │     │       → add_param_enum_attr("noalias")        ★ DUPLIQUÉ
              │     │     └── (nocapture deferred)
              │     ├── apply_nounwind_if_pure(cg, llvm_fn, f)
              │     │     ├── skip si f.is_native
              │     │     ├── skip si cg.hir.may_throw_for(f.id)
              │     │     └── INLINE add_attribute("nounwind")            ★ DUPLIQUÉ DIRECT
              │     └── mcg.declare_function(llvm_fn)
              │           → mcg.functions.push(llvm_fn)
              │
              ├── mcg.functions_frozen = true                             ← invariant
              │
              └── Pass 3 — pour chaque fn non-native :
                    functions::emit_body(cg, &hir.functions[i])           [functions/emit_body.rs]
                    │
                    ├── llvm_fn = mcg.functions[fid.0]
                    ├── entry_bb = ctx.append_basic_block(llvm_fn, "entry")
                    ├── builder.position_at_end(entry_bb)
                    │
                    ├── EmitFnCtx::new(cg)                                [ctx/emit_fn_ctx.rs]
                    │     ├── assert state vide (cleanup_stack, defer_stack, …)
                    │     ├── reset state à des valeurs neutres
                    │     └── retourne RAII guard
                    │
                    ├── state.current_class = if method { Some(class.0) }
                    ├── state.current_this  = if method { Some(self_param_id) }
                    ├── state.current_fp_mode = f.fp_mode
                    ├── state.local_slot_classes = sema.slot_classes
                    ├── state.function_uses_arena = scan(body, AnyArenaAlloc)
                    │
                    ├── functions::bind_params::bind_parameters(cg, llvm_fn, f) [functions/bind_params.rs]
                    │     ├── pour chaque param p[i]:
                    │     │     ├── llvm_p = llvm_fn.get_nth_param(i)
                    │     │     ├── si mutated_or_address_taken(p):
                    │     │     │     ├── alloca = build_entry_alloca(map(p.ty))
                    │     │     │     ├── store llvm_p into alloca
                    │     │     │     └── state.params.insert(p.id, ParamSlot::Alloca(alloca))
                    │     │     └── sinon:
                    │     │           └── state.params.insert(p.id, ParamSlot::Direct(llvm_p))
                    │
                    ├── push frame defer_stack
                    │
                    ├── lower_body(cg, &f.body)                           [functions/emit_body.rs]
                    │     ├── pour chaque stmt dans body.stmts:
                    │     │     └── dispatch_stmt::lower(cg, stmt)
                    │     ├── si body.result.is_some():
                    │     │     ├── val = lower_expr(body.result.unwrap())
                    │     │     ├── emit_function_exit(TailExpr(val))
                    │     │     └── set tail_returns = true
                    │     └── return tail_returns
                    │
                    ├── si !current_block_is_terminated():
                    │     └── emit_default_return(cg, ret_ty)             [functions/emit_body.rs]
                    │           └── emit_function_exit(Return(default))
                    │
                    ├── pop frame defer_stack
                    ├── assert state propre (success path only)
                    └── drop(EmitFnCtx) → reset
```

### 7.2 `dispatch_expr::lower` — exhaustif

> 35+ variantes. Chaque variante listée. Les helpers leaf appelés sont nommés.

```
dispatch_expr::lower(cg, expr)                                            [dispatch_expr.rs]
  match expr.kind:
  │
  ├── IntLiteral(v)         → lower_int_literal(cg, v, &expr.ty)          [→ leaves/literals.rs cible]
  ├── FloatLiteral(v)       → lower_float_literal(cg, v, &expr.ty)        [→ leaves/literals.rs cible]
  ├── BoolLiteral(b)        → bool_type.const_int(b as u64).into()
  ├── CharLiteral(c)        → i32_type.const_int(c as u64).into()
  ├── StringLiteral(id)     → lower_string_literal(cg, id.0)              [★ dup avec intern_cstring]
  │                              ├── string_globals.get(id) → return cached
  │                              ├── hir.strings[id] → text
  │                              ├── cstring_cache.get(text) → return
  │                              ├── build_global_string_ptr
  │                              └── insert string_globals + cstring_cache
  ├── NullLiteral           → opaque_ptr_type().const_null().into()
  │
  ├── Local(id)             → load_local(cg, id.0, &expr.ty)              [→ leaves/locals.rs cible]
  │                              ├── slot = state.locals.get(id)
  │                              ├── match slot:
  │                              │     ├── Direct(v) → return v
  │                              │     └── Alloca(p):
  │                              │           ├── cached_local_load(id) → return
  │                              │           ├── builder.build_load
  │                              │           └── record_local_load
  ├── Param(id)             → load_param(cg, id.0, &expr.ty)              [→ leaves/locals.rs cible]
  │                              └── slot.read(builder, llvm_ty, label)
  ├── Global(id)            → Err(Unsupported(top_level_global_unsupported))
  │
  ├── ArithBinary(b)        → ops::arith(cg, b.op, &b.lhs, &b.rhs, ty)    [ops/mod.rs]
  │                              ├── lower_expr(lhs), lower_expr(rhs)
  │                              ├── coerce_numeric(l, ty), coerce_numeric(r, ty)
  │                              ├── si is_float(ty):
  │                              │     └── arith_float(op, l, r)
  │                              │           ├── build_float_(add/sub/mul/div/rem)
  │                              │           └── fast_math::apply_to_float(state.current_fp_mode)
  │                              └── sinon:
  │                                    ├── lookup_int_arith_cache(op, l, r) → cached
  │                                    ├── arith_int(op, l, r)
  │                                    │     ├── si Div/Mod & !is_const_signed_div_safe:
  │                                    │     │     └── emit_signed_div_guard ★ DUP PATTERN
  │                                    │     │           ├── append panic_bb / ok_bb
  │                                    │     │           ├── compare r==0 || (r==-1 && l==MIN)
  │                                    │     │           ├── cond_branch
  │                                    │     │           ├── position_at_end(panic_bb)
  │                                    │     │           ├── runtime_call::emit_panic_msg
  │                                    │     │           └── position_at_end(ok_bb)
  │                                    │     └── build_int_(add/sub/mul/signed_div/signed_rem)
  │                                    └── record_int_arith_cache
  │
  ├── CmpBinary(b)          → ops::cmp(cg, b.op, &b.lhs, &b.rhs)          [ops/mod.rs]
  │                              ├── lower_expr(l), lower_expr(r)
  │                              ├── si pointer-impliqué → cmp_pointers
  │                              ├── promote_pair(lhs.ty, rhs.ty)
  │                              ├── coerce_numeric → coerce_numeric
  │                              └── build_(int|float)_compare
  │
  ├── BitBinary(b)          → ops::bit(cg, b.op, &b.lhs, &b.rhs)          [ops/mod.rs]
  ├── Unary(u)              → ops::unary(cg, u.op, &u.operand, ty)        [ops/mod.rs]
  ├── LogicBinary(b)        → logic::logic(cg, b.op, &b.lhs, &b.rhs)      [logic.rs]
  │                              ├── lower_expr(lhs)
  │                              ├── append rhs_block, merge_block
  │                              ├── build_conditional_branch (selon And/Or)
  │                              ├── lower_expr(rhs)
  │                              └── phi avec [(lhs_short, lhs_block), (r, rhs_exit)]
  │
  ├── Call(c)               → calls::lower_call(cg, target, args, ty, expr.id)   [calls.rs]
  │                              match target:
  │                              ├── Function(fid):
  │                              │     ├── llvm_fn = resolve_function(fid)       [ctx/resolve.rs]
  │                              │     ├── lower_args
  │                              │     └── lower_llvm_call
  │                              │           ├── builder.build_call
  │                              │           ├── tail_call::set_if_in(tail_call_sites, expr.id)
  │                              │           ├── extract value (handle void+Unit, void+!Unit)
  │                              │           └── exceptions::emit_post_call_unwind_check si may_throw   ★ DUP CHECK
  │                              ├── Method { class, method }:
  │                              │     ├── llvm_fn = resolve_method(class, method)
  │                              │     ├── lower_args (avec receiver = args[0])
  │                              │     └── lower_llvm_call (idem)
  │                              ├── Constructor(...):           → build_alloc cycle
  │                              ├── Builtin(id):
  │                              │     └── builtins::lower_builtin_call(cg, id, args)   [builtins/mod.rs]
  │                              │           ├── classify(id) → Builtin
  │                              │           ├── Print/Println → print::emit_print
  │                              │           │     ├── emit_print_arg ×N
  │                              │           │     │     ├── lower_expr(arg)
  │                              │           │     │     ├── coerce_print_arg
  │                              │           │     │     ├── intern_cstring(fmt) ★ DUP avec lower_string_literal
  │                              │           │     │     └── build_call(printf_*, fmt, val)
  │                              │           │     └── (zéro arg + println) emit \n only
  │                              │           ├── Exit/Sleep/Now → system::emit_stdlib_system_call
  │                              │           │     ├── AbiResolver::resolve_runtime
  │                              │           │     ├── declare_runtime_fn
  │                              │           │     ├── lower_args
  │                              │           │     └── build_call
  │                              ├── Lambda(_) | Import(_):     → Err(Internal(call_target_not_implemented))
  │
  ├── Assign(a)             → assignment::assign(cg, target, value, ty)   [assignment/assign.rs]
  │                              ├── lvalue_ptr(target)                    [assignment/lvalue.rs]
  │                              │     match target:
  │                              │     ├── Local(id) → state.locals.as_alloca
  │                              │     ├── Param(id) → state.params.as_alloca
  │                              │     ├── Deref(e)  → lower_expr → into_pointer_value
  │                              │     ├── Field {receiver, idx, origin}:
  │                              │     │     └── field_lvalue_ptr
  │                              │     │           ├── type_mapper.user_type
  │                              │     │           ├── lower_expr(receiver)
  │                              │     │           ├── as_ptr_or_spill
  │                              │     │           └── mem::cached_struct_field_gep
  │                              │     ├── Index {receiver, idx}:
  │                              │     │     └── index_lvalue_ptr
  │                              │     │           └── mem::compute_index_gep
  │                              │     └── Error → Err(Internal)
  │                              ├── lower_expr(value)
  │                              ├── coerce_numeric(v, target_ty)
  │                              ├── widen_to_storage si is_array_element_target ★ déplacer vers array_storage
  │                              ├── builder.build_store(ptr, stored)
  │                              ├── refresh_local_cache_after_store
  │                              │     ├── Local → record_local_load + invalidate_heap_ptr
  │                              │     └── Param → invalidate_heap_ptr
  │                              └── record_gep_store_forwarding
  │                                    ├── Index → record_gep_value
  │                                    ├── Field|Deref → invalidate_all_gep_values
  │                                    └── Local|Param → no-op
  │
  ├── Compound(c)           → assignment::compound(cg, op, target, value, ty)
  │                              ├── lvalue_ptr
  │                              ├── build_load
  │                              ├── lower_expr(value)
  │                              ├── apply_arith_op | apply_bit_op
  │                              ├── build_store
  │                              ├── refresh_local_cache_after_store
  │                              └── record_gep_store_forwarding
  │
  ├── IncDec(d)             → assignment::inc_dec(cg, target, op, ty)     [assignment/inc_dec.rs]
  │                              └── (pareil que compound, avec op = Add/Sub et const 1)
  │
  ├── AddrOf(inner)         → assignment::addr_of(cg, inner)              [assignment/mod.rs]
  │                              ├── clear_local_load_cache
  │                              └── match inner.kind:
  │                                    ├── Local → state.locals.as_alloca
  │                                    ├── Param → state.params.as_alloca
  │                                    └── _ → entry_alloca_init(lower_expr(inner))
  │
  ├── Deref(inner, ty)      → assignment::deref(cg, inner, ty)            [assignment/mod.rs]
  │                              └── builder.build_load(map(ty), lower_expr(inner).into_ptr)
  │
  ├── Ternary(c)            → control::ternary → control::diamond
  ├── If(c)                 → control::if_expr → control::diamond
  │     control::diamond:                                                  [control.rs]
  │        ├── append then_bb, else_bb, merge_bb
  │        ├── build_conditional_branch
  │        ├── lower_branch(then_bb, then_expr, merge_bb)
  │        │     ├── position_at_end(then_bb)
  │        │     ├── lower_expr(expr)
  │        │     ├── si terminated → return (None, None)
  │        │     └── build_unconditional_branch(merge_bb)
  │        ├── lower_branch(else_bb, else_expr, merge_bb)
  │        ├── position_at_end(merge_bb)
  │        └── seal_branches_with_phi (handles 0/1/2 live arms)
  │
  ├── Block(b)              → control::block_expr(cg, b)                  [control.rs]
  │                              ├── pour chaque stmt: dispatch_stmt::lower
  │                              └── lower_expr(b.result.unwrap_or(unit_placeholder))
  │
  ├── Cast(c)               → casts::lower(cg, expr, to, kind)            [casts.rs]
  │                              match kind:
  │                              ├── IntWidening   → sext
  │                              ├── IntTruncation → trunc
  │                              ├── IntToFloat    → sitofp
  │                              ├── FloatToInt    → fptosi
  │                              ├── FloatWidening → fpext
  │                              ├── Reinterpret   → reinterpret (bitcast same-cat)
  │                              ├── Upcast        → no-op (struct prefix)
  │                              └── Downcast      → Err(Unsupported)
  │
  ├── TupleInit(elems)      → aggregates::tuple_init                      [aggregates/tuple.rs]
  ├── ArrayInit(elems)      → aggregates::array_init                      [aggregates/array.rs]
  │                              ├── build_entry_alloca([N x T])
  │                              ├── pour chaque elem: gep + widen + store
  │                              └── build_load
  ├── ArrayRepeat {value, count} → aggregates::array_repeat
  │                              ├── lower_expr(count)
  │                              ├── lower_expr(value), widen_to_storage
  │                              ├── byte_replicable_fill_byte
  │                              ├── si zero & const → try_calloc_buffer
  │                              ├── sinon → malloc_array_buffer
  │                              └── fill_heap_buffer_with
  │                                    ├── memset fast path (byte replicable)
  │                                    └── emit_loop_fill (open-coded)
  │
  ├── This                  → aggregates::this_expr(cg, ty)               [aggregates/this_expr.rs]
  │                              ├── self_id = state.current_this
  │                              ├── slot = state.params.get(self_id)
  │                              └── slot.read(...)
  │
  ├── ScopedPath {ns, name} → aggregates::scoped_path                     [aggregates/scoped_path.rs]
  │                              ├── hir.type_def(ns) → expect Enum
  │                              └── i32.const_int(variants.position(name))
  │
  ├── Field(f)              → mem::field(cg, recv, idx, origin, ty)       [mem/field.rs]
  ├── SafeField(f)          → mem::safe_field (avec null-guard diamond)
  ├── Index(i)              → mem::index(cg, recv, idx, ty)               [mem/index.rs]
  │                              ├── compute_index_gep
  │                              │     ├── lower_expr(recv) → receiver_base_ptr ★ DUP avec idiom
  │                              │     ├── lower_expr(idx)
  │                              │     ├── cached_gep
  │                              │     └── build_in_bounds_gep + record_gep
  │                              ├── build_load
  │                              └── narrow_to_hir si bool
  ├── StructInit(s)         → mem::struct_init                            [mem/struct_init.rs]
  ├── HeapAlloc(a)          → allocation::heap_alloc                      [allocation.rs]
  │                              ├── stdlib_handle_classes.contains ★ DUP CHECK
  │                              │     → stdlib_handle_new (court-circuit)
  │                              └── build_alloc(Heap, ty, args)
  │                                    ├── alloc_via_runtime_call
  │                                    ├── memset_zero si !ctor_initializes_all_fields
  │                                    ├── invoke_ctor (avec post_call_unwind_check si may_throw)
  │                                    └── stamp_type_id (i32 to trailing slot)
  ├── StackAlloc(a)         → allocation::stack_alloc
  ├── ArenaAlloc(a)         → allocation::arena_alloc (set function_uses_arena)
  ├── SharedAlloc(a)        → allocation::shared_alloc
  ├── MallocArray(m)        → mem::malloc_array(cg, elem, count)          [mem/malloc_array.rs]
  │                              ├── lower_expr(count)
  │                              ├── si !provably_positive:
  │                              │     └── emit_array_size_guard ★ DUP PATTERN
  │                              │           ├── append panic_bb, ok_bb
  │                              │           ├── compare count <= 0
  │                              │           ├── cond_branch
  │                              │           ├── position_at_end(panic_bb) → emit_panic_msg
  │                              │           └── position_at_end(ok_bb)
  │                              ├── array_elem_storage_type
  │                              └── build_array_malloc
  │
  ├── RefcountInc(inner)    → refcount::refcount_inc                      [refcount.rs]
  ├── RefcountDec(inner)    → refcount::refcount_dec
  │
  ├── RangeBinary(r)        → stubs::range_binary                         [stubs.rs ★ RENAME range_value.rs]
  │                              ├── lower_expr(lo) + coerce_numeric
  │                              ├── lower_expr(hi) + coerce_numeric
  │                              ├── try_const_range → const_named_struct
  │                              └── alloca + 3×GEP/store + load
  │
  ├── StringConcat {parts}  → strings::string_concat                      [strings.rs]
  │                              ├── pour chaque part au-delà du premier:
  │                              │     └── emit_pair (RuntimeCall vers string_concat)
  │
  ├── Spawn(inner)          → concurrency::spawn_expr                     [concurrency/spawn.rs]
  │                              ├── resolve_target(inner) → (kind, fut_ty, args_plan)
  │                              │     match inner.kind:
  │                              │     ├── Call → SpawnKind::Function
  │                              │     ├── HeapAlloc → SpawnKind::Constructor
  │                              │     └── _ → Err(Unsupported)
  │                              ├── lower_spawn_args
  │                              ├── pack_args (heap struct + GEPs)        ★ DUP layout avec thunk
  │                              ├── thunk::build_thunk
  │                              │     ├── module.add_function (hors freeze invariant)
  │                              │     ├── unpack_args ★ DUP layout
  │                              │     ├── dispatch sur SpawnKind
  │                              │     ├── widen_value_to_i64
  │                              │     │     └── box_composite_result si composite
  │                              │     ├── build_call(axle_raw_free)
  │                              │     └── build_return
  │                              ├── build_fence(AcquireRelease)
  │                              └── build_call(axle_spawn_i64)
  │
  ├── AsyncBlock(b)         → stubs::async_block → Err(Unsupported)
  ├── Await(a)              → concurrency::await_expr
  │                              ├── lower_expr(future) → i64 handle
  │                              ├── build_call(axle_await_i64)
  │                              └── narrow_i64_to_hir_type
  │
  ├── TypeCheck(t)          → rtti::type_check                            [rtti.rs]
  │                              ├── peel_class_id(expr.ty)
  │                              ├── lower_expr(expr) → as_ptr_or_spill
  │                              ├── struct_gep tag_idx → load i32
  │                              ├── collect_descendants(against)
  │                              └── OR-chain de icmp eq
  │
  ├── Match(m)              → match_expr::match_expr(cg, scrut, arms, ty) [match_expr.rs]
  │                              ├── lower_expr(scrut)
  │                              ├── append merge_bb
  │                              ├── alloca pour merge slot (PAS de zero pre-store)
  │                              ├── pour chaque arm:
  │                              │     ├── append arm_body_bb, next_bb
  │                              │     ├── pattern_matches → i1
  │                              │     │     match pattern:
  │                              │     │     ├── Wildcard → const true
  │                              │     │     ├── Binding → alloca + store + state.locals.insert
  │                              │     │     ├── IntLiteral|BoolLiteral|CharLiteral → match_int_eq
  │                              │     │     ├── NullLiteral → match_null_literal (build_is_null)
  │                              │     │     ├── IntRange → match_int_range (≥ AND <)
  │                              │     │     ├── Or → match_or (fold OR)
  │                              │     │     ├── Struct → match_struct (récursif sur fields)
  │                              │     │     └── Unsupported → Err(Unsupported)
  │                              │     ├── si guard → guard_bb diamond
  │                              │     ├── lower body → store dans merge_alloca
  │                              │     └── restaurer bindings
  │                              ├── après tous arms : build_unreachable ★ NON-EXHAUSTIVE SILENT
  │                              ├── position_at_end(merge_bb)
  │                              └── build_load(merge_alloca)
  │
  ├── Lambda(_)             → stubs::lambda → Err(Unsupported)
  ├── NullCoalesce(nc)      → control::null_coalesce
  └── Error                 → Err(Internal(HIR_ERROR_REACHED_CODEGEN))
```

### 7.3 `dispatch_stmt::lower` — exhaustif

```
dispatch_stmt::lower(cg, stmt)                                            [dispatch_stmt.rs]
  match stmt.kind:
  │
  ├── Block(b)              → lower_block(cg, b)                          [→ stmt/block.rs cible]
  │                              ├── srem_abs_peephole::try_lower_pair
  │                              └── pour chaque stmt: lower(cg, stmt)
  │
  ├── If(c)                 → lower_if                                    [→ stmt/if_stmt.rs cible]
  │                              ├── append then_bb, [else_bb], merge_bb
  │                              ├── build_conditional_branch
  │                              ├── lower_block(then) + bridge merge
  │                              ├── lower_block(else) + bridge merge (else_if support)
  │                              └── position_at_end(merge_bb) si quelqu'un pointe dessus
  │
  ├── Switch(s)             → lower_switch                                [→ stmt/switch_stmt.rs cible]
  ├── Return(opt_expr)      → lower_return                                [→ stmt/return_stmt.rs cible]
  │                              └── emit_function_exit(ExitReason::Return(opt_val))      [exit.rs]
  │                                    ├── flush_pending_defers
  │                                    ├── emit_pending_cleanups
  │                                    ├── emit_arena_reset_if_used
  │                                    └── build_return(value)
  │
  ├── Throw(value)          → exceptions::throw_stmt                      [exceptions/throw.rs]
  │                              ├── lower_expr(value) → ptr
  │                              ├── static_class_id(value.ty)
  │                              ├── si try_catch_stack.last() :
  │                              │     ├── emit_cleanups_above_depth(scope.cleanup_depth)
  │                              │     └── scope.store_and_branch(ptr, class_const)
  │                              └── sinon (abort path):
  │                                    ├── emit_pending_cleanups        ★ DUP CHAÎNE
  │                                    ├── flush_pending_defers          ★ DUP CHAÎNE
  │                                    ├── emit_arena_reset_if_used      ★ DUP CHAÎNE
  │                                    └── emit_runtime_throw
  │                                          ├── emit_runtime_stash (RuntimeCall axle_throw)
  │                                          └── emit_unwind_terminator
  │
  ├── TryCatch {try, catches} → exceptions::try_catch_stmt                [exceptions/try_catch.rs]
  │                              ├── TryCatchLayout::allocate            [exceptions/try_layout.rs]
  │                              │     ├── value_slot, class_slot allocas
  │                              │     ├── dispatch_bb, exit_bb
  │                              │     └── handler_bbs[N]
  │                              ├── emit_try_body_with_scope            [exceptions/dispatch.rs]
  │                              │     ├── push TryScope sur stack
  │                              │     ├── lower_block(try_body)
  │                              │     ├── pop TryScope
  │                              │     └── bridge merge si !terminated
  │                              ├── emit_dispatch_chain
  │                              │     └── pour chaque catch: load class_slot → icmp eq → branch
  │                              ├── emit_rethrow_tail
  │                              │     └── rethrow_exception
  │                              │           ├── si outer try → outer.store_and_branch
  │                              │           └── sinon ★ DUP CHAÎNE :
  │                              │                 ├── emit_pending_cleanups
  │                              │                 ├── flush_pending_defers
  │                              │                 ├── emit_arena_reset_if_used
  │                              │                 ├── RuntimeCall axle_throw
  │                              │                 └── emit_unwind_terminator
  │                              ├── emit_catch_handlers
  │                              │     └── pour chaque handler: bind var, lower_block, bridge exit
  │                              └── position_at_end(exit_bb)
  │
  ├── Synchronized {lock, body} → synchronized_stmt                       [synchronized.rs]
  │                              ├── lower lock (or null) + as_ptr_or_spill
  │                              ├── mutex_call(MUTEX_LOCK)
  │                              ├── push Cleanup::MutexUnlock
  │                              ├── lower_block(body)
  │                              ├── pop Cleanup unconditionally
  │                              └── si !terminated: emit_cleanup(MutexUnlock)
  │
  ├── For/While/DoWhile/Loop → loops::HirLoopBuilder                     [loops/mod.rs]
  │                              shape variants : While, DoWhile, For
  │                              ├── ForOfRange → loops::range::for_of_range
  │                              │     ├── try idiom recognition (memset/memcpy)  [loops/idiom.rs]
  │                              │     ├── phi-driven induction
  │                              │     └── emit_range_(compare/body/update)
  │                              ├── While   → header_bb / body_bb / exit_bb pattern
  │                              ├── DoWhile → body_bb / cond_bb / exit_bb pattern
  │                              └── push LoopContext sur loop_stack
  │
  ├── Break                 → lower_break                                 [→ stmt/break_continue.rs cible]
  │                              ├── target = loop_stack.last()
  │                              ├── emit_cleanups_above_depth(target.cleanup_depth)
  │                              └── build_unconditional_branch(target.exit_bb)
  │
  ├── Continue              → lower_continue
  │                              ├── target = loop_stack.last()
  │                              ├── emit_cleanups_above_depth(target.cleanup_depth)
  │                              └── build_unconditional_branch(target.continue_bb)
  │
  ├── Defer(stmt)           → lower_defer
  │                              └── defer_stack.last_mut().push(stmt)
  │
  ├── VariableDecl {id, ty, init} → lower_variable_decl                  [→ stmt/var_decl.rs cible]
  │                              ├── slot_class = state.local_slot_classes[id]
  │                              ├── si Direct:
  │                              │     ├── debug_assert init.is_some()
  │                              │     ├── lower_expr(init) → coerce_numeric
  │                              │     └── state.locals.insert(id, Direct(v))
  │                              └── si Spilled (Alloca):
  │                                    ├── alloca = build_entry_alloca
  │                                    ├── si init: store
  │                                    ├── state.locals.insert(id, Alloca(p))
  │                                    └── (cache pre-warm via record_local_load si init eager)
  │
  ├── Free(operand)         → free_stmt(cg, operand)                     [free_stmt.rs]
  │                              └── RuntimeCall(FREE).arg_ptr.build
  │
  ├── Expression(e)         → lower_expr(e) (résultat ignoré)
  ├── Unset(_)              → Err(Unsupported(UNSUPPORTED_UNSET))
  ├── TryWithResources(_)   → Err(Unsupported(UNSUPPORTED_TRY_RESOURCES))
  ├── NestedTypeDecl(_)     → Err(Unsupported(UNSUPPORTED_NESTED_TYPE))
  └── Error                 → Err(Internal(HIR_STMT_ERROR_REACHED_CODEGEN))
```

### 7.4 Chaîne de sortie + cleanup — détail

```
exit::emit_function_exit(reason)                                          [exit.rs]
  ├── si current_block_is_terminated → return (no-op)
  ├── flush_pending_defers                                                [ctx/cleanup_chain.rs]
  │     ├── snapshot defer_stack.last()
  │     ├── pop frame
  │     ├── pour chaque deferred stmt en LIFO: dispatch_stmt::lower
  │     ├── si erreur → restore frame + Err
  │     └── si OK → frame perdu (return path le veut)
  ├── emit_pending_cleanups                                               [ctx/cleanup_chain.rs]
  │     ├── pour chaque frame de cleanup_stack en LIFO :
  │     │     └── pour chaque Cleanup en LIFO : synchronized::emit_cleanup
  ├── emit_arena_reset_if_used                                            [functions/arena_reset.rs]
  │     ├── si !function_uses_arena → no-op
  │     └── RuntimeCall(arena_reset)
  ├── match reason:
  │     ├── Return(None)    → build_return(None)
  │     ├── Return(Some(v)) → build_return(Some(&v))
  │     └── TailExpr(v)     → build_return(Some(&v))
  │
  └── (Throw NE PASSE PAS PAR ICI — try-scope ordering différent)


★ EN CIBLE :

ctx::cleanup::unwind_chain::run(cg)
  ├── flush_pending_defers
  ├── emit_pending_cleanups
  └── emit_arena_reset_if_used

exit::emit_function_exit(reason):
  ├── unwind_chain::run(cg)
  └── build_return(value)

throw_stmt::abort_path:
  ├── unwind_chain::run(cg)
  └── emit_runtime_throw

unwind::propagation:
  ├── unwind_chain::run(cg)
  └── emit_unwind_terminator

unwind::rethrow_exception (no outer):
  ├── unwind_chain::run(cg)
  ├── RuntimeCall(throw)
  └── emit_unwind_terminator
```

### 7.5 Allocation — flot complet

```
allocation::heap_alloc(cg, ty, args)                                      [allocation.rs]
  ├── si stdlib_handle_classes.contains(ty) ★ FACTORISER → cg.is_stdlib_handle(ty)
  │     └── stdlib_handle_new (raccourci ABI handle)
  └── build_alloc(AllocKind::Heap, ty, args)
        ├── alloc_via_runtime_call(kind, struct_ty)
        │     match kind:
        │     ├── Heap   → RuntimeCall(MALLOC)
        │     ├── Stack  → build_alloca direct
        │     ├── Arena  → RuntimeCall(arena_alloc) + set state.function_uses_arena
        │     └── Shared → RuntimeCall(shared_alloc, includes 16-byte refcount header)
        ├── si !ctor_initializes_all_fields:
        │     └── emit_memset_zero(ptr, struct_ty)                        [alloca.rs]
        ├── invoke_ctor(ptr, args)
        │     ├── lower_args_prepended(self=ptr, args)
        │     ├── build_call(ctor)
        │     ├── tail_call::set_if_in
        │     └── si may_throw_for(ctor.id) ★ FACTORISER → cg.callee_may_throw
        │           └── exceptions::emit_post_call_unwind_check
        └── si is_class : stamp_type_id (struct_gep trailing slot, store i32)
```

---

## 8. Roadmap de refonte — ordre + rationale

> **Règle absolue :** chaque step préserve les tests existants (unit + valid `.axle` + `is_failed`). Aucune nouvelle feature. Chaque step est *atomique* — peut shipper seul, sans casser le suivant.

### Phase A — Centralisation des poseurs d'attributs LLVM

**A1. Activer `optimization/llvm_attrs.rs`** *(petit)*
- Retirer `#![allow(dead_code)]`.
- Renommer module et déplacer dans `ctx/attr/api.rs`.
- API publique : `add_fn_enum`, `add_fn_string`, `add_param_enum`, `add_param_dereferenceable`, `add_call_enum`.
- Ajouter `debug_assert!(kind != 0, "unknown LLVM attribute: {name}")`.

**A2. Migrer `inline_hint.rs`** *(trivial)*
- Remplacer le helper local par `ctx::attr::add_fn_enum(cg, llvm_fn, "alwaysinline")`.

**A3. Migrer `optimization/fn_attrs.rs`** *(trivial)*
- Idem.

**A4. Migrer `optimization/param_attrs/{aliasing,nullness,safety}.rs`** *(trivial)*
- Tous les `add_param_enum_attr` remplacés par `ctx::attr::add_param_enum`.

**A5. Migrer `param_attrs.rs` (legacy)** *(trivial)*
- Garder le fichier (la sémantique `@noalias` annotation reste distincte d'`own<T>`).
- Remplacer son helper local par `ctx::attr::add_param_enum`.

**A6. Migrer `functions/declare.rs::apply_nounwind_if_pure`** *(trivial)*
- Le pattern direct inline disparaît → `ctx::attr::add_fn_enum(cg, llvm_fn, "nounwind")`.

**Bénéfice net.** Sept sites devenus zéro. Un changement d'inkwell = un seul edit. Tests CI capturent les régressions LLVM-version (debug_assert).

---

### Phase B — Renommer `stubs.rs`

**B1. Extraire `range_binary` vers `range_value.rs`** *(simple)*
- Fichier dédié au lowering Range<T>-as-value.
- Mise à jour de `dispatch_expr.rs` : `super::range_value::range_binary`.

**B2. Réduire `stubs.rs` aux vrais stubs** *(trivial)*
- Garde uniquement `async_block`, `lambda` (et ce qui s'ajoute à l'avenir).

**Bénéfice.** Le fichier `stubs.rs` mérite enfin son nom. Un dev cherche le lowering Range → trouve `range_value.rs` au premier coup d'œil.

---

### Phase C — Chaîne unwind unifiée

**C1. Créer `ctx/cleanup/unwind_chain.rs`** *(petit)*
- Une seule fonction `run(cg)` qui fait `flush_pending_defers + emit_pending_cleanups + emit_arena_reset_if_used`.

**C2. Migrer `exit::emit_function_exit`** *(trivial)*
- Appelle `unwind_chain::run`.

**C3. Migrer `throw_stmt` (abort path)** *(trivial)*
- Remplace les trois lignes manuelles par `cleanup::unwind_chain::run(cg)?`.

**C4. Migrer `unwind::emit_unwind_propagation`** *(trivial)*
- Idem.

**C5. Migrer `unwind::rethrow_exception` (no outer)** *(trivial)*
- Idem.

**Bénéfice.** Quatre sites au lieu de quatre implémentations. Demain on ajoute "release arena_refs locaux" = un edit.

---

### Phase D — Encapsuler les caches per-block

**D1. Créer `ctx/block_caches.rs`** *(moyen)*
- `BlockCacheRegistry { per_block: PerBlockCaches, function: FunctionCaches }`.
- Méthode `rotate()` qui flush exhaustivement les `per_block` (ne touche pas `function`).
- Migrer le contenu de `EmitState`.

**D2. Migrer `cache_api.rs`** *(petit)*
- Les méthodes deviennent des delegations vers `BlockCacheRegistry`.

**D3. Ajouter un test** *(petit)*
- Le test asserte que tous les champs de `PerBlockCaches` sont vides après `rotate()` — une garde structurelle qui survit à l'ajout d'un nouveau cache.

**D4. Ajouter `cg.position_at_new_bb(name)` wrapper** *(petit)*
- Combine `append_basic_block` + `position_at_end` + `rotate()`.
- Migrer progressivement les sites — c'est OK de laisser des `position_at_end` brutes pendant la transition (le rotate manuel précédent reste valide).

**Bénéfice.** L'invariant "rotation atomique" devient mécanique. Plus jamais d'oubli silencieux.

---

### Phase E — Splitter les dispatchers

**E1. Créer `dispatcher/expr.rs`** *(simple)*
- Garde *uniquement* le `match HirExprKind` qui route. Pas de fonctions auxiliaires.

**E2. Créer `leaves/literals.rs`** *(simple)*
- `lower_int_literal`, `lower_float_literal`.

**E3. Créer `leaves/string_literal.rs`** *(simple)*
- `lower_string_literal` *et* `intern_cstring` (déduplique avec `print.rs`).

**E4. Créer `leaves/locals.rs`** *(simple)*
- `load_local`, `load_param` qui appellent `slot.read()` (la méthode existe déjà, dormante).

**E5. Migrer `print.rs::intern_cstring`** *(trivial)*
- Utilise `leaves::string_literal::intern_cstring`.

**E6. Splitter `dispatch_stmt.rs`** *(simple)*
- `stmt/{if_stmt, switch_stmt, return_stmt, var_decl, break_continue, block}.rs`.
- Le dispatcher ne fait plus que router.

**Bénéfice.** SRP respecté. Le dispatcher fait un job. Les leaves font un job. Les caches sont consultés au bon endroit.

---

### Phase F — Extractions diverses

**F1. Helper `cg.is_stdlib_handle(class_id)`** *(trivial)*
- Méthode sur `ProgramCodegen`.
- Migrer les 4 sites (types.rs, allocation.rs, spawn.rs ×2).

**F2. Helper `cg.callee_may_throw(fid)`** *(trivial)*
- Méthode sur `ProgramCodegen`.
- Migrer calls.rs et allocation.rs.

**F3. Helper `cg.array_receiver_ptr(expr)`** *(petit)*
- Encapsule receiver_base_ptr + cache heap-ptr.
- Migrer `mem/index.rs::receiver_base_ptr` et `loops/idiom.rs::resolve_array_buffer_ptr`.

**F4. Déplacer `is_array_element_target` vers `array_storage.rs`** *(trivial)*

**F5. Déplacer `arith_op_tag` vers `ArithCacheKey::for_op`** *(trivial)*

**F6. Déplacer `emit_cleanup` vers `cleanup/`** *(petit)*
- Crée `cleanup/dispatch.rs` (fn `emit_cleanup`).
- `synchronized.rs` ne contient plus que la sémantique mutex.

---

### Phase G — Garde-fou runtime générique

**G1. Créer `runtime_call::emit_runtime_guard`** *(moyen)*
- Signature : `(cg, build_condition, panic_msg, label_prefix) -> Result<()>`.
- Encapsule le pattern `panic_bb + ok_bb + cond_branch + emit_panic_msg + position_at_end`.

**G2. Migrer `mem/malloc_array.rs::emit_array_size_guard`** *(petit)*
- Remplacer le pattern manuel par `emit_runtime_guard`.

**G3. Migrer `ops/mod.rs::emit_signed_div_guard`** *(petit)*

**Bénéfice.** Tous les futurs garde-fous (overflow add/sub/mul, null deref check, bounds check) passent par un seul site.

---

### Phase H — Layout spawn args partagé

**H1. Créer `concurrency/spawn_args_layout.rs`** *(petit)*
- Type `SpawnArgsLayout<'ctx> { struct_ty: StructType, field_tys: Vec<...> }`.
- Constructeur idempotent `from_arg_types(ctx, &arg_llvm_tys)`.

**H2. Migrer spawn.rs et thunk.rs** *(simple)*
- Les deux modules consomment le même layout — l'ABI ne peut plus dériver.

---

### Phase I — Robustification non-fonctionnelle

**I1. `match_expr` non-exhaustive → `axle_panic_msg`** *(petit, peut être derrière feature flag)*
- Remplacer `build_unreachable` par `emit_panic_msg("non-exhaustive match")`.
- Comportement utilisateur amélioré sans changement d'ABI.

**I2. `cmp_pointers` ordering → `Err(Internal)`** *(trivial)*
- `_ => return Err(internal_err("ordered comparison on pointers — sema invariant"))`.

**I3. `widen_value_to_i64` exhaustivité** *(petit)*
- Énumérer chaque variante de `HirType` au lieu du `_ => Err` final.

**I4. `match_or` empty → `Err(Internal)`** *(trivial)*
- Au lieu de `const_bool(false)` silencieux.

**I5. `RefcountInc` non-pointeur → `Err(Internal)`** *(trivial)*

---

### Ordre recommandé

```
A (centralisation attrs)  ─→ pas de dépendance, le plus rentable
B (renommer stubs)        ─→ indépendant
C (chaîne unwind)         ─→ indépendant
D (block caches)          ─→ indépendant, demande tests
E (split dispatchers)     ─→ après A et D (utilise les helpers extraits)
F (extractions)           ─→ peut être fait en parallèle
G (runtime guard)         ─→ indépendant
H (spawn layout)          ─→ indépendant
I (robustification)       ─→ peut être fait progressivement
```

---

## 9. Checklist final — ce qui reste *intact* après refonte

Pour rassurer : la refonte ne touche **pas** :

- ✅ La pipeline 3-pass (decl_types → declare_fns → emit_bodies).
- ✅ Le contrat sema↔codegen (HIR_*_REACHED_CODEGEN messages).
- ✅ Les builders fluents (RuntimeCall, HirAllocBuilder, HirLoopBuilder).
- ✅ Le centralisme `labels.rs`.
- ✅ La séparation Direct/Alloca via LocalSlot/ParamSlot.
- ✅ La logique exception polling (post_call_unwind_check + branch_weights cold).
- ✅ Les peepholes existantes (memset/memcpy idiom recognition, srem-abs, calloc fast-path, byte_replicable_fill_byte).
- ✅ Le cache cstring (juste centralisé).
- ✅ Tous les tests existants (unit + valid `.axle` + `is_failed`) — par construction.

Et la refonte **n'ajoute pas** :

- ❌ De nouvelle feature côté langage.
- ❌ De nouveau cache.
- ❌ De nouvelle classe d'erreur (les CodegenError variants restent les mêmes).
- ❌ De dépendance externe.
- ❌ D'invariant supplémentaire à maintenir.

Du nettoyage. Pas plus. Pas moins.

---

## 10. Annexe — où chaque problème est dans le code (greps utiles)

Pour les futures sessions :

```bash
# Les 6 helpers d'attributs dupliqués
grep -rn "fn add_function_enum_attribute\|fn add_param_enum_attribute\|fn add_param_enum_attr\|fn add_enum_fn_attr" crates/axle_codegen/src

# Les 3 sites qui répètent la chaîne unwind manuelle
grep -rn "emit_pending_cleanups()" crates/axle_codegen/src/hir_codegen/exceptions
grep -n "emit_pending_cleanups\|flush_pending_defers\|emit_arena_reset" crates/axle_codegen/src/hir_codegen/exceptions/{throw,unwind}.rs

# Les 4 sites qui checkent stdlib_handle_classes
grep -rn "stdlib_handle_classes\.contains" crates/axle_codegen/src/hir_codegen

# Les 2 sites avec le pattern panic_bb + ok_bb + emit_panic_msg
grep -rn "build_conditional_branch.*panic_bb" crates/axle_codegen/src/hir_codegen

# Les 2 receivers de buffer
grep -rn "fn receiver_base_ptr\|fn resolve_array_buffer_ptr" crates/axle_codegen/src/hir_codegen

# Le `add_attribute` direct dans declare.rs (apply_nounwind_if_pure)
grep -n "add_attribute" crates/axle_codegen/src/hir_codegen/functions/declare.rs

# Les caches per-block dans EmitState
grep -A 25 "pub.*struct EmitState" crates/axle_codegen/src/hir_codegen/ctx/emit_state.rs
```

---

## 11. Mot final — pourquoi ce travail vaut le coup

Le codegen Axle est *bien*. Ce rapport ne dit pas le contraire. Les builders fluents, la pipeline 3-pass, les caches per-block, la séparation Direct/Alloca, l'exception polling avec branch_weights cold — c'est de la bonne ingénierie compilateur.

Mais le module *grandit*. Et il grandit avec une dette de coordination qui s'accumule en silence : six poseurs d'attributs, trois chaînes unwind, deux trucs qui s'appellent `param_attrs`, un fichier "stubs" qui contient du code de prod. Chaque ajout récent (P1.1, P1.2, P1.7 dans `optimization/`) a été *correctement implémenté en isolation*. Le problème n'est jamais une feature individuelle. C'est l'absence d'urbanisme global.

La refonte proposée — environ 25 commits atomiques, chacun shipable seul, chacun préservant les tests — règle ça avant que l'ajout suivant le double. C'est une fenêtre. Plus on attend, plus le coût grimpe — pas linéairement, géométriquement, parce que chaque nouveau call site duplique un duplicat.

À faire maintenant, en priorité Phase A (centralisation attrs) + Phase C (chaîne unwind). Le reste peut attendre. Mais ces deux-là, c'est le delta entre "un compilateur propre qui grandit avec discipline" et "un compilateur qui grandit en accumulant la cruft".

— Fin du rapport.
