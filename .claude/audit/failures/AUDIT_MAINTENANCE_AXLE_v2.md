# Audit de maintenance — `axle_sema` & `axle_codegen`

> Cible : consolidation, pas d'ajout de feature.
> Lecture : tout `axle_sema/src/hir_builder/**`, `axle_codegen/src/hir_codegen/**`,
> `.claude/docs/*.md`.
> Tests, samples `.axle` (pass / fail) : conservés tels quels.
> Conventions architecturales documentées dans `04-SEMA.md` / `06-CODEGEN.md` /
> `09-MEMORY.md` : préservées et renforcées.

---

## Sommaire

1. [Synthèse exécutive](#1-synthèse-exécutive)
2. [Bugs de correction (priorité maximale)](#2-bugs-de-correction-priorité-maximale)
   - 2.1 Escape analysis : fuite via locals
   - 2.2 Exceptions : fuite de cleanup `synchronized` sur rethrow
   - 2.3 `slot_class` : `&arr[i]` ne marque pas `arr` mutable
   - 2.4 `lower_decls::on_impl_block` : fallback silencieux sur type inconnu
   - 2.5 `flow::walk_expr` : Block / Match / StructInit ignorés
   - 2.6 `compile_hir_to_*` : passes IR / triple inconsistants
3. [Problèmes structurels (responsabilité, hiérarchie)](#3-problèmes-structurels-responsabilité-hiérarchie)
   - 3.1 `LowerCtx` : god object
   - 3.2 `NamingCache` : façade qui fuit
   - 3.3 Accès direct aux champs `pub(super)` qui contournent la freeze
   - 3.4 `is_trivial_leaf` dupliqué `sema` ↔ `codegen`
   - 3.5 `is_pointer_like` ↔ `is_directly_storable` divergents
   - 3.6 `wrong_argument_count` mal classé dans `internal.rs`
   - 3.7 Rangement des fichiers : 5 propositions de déplacement
4. [Problèmes algorithmiques / performance](#4-problèmes-algorithmiques--performance)
   - 4.1 `may_throw::compute` : O(N²·D) au lieu d'O(N+E)
   - 4.2 `TypeIndices::compute` calculé deux fois
   - 4.3 `resolve_return_type` Method : scan O(N) du method_table
   - 4.4 Détecteurs sans court-circuit (`Detector`, `ThrowFinder`)
   - 4.5 `IdTable::contains_type_id` : O(N) inutile
   - 4.6 `try_inline_call` : 2 ids alloués au lieu de 1
5. [Doublons de code / helpers manquants](#5-doublons-de-code--helpers-manquants)
6. [Constantes hardcodées et messages d'erreur](#6-constantes-hardcodées-et-messages-derreur)
7. [Code mort à supprimer](#7-code-mort-à-supprimer)
8. [Fichiers trop longs à découper](#8-fichiers-trop-longs-à-découper)
9. [Architecture cible — schémas ASCII](#9-architecture-cible--schémas-ascii)
10. [Plan algorithmique complet (arbre d'appel)](#10-plan-algorithmique-complet-arbre-dappel)
11. [Plan de refactoring séquentiel](#11-plan-de-refactoring-séquentiel)
12. [Annexes — tables de mapping & invariants](#12-annexes--tables-de-mapping--invariants)
13. [Découvertes additionnelles (audit étendu)](#13-découvertes-additionnelles-audit-étendu)
    - 13.1 Nouveaux bugs de correction (sema)
    - 13.2 Nouveaux bugs de correction (codegen)
    - 13.3 Nouveaux problèmes structurels & doublons confirmés
    - 13.4 Nouveaux problèmes de design & limitations silencieuses
    - 13.5 Confirmations détaillées des bugs déjà documentés
    - 13.6 Récapitulatif par sévérité

---

## 1. Synthèse exécutive

### Niveau de gravité par axe

| Axe | Sévérité | Nb. items | Impact |
|---|---|---|---|
| Bugs de correction (mémoire / exceptions) | **🔴 critique** | 6 + **8** | UB possible, leaks de locks, écritures perdues |
| Problèmes structurels (responsabilité) | 🟡 élevée | 7 + **3** | Maintenance & évolutivité |
| Algorithmique / perf | 🟡 élevée | 6 + **4** | Lenteur compile, double travail |
| Doublons de code | 🟠 moyenne | 9 + **2** | Drift inévitable à terme |
| Nommage / rangement | 🟢 cosmétique | 5 + **3** | Lisibilité |
| Code mort | 🟢 cosmétique | 8 variants | Bruit / maintenance |
| Limitations silencieuses (sans diagnostic) | 🟡 élevée | **15** | Comportements inattendus user-facing |

> **Mise à jour audit étendu** : la première passe avait identifié 41 items.
> La deuxième passe (lots 5-22 — exploration exhaustive des 199 fichiers
> sema + 55 fichiers codegen) en a ajouté **35 supplémentaires**. Les
> nouvelles trouvailles sont consolidées en **§ 13**.

### Top-5 à corriger en premier

1. **Escape analysis ne suit pas les liaisons `let x = new T()` → return `x;`** —
   un object peut être mis sur la stack puis sa pointer retournée. UB silencieuse.
   [§ 2.1](#21-escape-analysis--fuite-via-locals).
2. **`rethrow_exception` et le post-call check côté try-scope ne flushent pas
   `cleanup_stack`** — un mutex `synchronized` peut rester verrouillé sur le chemin
   d'unwind. [§ 2.2](#22-exceptions--fuite-de-cleanup-synchronized-sur-rethrow) /
   [§ 13.2.1](#1321-emit_post_call_unwind_check-ne-flush-pas-cleanups-vers-try-scope-confirmation--22).
3. **`slot_class::MutationVisitor` ignore `&arr[i]` / `&this.field`** — quand
   `arr` est typé `HeapOwned<Array<T,N>>`, le pointeur est déjà chargé et OK, mais
   pour un `Borrow<Array>` non-dominator-stable, le cache `heap_ptr_cache_fn`
   peut servir des pointeurs périmés. [§ 2.3](#23-slot_class--arri-ne-marque-pas-arr-mutable).
4. **`assignment::field_lvalue_ptr` perd silencieusement les écritures sur struct
   by-value** — `struct_value.field = x` compile mais l'effet est jeté à la fin de
   fonction. Bug user-facing majeur. [§ 13.2.2](#1322-field_lvalue_ptr-perd-lécriture-sur-struct-by-value-).
5. **`match_expr` non-exhaustif retourne `zero_of(T)` silencieusement** — sans
   default arm matché, le merge_alloca conserve son zero d'init. Devrait être
   `unreachable`. [§ 13.2.3](#1323-match_expr-fall-through-silencieux-zero_of-).
6. **`LowerCtx` : god object** — 16 champs, mêle program HIR + erreurs +
   scope + ids + class context + bounds + flags. À éclater en 3-4 sous-structures
   pour rendre les pré-conditions de chaque pass type-system enforced.
   [§ 3.1](#31-lowerctx--god-object).
7. **`is_trivial_leaf` dupliqué entre `sema::inline_trivial` et
   `codegen::inline_hint`** — le commentaire dit "must mirror" mais rien ne l'enforce.
   [§ 3.4](#34-is_trivial_leaf-dupliqué-sema--codegen).

---

## 2. Bugs de correction (priorité maximale)

> Ces bugs ne dégradent **pas systématiquement** la sortie aujourd'hui, mais
> chacun est susceptible d'engendrer un comportement non défini ou un leak
> dès qu'un programme utilisateur sort des chemins testés par les samples.

### 2.1 Escape analysis : fuite via locals

**Fichier** : `crates/axle_sema/src/hir_builder/escape/collector.rs`
**Symptôme** : un `HeapAlloc` lié à un local puis exfiltré peut être promu sur la stack.

```axle
// Programme problématique
fn make() : Point {
    let p : Point = new Point(1, 2);   // (a) HeapAlloc bound to local p
    return p;                           // (b) return p — Local read, NOT HeapAlloc
}
```

Le walker `EscapeCollector::mark_if_heap` (ligne ~36) regarde uniquement
`HirExprKind::HeapAlloc(_)` et `HirExprKind::Cast(_)` (peel through). À l'étape
**(b)** ci-dessus, l'expression est `HirExprKind::Local(id)` — le marquage ne
s'effectue pas. Conséquence : le `HeapAlloc` à l'étape (a) n'est dans aucun set
d'escape, le `StackPromoter` le réécrit en `StackAlloc`, le retour exfiltre un
pointeur vers la stack frame du `make` qui vient d'être détruite : **UB**.

```
       ┌──────────────────────────┐
   (a) │ HeapAlloc(Point) bound  │      ← collector vise cette node
       │   to local `p`          │
       └────────────┬─────────────┘
                    │   passes through `let`
                    ▼
              ┌─────────────┐
        (b)   │ Local(p)    │   ← collector ne fait pas le pont
              └─────────────┘   `Return(Local(p))` ne marque pas (a)
```

**Correction proposée** (sans nouveau feature) :

1. Construire en pré-passe une carte `local_id → Option<HirNodeId>`
   où la valeur est le `HirNodeId` du `HeapAlloc` qui a initialisé le local
   (vide si l'init n'est pas un HeapAlloc).
2. Dans `mark_if_heap`, ajouter une branche `HirExprKind::Local(id)` qui
   consulte la carte et marque si présente.
3. Pour `let p = q;` (re-binding), propager : `local_origins.insert(p, local_origins.get(&q))`.
4. Pour `&local`, marquer aussi (l'adresse fuit).

**Test de régression à ajouter** (samples/compile_pass) :

```axle
// Doit forcer le HeapAlloc à rester sur le tas
class Box { val : i32; }
fn make_box(v : i32) : Box {
    let b = new Box(v);
    return b;     // pas de stack promotion, le pointeur survit
}
fn main() : i32 {
    let b = make_box(42);
    return b.val;  // 42, pas de UB
}
```

---

### 2.2 Exceptions : fuite de cleanup `synchronized` sur rethrow

**Fichiers** :
- `crates/axle_codegen/src/hir_codegen/exceptions.rs::rethrow_exception` (~ligne 513)
- `crates/axle_codegen/src/hir_codegen/exceptions.rs::route_throw_to_try_scope` (~ligne 104)
- `crates/axle_codegen/src/hir_codegen/exceptions.rs::emit_post_call_unwind_check`
  branche try-scope (~ligne 254)

**Pile sur le chemin de rethrow** :

```
              Source                       Codegen state stack
              ─────────────────            ───────────────────
              fn outer() {                  defer_stack: [[]]
                synchronized(m) {           cleanup_stack: [[Unlock(m)]]   ← cleanup empilé
                  try {                     try_catch_stack: [scope_inner]
                    helper();               (helper throws)
                  } catch (E1 e) { ... }    le catch ne matche pas →
                }                           rethrow tail
              }
```

`emit_post_call_unwind_check` côté try-scope (lignes 254-279) :
1. Lit class_id (sans clear), lit pointer (clear),
2. Stocke dans `scope.value_slot` / `scope.class_slot`,
3. Branche vers `scope.dispatch_bb`.
4. **Ne touche pas `cleanup_stack`.**

`rethrow_exception` (ligne 513) :
1. Si try-scope outer : stocke dans les slots de l'outer + branche.
2. Sinon : `flush_pending_defers`, `emit_arena_reset_if_used`, `runtime_throw`,
   `emit_unwind_terminator`. **Pas de `emit_pending_cleanups`.**

Conséquence : sur le chemin `synchronized → try → throw → catch ne matche
pas → rethrow → propagation hors fonction`, le `axle_mutex_unlock(m)` n'est
**jamais émis** — le mutex reste verrouillé pour les autres threads.

**Diagramme du chemin défaillant** :

```
emit_post_call_unwind_check (try-scope branch)
    │  store slots, br dispatch_bb
    ▼
emit_dispatch_chain          (no match → next_bb)
    │
    ▼
emit_rethrow_tail            (load slots → rethrow_exception)
    │
    ▼
rethrow_exception            (no outer → propagation path)
    │  flush_pending_defers ✓
    │  emit_arena_reset_if_used ✓
    │  runtime_throw ✓
    │  emit_unwind_terminator ✓
    └─ ✗ cleanup_stack NEVER WALKED ──── leak du mutex `synchronized`
```

**Correction proposée** :

Centraliser le séquencement de l'unwind dans une seule fonction. Ajouter
`emit_pending_cleanups` au début de la branche propagation de `rethrow_exception`,
**et** dans le chemin try-scope-but-rethrow `emit_post_call_unwind_check` quand
l'unwind sort *définitivement* d'un scope englobant — distinguer "rejoint un
try englobant" (pas de cleanup, mêmes scopes) de "sort de la fonction" (cleanup).

Clé conceptuelle : **les cleanups sont attachés à des scopes SOURCE**, pas
à des branches du CFG. Quand on quitte le scope, on flush. Quand on saute
vers un dispatch_bb d'un try plus bas dans le même scope synchronized, on ne
flush pas. Le bug actuel est de ne pas distinguer ces deux cas.

Implémenter une notion de **frontière de scope** :

```rust
enum UnwindKind {
    /// Restera dans le même scope synchronized englobant.
    /// Aucune frontière franchie → ne flushe rien.
    SameSyncScope,
    /// Quitte définitivement la fonction. Flush tout (cleanup + defer + arena).
    LeaveFunction,
}
fn emit_unwind(cg, kind: UnwindKind) -> Result<()>;
```

`emit_post_call_unwind_check` détermine `kind` en comparant la profondeur
du `cleanup_stack` au moment du try-scope vs. au moment courant. Le test
de régression doit vérifier qu'un programme `synchronized { try { throw; }
catch (Other) {} }` *à l'intérieur* d'une fn qui ne catche pas le throw
émet bien le `axle_mutex_unlock` avant de propager.

---

### 2.3 `slot_class` : `&arr[i]` ne marque pas `arr` mutable

**Fichier** : `crates/axle_sema/src/hir_builder/slot_class.rs::MutationVisitor::visit_expr`
(lignes ~158-176).

L'extraction d'adresse via `&local.field` ou `&local[idx]` ne marque pas `local`
comme adressé. La `match` ne traite que `Param`/`Local` directs :

```rust
HirExprKind::AddrOf(inner) => match inner.kind {
    HirExprKind::Param(id) => self.params_mutated.insert(id.0); ,
    HirExprKind::Local(id) => self.locals_mutated.insert(id.0); ,
    _ => {}   // ← &local[i], &local.field, &this.field tombent ici
},
```

**Impact réel** :

- Pour `local : HeapOwned<Array<i32, 4>>`, `&arr[i]` calcule un GEP à partir
  du pointeur stocké dans `arr`. Si on a marqué `arr` comme `Direct`,
  on lit le pointer SSA — fonctionne. Mais le `record_heap_ptr_dominator_stable`
  (codegen `stmt.rs::lower_variable_decl` ligne 293) cache ce pointer comme
  "dominator-stable", et un appel impur ailleurs invalide le cache via
  `clear_local_load_cache`. Pas de bug aujourd'hui sur ce sentier précis.

- Pour `local : Borrow<T>` ou `local : ArenaRef<T>` traversé par `&local.field`,
  on prend une adresse interne. Si l'ABI codegen attend un alloca (`Alloca`
  slot class), une absence d'alloca casse `lvalue_ptr` qui retournera
  `Err(internal_err)` — pas UB mais erreur de compile possible sur des
  patterns valides.

**Correction proposée** : étendre la branche `AddrOf` pour récursivement
peeler `Index`, `Field`, `SafeField`, `Deref` jusqu'à trouver le `Local`/`Param`
de base, et le marquer.

```rust
HirExprKind::AddrOf(inner) => {
    if let Some(root_id) = root_binding_of(&inner.kind) {
        match root_id {
            RootId::Param(id) => self.params_mutated.insert(id.0),
            RootId::Local(id) => self.locals_mutated.insert(id.0),
        };
    }
}
```

Avec un helper `root_binding_of` mutualisé dans `axle_hir::expr` (cf. § 5).

---

### 2.4 `lower_decls::on_impl_block` : fallback silencieux sur type inconnu

**Fichier** : `crates/axle_sema/src/hir_builder/passes/lower_decls.rs`
(lignes 136-167).

```rust
fn on_impl_block(&mut self, ctx, ..., b, span) {
    let class_type_id = ctx.naming.ids.lookup_type(&b.type_name);   // Option<TypeId>
    for m in &b.methods {
        ...
        let hf = if let Some(id) = class_type_id {
            function::convert_method(...)
        } else {
            function::convert(ctx, m, span)        // ← fallback silencieux
        };
        ctx.program.set_function(reserved, hf);
    }
}
```

`impl Foo { fn bar() {...} }` où `Foo` n'existe pas tombe dans `convert`
sans émettre de diagnostic — la méthode est convertie comme une free fn,
ses arguments ne reçoivent pas de `self`, et l'utilisateur reçoit plus tard
un E0002 au site d'appel sur le receveur, sans comprendre pourquoi.

**Correction proposée** :

```rust
let Some(class_type_id) = ctx.naming.ids.lookup_type(&b.type_name) else {
    ctx.err(SemanticError::undefined_type(&b.type_name, span));
    // continuer la lowering pour collecter d'autres erreurs sur les bodies
    for m in &b.methods {
        let hf = function::convert(ctx, m, span);
        ...
    }
    return;
};
```

Et factoriser la double recherche `lookup_type(&b.type_name)` (ligne 143
et ligne 170) en une seule variable locale.

---

### 2.5 `flow::walk_expr` : Block / Match / StructInit ignorés

**Fichier** : `crates/axle_sema/src/hir_builder/ownership/flow/walk.rs`
(lignes 289-298).

```rust
HirExprKind::StructInit(_)
| HirExprKind::ArrayInit(_)
| HirExprKind::ArrayRepeat { .. }
| HirExprKind::TupleInit(_) => {} // aggregate elements walked by escape, not flow
HirExprKind::Block(_) => {}            // expr-block — out of scope (sema rarely emits this)
HirExprKind::Match(_) => {}            // out of scope — pattern flow not modelled
```

Le commentaire affirme que les "aggregate elements [sont] walked by escape, not
flow", mais escape ne tracke ni les consume, ni les use-after-free. Donc :

```axle
fn f() : void {
    let p = new Box(0);
    free(p);
    let arr = [p];        // E0506 attendu — pas levé : tableau ignoré
}
```

Sample qui devrait produire E0506 — n'en produit pas aujourd'hui.

**Correction proposée** : recurser dans les éléments (pareil pour Match arms,
Block stmts), au moins pour appeler `check_readable` sur les `Local`/`Param`
sous-jacents. Ce sont des reads après tout.

Pour Block et Match, on peut déléguer à `walk_hir_block` / itérer les
arms — la logique de meet pour les match arms peut au moins être un join
linéaire des post-states.

---

### 2.6 `compile_hir_to_*` : passes IR / triple inconsistants

**Fichier** : `crates/axle_codegen/src/compiler.rs`.

| Méthode | Triple | run_ir_passes |
|---|---|---|
| `compile_hir_to_ir_str` | set après `compile_module` | ✓ |
| `compile_hir_to_binary` | délégué à `module_to_binary_with_cpu` | ✓ |
| `compile_hir_to_bitcode` | non set explicitement | ✓ |
| `compile_hir_to_bitcode_file` | hérite de `compile_hir_to_bitcode` | ✓ |
| `link_with_stdlib` | non set | **✗** |
| `merge_bitcodes` | non set | **✗** |

Inconsistance : `link_with_stdlib` (qui compile aussi du HIR utilisateur,
ligne 313 `compile_module(user_hir, ...)`) ne lance pas `run_ir_passes`. Le
chemin "user → linked-with-stdlib bitcode" produit donc du bitcode non
optimisé même quand `--O 3` est demandé.

**Correction proposée** : extraire un `compile_module_with_passes` qui
fait `compile_module` + `run_ir_passes`, et router toutes les méthodes
publiques par cette fonction. Le triple : laisser à `ProgramCodegen::new`
de set le triple (déjà fait via `set_triple(get_default_triple())` ligne
154), puis chaque méthode publique override seulement si `with_target`
fixait quelque chose.

---

## 3. Problèmes structurels (responsabilité, hiérarchie)

### 3.1 `LowerCtx` : god object

**Fichier** : `crates/axle_sema/src/hir_builder/ctx.rs::LowerCtx`.

Champs (16) classables en 4 axes orthogonaux :

```
LowerCtx
├─ A. SORTIE                                     ← écrit incrémentalement
│   ├─ program: HirProgram
│   └─ errors:  Vec<SemanticError>
├─ B. NAMING / SIGNATURES (lookup phase)         ← read-only après pass 1
│   ├─ naming: NamingCache { ids, sigs }
│   └─ stdlib_meta: StdlibMetadata
├─ C. ÉTAT PAR FONCTION (recyclé)                ← reset à begin_function
│   ├─ scope: ScopeEnv
│   ├─ current_locals: Vec<HirLocal>
│   ├─ current_class: Option<TypeId>
│   ├─ current_self_param: Option<ParamId>
│   ├─ bounds_scope: BoundsScope
│   ├─ next_local_id: u32
│   └─ next_param_id: u32
├─ D. CONFIG STATIQUE                             ← écrit une fois en construction
│   ├─ is_stdlib_module: bool
│   ├─ check_flow_ownership: bool
│   └─ inline_trivial: bool
└─  next_hir_node_id: u32                        ← global, pas per-function
```

Conséquences :

- Une pass lecture-seule (le walker `consume::check`) qui prend `&LowerCtx`
  voit aussi le `scope` et le `next_local_id` — pas pertinent.
- `save_function_state` / `restore_function_state` doit être tenu à jour
  manuellement (déjà déchargé sur `LowerFnCtx` RAII guard, OK).
- Le test "n'utilise que le naming" doit fabriquer un `LowerCtx::new()` complet
  alors qu'un `IdTable` + `SignatureTable` suffirait.

**Refactoring proposé** (§ 9 schéma) :

```
SemaPipeline
├─ NameTables   { ids: IdTable, sigs: SignatureTable }    ← phase 1 output
├─ ProgramSink  { program, errors, next_hir_node_id }     ← écriture incrémentale
├─ FnCtx        { scope, current_locals, current_class,   ← per-fn, resetable
│                 current_self_param, bounds_scope,
│                 next_local_id, next_param_id }
└─ Config       { is_stdlib_module, check_flow_ownership, ← read-only
                  inline_trivial, stdlib_meta }
```

Chaque pass prend `&NameTables`, `&Config`, et au choix `&mut ProgramSink` ±
`&mut FnCtx`. Plus aucun `&mut LowerCtx` ne passe par les API publiques de
`expr/`, `stmt/`, `function*`.

---

### 3.2 `NamingCache` : façade qui fuit

**Fichier** : `crates/axle_sema/src/hir_builder/tables.rs`.

```rust
pub struct NamingCache {
    pub ids: IdTable,
    pub sigs: SignatureTable,
}
```

Les champs `ids: IdTable` et `sigs: SignatureTable` sont `pub`, et leur
contenu est `pub(super)`. **Le pattern voulu** est : passer par les
setters/getters typés (`insert_function`, `lookup_type`, etc.) qui appliquent
la freeze guard. **Le pattern réel** est : ~12 sites contournent ces helpers.

Sites contre-exemples détectés :

| Fichier | Ligne | Forme du contournement |
|---|---:|---|
| `passes/preregister_ids.rs` | 256-259 | `ctx.naming.ids.globals_by_name.insert(...)` |
| `passes/mod.rs` | 149 | `ids.imports_by_name.get(alias)` (lecture, mais bypass `lookup_import`) |
| `passes/mod.rs` | 163 | `ids.imports_by_name.insert(...)` au lieu de `insert_import` |
| `passes/lower_decls.rs` | 146 | `ctx.naming.ids.functions_by_name.get(&key)` au lieu de `lookup_function` |
| `passes/lower_decls.rs` | 171 | `ctx.naming.sigs.method_tables.entry(type_id).or_default()` (acceptable mais directe) |
| `expr/scoped_path.rs` | 22 | `ctx.naming.ids.lookup_type(...)` ✓ (bon usage) |
| `stmt/mod.rs` | 155 | `nested.naming.ids.insert_function(...)` ✓ (avant freeze) |
| `hir_builder/types/mod.rs` | 212 | `self.ids.types_by_name.get(name)` au lieu de `lookup_type` |
| `hir_builder/types/mod.rs` | 213 | `self.sigs.class_type_ids.contains(&id)` au lieu de `is_class()` |

**Correction proposée** :

1. Rendre les deux champs `ids`/`sigs` `pub(super)` (pas `pub`).
2. Audit grep : tout `naming.ids.<HashMap_field>` → remplacer par typed getter/setter.
3. Ajouter les setters manquants (`SignatureTable::insert_method_entry`,
   `register_field_layout`).

---

### 3.3 Accès direct aux champs `pub(super)` qui contournent la freeze

Cf. § 3.2. La freeze guard `IdTable::frozen` est défaite par `imports_by_name.insert`
direct dans `passes/mod.rs::register_import_binding` (ligne 163). Aujourd'hui
ce site tourne avant freeze — pas de bug. Mais si demain un appelant de
`register_import_binding` est ajouté en post-freeze (par exemple dans un futur
`use` synthétisé après lowering), la guard ne se déclenchera pas. **Cassure
silencieuse**.

**Correction** : `IdTable::insert_import` doit être le seul point d'entrée.
La même logique vaut pour `globals_by_name` (`insert_global` existe, n'est
pas utilisé par `preregister_ids::on_variable`).

---

### 3.4 `is_trivial_leaf` dupliqué `sema` ↔ `codegen`

**Fichiers** :
- `crates/axle_sema/src/hir_builder/inline_trivial.rs` (lignes 92-107)
- `crates/axle_codegen/src/hir_codegen/inline_hint.rs` (lignes 72-87)

**Fonction commune** :

```rust
fn is_trivial_leaf(e: &HirExpr) -> bool {
    match &e.kind {
        IntLiteral | FloatLiteral | BoolLiteral | CharLiteral
        | Local | Param | This => true,
        Unary(u) => is_trivial_leaf(&u.operand),
        ArithBinary(ab) => is_trivial_leaf(&ab.lhs) && is_trivial_leaf(&ab.rhs),
        CmpBinary(cb) => ...,
        BitBinary(bb) => ...,
        _ => false,
    }
}
```

**Risque** : un dev ajoute un cas dans une copie et oublie l'autre — sema
inline mais codegen ne tag plus `alwaysinline`, ou inversement. Drift garanti.

**Correction** : déplacer cette fonction dans `axle_hir/src/expr.rs` (à
côté du `HirExpr` dont elle parle), avec un nom explicite :

```rust
// crates/axle_hir/src/expr.rs
impl HirExpr {
    /// True iff `self` is a side-effect-free arithmetic / read leaf
    /// over locals, params, literals, and `this`. Used by both:
    /// - sema's `inline_trivial` to decide if a callee body can be
    ///   substituted (purity gate),
    /// - codegen's `inline_hint` to decide if `alwaysinline` is safe.
    pub fn is_pure_arith_leaf(&self) -> bool { ... }
}
```

Et mettre à jour les deux callers pour pointer vers cette fonction unique.
Garantie : `+1` variant `HirExprKind` → tous les callers cassent à la
compilation.

---

### 3.5 `is_pointer_like` ↔ `is_directly_storable` divergents

**Fichiers** :
- `crates/axle_hir/src/ty.rs::HirType::is_pointer_like` (ligne 137)
- `crates/axle_sema/src/hir_builder/slot_class.rs::is_directly_storable` (ligne 103)

| Type | `is_pointer_like` | `is_directly_storable` |
|---|---|---|
| I8/I16/I32/I64/F32/F64/Bool/Char/Unit | ✗ | ✓ |
| String | ✗ | ✓ |
| HeapOwned/HeapShared/Borrow/ArenaRef | ✓ | ✓ |
| Nullable | ✗ | ✓ |
| Array { ... } | ✗ | ✗ |

Les deux concepts diffèrent, mais le commentaire de `is_directly_storable`
dit "pointer-like wrappers (HeapOwned, Borrow, etc.) whose value is just
an i8*". Si demain on retire `Nullable` de `is_directly_storable` (ce qui
est cohérent avec is_pointer_like), tous les tests passent — silencieusement
on aurait régressé.

**Correction proposée** : factoriser sous trois prédicats nommés explicitement
dans `axle_hir/src/ty.rs` :

```rust
impl HirType {
    /// One LLVM SSA value, no addressable storage required for the
    /// containing binding. Scalars + Pointer-shape wrappers + Nullable
    /// + String. Used by sema's `slot_class` to decide
    /// SlotClass::Direct vs Alloca.
    pub fn fits_in_ssa_value(&self) -> bool { ... }

    /// True for memory-aware pointer wrappers — HeapOwned, HeapShared,
    /// Borrow, ArenaRef. Used by codegen for heap-pointer cache eligibility.
    pub fn is_memory_pointer(&self) -> bool { ... }

    /// `Array { size: Static(_) }` or `Tuple` — needs an addressable
    /// alloca because indexing emits GEPs.
    pub fn requires_alloca_storage(&self) -> bool { ... }
}
```

Renommer pour qu'on sache *immédiatement* à quoi sert chaque prédicat.

---

### 3.6 `wrong_argument_count` mal classé dans `internal.rs`

**Fichier** : `crates/axle_sema/src/error/msg/internal.rs` (lignes 11-14).

```rust
def_error!(
    wrong_argument_count(expected: usize, found: usize) = E0006,
    "Wrong number of arguments: expected {expected}, found {found}"
);
```

C'est un diagnostic utilisateur (E0006), pas un bug interne. Doit être dans
`error/msg/types.rs` ou `error/msg/calls.rs` (créer si manquant). Le fichier
`internal.rs` doit ne contenir que `pre_pass_missing` / `internal_invariant`.

---

### 3.7 Rangement des fichiers : 5 propositions de déplacement

| Avant | Après | Raison |
|---|---|---|
| `axle_sema/src/error/msg/internal.rs::wrong_argument_count` | `axle_sema/src/error/msg/calls.rs` | E0006 est user-facing |
| `axle_sema/src/hir_builder/slot_class.rs::is_directly_storable` | `axle_hir/src/ty.rs::HirType::fits_in_ssa_value` | Même concept que `is_pointer_like` |
| `axle_sema/src/hir_builder/inline_trivial.rs::is_trivial_leaf` + `axle_codegen/src/hir_codegen/inline_hint.rs::is_trivial_leaf` | `axle_hir/src/expr.rs::HirExpr::is_pure_arith_leaf` | Fusion (cf. § 3.4) |
| `axle_sema/src/hir_builder/may_throw.rs` | `axle_sema/src/hir_builder/passes/may_throw.rs` ou créer un dossier `analyses/` | C'est une analyse globale post-lowering, pas du `hir_builder` proprement dit |
| `axle_codegen/src/hir_codegen/srem_abs_peephole.rs` | `axle_codegen/src/hir_codegen/peepholes/srem_abs.rs` | Préparer l'arrivée d'autres peepholes (renommage cohérent) |

Et créer un sous-dossier `axle_sema/src/hir_builder/analyses/` pour héberger
toutes les passes structurelles non-lowering (analogue à `passes/` mais en
phase 2) :

```
axle_sema/src/hir_builder/
├── passes/                        ← phase 1 (decl visitors)
│   ├── preregister_ids.rs
│   ├── preregister_signatures.rs
│   └── lower_decls.rs
├── analyses/                      ← phase 2 (HirVisit walkers, NEW)
│   ├── const_fold.rs              ← actuellement à racine
│   ├── escape/                    ← déjà en sous-dossier
│   ├── ownership/                 ← déjà en sous-dossier
│   ├── exception_check.rs         ← actuellement à racine
│   ├── flow/                      ← déjà en sous-dossier
│   ├── range_check.rs             ← actuellement à racine
│   ├── return_type.rs             ← actuellement à racine
│   ├── slot_class.rs              ← actuellement à racine
│   ├── may_throw.rs               ← actuellement à racine
│   └── inline_trivial.rs          ← actuellement à racine
└── ...
```

Bénéfices :
- "tout sous `analyses/` est read-only sur la structure HIR (sauf inline_trivial
  + slot_class + escape qui annotent ou réécrivent)" — rule typeable.
- Le `mod.rs` du `hir_builder` n'a plus 25 modules à lister, juste 4-5
  (passes, analyses, expr, stmt, …).

---

## 4. Problèmes algorithmiques / performance

### 4.1 `may_throw::compute` : O(N²·D) au lieu d'O(N+E)

**Fichier** : `crates/axle_sema/src/hir_builder/may_throw.rs::compute`.

```rust
loop {
    let mut changed = false;
    for f in &program.functions {
        if set.contains(&f.id) { continue; }
        if calls_any_in_set(&f.body, &set, &ctor_lookup) {
            set.insert(f.id);
            changed = true;
        }
    }
    if !changed { break; }
}
```

Chaque itération : `O(N)` fonctions × `O(body_size)` walk = `O(B)` total.
`D` itérations pour converger en profondeur de la chaîne d'appels. Pour des
programmes typiques, `D = 3-5`, donc `3-5×B` — aujourd'hui acceptable.

**Mais** : un programme pathologique avec une chaîne d'appels A→B→C→…→Z
où Z est l'unique throw force `D = 26` itérations, chacune relisant tous les
bodies. Les builds CI sur stdlib (centaines de fonctions) commencent à le
sentir.

**Correction proposée** : worklist sur le **graphe d'appels inversé**.

```rust
fn compute(program: &mut HirProgram) {
    // Pass 1 — extraire pour chaque fid son ensemble de callees (statiques)
    //          + flag "throws directly" (throws clause non vide ou body Throw).
    let mut callees : Vec<HashSet<FunctionId>> = ...;
    let mut throws_self : HashSet<FunctionId> = ...;

    // Pass 2 — graphe inversé : pour chaque fid, qui m'appelle ?
    let mut callers : HashMap<FunctionId, Vec<FunctionId>> = ...;

    // Worklist : seed avec les fns qui throwent par elles-mêmes.
    let mut set : HashSet<FunctionId> = throws_self.clone();
    let mut work : VecDeque<FunctionId> = throws_self.into_iter().collect();
    while let Some(id) = work.pop_front() {
        for caller in callers.get(&id).into_iter().flatten() {
            if set.insert(*caller) {
                work.push_back(*caller);
            }
        }
    }
    program.may_throw = set;
}
```

Complexité : `O(N + E)` où `E` = nombre d'arêtes (call sites × callee distincts).
Pas de re-walk des bodies.

Implication pour la correction des bugs : si demain on enrichit `may_throw`
avec `Method` targets, le shape "graphe inversé" rend l'extension naturelle
(une arête par méthode résolue).

---

### 4.2 `TypeIndices::compute` calculé deux fois

**Fichiers** :
- `crates/axle_sema/src/hir_builder/may_throw.rs` ligne 44 (sema-side)
- `crates/axle_codegen/src/hir_codegen/ctx/program_codegen.rs::compile` ligne 696 (codegen-side)

`TypeIndices::compute(hir)` est calculé une fois en sema (uniquement pour
extraire les ctors), une fois en codegen (pour `class_defs` / `class_bases`).
Walks complets du `HirProgram`.

**Correction proposée** :
1. Calculer `TypeIndices` une fois et le stocker sur `HirProgram` (champ
   `pub indices: TypeIndices` ou `pub fn indices(&self) -> &TypeIndices`
   avec `OnceCell`).
2. Sema utilise `program.indices()` ; codegen aussi.
3. Si demain une pass mute `program.types`, invalider via `program.invalidate_indices()`.

Ou plus simplement, ne pas en avoir besoin côté sema : au moment où
`may_throw::compute` tourne, `program.types` est figé. Une simple boucle
locale qui collecte `(TypeId → ctor FunctionId)` suffit, sans appeler
`TypeIndices::compute` en entier.

```rust
fn collect_ctor_lookup(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    program.types.iter().filter_map(|(id, def)| match def {
        HirTypeDef::Class { name, .. } => {
            let ctor_name = naming::ctor_of(name);
            program.functions.iter()
                .find(|f| f.name == ctor_name)
                .map(|f| (*id, f.id))
        }
        _ => None,
    }).collect()
}
```

(Cette mini-fonction reste cohérente avec le découpage : chaque analyse
calcule juste ce dont elle a besoin.)

---

### 4.3 `resolve_return_type` Method : scan O(N) du method_table

**Fichier** : `crates/axle_sema/src/hir_builder/expr/calls.rs::resolve_return_type`
(lignes 172-179).

```rust
HirCallTarget::Method { class, method } => ctx
    .naming.sigs.method_tables.get(class)
    .and_then(|table| table.values().find(|entry| entry.method == *method))
    //                              └─── O(N) scan
    .map(|entry| fn_return_type(ctx, entry.function))
    .unwrap_or(HirType::Unit),
```

`method_tables: HashMap<TypeId, HashMap<String, MethodEntry>>` — mais le
lookup ici se fait par `MethodId`, pas par nom. La structure est mal
choisie pour cet accès.

**Correction proposée** : ajouter un index parallèle `method_id_to_function:
HashMap<TypeId, Vec<FunctionId>>` indexé par `MethodId.0`. Coût : un Vec
par classe, lookup O(1). Ou stocker directement la table comme `Vec<MethodEntry>`
dans `axle_hir::HirTypeDef::Class.methods` et indexer par MethodId — c'est
**déjà la forme** dans le HIR (`HirTypeDef::Class { methods: Vec<FunctionId>, .. }`).

Donc la correction simple : passer par `program.type_def(class)` et indexer
le Vec :

```rust
HirCallTarget::Method { class, method } => {
    match ctx.program.type_def(*class) {
        HirTypeDef::Class { methods, .. } => methods
            .get(method.0 as usize)
            .map(|fid| fn_return_type(ctx, *fid))
            .unwrap_or(HirType::Unit),
        _ => HirType::Unit,
    }
}
```

`O(1)` strict. Et même chose côté codegen `resolve_method` (qui le fait
déjà bien — exemple à imiter).

---

### 4.4 Détecteurs sans court-circuit

**Fichiers** :
- `crates/axle_codegen/src/hir_codegen/functions/arena_reset.rs::function_body_uses_arena`
- `crates/axle_sema/src/hir_builder/may_throw.rs::ThrowFinder`
- (par symétrie) `CallScanner` dans le même fichier

Le pattern :

```rust
struct Detector { found: bool }
impl HirVisit for Detector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
            self.found = true;
        }
        walk_hir_expr(self, expr);  // ← continue à walker même si found
    }
}
```

Le `HirVisit` trait n'a pas de mécanisme de bail-out. Walk continue
même après `self.found = true`. Pour des bodies de 10k expressions, gaspillage.

**Correction proposée** : ajouter un check au début :

```rust
fn visit_expr(&mut self, expr: &HirExpr) {
    if self.found { return; }
    if matches!(expr.kind, HirExprKind::ArenaAlloc(_)) {
        self.found = true;
        return;
    }
    walk_hir_expr(self, expr);
}
```

Et factoriser ce pattern récurrent en un helper `axle_hir::visitor::FoundFlag`
ou un trait dérivé `EarlyReturnVisit`.

---

### 4.5 `IdTable::contains_type_id` : O(N) inutile

**Fichier** : `crates/axle_sema/src/hir_builder/tables.rs::IdTable::contains_type_id`
(lignes 186-188).

```rust
pub fn contains_type_id(&self, id: TypeId) -> bool {
    self.types_by_name.values().any(|tid| *tid == id)
}
```

`O(N)` sur le nombre de types. Appelé par `access::is_field_visible_here`
(check récurrent à chaque accès `obj.field`).

**Correction proposée** : `id.0 < program.types.len()` est un test équivalent
si on garantit que `program.types[i].0 == TypeId::new(i)` (invariant déjà
respecté par `push_type`). On peut donc simplement bypasser cette méthode.

Ou stocker un `HashSet<TypeId>` qu'on remplit en parallèle de `types_by_name`.

---

### 4.6 `try_inline_call` : 2 ids alloués au lieu de 1

**Fichier** : `crates/axle_sema/src/hir_builder/inline_trivial.rs::try_inline_call`
(lignes 140-161).

```rust
let inlined = substitute_params(body, &call.args, next_node_id);
//   substitute_params -> renumber_in_place : alloue un id pour la racine
expr.kind = inlined.kind;
expr.id = HirNodeId::new(*next_node_id);
*next_node_id += 1;
//   ← un 2e id pour le même node
```

`substitute_params` retourne un `HirExpr` complet (id + kind + ty). Ensuite
on conserve `expr.id` ancien à zéro mais on ré-alloue un id frais. La racine
de `inlined.id` est jetée. `+1` id consommé sans raison.

**Correction proposée** :

```rust
let inlined = substitute_params(body, &call.args, next_node_id);
expr.id = inlined.id;
expr.kind = inlined.kind;
expr.ty = inlined.ty;        // ← bonus correctness : utiliser le ty de l'inlined
                              // sinon expr.ty (du Call) reste, qui est
                              // déjà cohérent (return type), mais sécurité +
```

(Pas de bug d'IR, juste du gaspillage d'IDs.)

---

## 5. Doublons de code / helpers manquants

| # | Doublon | Localisation | Helper proposé | Lieu |
|---|---|---|---|---|
| 1 | `is_trivial_leaf` | sema `inline_trivial.rs` + codegen `inline_hint.rs` | `HirExpr::is_pure_arith_leaf` | `axle_hir::expr` |
| 2 | "peel pointer wrapper" via `match HeapOwned/HeapShared/Borrow/ArenaRef` | `exception_check::type_name`, codegen `exceptions::static_class_id`, `escape::collector::mark_if_heap`, `assignability::*` | `HirType::peel_pointer` (existe !) — utiliser systématiquement | `axle_hir::ty` |
| 3 | "find root binding behind addr/field/index" | `slot_class`, `flow::diagnostics::key_of`, `escape::mark_if_heap` (partiellement) | `HirExpr::root_binding(&self) -> Option<RootBinding>` | `axle_hir::expr` |
| 4 | "is HeapAlloc / StackAlloc / SharedAlloc / ArenaAlloc" | `escape::collector`, `flow::walk` | `HirExprKind::is_allocation()` | `axle_hir::expr` |
| 5 | "fresh HirNodeId allocation" | `LowerCtx::alloc_hir_node_id` (sema) + `inline_trivial::renumber_in_place` (sema) + `HirProgram::next_node_id` (post-sema) | unifier sous un trait `NodeIdAllocator` | `axle_hir::ids` |
| 6 | Détection "function body utilise X" | `arena_reset::function_body_uses_arena`, `may_throw::contains_direct_throw`, `may_throw::calls_any_in_set` | macro `body_contains!(pattern => action)` ou helper `walk_until` | `axle_hir::visitor` |
| 7 | "lookup or-error pattern" | `lookup_type_or_err`, `lookup_function_or_err`, futur `lookup_global_or_err` | générer via macro `lookup_*_or_err!` | `LowerCtx` impl |
| 8 | "match on HirCallTarget cas par cas" | `calls.rs::resolve_return_type`, `may_throw::CallScanner`, codegen `calls::lower_call` | trait `HirCallTarget::dispatch<T>` ou typed fn pointer table | `axle_hir::expr` |
| 9 | "build_alloca + store + load roundtrip pour params" | `bind_params.rs::Alloca` arm + `lvalue_ptr` + `cached_local_load` | déjà partiellement extrait, mais 4 autres sites font le même pattern manuellement | `slot::ParamSlot` méthode |

Ces 9 doublons sont la principale source de drift potentiel. Chacun mérite
un PR de consolidation.

---

## 6. Constantes hardcodées et messages d'erreur

### 6.1 Bonne pratique déjà en place

- `axle_codegen/src/labels.rs` — 60+ constantes LLVM.
- `axle_common::abi::symbol` — symboles runtime.
- `axle_common::abi::fn_name` — `MAIN`, etc.
- `axle_codegen/src/error/msg/*.rs` — messages d'erreur sans inline.

### 6.2 À déplacer dans des constantes

| Site | Valeur en clair | Constante proposée |
|---|---|---|
| `flow/walk.rs::MAX_LOOP_ITERS` | `8` | OK déjà nommée, mais à exporter + commenter sa justification (lattice à 6 états) |
| `escape/collector.rs::CalleeOwnershipMap` | `Vec<Vec<OwnershipKind>>` | rester typé mais ajouter un alias dédié `CalleeParamOwnership` |
| `axle_runtime/arena.rs::CHUNK_SIZE` | `64 * 1024` | OK déjà constante |
| `axle_runtime/arena.rs::ALIGN` | `16` | OK déjà constante |
| `compiler.rs::Compiler::merge_bitcodes` ligne 337 | `format!("merge-input-{}", idx)` | `LL_MERGE_INPUT_PREFIX` dans labels.rs |
| `program_codegen.rs::reset_per_function_state` doc says "i8 0" | `i8` placeholder pour Unit | constante `UNIT_PLACEHOLDER_BIT_WIDTH = 8` ou méthode dédiée OK |
| `exceptions.rs::route_throw_to_try_scope` ligne 114 | `class_id.unwrap_or(u32::MAX)` | constante `INVALID_CLASS_ID: u32 = u32::MAX` |
| `exceptions.rs::emit_post_call_unwind_check` ligne 246 | `"post_call.unwind"` / `"post_call.cont"` | dans `labels.rs` (`LL_POST_CALL_UNWIND` / `LL_POST_CALL_CONT`) |
| `slot.rs::ParamSlot::as_alloca` err msg | `"attempted to take the address of (or write through) a Direct param ..."` | dans `error/msg/invariants.rs` |

### 6.3 Messages d'erreur sema "internes" mal placés

`error/msg/internal.rs` héberge `wrong_argument_count` (E0006, user-facing).
À déplacer (cf. § 3.6).

---

## 7. Code mort à supprimer

### 7.1 `CodegenError` — variants jamais instanciés

Grep `grep -rn 'CodegenError::<Variant>' axle_codegen/src` (hors error/mod.rs) :

- `UnknownType` — 0 instanciation
- `UndefinedVariable` — 0
- `UndefinedFunction` — 0
- `TypeMismatch` — 0
- `InvalidMemoryOperation` — 0
- `InvalidDereference` — 0
- `VoidValueExpected` — 0
- `TypeMappingError` — 0

**8 variants morts**. `CodegenError` ne doit garder que :

```rust
pub enum CodegenError {
    LlvmError { message: String },
    EmitError { message: String },
    Internal { message: String },
    Unsupported { feature: String },
    RuntimeLibNotFound { lib_name: String, searched: String },
}
```

Plus simple, plus fidèle à la réalité. La méthode `span()` peut être
supprimée (aucun variant ne porte de span aujourd'hui dans le set utile
sauf si on en rajoute via `Internal { span: Option<Span>, ... }` — à
faire dans un PR séparé).

### 7.2 Helpers `def_error!` non appelés

Audit séparé recommandé via `cargo +nightly rustc -- -W dead_code` pour
identifier les `pub def_error!(...)` sans caller. (Pas exhaustivement gréppé ici.)

### 7.3 `KindTemplate::Free` constructor jamais utilisé

`function_builder.rs` ligne 41 : `#[allow(dead_code)] enum KindTemplate { Free, ... }`.
`Free` n'est jamais construit explicitement (c'est le default), c'est seulement
le pattern catch-all dans le match. Le `#[allow(dead_code)]` cache un signal.
À nettoyer.

---

## 8. Fichiers trop longs à découper

Métriques (en LOC, hors tests) :

| Fichier | LOC | Découpage proposé |
|---|---:|---|
| `axle_codegen/src/hir_codegen/ctx/program_codegen.rs` | ~720 | 4 sous-modules : `caches.rs` (heap_ptr/local_load/gep/arith), `runtime_decl.rs` (declare_runtime_fn + apply_purity_attrs), `resolve.rs` (resolve_function/resolve_method), `lifecycle.rs` (compile pass + reset/freeze) |
| `axle_codegen/src/hir_codegen/exceptions.rs` | 542 | 3 fichiers : `throw.rs` (throw_stmt + emit_runtime_throw + emit_runtime_stash), `try_catch.rs` (try_catch_stmt + TryCatchLayout + 4 phases), `unwind.rs` (emit_post_call_unwind_check + emit_unwind_terminator + emit_unwind_propagation + rethrow_exception) |
| `axle_sema/src/hir_builder/inline_trivial.rs` | 456 (incl. tests) | OK |
| `axle_sema/src/hir_builder/ownership/flow/walk.rs` | 300 | 2 fichiers : `walk_stmt.rs`, `walk_expr.rs` |
| `axle_sema/src/hir_builder/ctx.rs` | 580 | Conséquence du § 3.1 : éclater en `program_sink.rs`, `fn_ctx.rs`, `pipeline.rs` |
| `axle_codegen/src/hir_codegen/loops/idiom.rs` | 16K | Investigation requise (peeholes loops idiom) |

---

## 9. Architecture cible — schémas ASCII

### 9.1 Pipeline sema (cible)

```
┌─────────────────────────────────────────────────────────────────────┐
│                       analyze_with_opts(ast, opts)                  │
└─────────────────────────────────┬───────────────────────────────────┘
                                  │
                                  ▼
                   ┌─────────────────────────────┐
                   │   SemaPipeline::run         │   (nouveau orchestrateur)
                   └─────────────┬───────────────┘
                                 │
                ┌────────────────┼────────────────┐
                │                │                │
                ▼                ▼                ▼
          ┌─────────┐      ┌──────────┐    ┌─────────────┐
          │ Phase 0 │      │ Phase 1  │    │ Phase 2     │
          │ Synth   │      │ Decl     │    │ Analyses    │
          │ stdlib  │      │ visitors │    │ (HirVisit)  │
          └────┬────┘      └────┬─────┘    └──────┬──────┘
               │                │                  │
               ▼                ▼                  ▼
       synthesize_prelude    preregister_ids   const_fold
       synthesize_imports    preregister_sigs  escape::promote
                             lower_decls       ownership::check
                                  │            exception_check
                              FREEZE           flow::check
                              IdTable          return_type::check
                                               range_check
                                               inline_trivial
                                               slot_class::annotate
                                               may_throw::compute
                                  │
                                  ▼
                            ┌──────────┐
                            │ HirProgram│  (sortie immutable)
                            └──────────┘

LÉGENDE :
  ─────  flux de données (HIR mutable jusqu'au freeze)
  ─►     appel direct
  FREEZE point de gel : IdTable n'accepte plus d'insert
```

### 9.2 Découpage de l'état (LowerCtx → 4 structs)

```
┌──────────────────────────────────────────────────────────────────────┐
│                          AVANT (LowerCtx, god object)                 │
└──────────────────────────────────────────────────────────────────────┘
              ┌────────────────────────────────────┐
              │ LowerCtx                           │
              │  ├ program  ← mutable              │
              │  ├ errors   ← mutable              │
              │  ├ scope    ← reset/fn             │
              │  ├ naming   ← read after pass1     │
              │  ├ stdlib_meta ← read              │
              │  ├ next_*_id (×3) ← mutable        │
              │  ├ current_class ← per-fn          │
              │  ├ current_self_param ← per-fn     │
              │  ├ bounds_scope ← per-fn           │
              │  ├ is_stdlib_module ← const        │
              │  ├ check_flow_ownership ← const    │
              │  └ inline_trivial ← const          │
              └────────────────────────────────────┘
                          ↑
                          │ tout le monde prend &mut LowerCtx

┌──────────────────────────────────────────────────────────────────────┐
│                          APRÈS (4 structs typées)                     │
└──────────────────────────────────────────────────────────────────────┘

   ┌──────────────────┐    ┌──────────────────┐
   │  NameTables      │    │  Config          │
   │   ids: IdTable   │    │   is_stdlib_mod  │  read-only
   │   sigs: SigTable │    │   inline_trivial │  for Phase 2
   └────────┬─────────┘    │   stdlib_meta    │
            │              └──────────────────┘
            │ pass 1 fills
            ▼
   ┌──────────────────┐
   │  ProgramSink     │
   │   program        │   ◄────── ProgramSink::push_function/push_type
   │   errors         │   ◄────── ProgramSink::err
   │   next_node_id   │
   └────────┬─────────┘
            │
            │ scope.lookup, declare etc
            ▼
   ┌──────────────────┐
   │  FnCtx           │   per-function reset/snapshot
   │   scope          │   begin_function / end_function
   │   current_locals │   save_state / restore_state
   │   current_class  │
   │   current_self_param
   │   bounds_scope   │
   │   next_local_id  │
   │   next_param_id  │
   └──────────────────┘

   Signatures de pass typiques :

     fn preregister_ids(
         names: &mut NameTables,
         sink: &mut ProgramSink,
         cfg: &Config,
         ast: &Program,
     );

     fn convert(
         decl: &FunctionDecl,
         names: &NameTables,         ← lecture seule en Phase 1+
         cfg: &Config,
         sink: &mut ProgramSink,
         fnctx: &mut FnCtx,
     ) -> HirFunction;

   Avantage clé : un walker read-only (consume::check) ne prend que
   `&NameTables` + `&HirProgram` + `&mut Vec<SemanticError>`, jamais FnCtx.
   Le compilateur empêche les pass de muter ce qu'elles ne devraient pas.
```

### 9.3 Pipeline codegen (réorganisé)

```
                 compile_hir_to_module_with_meta(hir, ctx, name, meta)
                                  │
                                  ▼
                   ┌─────────────────────────────┐
                   │   ProgramCodegen::new       │
                   │   - context init            │
                   │   - module + builder        │
                   │   - type_mapper             │
                   │   - empty caches            │
                   └────────────┬────────────────┘
                                │
                                ▼
                   ┌─────────────────────────────┐
                   │   ProgramCodegen::compile   │
                   └────┬────────────────────────┘
                        │
            ┌───────────┼────────────┬───────────┐
            ▼           ▼            ▼           ▼
       Pass 0       Pass 1      indices       Pass 2
       (types)      (sigs)      (compute)     (bodies)
       decl_types   functions   TypeIndices   functions::
       ::declare_   ::declare    ::compute    emit_body(per fn)
       all                        │
                                  ▼
                            FREEZE functions
                            (mcg.functions_frozen = true)

   Sub-étapes de emit_body (per fn) :

      emit_body(fn)
         ├─ create entry BB
         ├─ EmitFnCtx::new(cg)     ← reset per-fn state
         ├─ set current_this/class
         ├─ snapshot slot classes
         ├─ pre-scan body for ArenaAlloc → uses_arena flag
         ├─ bind_parameters
         ├─ defer_stack.push([])
         ├─ stmt::lower_block(body)  OR  lower_body(tail-as-return)
         ├─ if !terminated: emit_default_return
         ├─ defer_stack.pop()
         ├─ assert_per_function_state_clean (debug only)
         └─ EmitFnCtx::drop  ← reset_per_function_state
```

### 9.4 Cleanup chain canonique (à durcir post-bug 2.2)

```
                           emit_function_exit(reason)
                              │ (façade unique)
                              ▼
                  ┌────────────────────────┐
                  │ 1. emit_pending_       │   ← walks cleanup_stack frames
                  │    cleanups (LIFO)     │     (synchronized unlocks etc)
                  └───────────┬────────────┘
                              ▼
                  ┌────────────────────────┐
                  │ 2. flush_pending_      │   ← LIFO defer execution
                  │    defers              │     (axle_runtime::* free etc)
                  └───────────┬────────────┘
                              ▼
                  ┌────────────────────────┐
                  │ 3. emit_arena_reset    │   ← if function_uses_arena
                  │    _if_used            │
                  └───────────┬────────────┘
                              ▼
                  ┌────────────────────────┐
                  │ 4. emit terminator     │   ← ret val | unreachable | ret void
                  │    (per ExitReason)    │
                  └────────────────────────┘

   Tout `lower_return`, `throw_stmt` (abort path), `rethrow_exception` (no
   outer try), et `emit_post_call_unwind_check` (no try-scope branch)
   passent par cette façade. AUCUN site n'écrit ces 4 étapes manuellement.
   Bug 2.2 disparaît par construction.
```

### 9.5 Caches codegen (clarification)

```
            ┌─────────────────────────┐
            │  Per-block caches       │   reset on block change
            │   - local_load_cache    │   (rotate_caches_for_current_block)
            │   - heap_ptr_cache      │
            │   - gep_cache           │
            │   - gep_value_cache     │
            │   - arith_cache         │
            └────────────┬────────────┘
                         │ block change ?
                         ▼
                    ┌─────────┐
                    │ rotate  │
                    └─────────┘

            ┌─────────────────────────┐
            │  Function-scoped caches │   survive across blocks
            │   - heap_ptr_cache_fn   │   (only entry-block defs)
            └────────────┬────────────┘
                         │ alias-leak event ? (call w/ ptrs, &local)
                         ▼
                    ┌─────────────┐
                    │ clear_local │
                    │ _load_cache │   ← drops both per-block AND fn-scoped
                    └─────────────┘
```

---

## 10. Plan algorithmique complet (arbre d'appel)

> Cible : tout cas est traité explicitement, pas de match wildcard, pas
> de fallback silencieux. Chaque fonction est un point unique de
> responsabilité avec une intention claire dans son nom.

### 10.1 Sema — Phase 1 (decl visitors)

```
build_with_ctx(ast, ctx)
│
├─ synthesize_prelude(ctx)
│    │
│    └─ for name in ctx.config.stdlib_meta.prelude.free_functions :
│        └─ stdlib_class::synthesize(ctx, name, span)
│
├─ synthesize_imports(ctx, ast)
│    │
│    └─ for decl in ast.declarations where DeclKind::Use :
│         └─ walk_use_tree(tree, span, |leaf| stdlib_class::synthesize(ctx, leaf, span))
│
├─ passes::preregister_ids(ctx, ast)            ← RegisterVisitor
│    │
│    └─ for decl in ast.declarations (filtered, non-synthetic) :
│         ├─ on_function   : reg_fn  + push placeholder
│         ├─ on_struct     : reg_type
│         ├─ on_class      : reg_type + reg_fn(ctor/dtor/methods)
│         ├─ on_interface  : reg_type
│         ├─ on_enum       : reg_type
│         ├─ on_type_alias : reg_type
│         ├─ on_impl_block : reg_fn(method) per item
│         ├─ on_use        : register_import_binding (dedupe)
│         └─ on_variable   : push HirGlobal + insert_global (typed)
│
├─ passes::preregister_signatures(ctx, ast)     ← SignatureVisitor
│    │
│    └─ for decl in ast.declarations :
│         └─ for each fn-shape : resolve return_type + param tys + throws
│             → write into program.functions[fid]
│
├─ passes::lower_declarations(ctx, ast)         ← LowerVisitor
│    │
│    └─ for decl :
│         ├─ on_function   : function::convert        → set_function(fid)
│         ├─ on_struct     : type_def::struct_def     → push_type
│         ├─ on_class      : type_def::class_def      → push_type
│         │                   + per ClassMember :
│         │                       ├─ Method      : convert_method      → set_function
│         │                       ├─ Constructor : convert_constructor → set_function
│         │                       ├─ Destructor  : convert_destructor  → set_function
│         │                       └─ Field       : (already on TypeDef)
│         ├─ on_impl_block : RESOLVE_OR_ERR(class) →
│         │                   convert_method per item OR convert (free) only
│         │                   if class resolved AND target says "free fn"
│         ├─ on_interface  : type_def::interface_def  → push_type
│         ├─ on_enum       : type_def::enum_def       → push_type
│         ├─ on_type_alias : type_def::alias_def      → push_type
│         └─ (on_use, on_variable handled in earlier passes)
│
├─ ctx.naming.ids.freeze()                       ← invariant gate
├─ ctx.program.next_node_id = ctx.next_hir_node_id()
│
├─ if ctx.errors.is_empty() :
│    │
│    ▼  Phase 2 — analyses
```

### 10.2 Sema — Phase 2 (HirVisit analyses)

```
Phase 2 (séquentielle, chaque analyse complète avant la suivante)
│
├─ const_fold::fold_program(&mut program)
│    │
│    └─ for fn / lambda body :
│         walk_hir_block_mut(folder, body)
│         folder.visit_expr(&mut e):
│             match arith over IntLit/FloatLit → constant compute
│             else: walk_hir_expr_mut (recurse)
│
├─ escape::promote_stack_allocations(&mut program)
│    │
│    ├─ build CalleeOwnershipMap
│    │
│    └─ for each fn / lambda :
│         ├─ collect_escaped_block(body, callee_map) → HashSet<HirNodeId>
│         │   └─ EscapeCollector visits :
│         │       - Return / Throw / SuperCall args
│         │       - Call args (filtered by callee param ownership)
│         │       - Allocation init args (escapes through ctor)
│         │       - StructInit fields
│         │       - Aggregate elements (Array/Tuple/Repeat)
│         │       - Field/Compound writes (target = Field)
│         │       - Spawn / Ternary / If branches
│         │       - TryResources init
│         │       - **NEW**: Local read whose origin is HeapAlloc (bug 2.1 fix)
│         │
│         └─ StackPromoter (HirVisitMut) rewrites HeapAlloc → StackAlloc
│             pour tout id ∉ escaped set
│
├─ ownership::check(&program, errors, check_flow)
│    │
│    └─ for each fn (skip is_native) :
│         ├─ consume::check_function   → E0280
│         ├─ mutate::check_function    → E0281
│         └─ if check_flow :
│             flow::check_function     → E0501..E0508
│             ├─ seed_params(state)
│             ├─ walk::walk_block(block, state)
│             │   ├─ walk_stmt :
│             │   │   ├─ VariableDecl  → set Local LiveOwned
│             │   │   ├─ Free          → set target Dropped
│             │   │   ├─ If/While/...  → walk_loop_body_fixpoint (max 8) + meet
│             │   │   ├─ Switch        → walk_switch_branches + meet
│             │   │   ├─ TryCatch/Sync/... → no-op (out of scope, documented)
│             │   │   └─ ...
│             │   └─ walk_expr :
│             │       ├─ Local/Param   → check_readable
│             │       ├─ Call          → walk args, apply_call_consume
│             │       ├─ Assign/Compound/IncDec → walk value, apply_lvalue_write
│             │       ├─ RefcountInc/Dec → tally
│             │       ├─ Field/Index   → walk receiver
│             │       ├─ ArithBinary/.../Cast → walk children
│             │       ├─ If/Ternary    → branch + meet
│             │       └─ **NEW** StructInit/ArrayInit/Block/Match → recurse for reads
│             └─ emit_refcount_imbalance
│
├─ exception_check::check(&program, errors)
│    │
│    └─ for each fn :
│         ├─ build own throws set
│         ├─ ExceptionVisitor (catch_stack stack-of-set) visits body :
│         │   ├─ stmt: TryCatch → push, walk try + catches, pop
│         │   └─ expr: Call(Function(fid)) → check callee.throws coverage
│         │
│         └─ emit E0005 if a throws is uncovered
│
├─ flow::check(&program, errors)
│    │
│    ├─ flow::bare_return::check       → E0009 sur return None dans non-Unit
│    ├─ flow::bool_condition::check    → E0001 sur cond non-Bool
│    ├─ flow::break_continue::check    → E0008 / E0013
│    └─ flow::reachable_return::check  → E0001 sur fn manquant un return
│
├─ return_type::check(&program, errors)
│    │
│    └─ E0001 / E0009 sur Return(Some(e)) avec e.ty incompatible
│
├─ range_check::check(&program, errors)
│    │
│    └─ E0517 sur for-of dont l'itérable n'est pas un Range
│
├─ if config.inline_trivial :
│    inline_trivial::run(&mut program)
│    │
│    ├─ collect trivial_bodies HashMap<FunctionId, &HirExpr>
│    │   où trivial_return_expr(f) = Some(e) AND HirExpr::is_pure_arith_leaf
│    │
│    └─ TrivialInliner (HirVisitMut) :
│         visit_expr :
│             ├─ Spawn(Call(...)) : ne pas inliner le Call interne, walk args only
│             ├─ Recurse children (walk_hir_expr_mut)
│             └─ try_inline_call :
│                 if expr is Call(Function(fid)) AND fid in trivial_bodies
│                 AND every arg is_pure_arith_leaf :
│                     replace expr with substitute_params(body, args, &mut next_id)
│
├─ slot_class::run(&mut program)                 ← annotateur, doit run après inline
│    │
│    └─ for each fn / lambda :
│         ├─ MutationVisitor::visit_expr :
│         │   ├─ Assign / Compound / IncDec target → mark mutated
│         │   ├─ AddrOf(inner) :
│         │   │   ├─ direct Param/Local → mark
│         │   │   └─ **NEW**: peel Index/Field/SafeField/Deref to root → mark
│         │   └─ recurse
│         ├─ apply_params : Direct si !mutated, Alloca sinon
│         └─ apply_locals : Direct si !mutated AND fits_in_ssa_value, Alloca sinon
│
├─ may_throw::compute(&mut program)              ← après inline + slot_class
│    │
│    ├─ pass 1 : seed (throws clause non vide, body contains Throw, is_native)
│    ├─ pass 2 : build callees graph (for/each fn)
│    ├─ pass 3 : reverse it → callers map
│    └─ pass 4 : worklist BFS depth from seeds → set converged
│
└─ #[cfg(debug)] :
    ├─ program.assert_well_formed()
    └─ program.validate_references()

→ return Ok(program) | Err(errors)
```

### 10.3 Codegen — pipeline (cible)

```
compile_hir_to_module_with_meta(hir, ctx, name, meta)
│
└─ ProgramCodegen::new(ctx, name, meta, hir)?
    │
    ├─ Target::initialize_native
    ├─ create module / builder / type_mapper
    └─ default state (empty caches, no functions)

ProgramCodegen::compile(hir)
│
├─ Pass 0 — declare user types
│   decl_types::declare_all(self, hir)
│       └─ topo sort types, declare LLVM struct per Class/Struct
│
├─ Pass 1 — declare every function signature
│   for f in hir.functions :
│       functions::declare(self, f)
│       (uses HirTypeMapper, ABI param/return mapping, inline_hint)
│
├─ Compute TypeIndices (after both decl passes succeed)
│
├─ FREEZE function table
│   self.mcg.freeze_functions()
│
└─ Pass 2 — emit bodies
    for (i, f) in hir.functions :
        if f.is_native: continue
        functions::emit_body(self, i, f)
            │
            ├─ create entry BB
            ├─ EmitFnCtx::new(cg)         ← snapshot+reset per-fn state
            │     │
            │     ├─ assert_per_function_state_clean (pre-check, debug)
            │     └─ reset_per_function_state
            │
            ├─ set current_this / current_class (from f.kind)
            ├─ snapshot local_slot_classes
            ├─ pre-scan: function_uses_arena = body_contains_arena_alloc(f.body)
            ├─ bind_parameters(f)
            │     for each param :
            │         match slot_class :
            │             Alloca : entry_alloca + store(incoming_arg)
            │             Direct : ParamSlot::Direct(incoming_arg)
            │
            ├─ defer_stack.push([])
            ├─ lower_body(f) :
            │     if f.body.result is Some AND fn returns non-Unit :
            │         lower stmts (early return on terminated)
            │         lower tail expr
            │         emit_function_exit(ExitReason::TailExpr)
            │     else :
            │         stmt::lower_block(f.body)
            │
            ├─ if !terminated :
            │     effective_ret = effective_return_type(f)
            │     emit_default_return(f, effective_ret)
            │         └─ emit_function_exit(ExitReason::DefaultReturn)
            │
            ├─ defer_stack.pop()
            └─ assert_per_function_state_clean (post-check, debug)
            │
            └─ EmitFnCtx::drop : reset_per_function_state
```

### 10.4 Codegen — `emit_function_exit` (façade unique post-bug-2.2)

```
emit_function_exit(reason: ExitReason)
│
├─ 1. emit_pending_cleanups()              ← walks cleanup_stack
│
├─ 2. flush_pending_defers()               ← LIFO defer
│
├─ 3. emit_arena_reset_if_used()           ← if function_uses_arena
│
└─ 4. match reason :
      ├─ Return { value: Some(v) }       → coerce + build_return(v)
      ├─ Return { value: None }          → build_return(None)
      ├─ TailExpr { value }              → coerce + build_return(value)
      ├─ DefaultReturn { effective_ret } → zero-of(effective_ret) | build_return(None)
      └─ UncaughtThrow                    → axle_unhandled_exception + unreachable
                                              (only for `main`)
```

### 10.5 Codegen — exception unwind (post-bug-2.2)

```
emit_post_call_unwind_check()
│
└─ append unwind_bb / normal_bb (cond branch on axle_has_exception)
   position_at_end(unwind_bb)
   │
   └─ emit_unwind_route(cg)               ← nouveau routeur unique
        │
        ├─ load class_id (non-clearing) + take ptr
        │
        └─ if let Some(scope) = state.try_catch_stack.last() :
              # On reste dans la fonction, chemin (a)
              # Sait-on si on quitte un scope synchronized englobant ?
              # → comparer cleanup_depth_at_scope_push vs current
              if cleanup_depth_unchanged(scope) :
                  store(scope.value_slot, ptr)
                  store(scope.class_slot, class_id)
                  br scope.dispatch_bb
              else :
                  # Le throw quitte un cleanup scope intermédiaire
                  # entre push-try et current. Émettre les cleanups de
                  # la frontière, puis brancher.
                  emit_cleanups_until(scope.cleanup_depth)
                  store + br scope.dispatch_bb
        else :
              # Aucun try englobant : sortie de fonction
              emit_function_exit(ExitReason::UncaughtThrow)


emit_dispatch_chain(layout, catches)        ← unchanged
   for catch in catches :
       cmp class_val == expected → handler[i] OR next_bb
   last next_bb is "rethrow" tail


emit_rethrow_tail(layout)
   load value_slot, class_slot
   rethrow_exception(value, class_id)
   │
   └─ if let Some(outer) = try_catch_stack.last() :
         emit_cleanups_until(outer.cleanup_depth)   ← NEW
         store outer.value_slot/class_slot
         br outer.dispatch_bb
      else :
         emit_function_exit(UncaughtThrow)
```

### 10.6 Tableau de routage des `HirExprKind` (codegen)

| Variant | Module / fonction | Statut | Notes |
|---|---|---|---|
| IntLiteral | expr.rs | ✓ | const |
| FloatLiteral / Bool / Char / Null | expr.rs | ✓ | const |
| StringLiteral | strings.rs | ✓ | global cstring dedup |
| StringConcat | strings.rs | ✓ | RuntimeCall |
| Local | expr.rs / load_local + slot | ✓ | cache + Direct/Alloca |
| Param | expr.rs / load_param + slot | ✓ | cache + Direct/Alloca |
| Global | expr.rs (pending) | ✓ | |
| This | aggregates/this_expr.rs | ✓ | via current_this/Param(0) |
| ScopedPath | aggregates/scoped_path.rs | ✓ | |
| Field / SafeField | mem/field.rs | ✓ | GEP cache |
| Index | mem/index.rs | ✓ | GEP cache |
| Unary | ops/mod.rs | ✓ | |
| ArithBinary | ops/mod.rs + numeric.rs | ✓ | int/float dispatch + arith cache |
| CmpBinary | ops/mod.rs | ✓ | |
| LogicBinary | logic.rs | ✓ | short-circuit |
| BitBinary | ops/mod.rs | ✓ | |
| RangeBinary | pending.rs | ⚠ Unsupported | needs stdlib Range<T> |
| Call | calls.rs | ✓ | + post-call unwind check |
| Cast | casts.rs | ✓ | |
| TypeCheck | pending.rs | ⚠ Unsupported | needs RTTI |
| Block | control.rs | ✓ | |
| If / Ternary | control.rs | ✓ | |
| Match | match_expr.rs | ✓ | |
| Assign / Compound / IncDec | assignment/* | ✓ | |
| Deref / AddrOf | assignment/lvalue.rs | ✓ | |
| RefcountInc / RefcountDec | misc.rs | ✓ | RuntimeCall |
| HeapAlloc / StackAlloc / ArenaAlloc / SharedAlloc | allocation.rs | ✓ | HirAllocBuilder |
| MallocArray | mem/malloc_array.rs | ✓ | |
| StructInit | mem/struct_init.rs | ✓ | |
| ArrayInit / ArrayRepeat | aggregates/array.rs | ✓ | |
| TupleInit | aggregates/tuple.rs | ✓ | |
| Spawn / AsyncBlock / Await | pending.rs | ⚠ Unsupported | concurrency lowering |
| Lambda | pending.rs | ⚠ Unsupported | closure conv |
| Error | expr.rs | ⚠ Internal | sema bug if reached |

**Invariant** : tout dispatcher `match` sur `HirExprKind` doit être **exhaustif**
(pas de `_ => ...`). Idem `HirStmtKind` et `HirCallTarget`. C'est déjà le cas
dans la majorité des sites — l'audit vise à le rendre uniforme.

---

## 11. Plan de refactoring séquentiel

> Ordre conçu pour minimiser les risques de régression. Chaque étape est
> autonome, testable, et n'a pas de dépendance forte sur les suivantes.

### Lot A — Corrections de correction (priorité maximale)

| # | Item | Fichier(s) | Effort |
|---|---|---|---|
| A1 | Bug escape via locals (§ 2.1) | `escape/collector.rs` + nouvel index dans `escape/mod.rs` | M |
| A2 | Bug cleanup non flushé sur rethrow (§ 2.2) | `exceptions.rs` + nouvelle façade `emit_function_exit` (§ 9.4) | L |
| A3 | Bug `&local.field` ignoré (§ 2.3) | `slot_class.rs` + helper `root_binding_of` dans `axle_hir::expr` | S |
| A4 | Fallback silencieux on_impl_block (§ 2.4) | `passes/lower_decls.rs` | S |
| A5 | flow walker ignore Block/Match/StructInit (§ 2.5) | `flow/walk.rs::walk_expr` | M |
| A6 | Compiler IR passes inconsistance (§ 2.6) | `compiler.rs` | S |

**Tests de non-régression** :
- A1 : ajouter `samples/compile_pass/escape_via_local.axle`.
- A2 : ajouter `samples/compile_pass/synchronized_throw_propagation.axle`
  (le binaire doit produire la sortie attendue + valgrind/sanitizer ne doit
  pas signaler de mutex leaké).
- A3 : test unitaire dans `slot_class.rs` (`addr_of_indexed_local_marks_root`).
- A4 : ajouter `samples/compile_fail/impl_unknown_type.axle`.
- A5 : ajouter `samples/compile_fail/use_after_free_in_array_init.axle`.
- A6 : test unitaire `link_with_stdlib_runs_passes_at_O3`.

### Lot B — Consolidation des structures (responsabilité)

| # | Item | Effort |
|---|---|---|
| B1 | Audit grep + fix : remplacer tout `naming.ids.<map>.insert/get` par typed setters/getters (§ 3.2 / 3.3) | M |
| B2 | Mutualiser `is_trivial_leaf` dans `axle_hir::expr::is_pure_arith_leaf` (§ 3.4) | S |
| B3 | Renommer `is_directly_storable` → `HirType::fits_in_ssa_value` + le déplacer (§ 3.5) | S |
| B4 | Déplacer `wrong_argument_count` hors d'`internal.rs` (§ 3.6) | S |
| B5 | Créer dossier `analyses/` et y déplacer les passes Phase-2 (§ 3.7) | M (rebrandage massif des `mod.rs`) |
| B6 | Eclater `LowerCtx` en 4 structs (§ 3.1 / § 9.2) | XL — gros refactor |

B6 est le plus impactant et le plus long. Il peut être fait progressivement
par "split en place" : d'abord créer les sous-structs comme `pub` champs de
`LowerCtx`, puis chaque pass migre vers des refs typées.

### Lot C — Performance

| # | Item | Effort |
|---|---|---|
| C1 | `may_throw::compute` worklist sur graph inversé (§ 4.1) | M |
| C2 | Mutualiser `TypeIndices::compute` (§ 4.2) | S |
| C3 | `resolve_return_type` Method O(1) (§ 4.3) | S |
| C4 | Court-circuit dans Detector / ThrowFinder (§ 4.4) | S |
| C5 | `IdTable::contains_type_id` O(1) (§ 4.5) | S |
| C6 | `try_inline_call` économie d'id (§ 4.6) | S |

### Lot D — Doublons et helpers

| # | Item | Effort |
|---|---|---|
| D1 | `HirExpr::root_binding` (§ 5 #3) | M |
| D2 | `HirExprKind::is_allocation` (§ 5 #4) | S |
| D3 | Macro `lookup_*_or_err!` (§ 5 #7) | S |
| D4 | Trait `EarlyReturnVisit` (§ 4.4 + § 5 #6) | M |
| D5 | Audit utilisation systématique de `HirType::peel_pointer` (§ 5 #2) | S |

### Lot E — Code mort / nettoyage

| # | Item | Effort |
|---|---|---|
| E1 | Supprimer 8 variants `CodegenError` morts (§ 7.1) | S |
| E2 | Audit `cargo +nightly -W dead_code` | S |
| E3 | `KindTemplate::Free` revue : retirer `#[allow(dead_code)]` ou pruner (§ 7.3) | S |
| E4 | Centraliser `"post_call.unwind"` etc dans `labels.rs` (§ 6.2) | S |
| E5 | Documenter MAX_LOOP_ITERS = 8 et lattice (§ 6.2) | S |

### Lot F — Découpage de fichiers

| # | Item | Effort |
|---|---|---|
| F1 | `program_codegen.rs` → 4 modules (caches/runtime_decl/resolve/lifecycle) (§ 8) | M |
| F2 | `exceptions.rs` → 3 modules (throw/try_catch/unwind) (§ 8) | M |
| F3 | `flow/walk.rs` → walk_stmt + walk_expr (§ 8) | S |
| F4 | `ctx.rs` après B6 (§ 8) | XL (couplé avec B6) |

### Ordre suggéré

```
Phase 1 (sprint court) : E1, E3, E4, B2, B3, B4, C2, C3, C4, C5, C6, A6
Phase 2 (1-2 semaines) : A4, A3, A5, B1, D1, D2, D5
Phase 3 (sprint clé)   : A1, A2 (avec § 9.4 émergence de emit_function_exit)
Phase 4 (chantier)     : B5 (rebrandage analyses/)
Phase 5 (long)         : B6, F1, F2, F4, C1
Phase 6 (suite)        : F3, D3, D4, E2
```

---

## 12. Annexes — tables de mapping & invariants

### 12.1 Invariants du HIR à vérifier en debug

| Invariant | Site de l'assert | Phase |
|---|---|---|
| Tout `HirNodeId` est unique dans `program` | `program.validate_references` | post-Phase-2 |
| `IdTable.frozen == true` après pass 1 | `assert_unfrozen` à chaque insert | en cours |
| `program.types[i].0 == TypeId::new(i)` | implicit dans `push_type` | toujours |
| `program.functions[fid].id == fid` | assert dans `push_function` ? À ajouter | recommandé |
| `mcg.functions_frozen == true` durant emit_body | `declare_function` panics | en cours |
| `cleanup_stack/defer_stack/loop_stack/try_catch_stack` vides entre fonctions | `assert_per_function_state_clean` (debug only) | en cours |
| Tout `HirCallTarget::Function(fid)` pointe sur un fid valide | walker ad-hoc à ajouter en debug | TODO |
| Tout `HirCallTarget::Method { class, method }` : `class` est une class TypeId, `method.0 < class.methods.len()` | walker ad-hoc à ajouter en debug | TODO |

### 12.2 Mapping `ErrorCode` → fichier de production (post-réorganisation)

| Code | Catégorie | Fichier emit |
|---|---|---|
| E0001 | Type mismatch / cond | `flow/bool_condition.rs`, `return_type.rs`, `expr/*` |
| E0002 | Undefined variable | `expr/identifier.rs`, `expr/calls.rs` |
| E0003 | Duplicate decl | `passes/preregister_ids.rs` |
| E0004 | Mutability / access | `expr/lvalue.rs`, `expr/access.rs` |
| E0005 | Unhandled exception | `analyses/exception_check.rs` |
| E0006 | Wrong arg count | `expr/calls.rs` |
| E0008 | Break outside loop | `flow/break_continue.rs` |
| E0009 | Return type / bare return | `flow/bare_return.rs`, `return_type.rs` |
| E0013 | Continue outside loop | `flow/break_continue.rs` |
| E0014 | Undefined type | `hir_builder/types/*` |
| E0015-E0018 | Method/field/namespace | `expr/access.rs`, `expr/scoped_path.rs`, `expr/calls.rs` |
| E0019 | Division by zero (literal) | `expr/arith_binary.rs` |
| E0021 | Unreachable code | `flow/reachable_return.rs` (à étendre) |
| E0280 | Owned consumed > 1 | `analyses/ownership/consume.rs` |
| E0281 | Mutable never mutated | `analyses/ownership/mutate.rs` |
| E0282 | Refcount on non-shared | `expr/pointer_ops.rs` |
| E0293-E0295 | Bounds | `bounds/mod.rs` |
| E0501-E0508 | Flow ownership | `analyses/ownership/flow/*` |
| E0517 | for-of non-Range | `analyses/range_check.rs` |

### 12.3 Liste des `HirExprKind` et localisation de leur emit (sema)

| Variant | Fichier sema |
|---|---|
| IntLiteral | `expr/literals.rs` |
| FloatLiteral / Bool / Char | `expr/literals.rs` |
| StringLiteral | `expr/literals.rs` |
| NullLiteral | `expr/literals.rs` |
| Identifier | `expr/identifier.rs` |
| This | `expr/this_expr.rs` |
| ScopedPath | `expr/scoped_path.rs` |
| Field / SafeField | `expr/access.rs` |
| Index | `expr/collections.rs` |
| Unary | `expr/unary.rs` |
| ArithBinary | `expr/arith_binary.rs` (+ `route_add` à `expr/mod.rs::dispatch_binary`) |
| CmpBinary | `expr/cmp_binary.rs` |
| LogicBinary | `expr/logic_binary.rs` |
| BitBinary | `expr/bit_binary.rs` |
| RangeBinary | `expr/range_binary.rs` |
| StringConcat | `expr/string_concat.rs` |
| Call | `expr/calls.rs` |
| Cast / TypeCheck | `expr/type_ops.rs` |
| Block | `expr/control.rs` (`block_expr`) |
| If / Ternary | `expr/control.rs` |
| Match | `expr/match_expr.rs` |
| Assign / Compound / IncDec | `expr/assignment.rs` |
| Deref / AddrOf | `expr/pointer_ops.rs` |
| RefcountInc / RefcountDec | `expr/pointer_ops.rs` |
| HeapAlloc | `expr/allocation.rs::new_expr` |
| StackAlloc | (sema produit HeapAlloc, escape::promote la convertit) |
| ArenaAlloc | `expr/allocation.rs::arena_allocate` |
| SharedAlloc | `stdlib_class/*` (synthèse) |
| MallocArray | `expr/allocation.rs::malloc` |
| StructInit | `expr/allocation.rs::struct_init` |
| ArrayInit / ArrayRepeat / TupleInit | `expr/collections.rs` |
| Lambda | `expr/lambda.rs` |
| Spawn / AsyncBlock / Await | `expr/concurrency.rs` |
| Error | placeholder via `ctx.make_error` |

### 12.4 Liste des `HirStmtKind` et localisation

| Variant | Fichier sema | Fichier codegen |
|---|---|---|
| VariableDecl | `stmt/var_decl.rs` | `stmt.rs::lower_variable_decl` |
| Expression | `stmt/mod.rs` (inline) | `stmt.rs` (inline) |
| Return | `stmt/return_stmt.rs` | `stmt.rs::lower_return` |
| Break / Continue | `stmt/mod.rs` (inline) | `stmt.rs::lower_break/continue` |
| Block | `stmt/block.rs` | `stmt.rs::lower_block` |
| If | `stmt/if_stmt.rs` | `stmt.rs::lower_if` |
| While / DoWhile / ForLoop / ForOf / ForIn | `stmt/loops.rs` | `loops/mod.rs` |
| Switch | `stmt/switch.rs` | `stmt.rs::lower_switch` |
| Throw / TryCatch / TryResources | `stmt/exceptions.rs` | `exceptions.rs` (à splitter, § 8) |
| Synchronized | `stmt/misc.rs` | `synchronized.rs` |
| Defer | `stmt/misc.rs` | `stmt.rs::HirStmtKind::Defer` |
| Free | `stmt/misc.rs` | `misc.rs::free_stmt` |
| SuperCall | `stmt/misc.rs` | `misc.rs::super_call` |
| Unset | `stmt/misc.rs` | `pending.rs` (Unsupported) |
| NestedItem | `stmt/mod.rs::lower_nested_function` | `stmt.rs` (no-op for Function variant) |
| Error | (placeholder) | `stmt.rs` (Internal err) |

### 12.5 Métriques clés (avant refactoring)

```
crates/axle_sema/src/                      940 KB
  hir_builder/                             744 KB
  error/                                    60 KB
  tests/                                    92 KB

crates/axle_codegen/src/                   812 KB
  hir_codegen/                             636 KB
  binary/                                   40 KB
  error/                                    56 KB

Top-5 fichiers les plus volumineux (LOC, hors tests):
  1. axle_codegen/.../program_codegen.rs        ~720
  2. axle_codegen/.../exceptions.rs              542
  3. axle_sema/.../ctx.rs                        580
  4. axle_codegen/.../loops/idiom.rs             ~600
  5. axle_codegen/.../assignment/tests.rs        ~400 (tests, OK)

Variants HirExprKind : ~35
Variants HirStmtKind : ~20
ErrorCodes sema : 22
Constantes labels.rs : 60+
Symboles ABI : ~15
```

### 12.6 Pré-conditions / post-conditions par phase

```
Phase 0  (synthèse stdlib)
  pre  : ctx neuf, IdTable vide, program vide
  post : program.functions/types contient les stubs stdlib synthétisés,
         leurs ids sont enregistrés dans ctx.naming.ids

Phase 1.1 (preregister_ids)
  pre  : Phase 0 done. compteurs RegisterVisitor seedés depuis program.{functions,types}.len()
  post : program.functions[N..] = placeholders user fns
         IdTable contient toutes les paires (name, id) top-level
         globals_by_name peuplé pour les `let global = ...`

Phase 1.2 (preregister_signatures)
  pre  : Phase 1.1 done.
  post : program.functions[fid].return_type / .throws sont résolus pour tout user fn

Phase 1.3 (lower_declarations)
  pre  : Phase 1.2 done.
  post : program.functions[fid].body est rempli pour tout user fn
         program.types est rempli (struct/class/enum/interface/alias)
         program.lambdas contient toutes les lambdas closurées
         Tous les `current_locals` ont été drainés

Pré-Phase-2 :
  - IdTable.freeze() — toute insertion ultérieure panique
  - program.next_node_id = ctx.next_hir_node_id
  - Si errors non vide : abort sans run Phase 2

Phase 2 (analyses) :
  pre  : HIR figé. errors est vide.
  inv  : Aucune analyse n'ajoute / supprime de FunctionId, TypeId, LocalId, ParamId
         Les annotateurs (slot_class, may_throw) écrivent uniquement des champs annotation
         Les rewriters (escape::promote, const_fold, inline_trivial) modifient des
         HirExprKind/HirStmtKind sans toucher aux ids exposés (next_node_id pour les
         nouveaux nodes uniquement)
  post : program est rendu immutable (returned by value)
```

---

## 13. Découvertes additionnelles (audit étendu)

> Cette section consolide les ~58 trouvailles supplémentaires révélées par
> la deuxième passe d'audit, qui a couvert **tous** les fichiers non lus à
> la première passe : 199 .rs sema (intégralement) et 55+ .rs codegen.
>
> Convention de sévérité reprise du § 1 :
> 🔴 critique • 🟡 élevée • 🟠 moyenne • 🟢 cosmétique

---

### 13.1 Nouveaux bugs de correction (sema)

#### 13.1.1 🔴 `assignment::compound` ne valide pas l'assignability

**Fichier** : `axle_sema/src/hir_builder/expr/assignment.rs::compound_assign`

`assign` (le `=` simple) appelle `is_assignable` pour vérifier que
`rhs` peut être stocké dans `lvalue.ty`. `compound_assign` (`+=`, `-=`,
`*=`, etc.) ne le fait **pas**. Conséquence :

```axle
let s : String = "hello"
s += 42        // accepté, lower vers `s = s + 42` → confusion silencieuse
```

Le check est l'unique différence sémantique entre les deux paths ; les
laisser asymétriques est un bug de validation.

**Correctif** : factoriser `assign` et `compound` autour d'un helper
`assignable_or_diag(lvalue.ty, rhs.ty, ctx, span)`.

#### 13.1.2 🟡 `compound` bit-desugar re-évalue le target → side-effects doublés

**Fichier** : même module.

Pour `arr[expr_with_side_effect()] |= 1`, la passe sema lower vers
`arr[expr_with_side_effect()] = arr[expr_with_side_effect()] | 1`.
Le `expr_with_side_effect()` est évalué **deux fois**. Cela diverge
de la sémantique d'un user qui s'attend au comportement C-like.

**Correctif** : binder le target dans un local frais avant le desugar
(`let __tmp_idx = expr_with_side_effect(); arr[__tmp_idx] = arr[__tmp_idx] | 1`).

#### 13.1.3 🟡 `lvalue::convert` ne vérifie la mutabilité QUE pour `Identifier`

**Fichier** : `axle_sema/src/hir_builder/expr/lvalue.rs::convert`

Le check `Mutability::Const` n'est testé que pour `Identifier(name)`.
Pour `Field(receiver, name)` / `Index(arr, i)` / `Deref(p)`, aucune
validation de mutabilité n'est faite.

```axle
let p : Point = Point{x: 0, y: 0}
p.x = 5       // accepté — la mutation passe au codegen sans diagnostic
              // (et tombe dans le bug § 13.2.2)
```

**Correctif** : factoriser un helper `assert_mutable(lvalue, ctx)`
appelé pour les 4 variants.

#### 13.1.4 🟡 `exception_check::visit_expr` ne traite que `HirCallTarget::Function`

**Fichier** : `axle_sema/src/hir_builder/exception_check.rs:79-97`

```rust
if let HirCallTarget::Function(fid) = &c.target { /* check throws */ }
// Method, Constructor, Builtin, Lambda, Import → silencieusement ignorés
```

Une méthode déclarant `throws X` peut être appelée sans `try` ni `throws`
dans la fonction enclosing — **pas de E0005**. Faux négatif majeur.

**Correctif** : dispatcher aussi sur `Method { class, method }` et
`Constructor(type_id)`, en cherchant la signature via `program.indices`
(dont `method_tables` et `constructors`).

#### 13.1.5 🟡 `mutate::check_function` ne traite que `HirLValue::Param` direct

**Fichier** : `axle_sema/src/hir_builder/ownership/mutate.rs`

Pour vérifier que `mut<T> p` est effectivement muté (E0281), le visiteur
ne reconnaît que `Assign(Param(p), …)`. Si la mutation est sur un champ
ou via `&p`, le param est marqué "non muté" → faux positif E0281.

```axle
fn f(mut<Point> p) {
  p.x = 5         // mutation indirecte → E0281 levé à tort
}
```

**Correctif** : étendre `record_lvalue_mutation` pour suivre `Field` /
`Index` / `Deref` jusqu'à la racine.

#### 13.1.6 🟠 `lvalue::convert` index_access ne vérifie pas que receiver est indexable

**Fichier** : `axle_sema/src/hir_builder/expr/access.rs::index_access`

```rust
let elem_ty = peel_indexable(&recv.ty).unwrap_or(/* fallback silent */);
```

`5[0]` (int indexé) est accepté silencieusement par sema, le codegen
fait alors un `internal_err`. Devrait être un E0001 à sema time avec
le span du receiver.

#### 13.1.7 🟠 `range_binary::check` ne valide ni le type ni la cohérence des bornes

**Fichier** : `axle_sema/src/hir_builder/expr/range_binary.rs`

`a..b` est accepté pour `(a: String, b: bool)`. Aucun check :
- que `lo.ty` et `hi.ty` sont compatibles ;
- qu'ils sont numériques.

Le codegen pétouille plus tard sur un `coerce_numeric` non-numérique.

#### 13.1.8 🟠 `for_in` / `do_while` ne pushent pas `bounds_scope`

**Fichier** : `axle_sema/src/hir_builder/stmt/loops.rs`

`while` et `for` pushent `bounds_scope` pour permettre à `bounds::infer`
de traquer les bornes (et donc émettre E0293/E0294/E0295 dans le body).
Mais `for_in` (sur `Range`) et `do_while` ne le font pas → la passe de
bounds est neutralisée à l'intérieur.

#### 13.1.9 🟠 `loops::element_type_of` `_ => Unit` silencieux

**Fichier** : `axle_sema/src/hir_builder/stmt/loops.rs::element_type_of`

```rust
match iter.ty {
  HirType::Range(elem) => *elem,
  HirType::Array { elem, .. } => *elem,
  _ => HirType::Unit,    // for x of 5 → Unit silently
}
```

`for x of 5 { }` accepte sans diagnostic, x est typé Unit, le body
voit un x non utilisable. Devrait croiser `range_check` qui teste
déjà la même chose mais ne déclenche pas pour `_`.

#### 13.1.10 🟠 `flow/break_continue` traite Switch comme loop pour `continue`

**Fichier** : `axle_sema/src/hir_builder/flow/break_continue.rs`

Le visiteur push une frame loop pour Switch (utile pour `break`), mais
`continue` n'a pas de sens dans un switch. Si user écrit
`switch x { case 1: continue }`, sema accepte sans E0013 — bug.

**Correctif** : différencier les frames `LoopFrame` et `SwitchFrame`,
le `continue` ne peut sortir que d'un `LoopFrame`.

#### 13.1.11 🟠 `flow/reachable_return` faux positifs sur termination

**Fichier** : `axle_sema/src/hir_builder/flow/reachable_return.rs`

Deux problèmes :

- **L35-40** : "any Return/Throw anywhere" — un return dans une branche
  conditionnelle marque la fonction comme "termine toujours", même si
  l'autre branche peut tomber jusqu'au bout. Faux négatif E0009 (missing
  return) sur du code incorrect.

- **L67** : `Expression(_) => true` — toute expression statement
  considérée comme "terminer la branche", ce qui est trop permissif :
  `1 + 2;` n'est pas un terminateur.

#### 13.1.12 🟠 `assignability::is_assignable` accepte tous les User↔User

**Fichier** : `axle_sema/src/assignability.rs:111-113`

```rust
pub fn is_assignable(from: &HirType, to: &HirType, ctx: AssignContext) -> bool {
    is_assignable_with_class_base(from, to, ctx, |_, _| true)
}
```

La version sans `class_base` accepte `User(StructA) → User(StructB)`
toujours. Documenté comme "legacy / tests only" mais utilisé à plusieurs
sites de production. À forcer vers `LowerCtx::is_assignable_in` quand
un ctx existe.

#### 13.1.13 🟠 `enum_def` : aucune vérification d'unicité des noms de variants

**Fichier** : `axle_sema/src/hir_builder/type_def.rs::enum_def`

```axle
enum Color { Red, Red }   // accepté silencieusement
```

`scoped_path` (codegen) prend la première occurrence ; les autres
deviennent inaccessibles → bug user-facing.

#### 13.1.14 🟠 `as_named` retourne None pour AxleType non-Named sans erreur

**Fichier** : `axle_sema/src/hir_builder/type_def.rs:323-328`

```axle
class A extends (i32, i32)   // tuple en base — silencieusement ignoré
```

`as_named` retourne None, `lower_class_inheritance` filter_map sans
diagnostic. Devrait émettre E0001 ("class base must be a named type").

#### 13.1.15 🟠 4 copies de `signed_range_of` / `sized_int_range`

**Fichiers** :
- `expr/literals.rs` (locale)
- `expr/arith_binary.rs` (locale, admis dans commentaire)
- `int_eval/limits.rs::signed_range_of` (publique)
- `int_eval/limits.rs::fits` (publique)

Les 4 calculent `(-(2^(n-1)), 2^(n-1) - 1)` selon la largeur. Devraient
toutes router vers `int_eval::limits` — déjà documenté en commentaire.

#### 13.1.16 🟢 Validations manquantes aux call sites

| Site | Manque |
|---|---|
| `free` (stmt/misc) | aucune vérif type pointer-like |
| `super_call` | aucune vérif d'être dans méthode/ctor de classe enfant |
| `switch` (stmt) | pas de check unicité / type switchable |
| `try_resources` | ne push pas `current_locals` (ressources absentes du HIR locals) |
| `struct_init` | n'enforce ni visibility, ni complétude des fields, ni type |
| `inc_dec` | accepte n'importe quel type (pas de check numérique) |
| `array_init` | utilise `AssignContext::MatchArm` (justifié mais nommage trompeur) |

---

### 13.2 Nouveaux bugs de correction (codegen)

#### 13.2.1 🔴 `emit_post_call_unwind_check` ne flush pas cleanups vers try-scope (confirmation § 2.2)

**Fichier** : `axle_codegen/src/hir_codegen/exceptions.rs:254-279`

Lors d'un appel à une fonction qui throw, et où un `try` englobe le
`synchronized` :

```axle
synchronized (lock) {
  try {
    fn_that_throws()    // poll_check trouve l'exception
                        // → branche vers try-dispatch
                        // SANS unlock le mutex !
  } catch (E) { ... }
}
```

Le commentaire ligne 254-260 dit "Read class_id, store, branch" mais
**ne mentionne PAS `emit_pending_cleanups`**. Le mutex est leaké quand
le catch consume l'exception et continue.

**Correctif** : appeler `cg.emit_pending_cleanups()` avant le store
vers les slots de try-scope, comme c'est déjà fait dans `throw_stmt`
ligne 76 du même fichier.

#### 13.2.2 🔴 `field_lvalue_ptr` perd l'écriture sur struct by-value 🚨

**Fichier** : `axle_codegen/src/hir_codegen/assignment/lvalue.rs:68-84`

```rust
fn field_lvalue_ptr(...) -> Result<PointerValue, ...> {
    let recv_val = cg.lower_expr(receiver)?;
    let recv_ptr = cg.as_ptr_or_spill(recv_val, labels::LL_LV_RECV_TMP)?;
    //                ^^^^^^^^^^^^^^^^^ spill alloca — l'écriture
    //                                 est perdue à fin de fn
    cg.mcg.builder.build_struct_gep(st, recv_ptr, index, ...)
}
```

Le commentaire ligne 64-67 admet :
> "The alloca write is discarded at end of function, which mirrors the
> semantics of mutating a non-reference struct literal: the write
> compiles but has no observable effect."

C'est un **bug majeur user-facing**. Le user écrit
`some_struct_value.field = x;` et obtient :
1. **Pas de diagnostic** au sema (le check de `mutability` ne couvre pas
   `Field` lvalue, cf § 13.1.3).
2. **Pas de warning** au codegen.
3. **Pas d'effet runtime** — l'instruction "marche" mais ne fait rien.

**Correctif** : rejeter au sema (`expr/lvalue::convert::Field` doit
vérifier que `receiver.ty` est pointer-like, sinon E0001 "cannot
mutate a struct value, take a borrow first").

#### 13.2.3 🔴 `match_expr` non-exhaustif retourne `zero_of(T)` silencieusement 🚨

**Fichier** : `axle_codegen/src/hir_codegen/match_expr.rs:25-65`

```rust
let merge_alloca = cg.build_entry_alloca(llvm_result_ty, ...)?;
cg.mcg.builder.build_store(merge_alloca, cg.zero_of(llvm_result_ty))?;
//                         ^^^^^^^^^^^^^^ zero d'init initial

for arm in arms { /* test, branch, store body_val si match */ }

cg.mcg.builder.build_unconditional_branch(merge_bb)?;
//             ^^^^^^^^^^^^^^^^^^^^^^^^^^ fall-through après tous les
//             arms : si aucun ne matche, merge_alloca reste à zero_of
```

Pour `match x { 1 => "a", 2 => "b" }` avec `x = 3`, le codegen renvoie
`""` (zero_of(String) = null pointer). User-visible : silently corrupt.

**Correctif** : émettre `cg.mcg.builder.build_unreachable()` à la place,
ou un appel runtime vers `axle_match_non_exhaustive_panic()`. Le sema
devrait aussi vérifier la totalité.

#### 13.2.4 🔴 `await_op::await_expr` ignore `_timeout` 🚨

**Fichier** : `axle_codegen/src/hir_codegen/concurrency/await_op.rs:17-22`

```rust
pub(in crate::hir_codegen) fn await_expr(...,
    _timeout: Option<&HirExpr>,    // ← ignoré
    result_ty: &HirType,
) -> ... {
    let handle = cg.lower_expr(fut)?;
    let handle_i64 = handle.into_int_value();
    let await_fn_ty = i64_ty.fn_type(&[i64_ty.into()], false);
    //                          ^^^^^^^^^^^^^^^^^^^^^^ pas de timeout
```

User peut écrire `await(future, 5000)` mais le timeout n'est jamais
transmis au runtime. Soit :
- le sema doit refuser le timeout tant que codegen ne le supporte pas,
- soit le codegen doit le router vers `axle_await_with_timeout(handle, ms)`.

#### 13.2.5 🟡 `spawn::pack_args` `size_guess` ignore le padding

**Fichier** : `axle_codegen/src/hir_codegen/concurrency/spawn.rs:209-245`

```rust
let size_const = struct_ty.size_of();  // taille réelle du struct, padding inclus
// MAIS ensuite :
let size_guess: u64 = arg_llvm_tys.iter()
    .filter_map(|t| t.size_of().map(|c| c.get_zero_extended_constant().unwrap_or(0)))
    .sum();
//   ^^^^^^^^^^^ somme naïve, IGNORE le padding inter-champs

return Ok((ptr, size_guess.max(1)));
```

Pour `(i8, i64)` : `size_guess = 1 + 8 = 9`, mais struct = 16 bytes
(padding 7). Le thunk appelle `axle_raw_free(ptr, 9)` → l'allocateur
peut planter ou freer une mauvaise quantité.

**Correctif** : retourner `size_const.get_zero_extended_constant()`
plutôt que la somme.

#### 13.2.6 🟡 `compiler::link_with_stdlib` ne run_ir_passes pas après linkage

**Fichier** : `axle_codegen/src/compiler.rs:307-329`

```rust
pub fn link_with_stdlib(&self, user_hir, stdlib_bitcode) -> ... {
    let user_module = self.compile_module(user_hir, &context)?;
    // Pas de self.run_ir_passes(&user_module)? avant le link
    user_module.link_in_module(stdlib_module)?;
    Ok(user_module.write_bitcode_to_memory()...)
    // Pas non plus après le link
}
```

Si `with_opt_level(O3)` + `link_with_stdlib` : les passes ne tournent
ni avant ni après → optimisation silencieusement absente.

**Correctif** : appeler `self.run_ir_passes(&user_module)` après le link.

#### 13.2.7 🟡 `aggregates/scoped_path` scan O(N) au lieu de `type_def(id)`

**Fichier** : `axle_codegen/src/hir_codegen/aggregates/scoped_path.rs:23-28`

```rust
let def = cg.hir.types.iter()
    .find(|(id, _)| *id == namespace)        // O(N) scan
    .map(|(_, d)| d);
```

`HirProgram::type_def(id)` est O(1) (indexation directe).

#### 13.2.8 🟡 `compile_hir_to_*` triple inconsistant (confirmation § 2.6)

Trois méthodes du `Compiler` :

| Méthode | `set_triple` ? | `run_ir_passes` ? |
|---|---|---|
| `compile_hir_to_ir_str` | ✅ ligne 237 | ✅ ligne 240 |
| `compile_hir_to_binary` | ❌ (pas avant `run_ir_passes`) | ✅ |
| `compile_hir_to_bitcode` | ❌ | ✅ |
| `link_with_stdlib` | ❌ | ❌ § 13.2.6 |

`run_ir_passes` re-set le triple via `effective_target().triple()` en
interne, donc le **TargetMachine** a le bon triple. Mais le **module
LLVM** lui-même n'a pas le triple set pour le bitcode et le binary
output. Confirme § 2.6 du rapport principal.

#### 13.2.9 🟢 `target::host()` fallback x86_64 silencieux

**Fichier** : `axle_codegen/src/target.rs:53-63`

```rust
let arch = if cfg!(target_arch = "x86_64") { Arch::X86_64 }
           else if cfg!(target_arch = "aarch64") { Arch::Aarch64 }
           else { Arch::X86_64 };  // ← wasm32, riscv64, etc. silently → x86_64
```

Bug théorique sur hôtes exotiques. Devrait au minimum émettre un
`eprintln!` warning si l'arch détectée n'est ni x86_64 ni aarch64.

#### 13.2.10 🟢 `binary/object::module_to_binary_with_cpu` resource leak

**Fichier** : `axle_codegen/src/binary/object.rs:67-93`

```rust
let temp_dir = create_temp_dir()?;
let obj_file = temp_dir.join(...);
compile_module_to_object(module, &obj_file, cpu)?;     // ← peut échouer
link_to_executable(target, &temp_dir, &obj_file, output)?;  // ← peut échouer
// Cleanup ICI seulement, mais si l'un des deux ?-shortcuts → leak
fs::remove_dir_all(&temp_dir).ok();
```

Si `compile_module_to_object` ou `link_to_executable` échoue, `temp_dir`
n'est jamais nettoyé. Resource leak léger à long terme.

**Correctif** : utiliser un guard RAII (struct `TempDir { path: PathBuf }`
avec impl `Drop` qui appelle `remove_dir_all`).

#### 13.2.11 🟢 `abi_resolver::resolve_runtime` accepte les clés inconnues

**Fichier** : `axle_codegen/src/abi_resolver.rs:70`

```rust
match key {
  fn_name::THROW => symbol::THROW.to_string(),
  // ...
  other => other.to_string(),    // ← typo dans `fn_name::SOMETHIN_GNEW` 
                                 //   produit un symbole illisible
}
```

**Correctif** : `_ => panic!("unknown runtime key: {key}")` ou
`_ => return Err(internal_err(...))`.

#### 13.2.12 🟢 macOS triples hardcodés potentiellement obsolètes

**Fichier** : `axle_codegen/src/target.rs:28-29`

```rust
pub const TARGET_TRIPLE_MACOS_X86_64: &str = "x86_64-apple-macosx10.7.0";
pub const TARGET_TRIPLE_MACOS_AARCH64: &str = "aarch64-apple-macosx11.0.0";
```

LLVM 18+ pourrait demander des versions plus récentes (12.0, 14.0).
À vérifier sur un build récent.

#### 13.2.13 🟢 `binary/object::create_temp_dir` PID-based

**Fichier** : `axle_codegen/src/binary/object.rs:152-162`

`build_<pid>` → si PID a wrappé (32-bit pid sur Linux), conflit avec
un build concurrent. Edge case mais reproductible sous charge.

**Correctif** : `format!("{}{}", BUILD_DIR_PREFIX, std::process::id() ^ random_u32())`
ou utiliser `tempfile::TempDir`.

---

### 13.3 Nouveaux problèmes structurels & doublons confirmés

#### 13.3.1 🟡 Confirmation § 3.2 — `NamingCache.types_by_name.insert` direct dans 12+ sites

La deuxième passe a confirmé l'usage de `ctx.naming.ids.types_by_name.insert(...)`
**hors** des helpers typés (`insert_type` / `insert_function`) à ces sites :

| Fichier | Ligne | Action |
|---|---|---|
| `stdlib_class/mod.rs` | 86-89 | `types_by_name.insert(class_name, type_id)` |
| `type_def.rs` | 246 | `field_layouts.insert(id, entries)` |
| `types/mod.rs::resolve_named` | 212-213 | `types_by_name.get(name)` direct (read) |
| `program.rs::tests` | 158-159 | `ids.types_by_name.is_empty()` (test, OK) |
| `passes/preregister_signatures` | indirect via `lookup_function` (read, OK) |
| `stdlib_class/mod.rs` | 100 | `program.stdlib_handle_classes.insert(type_id)` |
| `stdlib_class/mod.rs` | 101 | `field_layouts.insert(type_id, layout)` |
| `stdlib_class/mod.rs` | 235-243 | `method_tables.entry(class_id).or_default().insert(...)` |
| `type_def.rs` | 65-66 | `method_tables.insert`, `class_type_ids.insert` |

Le freeze guard (`naming.ids.freeze()`) ne couvre que `IdTable`, pas
`SignatureTable`. Plusieurs des sites ci-dessus écrivent dans
`field_layouts` / `method_tables` après le freeze.

**Correctif (étendu)** : étendre la freeze guard à `SignatureTable`,
puis fournir des helpers typés `insert_field_layout` /
`insert_method_table` qui asserent `!frozen`.

#### 13.3.2 🟡 `inline_trivial::is_trivial_leaf` ↔ `inline_hint::is_trivial_leaf` (confirmation § 3.4)

Lecture confirmée : les deux fonctions ont un `match` quasi identique
sur 8 variants `HirExprKind`. Toute évolution doit modifier les deux
sites.

```text
sema/inline_trivial.rs:92-107   ←─── must mirror ───→   codegen/inline_hint.rs:72-87

  IntLiteral, FloatLiteral, BoolLiteral, CharLiteral,
  Local, Param, This,
  Unary { recurse },
  ArithBinary { recurse lhs+rhs },
  CmpBinary  { recurse lhs+rhs },
  BitBinary  { recurse lhs+rhs },
  _ => false
```

**Correctif** : extraire `axle_hir::is_trivial_leaf(&HirExpr) -> bool`
dans le crate `axle_hir`. Les deux sema/codegen importent.

#### 13.3.3 🟡 `LowerCtx` god object — détails additionnels (confirmation § 3.1)

La deuxième passe a confirmé :
- 16 champs (déjà mentionnés § 3.1).
- `program.rs::SemaProgram` documente explicitement la transition
  vers le découpage de `LowerCtx` (W2.1 / W2.3 / W2.4 / W2.5 dans le
  rearchitecture), mais le wrapper `SemaProgram` ne fait que **wraper**
  `LowerCtx::new()` aujourd'hui — la vraie séparation reste à faire.
- Le wrapper `SemaProgram` expose `ctx_mut()` qui rend tout l'objet
  mutable au caller, annulant le bénéfice du wrapping.

#### 13.3.4 🟢 `pretty.rs` traite `HirType::Function` (rectification mineure)

J'avais noté en première passe une suspicion d'exhaustivité incomplète
sur `HirType::Function` dans `pretty_type` ; relecture confirme que
le match couvre bien tous les variants. Pas un bug.

---

### 13.4 Nouveaux problèmes de design & limitations silencieuses

Cette catégorie regroupe les comportements documentés dans les
commentaires comme "TODO" / "MVP only" / "limitation" mais qui
n'émettent **aucun diagnostic à l'utilisateur** quand il déclenche le
chemin limité.

| # | Symptôme | Localisation | Impact user |
|---|---|---|---|
| L01 | `is_covered` (E0005) basé sur le **nom** de classe seul, pas l'inheritance | `exception_check.rs:101-103` | `catch (Exception)` n'attrape pas `IOException` même si IOException extends Exception |
| L02 | `type_name` ne peel pas `Nullable` pour exception types | `exception_check.rs:113` | `throws Nullable<Foo>` non reconnu (rare) |
| L03 | `lambda::check` ignore les Hits sur generic params | `expr/lambda.rs` | Lambdas génériques non typecheckés correctement |
| L04 | `async_block` toujours typé `AsyncFuture<Unit>` | `expr/async_block.rs` | Limitation MVP, mais sans diagnostic |
| L05 | `Pointer(T)` AST → toujours `HeapOwned<T>` HIR | `types/mod.rs:133` | Pass 6 narrowing pas encore branché |
| L06 | `try_resources` ne push pas `current_locals` | `stmt/exceptions.rs` | Bug latent quand TryResources sera implémenté côté codegen |
| L07 | `super_call` aucune vérif d'être dans méthode/ctor classe enfant | `stmt/misc.rs` | `super(...)` toplevel accepté |
| L08 | `Downcast` rejeté codegen, mais sema émet `Reinterpret` | `casts.rs:36` | User cast bypass sans RTTI |
| L09 | `pending::range_binary` toujours alloca (pas optimisé pour const) | `pending.rs` | Range constants pas folded |
| L10 | `stdlib_handle_classes` méthodes spawn rejetées | `concurrency/spawn.rs` | `spawn obj.method()` sur AtomicInteger fail |
| L11 | `Lambda` / `Import` HirCallTarget → Unsupported | `calls.rs:80-82` | Documenté |
| L12 | `for_in` pas de `bounds_scope` (cf § 13.1.8) | `stmt/loops.rs` | Bounds inactifs dans for_in |
| L13 | `match_expr::Binding` alloca pas cleanup post-arm | `match_expr.rs:51-57` | LocalIds collidant non gérés |
| L14 | `abi_resolver::resolve_runtime` accepte clés inconnues | `abi_resolver.rs:70` | Typos silencieux |
| L15 | `assignability::pointer_wrapper_compatible` accepte `T ↔ HeapOwned<T>` | `assignability.rs:201-204` | Auto-boxing/unboxing silencieux |

Aucun de ces points n'est par lui-même un crash. Mais cumulés, ils
forment une "zone grise" où le compilateur accepte du code que
l'utilisateur ne s'attend pas à voir compiler — chaque ligne mérite
soit une mention dans la doc utilisateur (`docs/limitations.md`),
soit un diagnostic.

---

### 13.5 Confirmations détaillées des bugs déjà documentés

#### 13.5.1 § 2.3 (`slot_class::MutationVisitor`) — lecture confirmée

**Fichier** : `axle_sema/src/hir_builder/slot_class.rs:138-145, 163-170`

```rust
fn record_lvalue_mutation(&mut self, lv: &HirLValue) {
    match lv {
        HirLValue::Param(id) => { self.params_mutated.insert(id.0); }
        HirLValue::Local(id) => { self.locals_mutated.insert(id.0); }
        _ => {}    // Field, Index, Deref → silencieusement ignorés
    }
}
```

et plus loin :

```rust
HirExprKind::AddrOf(inner) => match inner.kind {
    HirExprKind::Param(id) => { self.params_mutated.insert(id.0); }
    HirExprKind::Local(id) => { self.locals_mutated.insert(id.0); }
    _ => {}    // &local.field, &arr[i] → ignorés
}
```

#### 13.5.2 § 2.5 (`flow::walk_expr` Block / Match / StructInit) — lecture confirmée

**Fichier** : `axle_sema/src/hir_builder/flow/walk.rs:283-298`

14 variants exhaustivement listés en `=> {}` :

```text
StringConcat, HeapAlloc, StackAlloc, ArenaAlloc, SharedAlloc,
StructInit, ArrayInit, ArrayRepeat, TupleInit,
Block, Match, Deref, AddrOf,
Spawn, AsyncBlock, Await, Lambda
```

Chacun de ces variants peut contenir un `Throw` ou un `Return` que
`walk_expr` n'atteindra jamais → `reachable_return` faux négatifs.

#### 13.5.3 § 4.6 (`try_inline_call` 2 ids alloués) — lecture confirmée

**Fichier** : `axle_sema/src/hir_builder/inline_trivial.rs:155-161`

```rust
let inlined = substitute_params(body, &call.args, next_node_id);
//            ^^^^^^^^^^^^^^^^^^ via renumber_in_place : déjà un id
//                               alloué pour la racine
expr.kind = inlined.kind;
expr.id = HirNodeId::new(*next_node_id);   // ← second id
*next_node_id += 1;                        //   alloué inutilement
```

`substitute_params` → `renumber_in_place` (ligne 226) appelle
`expr.id = HirNodeId::new(*next_node_id); *next_node_id += 1;` pour la
racine déjà. Le second alloc à la ligne 159-160 incrémente le compteur
de 1 en plus. **Double allocation**.

#### 13.5.4 § 4.7 (`TypeIndices::compute` calculé deux fois) — lecture confirmée

**Sites** :
- `axle_sema/src/hir_builder/may_throw.rs:44` :
  `let ctor_lookup = TypeIndices::compute(program).constructors.into_iter().collect();`
- `axle_codegen/src/hir_codegen/ctx/program_codegen.rs:696` :
  `self.indices = axle_hir::TypeIndices::compute(hir);`

Sema le calcule pour `may_throw`, codegen pour la dispatch des
constructors / methods. Les deux passes parcourent l'intégralité de
`program.types` indépendamment.

**Correctif** : sema le pousse dans `HirProgram::type_indices: OnceCell<TypeIndices>`,
codegen lit la cell.

#### 13.5.5 § 7.1 (variants `CodegenError` morts) — confirmation partielle

Lecture de `axle_codegen/src/error/mod.rs` confirme la présence des
13 variants. Le rapport principal mentionnait "8 morts". À recroiser
avec un grep sur `CodegenError::UnknownType {`, etc., dans les 55+
fichiers codegen — chantier d'une heure.

---

### 13.6 Récapitulatif par sévérité

#### 🔴 Bugs critiques additionnels (4)

| # | Localisation | Symptôme |
|---|---|---|
| 13.2.1 | `exceptions.rs:254` | Cleanup synchronized non flush sur try-scope dispatch |
| 13.2.2 | `assignment/lvalue.rs:68` | `struct_value.field = x` silencieusement perdu |
| 13.2.3 | `match_expr.rs:65` | Match non-exhaustif → `zero_of(T)` |
| 13.2.4 | `await_op.rs:20` | Timeout d'`await` ignoré |

#### 🟡 Bugs élevés additionnels (8)

| # | Localisation | Symptôme |
|---|---|---|
| 13.1.1 | `assignment::compound` | Pas de check assignability |
| 13.1.2 | `compound` desugar | Side-effects doublés sur target |
| 13.1.3 | `lvalue::convert` | Mutabilité non vérifiée pour Field/Index/Deref |
| 13.1.4 | `exception_check::visit_expr` | E0005 ignore Method/Constructor |
| 13.1.5 | `mutate::check_function` | E0281 faux positif sur mutation indirecte |
| 13.2.5 | `spawn::pack_args` | `size_guess` ignore le padding |
| 13.2.6 | `compiler::link_with_stdlib` | Passes IR pas appliquées après link |
| 13.2.7 | `aggregates/scoped_path` | Scan O(N) au lieu de `type_def(id)` |

#### 🟠 Bugs moyens additionnels (8)

| # | Localisation | Symptôme |
|---|---|---|
| 13.1.6-7 | `access::index_access`, `range_binary::check` | Validations type manquantes |
| 13.1.8-11 | `loops`, `flow/break_continue`, `flow/reachable_return` | Visiteurs incomplets |
| 13.1.12-14 | `assignability`, `enum_def`, `as_named` | Permissivité excessive |
| 13.1.15 | 4 copies `signed_range_of` | Doublon |

#### 🟢 Cosmétique additionnel (8)

| # | Localisation | Symptôme |
|---|---|---|
| 13.1.16 | 7 sites de validations manquantes | TODO docs |
| 13.2.8 | `compile_hir_to_*` triple inconsistant | Cohérence |
| 13.2.9-13 | `target::host`, tempdir, abi_resolver, macOS triples | Edge cases |

#### 🔁 Confirmations de bugs déjà documentés (5)

- § 2.2 (cleanup synchronized) — lecture étendue confirme aussi le
  chemin polling check vers try-scope (§ 13.2.1).
- § 2.3 (slot_class) — lecture confirme exactement.
- § 2.5 (flow walk) — 14 variants confirmés.
- § 3.4 (`is_trivial_leaf` dupliqué) — lecture identique des 2 sites.
- § 4.6 (`try_inline_call`) — double allocation d'id confirmée.
- § 4.7 (TypeIndices deux fois) — confirmé.

---

### 13.7 Plan d'action enrichi

Suite à ces nouvelles trouvailles, **3 priorités à insérer dans le
plan de refactoring séquentiel** (§ 11) :

#### Lot G — Bugs user-facing supplémentaires (avant Lot A)

> **Effort : ~2 jours.** Doit passer avant les chantiers structurels
> car les bugs sont user-visible.

1. **§ 13.2.2** : rejeter au sema `field_lvalue::Field` quand le
   receiver n'est pas pointer-like.
2. **§ 13.2.3** : émettre `unreachable` (ou panic runtime) sur match
   non-exhaustif dans codegen + ajouter un check d'exhaustivité au sema.
3. **§ 13.2.4** : router le timeout vers `axle_await_with_timeout`
   ou rejeter au sema.
4. **§ 13.2.1** : appeler `emit_pending_cleanups` avant la branche
   vers try-scope dans `emit_post_call_unwind_check`.

#### Lot H — Validations sema manquantes (parallèle au Lot G)

> **Effort : ~1 jour.** Tous des ajouts de check, pas de refactoring.

5. **§ 13.1.1** : check assignability dans `compound`.
6. **§ 13.1.3** : check mutability dans `lvalue::convert` pour Field/Index/Deref.
7. **§ 13.1.4** : étendre `exception_check::visit_expr` à Method/Constructor.
8. **§ 13.1.5** : étendre `mutate::check_function` aux mutations indirectes.

#### Lot I — Doublons & limitations docs (après les Lots A-F)

> **Effort : ~1 jour.** Améliorations qualité, sans urgence.

9. **§ 13.1.15** : router toutes les copies de `signed_range_of` vers
   `int_eval::limits`.
10. **§ 13.3.2** : extraire `is_trivial_leaf` dans `axle_hir`.
11. **§ 13.4** : créer `docs/limitations.md` listant les 15 zones grises.
12. **§ 13.5.4** : pousser `TypeIndices` dans `HirProgram::type_indices`
    (OnceCell).

---

## Conclusion — durcissement global

Le pipeline actuel est solide sur la sémantique (HIR-first, dispatchers
exhaustifs, freeze guards). Les bugs détectés sont tous **localisés** et
ne traduisent pas un défaut de design global.

> **Mise à jour audit étendu (lots 5-22).** La deuxième passe a confirmé
> tous les bugs critiques de la première et en a découvert **4 nouveaux
> 🔴 critiques** (§ 13.2.1-4) qui sont user-facing immédiat (écriture
> perdue, match non-exhaustif silencieux, timeout ignoré, cleanup leaké
> par polling), plus **8 🟡 élevés** côté sema (validations manquantes
> et perms excessives) et **8 🟠 moyens** (incohérences fines).

Les actions priortaires sont :

1. **Bugs user-facing supplémentaires (§ 13.7 Lot G)** : à corriger en
   tout premier — les bugs de § 13.2.2 (struct_value.field = x perdu),
   § 13.2.3 (match silencieux), § 13.2.4 (timeout ignoré) produisent
   du code observable incorrect dès maintenant.
2. **Bugs de mémoire et d'exception** (§ 2.1, § 2.2 + § 13.2.1, § 2.3) :
   à corriger en deuxième vague, ils peuvent silencieusement produire
   du code incorrect sur les chemins de gestion d'erreur.
3. **Validations sema manquantes (§ 13.7 Lot H)** : 4 checks à ajouter
   pour fermer les faux positifs E0281 (mutate indirect) et faux
   négatifs E0005 (method throws).
4. **Centralisation des cleanup chains** (§ 9.4) : prérequis pour § 2.2
   et § 13.2.1.
5. **Mutualisation `is_trivial_leaf` + `is_pointer_like`** (§ 3.4 / § 3.5
   + § 13.3.2) : pour interrompre la dérive avant qu'elle ne s'installe.
6. **Découpage de `LowerCtx`** (§ 3.1 / § 9.2 + § 13.3.3) : chantier
   long mais qui rendra toute future feature/PR plus facile à raisonner.

Tous les autres items (perf, code mort, nommage, limitations docs) peuvent
être traités en parallèle, sans dépendance forte sur les bugs ci-dessus.

Une fois les Lots G, A et B appliqués, le pipeline est consolidé et chaque
nouveau variant `HirExprKind` / `HirStmtKind` casse à la compilation tous
les sites concernés — la garantie "no surprise" demandée est restaurée,
et les 15 zones grises identifiées en § 13.4 sont soit fermées, soit
documentées de manière user-visible.
