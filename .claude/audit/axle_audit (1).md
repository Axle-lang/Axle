# Axle Compiler — Audit Technique Complet

> **Périmètre** : crates `axle_sema`, `axle_codegen`, `axle_runtime`, `axle_hir`, `axle_cli`  
> **Focus** : performance mémoire, ownership system, architecture, CI/CD  
> **Baseline bench** : `hyperfine --runs 500` → Axle 140.9ms vs C++ heap 105.9ms (1.33×)

---

## Table des matières

1. [Résumé exécutif](#1-résumé-exécutif)
2. [Performance & Mémoire](#2-performance--mémoire)
   - 2.1 [Escape analysis aveugle aux callee signatures](#21-escape-analysis-aveugle-aux-callee-signatures)
   - 2.2 [axle_arena_reset jamais appelé](#22-axle_arena_reset-jamais-appelé)
   - 2.3 [T[N] alloue toujours sur le heap](#23-tn-alloue-toujours-sur-le-heap)
   - 2.4 [HirCallTarget::Constructor — toujours heap](#24-hircalltargetconstructor--toujours-heap)
   - 2.5 [Explication du System time](#25-explication-du-system-time)
3. [Ownership System — État réel](#3-ownership-system--état-réel)
   - 3.1 [--check-flow-ownership : fonctionnel mais incomplet](#31---check-flow-ownership--fonctionnel-mais-incomplet)
   - 3.2 [OwnershipKind déconnecté du codegen](#32-ownershipkind-déconnecté-du-codegen)
4. [Problèmes structurels — Sema](#4-problèmes-structurels--sema)
   - 4.1 [LowerCtx est un alias nu](#41-lowerctx-est-un-alias-nu)
   - 4.2 [Double source de vérité](#42-double-source-de-vérité)
   - 4.3 [stdlib_metadata : lookup O(M×F)](#43-stdlib_metadata--lookup-omf)
5. [Problèmes structurels — Codegen](#5-problèmes-structurels--codegen)
   - 5.1 [Features non implémentées](#51-features-non-implémentées)
   - 5.2 [Collision d'induction dans les for imbriqués](#52-collision-dinduction-dans-les-for-imbriqués)
   - 5.3 [as_ptr_or_spill — spill silencieux](#53-as_ptr_or_spill--spill-silencieux)
6. [CLI — Flags documentés mais absents](#6-cli--flags-documentés-mais-absents)
7. [CI/CD — Trous critiques](#7-cicd--trous-critiques)
8. [Plan d'action priorisé](#8-plan-daction-priorisé)
9. [Annexe — Cartographie des fichiers clés](#9-annexe--cartographie-des-fichiers-clés)

---

## 1. Résumé exécutif

### Verdict global

L'architecture d'Axle est **conceptuellement saine** — pipeline `parser → sema → HIR → codegen` bien séparé, arena runtime bien écrit, escape analysis présente. Mais plusieurs dettes techniques empêchent d'atteindre le potentiel de performance réel du compilateur.

Le résultat bench actuel (1.33× C++) est **trompeur** : la différence n'est pas dans le codegen LLVM (User time quasi-identique : 113ms vs 105ms), mais dans le **System time** (26.9ms vs 0.8ms), révélateur d'appels kernel excessifs dus à des `malloc` qui devraient être des bump-pointer ou des stack slots.

### Verdict par crate

| Crate | Verdict | Problème principal |
|---|---|---|
| `axle_runtime` | ✅ Sain | Arena correcte, refcount correct. Non utilisés au plein potentiel. |
| `axle_hir` | ✅ Acceptable | `stdlib_metadata` lookup O(M×F) signalé. |
| `axle_codegen` | ⚠️ Acceptable | Features manquantes, `Constructor` toujours heap, induction collision. |
| `axle_sema` | ❌ Problèmes | Escape analysis trop conservative, `LowerCtx` alias, double vérité. |
| `axle_cli` | ❌ Incomplet | Flags de debug/inspection absents malgré être documentés. |

---

## 2. Performance & Mémoire

### 2.1 Escape analysis aveugle aux callee signatures

**Fichier** : `crates/axle_sema/src/hir_builder/escape.rs`  
**Sévérité** : 🔴 Critique (impact direct sur les System calls)

#### Problème

`EscapeCollector` marque comme "escaped" **tout argument passé à une fonction**, sans exception :

```rust
// Dans EscapeCollector::visit_expr
HirExprKind::Call(c) => {
    // Conservative: any arg to a call may be stored by the callee.
    for a in &c.args {
        self.mark_if_heap(a);  // ← TOUJOURS escaped
    }
}
```

La cause racine est structurelle : `collect_escaped_block` ne prend qu'un `&HirBlock` — il **n'a pas accès à `HirProgram`**, donc impossible de consulter `callee.params[i].ownership` pour distinguer un paramètre `Borrowed` (qui ne peut pas stocker l'objet) d'un `Owned` (qui le consomme).

#### Conséquence dans le benchmark

Toutes ces allocations restent en `HeapAlloc` → `@malloc` au lieu de `StackAlloc` → `alloca` :

```axle
// Test 4 : new Point(n, n*n) → HeapAlloc car passé à manhattan(p: Point)
fn manhattan(p : Point) : i32 { return p.x + p.y; }
// Point ne peut pas s'échapper : c'est un Borrowed, il est juste lu.
// Mais EscapeCollector ne le sait pas → malloc × 500 000 × 6 = 3M mallocs

// Test 5 : accumulate(acc, q*q) → acc est HeapAlloc car passé en arg
fn accumulate(acc : Accumulator, val : i64) : void { acc.total = acc.total + val; }
// Idem : acc est passé par référence, pas stocké ailleurs
```

#### Fix

Passer `&HirProgram` à `collect_escaped_block` et conditionner `mark_if_heap` sur l'ownership réel du paramètre callee :

```rust
// Signature actuelle :
fn collect_escaped_block(block: &HirBlock) -> HashSet<HirNodeId>

// Signature cible :
fn collect_escaped_block(block: &HirBlock, program: &HirProgram) -> HashSet<HirNodeId>

// Dans EscapeCollector::visit_expr, remplacer :
HirExprKind::Call(c) => {
    for a in &c.args {
        self.mark_if_heap(a);  // trop conservative
    }
}

// Par :
HirExprKind::Call(c) => {
    if let HirCallTarget::Function(fid) = c.target {
        let callee = self.program.functions.get(fid.0 as usize);
        for (i, arg) in c.args.iter().enumerate() {
            let ownership = callee
                .and_then(|f| f.params.get(i))
                .map(|p| p.ownership);
            // Seul Owned/Shared peut stocker l'objet durablement
            if !matches!(ownership, Some(OwnershipKind::Borrowed | OwnershipKind::Mutable)) {
                self.mark_if_heap(arg);
            }
        }
    } else {
        // Cible inconnue → rester conservatif
        for a in &c.args { self.mark_if_heap(a); }
    }
}
```

**Impact estimé** : la quasi-totalité des `new Point(...)`, `new Accumulator(...)` dans les boucles serait promue en `StackAlloc`. System time devrait chuter de ~26ms à ~2-3ms.

---

### 2.2 `axle_arena_reset` jamais appelé

**Fichiers** : `crates/axle_runtime/src/arena.rs`, `crates/axle_codegen/src/hir_codegen/`  
**Sévérité** : 🔴 Critique (fuite mémoire de l'arena)

#### Problème

L'arena runtime est parfaitement implémentée — bump pointer, chunks de 64 KiB, freelist pour réutilisation :

```rust
// axle_runtime/src/arena.rs
pub extern "C" fn axle_arena_reset() {
    ARENA.with(|cell| {
        let mut state = cell.borrow_mut();
        while let Some(mut chunk) = state.chunks.pop() {
            chunk.reset();           // cursor = 0
            state.freelist.push(chunk); // chunk réutilisable
        }
        // Free big allocations.
        for (ptr, layout) in state.big_allocs.drain(..) {
            unsafe { dealloc(ptr, layout) }
        }
    });
}
```

Mais **aucun fichier dans `axle_codegen`** n'émet d'appel à `axle_arena_reset`. J'ai inspecté tous les fichiers `hir_codegen/` — le symbole n'apparaît nulle part côté codegen. La mémoire arena est allouée via `axle_arena_allocate` (quand `arena Foo(args)` est utilisé explicitement) mais **jamais libérée**.

#### Conséquence

Dans l'état actuel, le mot-clé `arena` produit des allocations qui ne sont jamais remises dans la freelist. À chaque `arena_allocate`, un nouveau chunk peut être créé mais aucun n'est jamais réutilisé → comportement identique à `malloc` en termes de consommation mémoire, sans la libération individuelle.

#### Fix

Émettre un appel `axle_arena_reset` en fin de fonction (après le `ret`), ou à la sortie de chaque scope délimité, selon la granularité souhaitée. La stratégie la plus simple est **par-fonction** :

```rust
// Dans axle_codegen/src/hir_codegen/functions.rs, emit_body :
// Après lower_body, avant le drop de EmitFnCtx :
if function_uses_arena_alloc(f) {
    emit_arena_reset_call(cg)?;
}
```

La détection `function_uses_arena_alloc` peut être un simple walk du HIR cherchant `HirExprKind::ArenaAlloc`.

---

### 2.3 `T[N]` alloue toujours sur le heap

**Fichier** : `crates/axle_sema/src/hir_builder/expr/collections.rs`  
**Sévérité** : 🟡 Moyen

#### Problème

La syntaxe `T[N]` (ex: `let arr : i32[3] = i32[3]`) est lowered vers `ArrayRepeat` → `HeapOwned` → `build_array_malloc` :

```rust
// collections.rs, array_repeat()
// Heap-backed: returning `HeapOwned<elem>` lets indexing flow through
// the existing `peel_pointer_element` path. The static count is preserved
// on the let binding via `promote_array_size` when the user spells out
// the array shape on the LHS.
ctx.make_expr(
    span,
    HirType::HeapOwned(Box::new(elem_ty)),  // ← toujours heap
    HirExprKind::ArrayRepeat { value, count },
)
```

Le commentaire justifie le choix pour `boolean[2_000_000]` (stack overflow sur Windows avec stack 1 MiB). C'est légitime pour les grands tableaux. **Mais `i32[3]` en boucle tight fait aussi `build_array_malloc`**.

En revanche, les littéraux `[a, b, c]` utilisent correctement `build_entry_alloca` → stack. La divergence est donc syntaxique, pas sémantique.

#### Fix

Ajouter une heuristique de seuil en sema ou codegen :

```rust
// Si count est un littéral entier ET size_of(elem) * count <= THRESHOLD
// → émettre HirExprKind::ArrayInit (stack via alloca) plutôt que ArrayRepeat
const STACK_ARRAY_THRESHOLD_BYTES: usize = 512;

let count_val = /* extraire le littéral */;
let elem_size = /* approximation : 4 pour i32, 8 pour i64, etc. */;
if elem_size * count_val <= STACK_ARRAY_THRESHOLD_BYTES {
    // → stack path
} else {
    // → heap path actuel
}
```

---

### 2.4 `HirCallTarget::Constructor` — toujours heap

**Fichier** : `crates/axle_codegen/src/hir_codegen/calls.rs`  
**Sévérité** : 🟡 Moyen

Le code le signale lui-même via un commentaire d'audit :

```rust
HirCallTarget::Constructor(ty) => {
    // Audit P.3 (P-CG-08): this path always heap-allocates.
    // If sema's escape-analysis pass had promoted the construction to stack,
    // the HIR carries HirExprKind::StackAlloc, NOT this Call(Constructor)
    // variant — so reaching here means the receiver genuinely escapes.
    super::allocation::heap_alloc(cg, *ty, args)
}
```

Les `Foo(args)` sans `new` explicite prennent ce chemin. L'escape analysis ne s'applique pas ici car le `HirExprKind` n'est pas `HeapAlloc` — il est `Call(Constructor)`. Ces allocations ne peuvent pas être promues en stack même si l'objet ne s'échappe pas.

#### Fix

Unifier le path `Constructor` avec `HeapAlloc` au niveau sema (émettre `HirExprKind::HeapAlloc` dans les deux cas), ce qui laisserait `promote_stack_allocations` s'en charger.

---

### 2.5 Explication du System time

Le résumé chiffré de la décomposition du bench :

```
Axle  → User: 113.8ms,  System: 26.9ms  (total 140.9ms)
C++   → User: 105.0ms,  System:  0.8ms  (total 105.9ms)
```

| Source | Cause | Syscalls générés |
|---|---|---|
| Escape analysis conservative (§2.1) | `new Point(n, n*n)` passé à `manhattan()` → HeapAlloc | ~3M `malloc` |
| `T[N]` → heap (§2.3) | `i32[3]` en boucle → `build_array_malloc` | ~2.5M `malloc` |
| Différence User time (~8ms) | Overhead appel malloc, fragmentation freelist | N/A |

Le User time quasi-identique (113 vs 105ms) confirme que **le codegen LLVM produit un code de qualité correcte** — la différence n'est pas dans les instructions générées mais dans l'allocateur.

---

## 3. Ownership System — État réel

### 3.1 `--check-flow-ownership` : fonctionnel mais incomplet

**Fichier** : `crates/axle_sema/src/hir_builder/ownership/flow.rs`  
**Sévérité** : 🟡 Moyen

#### Ce qui fonctionne

Le flag est correctement wiré : `CLI → PipelineOpts → build_with_ctx → ownership::check`. La lattice est implémentée :

```
Live
 ├── LiveOwned    (valeur possédée, consommable)
 ├── LiveBorrow   (référence, non-consommable)
 └── LiveShared   (partagée, refcountée)
      │
   Consumed       (own<T> transféré)
      │
   Dropped        (free(x) explicite)

MaybeConsumed     (meet de deux branches contradictoires)
```

Le `meet` at if/else joins est correct. Use-after-free (E0506) est détecté. Refcount imbalance (E0508) est détecté.

#### Ce qui manque

**Pas de loop fixpoint** : les boucles sont walkées une seule fois avec l'état d'entrée :

```rust
// ownership/flow.rs, walk_stmt, HirStmtKind::While :
HirStmtKind::While(w) => {
    walk_expr(t, &w.condition, state);
    walk_block(t, &w.body, state);  // ← une seule passe
}
```

Conséquence : `while (true) { consume(p); }` → `p` est consommé à l'itération 1, l'état devient `Consumed`, mais le checker ne reboucle pas → l'usage à l'itération 2 n'est pas détecté.

**Diagnostics partiellement couverts** :

| Diagnostic | Statut |
|---|---|
| E0501 — own<T> consommé 2× sur un path | ⚠️ Détecté par `consume.rs` (branch-blind), non par `flow.rs` (pas de fixpoint) |
| E0504 — own<T> arg depuis un LiveBorrow | ✅ Implémenté |
| E0505 — consume conditionnel + lecture après merge | ✅ Implémenté via MaybeConsumed |
| E0506 — use-after-free | ✅ Implémenté |
| E0507 — free en branche unreachable | ❌ Pas implémenté (nécessite analyse de reachabilité) |
| E0508 — refcount imbalance | ✅ Implémenté |

**Aucun test d'intégration** ne déclenche E0501/E0504/E0505/E0508 sur un vrai sample `.axle`.

#### Fix

Pour le loop fixpoint, ajouter une itération jusqu'à stabilisation :

```rust
HirStmtKind::While(w) => {
    walk_expr(t, &w.condition, state);
    loop {
        let prev = state.clone();
        walk_block(t, &w.body, state);
        if state == prev { break; }  // fixpoint atteint
    }
}
```

---

### 3.2 `OwnershipKind` déconnecté du codegen

**Sévérité** : 🟡 Moyen (correctness future)

`HirParameter.ownership` est correctement propagé dans le HIR. Mais en codegen (`functions.rs`, `calls.rs`), tous les paramètres sont liés identiquement — pas de convention d'appel différente entre `Borrowed` et `Owned`. Un `own<T>` n'est pas move-sémantique au niveau LLVM : l'objet est juste passé par pointeur comme n'importe quel autre argument.

Cela n'est pas un bug aujourd'hui car l'ownership est purement statique (checked au sema, non enforced au runtime), mais **bloquera toute implémentation de destructeurs automatiques**.

---

## 4. Problèmes structurels — Sema

### 4.1 `LowerCtx` est un alias nu

**Fichier** : `crates/axle_sema/src/hir_builder/mod.rs`  
**Sévérité** : 🟡 Moyen (dette architecturale)

Le rapport d'audit interne le note. `LowerCtx` est documenté comme distinct de `SemaCtx` mais dans le code actuel, c'est le même type. Aucune contrainte de borrow ni de phase n'est exprimée dans le système de types Rust. 78 call sites accèdent directement à `ctx.naming.<field>` sans validation de quelle phase est active.

Conséquence : un futur contributeur peut appeler une fonction de pass-3 depuis pass-1, et le compilateur Rust ne dira rien.

#### Architecture cible

```rust
// Phase 1 : seul IdTable est mutable
struct Pass1Ctx<'a> {
    ids: &'a mut IdTable,
    errors: &'a mut Vec<SemanticError>,
}

// Phase 2 : IdTable immutable, SignatureTable mutable
struct Pass2Ctx<'a> {
    ids: &'a IdTable,
    sigs: &'a mut SignatureTable,
    errors: &'a mut Vec<SemanticError>,
}

// Phase 3 : tout disponible, program mutable
struct LowerCtx<'a> {
    ids: &'a IdTable,
    sigs: &'a SignatureTable,
    program: &'a mut HirProgram,
    errors: &'a mut Vec<SemanticError>,
}
```

---

### 4.2 Double source de vérité

**Sévérité** : 🟡 Moyen

Trois redondances identifiées sans invariant de synchronisation :

| Donnée | Emplacement 1 | Emplacement 2 | Risque |
|---|---|---|---|
| Return types de fonctions | `NamingCache.fn_return_types` | `program.functions[id].return_type` | Divergence silencieuse si un seul côté est mis à jour |
| Handle classes | `ctx.naming.sigs.stdlib_handle_classes` | `ctx.program.stdlib_handle_classes` | Idem |
| Field layouts | `ctx.naming.sigs.field_layouts` | champs dans `HirTypeDef::Class.fields` | Désynchronisation possible après pass-3 |

---

### 4.3 `stdlib_metadata` : lookup O(M×F)

**Fichier** : `crates/axle_hir/src/stdlib_metadata.rs`  
**Sévérité** : 🟢 Faible (sauf gros projets)

`find_class_any_module(name)` itère linéairement sur tous les modules (`M`) puis toutes les classes (`F`) à chaque appel. Appelé dans `register_import_binding` pour chaque `use` déclaration. Sur un projet avec beaucoup d'imports stdlib, ce lookup se dégrade en O(déclarations × M × F).

**Fix** : pré-construire un `HashMap<&str, (&Module, &ClassDef)>` à l'initialisation de `StdlibMetadata`.

---

## 5. Problèmes structurels — Codegen

### 5.1 Features non implémentées

**Fichier** : `crates/axle_codegen/src/hir_codegen/stmt.rs`  
**Sévérité** : 🟡 Moyen (UX dégradée)

Ces constructions compilent sans erreur en sema puis échouent en codegen avec `CodegenError::Unsupported`, au lieu d'être rejetées proprement en sema :

| Feature | Status | Note |
|---|---|---|
| `for-of` sur non-Range | Unsupported | Wave 5 planifiée |
| Lambda / Import calls | Unsupported | Tables de fonctions runtime manquantes |
| `try-resources` | Unsupported | — |
| `unset` | Unsupported | — |
| Nested types | Unsupported | — |
| Spawn élargi | Partiel | Restreint |

**Fix immédiat** (sans implémenter les features) : détecter ces constructions en sema et émettre une `SemanticError` claire avec un message "not yet supported", plutôt que laisser passer jusqu'au codegen.

---

### 5.2 Collision d'induction dans les for imbriqués

**Fichier** : `crates/axle_codegen/src/hir_codegen/loops.rs`  
**Sévérité** : 🟡 Moyen (bug potentiel)

Dans `for_of_range`, l'induction variable est insérée dans `cg.state.locals` par son `local_id` :

```rust
let induction = cg.build_entry_alloca(ll_elem, labels::LL_FOR_BIND)?;
cg.state.locals.insert(local_id.0, induction);
```

Si deux boucles `for` imbriquées utilisent une variable de **même nom** (et donc potentiellement le même `local_id` si le scope est mal géré), le `insert` du inner for écrase le slot du outer for. La variable du outer devient un pointeur vers le slot du inner — usage-after-scope potentiel.

**À vérifier** : comment le sema assigne les `LocalId` pour des variables de même nom dans des scopes imbriqués. Si chaque `let k` dans chaque boucle reçoit un `LocalId` distinct, le problème n'existe pas. Si le resolver réutilise le même id pour des scopes différents, c'est un bug.

---

### 5.3 `as_ptr_or_spill` — spill silencieux

**Fichier** : `crates/axle_codegen/src/hir_codegen/spill.rs`  
**Sévérité** : 🟢 Faible

```rust
pub(crate) fn as_ptr_or_spill(&mut self, val: BasicValueEnum<'ctx>, label: &str)
    -> Result<PointerValue<'ctx>, CodegenError>
{
    match val {
        BasicValueEnum::PointerValue(p) => Ok(p),
        other => self.entry_alloca_init(other.get_type(), other, label),
    }
}
```

Chaque appel à `as_ptr_or_spill` sur une valeur non-pointer crée un **nouvel alloca dans l'entry block**. Si la même expression struct est spill-ée à plusieurs endroits (ex: `p.x` puis `p.y` depuis le même `StructInit`), deux slots distincts sont créés. Correct en termes de sémantique, mais peut accumuler des allocas inutiles dans l'entry block.

**Impact** : négligeable sur le bench actuel (les structs sont petits), mais devient visible si on spille fréquemment de grands structs.

---

## 6. CLI — Flags documentés mais absents

**Fichiers** : `crates/axle_cli/src/main.rs`, `.claude/audit/AXLE_PERF_DEBUG_GUIDE.md`  
**Sévérité** : 🔴 Critique (bloque tout debugging sérieux)

Le guide de performance référence abondamment ces commandes. **Aucune n'existe** dans le CLI actuel :

| Commande documentée | Existe ? | API sous-jacente disponible ? |
|---|---|---|
| `axle build --emit=llvm` | ❌ | ✅ `Compiler::compile_hir_to_ir_str` |
| `axle build --emit=asm` | ❌ | ✅ Via bitcode → `llc` |
| `axle build --emit=bitcode` | ❌ | ✅ `Compiler::compile_hir_to_bitcode` |
| `axle check --emit=hir` | ❌ | ⚠️ Seulement via `{:#?}` (verbeux) |
| `axle build -O3` | ❌ | ✅ Dans `Compiler` |
| `axle build -g` | ❌ | ⚠️ DWARF partiel |
| `axle build --sanitize=address` | ❌ | ❌ Non implémenté |

Les APIs `Compiler::compile_hir_to_ir_str` et `compile_hir_to_bitcode` existent et fonctionnent (utilisées dans les tests). Le CLI ne les expose pas.

#### Fix minimal pour débloquer le debugging

```rust
// axle_cli/src/main.rs — ajout de ~50 lignes

#[derive(clap::ValueEnum, Clone, Debug)]
enum EmitKind { Binary, Llvm, Hir }

// Dans Build { ... } :
#[arg(long, value_enum, default_value_t = EmitKind::Binary)]
emit: EmitKind,

#[arg(short = 'O', default_value = "0")]
opt_level: String,

// Dans build_command :
match opts.emit {
    EmitKind::Llvm => {
        let ir = Compiler::new(&module_name).compile_hir_to_ir_str(hir)?;
        fs::write(out_path, ir)?;
    }
    EmitKind::Hir => {
        // pretty-print HIR (voir §7 du rapport)
    }
    EmitKind::Binary => { /* chemin actuel */ }
}
```

---

## 7. CI/CD — Trous critiques

**Sévérité** : 🔴 Critique (régressions non détectées)

### Scripts de garde non wirés

Trois scripts existent dans `tools/` mais ne sont appelés par **aucun job CI** :

```
tools/check_layers.sh              # détecte axle_codegen → axle_ast
tools/check_no_dummy_span.sh       # détecte les Span::dummy() en prod
tools/check_no_debug_format_in_diag.sh  # détecte les format! inline dans les diags
```

La violation de layer `axle_codegen → axle_ast` est dans `KNOWN_VIOLATIONS` — elle est donc silencieuse et ne bloquera jamais une PR.

### Tests d'intégration incomplets

Les tests `axle_cli/tests/integration.rs` et `euler.rs` vérifient que la compilation **ne plante pas**, mais ne vérifient pas que le **binaire produit tourne correctement** ni que sa **sortie est correcte**.

Un bug codegen qui produit un binaire qui segfault ou qui donne une mauvaise réponse passerait les tests sans alerte.

### Fix recommandé

```rust
// tests/integration_run.rs
#[test]
fn euler_problem_10_gives_correct_answer() {
    let output = compile_and_run("tests/samples/euler/p10.axle");
    assert_eq!(output.stdout.trim(), "142913828922");
    assert!(output.status.success());
}
```

Et pour les `compile_fail` :

```rust
#[test]
fn use_after_free_is_rejected() {
    let result = compile_only("tests/samples/compile_fail/use_after_free.axle");
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("E0506"));
}
```

---

## 8. Plan d'action priorisé

### 🔴 Priorité 1 — Impact performance immédiat (< 1 jour chacun)

| # | Action | Fichier(s) | Impact |
|---|---|---|---|
| P1 | Passer `&HirProgram` à `EscapeCollector`, conditionner `mark_if_heap` sur `OwnershipKind` | `escape.rs` | System time : -80% estimé |
| P2 | Émettre `axle_arena_reset` en fin de fonction dans codegen | `functions.rs`, `runtime_call.rs` | Mémoire arena libérée |
| P3 | Exposer `--emit=llvm`, `--emit=hir`, `-O3` dans le CLI | `axle_cli/src/main.rs` | Debug possible |

### 🟡 Priorité 2 — Correctness & robustesse (< 1 semaine)

| # | Action | Fichier(s) | Impact |
|---|---|---|---|
| P4 | Stack promotion de `T[N]` si `size ≤ 512 bytes` | `collections.rs`, `aggregates.rs` | Loops tight sans malloc |
| P5 | Loop fixpoint dans `flow.rs` | `ownership/flow.rs` | Ownership analysis correcte |
| P6 | Wirer les 3 scripts de garde en CI | `.github/workflows/` | Régressions bloquées |
| P7 | Tests `compile_and_run` avec vérification de sortie | `axle_cli/tests/` | Garantie de correction |
| P8 | Rejeter `for-of` non-Range en sema (pas en codegen) | `hir_builder/stmt/loops.rs` | UX erreur claire |

### 🟢 Priorité 3 — Architecture long terme (> 1 semaine)

| # | Action | Fichier(s) | Impact |
|---|---|---|---|
| P9 | Split `SemaCtx` → `IdTable` / `SignatureTable` / `LowerCtx` typés par phase | `hir_builder/mod.rs`, `ctx.rs` | Architecture robuste |
| P10 | Unifier `fn_return_types` avec `program.functions[id].return_type` | `hir_builder/ctx.rs` | Éliminer double vérité |
| P11 | HIR pretty-printer dédié (pas `{:#?}`) | `axle_hir/src/pretty.rs` (nouveau) | Debug compilateur |
| P12 | Index `HashMap` dans `stdlib_metadata` | `axle_hir/src/stdlib_metadata.rs` | Compile time sur gros projets |
| P13 | `HirCallTarget::Constructor` → `HeapAlloc` en sema | `hir_builder/expr/calls.rs` | Escape analysis couvre ce path |

---

## 9. Annexe — Cartographie des fichiers clés

### Fichiers performance-critiques

```
axle_sema/src/hir_builder/escape.rs          ← escape analysis (P1)
axle_sema/src/hir_builder/expr/collections.rs ← T[N] allocation (P4)
axle_sema/src/hir_builder/expr/allocation.rs  ← new Foo() lowering
axle_codegen/src/hir_codegen/allocation.rs    ← heap/stack/arena dispatch
axle_codegen/src/hir_codegen/aggregates.rs    ← array_repeat → build_array_malloc
axle_codegen/src/hir_codegen/functions.rs     ← emit_body (P2 : arena_reset ici)
axle_runtime/src/arena.rs                     ← bump allocator (correct, sous-utilisé)
axle_runtime/src/refcount.rs                  ← shared allocator (correct)
```

### Fichiers ownership-critiques

```
axle_sema/src/hir_builder/ownership/mod.rs    ← entry point ownership check
axle_sema/src/hir_builder/ownership/flow.rs   ← lattice flow (649 LOC, loop fixpoint manquant)
axle_sema/src/hir_builder/ownership/consume.rs ← check branch-blind actif par défaut
axle_hir/src/ty.rs                            ← HirType::HeapOwned / ArenaRef / Borrow
axle_common/src/abi.rs                        ← OwnershipKind
```

### Fichiers CLI/CI

```
axle_cli/src/main.rs        ← flags manquants (P3)
axle_cli/src/pipeline.rs    ← PipelineOpts.check_flow_ownership
axle_cli/tests/euler.rs     ← tests sans vérification de sortie (P7)
.github/workflows/           ← CI sans scripts de garde (P6)
tools/check_layers.sh        ← non wiré
```

### Fichiers architecture

```
axle_sema/src/hir_builder/mod.rs     ← build_with_ctx, god-object LowerCtx
axle_sema/src/hir_builder/ctx.rs     ← SemaCtx = LowerCtx, NamingCache (P9, P10)
axle_sema/src/hir_builder/passes.rs  ← 3 passes preregister/sig/lower
axle_hir/src/stdlib_metadata.rs      ← lookup O(M×F) (P12)
axle_codegen/src/hir_codegen/mod.rs  ← EmitFnCtx guard, ProgramCodegen
axle_codegen/src/hir_codegen/alloca.rs ← build_entry_alloca canonical
```

---

*Audit réalisé par lecture complète des crates `axle_sema`, `axle_codegen`, `axle_runtime`, `axle_hir`, `axle_cli` et de la documentation interne `.claude/audit/`.*
