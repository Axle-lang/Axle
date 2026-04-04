# 05 — MEMORY SAFETY (axle_safety)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter toutes les analyses de sûreté mémoire à la compilation.
> **Prérequis** : Analyse sémantique (04) complétée
> **Crate** : `crates/axle_safety/`
> **Estimation** : 6-10 semaines (phase la plus critique)

---

## SOMMAIRE

1. [Vue d'ensemble](#1-vue-densemble)
2. [Auto-defer analysis](#2-auto-defer-analysis)
3. [Escape analysis](#3-escape-analysis)
4. [Use-after-free detection](#4-use-after-free-detection)
5. [Double-free detection](#5-double-free-detection)
6. [Null safety flow analysis](#6-null-safety-flow-analysis)
7. [Bounds checking statique](#7-bounds-checking-statique)
8. [Data race detection](#8-data-race-detection)
9. [Architecture CFG](#9-architecture-cfg)
10. [Critères de validation](#10-critères-de-validation)

---

## 1. Vue d'Ensemble

### Toutes les analyses sont statiques (compile-time)

Axle ne fait PAS d'analyse à l'exécution (pas de sanitizer runtime). Tout est détecté par le compilateur. Cela signifie :
- **Faux positifs possibles** — le compilateur peut rejeter du code correct (conservatif)
- **Pas de faux négatifs** — si le compilateur accepte, c'est garanti safe (objectif 95%)
- **Pas de coût runtime** — zéro overhead en performance

### Pipeline des analyses

```
AST annoté (types résolus)
    │
    ▼ Construire le CFG (Control Flow Graph)
    │
    ├─▶ Auto-defer analysis     → Insère les defer free() automatiques
    ├─▶ Escape analysis         → Détermine quels pointeurs "s'échappent" du scope
    ├─▶ Use-after-free detection → Vérifie qu'aucun pointeur freed n'est utilisé
    ├─▶ Double-free detection   → Vérifie qu'aucun pointeur n'est freed deux fois
    ├─▶ Null safety analysis    → Vérifie que les nullables sont vérifiés avant usage
    ├─▶ Bounds check analysis   → Vérifie les indices de tableaux constants
    └─▶ Data race detection     → Vérifie que shared est protégé par lock
    │
    ▼ AST vérifié + instructions de defer générées
```

### Énumération SafetyError

```rust
pub enum SafetyError {
    /// Utilisation d'un pointeur après free()
    UseAfterFree {
        variable: String,
        span: Span,
    },
    
    /// Utilisation conditionnelle après free (if-else path divergence)
    ConditionalUseAfterFree {
        variable: String,
        span: Span,
    },
    
    /// free() appelé deux fois sur le même pointeur
    DoubleFree {
        variable: String,
        span: Span,
    },
    
    /// Conditionnelle double-free (if-else path divergence)
    ConditionalDoubleFree {
        variable: String,
        span: Span,
    },
    
    /// Déréférence d'un pointeur nullable sans vérification null
    NullDereference {
        variable: String,
        span: Span,
    },
    
    /// Déréférence conditionnelle nullable sans vérification dans une branche
    ConditionalNullDereference {
        variable: String,
        span: Span,
    },
    
    /// Accès tableau hors limites (index statiquement connu)
    OutOfBounds {
        index: i64,
        size: u64,
        span: Span,
    },
    
    /// Index de tableau négatif
    NegativeIndex {
        index: i64,
        span: Span,
    },
    
    /// Data race : accès non-synchronisé à une variable shared
    DataRace {
        variable: String,
        span: Span,
        access_type: AccessType,
    },
    
    /// Violation du modèle de mémoire (ex: unsafe cast invalide)
    InvalidMemoryModel {
        reason: String,
        span: Span,
    },
}

pub enum AccessType {
    Read,
    Write,
}
```

---

## 2. Auto-Defer Analysis

### Règle

**Si une variable locale est allouée avec `malloc`, n'est PAS retournée, PAS partagée (shared), et PAS stockée dans une structure/champ, le compilateur insère automatiquement `defer free(variable)` juste après l'allocation.**

### Algorithme

```rust
pub struct AutoDeferAnalysis {
    defers_to_insert: Vec<DeferInstruction>,
}

pub struct DeferInstruction {
    pub variable: String,
    pub block_id: usize,       // ID du bloc CFG où insérer le defer
}

fn analyze_function(func: &FunctionDecl, cfg: &CFG) -> Vec<DeferInstruction> {
    let mut defers = Vec::new();

    for (block_id, block) in &cfg.blocks {
        for stmt in &block.statements {
            if let StatementKind::VariableDecl(var) = &stmt.kind {
                if let Some(Expression { kind: ExpressionKind::Malloc { .. }, .. }) = &var.initializer {
                    // C'est un malloc local
                    let escapes = does_variable_escape(func, &var.name);

                    if !escapes {
                        defers.push(DeferInstruction {
                            variable: var.name.clone(),
                            block_id: *block_id,
                        });
                    }
                }
            }
        }
    }
    defers
}
```

### does_variable_escape — Les cas

```rust
/// Vérifie si un pointeur "s'échappe" de la fonction courante.
fn does_variable_escape(func: &FunctionDecl, var_name: &str) -> bool {
    let mut escapes = false;

    visit_expressions(&func.body, |expr| {
        match &expr.kind {
            // Cas 1 : retourné → escape
            // return buffer;
            ExpressionKind::Return(Some(inner)) if references_var(inner, var_name) => {
                escapes = true;
            }

            // Cas 2 : stocké dans un champ → escape
            // (*node).next = buffer;
            // this.data = buffer;
            ExpressionKind::Assignment { target, value } if references_var(value, var_name) => {
                if is_field_access(target) || is_dereference_field(target) {
                    escapes = true;
                }
            }

            // Cas 3 : passé à une variable shared → escape
            // globalBuffer = buffer;
            ExpressionKind::Assignment { target, value } if references_var(value, var_name) => {
                if is_shared_variable(target) {
                    escapes = true;
                }
            }

            // Cas 4 : passé à une fonction qui stocke (heuristique)
            // addToList(buffer) → on ne peut pas savoir si la liste stocke
            // → CONSERVATIF : si passé comme argument à une fonction, on check la signature
            ExpressionKind::FunctionCall { args, .. } => {
                for arg in args {
                    if references_var(arg, var_name) {
                        // Si le paramètre est ptr<T> et la fonction n'est pas connue → escape
                        // Si la fonction est connue et ne stocke pas → ok
                        // → Par défaut : escape = true (conservatif)
                        escapes = true;
                    }
                }
            }

            // Cas 5 : assigné à une autre variable locale → l'autre variable hérite du defer
            // var other = buffer; → buffer ne reçoit PAS de defer, other oui? Non.
            // → On ne defer que la variable originale du malloc.
            // → Si assigné à une autre variable, c'est un alias → escape
            ExpressionKind::Assignment { value, .. } if references_var(value, var_name) => {
                escapes = true;
            }

            _ => {}
        }
    });

    escapes
}
```

### Cas spéciaux

| Situation | Auto-defer ? | Raison |
|-----------|-------------|--------|
| `var p = malloc<i32>(1);` + utilisation locale | ✅ Oui | N'échappe pas |
| `var p = malloc<i32>(1); return p;` | ❌ Non | Retourné |
| `var p = malloc<i32>(1); this.data = p;` | ❌ Non | Stocké dans champ |
| `var p = malloc<i32>(1); shared_global = p;` | ❌ Non | Variable shared |
| `var p = malloc<i32>(1); someFunction(p);` | ❌ Non (conservatif) | Pourrait être stocké |
| `var p = malloc<i32>(1); var q = p;` | ❌ Non | Alias créé |
| `var p = malloc<i32>(1); free(p);` | ❌ Non | Déjà freed manuellement |
| `var p = malloc<i32>(1); defer free(p);` | ❌ Non | Déjà defer manuel |

---

## 3. Escape Analysis

### Objectif

Déterminer pour chaque allocation si le pointeur reste local au scope ou s'échappe. Utilisé par auto-defer et par les optimisations LLVM.

### Implémentation : Data Flow Analysis

```rust
#[derive(Debug, Clone, PartialEq)]
enum EscapeState {
    Local,          // Ne quitte jamais le scope
    MayEscape,      // Pourrait s'échapper (conservatif)
    Escaped,        // S'échappe définitivement
}

struct EscapeAnalyzer {
    states: HashMap<String, EscapeState>,
}

impl EscapeAnalyzer {
    fn analyze_block(&mut self, block: &Block) {
        for stmt in &block.statements {
            self.analyze_statement(stmt);
        }
    }

    fn analyze_statement(&mut self, stmt: &Statement) {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => {
                if is_malloc_init(&v.initializer) {
                    self.states.insert(v.name.clone(), EscapeState::Local);
                }
            }
            StatementKind::Return(Some(expr)) => {
                for var in extract_variable_refs(expr) {
                    if let Some(state) = self.states.get_mut(&var) {
                        *state = EscapeState::Escaped;
                    }
                }
            }
            // ... analyser chaque statement pour les cas d'escape
            _ => {}
        }
    }
}
```

---

## 4. Use-After-Free Detection

### Algorithme

Sur le CFG, tracker l'état de chaque pointeur : `Alive` / `Freed` / `MaybeFreed`.

```rust
#[derive(Debug, Clone, PartialEq)]
enum PointerState {
    Uninitialized,
    Alive,
    Freed,         // free() explicite ou defer free() exécuté
    MaybeFreed,    // freed dans une branche d'un if, mais pas l'autre
}

fn check_use_after_free(func: &FunctionDecl) -> Vec<SafetyError> {
    let cfg = CfgBuilder::build_from_function(func);
    let mut errors = Vec::new();

    // Pour chaque variable pointeur, tracker son état à travers le CFG
    for (var, alloc_block_id) in find_all_pointer_vars(func) {
        let mut states: HashMap<BlockId, PointerState> = HashMap::new();
        states.insert(alloc_block_id, PointerState::Alive);

        // Propagation forward sur le CFG
        for node in cfg.topological_order() {
            let incoming_states: Vec<PointerState> = cfg.predecessors(node)
                .map(|pred| states.get(&pred).cloned().unwrap_or(PointerState::Uninitialized))
                .collect();

            // Merge : si un prédécesseur est Freed et un autre Alive → MaybeFreed
            let merged = merge_states(&incoming_states);

            // Vérifier les usages dans ce nœud
            if uses_variable(cfg.node(node), &var) {
                if merged == PointerState::Freed || merged == PointerState::MaybeFreed {
                    errors.push(SafetyError::UseAfterFree {
                        variable: var.clone(),
                        use_span: cfg.node(node).span,
                        free_span: find_free_span(func, &var),
                    });
                }
            }

            // Mettre à jour l'état si ce nœud contient free(var)
            if frees_variable(cfg.node(node), &var) {
                states.insert(node, PointerState::Freed);
            } else {
                states.insert(node, merged);
            }
        }
    }
    errors
}
```

### Exemples

```axle
var p = malloc<i32>(1);
free(p);
print(*p);  // ❌ E1001: Use of 'p' after free at line 2

var p = malloc<i32>(1);
if (condition) {
    free(p);
}
print(*p);  // ❌ E1002: 'p' may have been freed at line 3 (conditional free)

var p = malloc<i32>(1);
if (condition) {
    free(p);
} else {
    free(p);
}
// OK : p freed dans les deux branches, pas d'usage après
```

---

## 5. Double-Free Detection

### Algorithme

Similaire à UAF mais on vérifie qu'un pointeur `Freed` n'est pas freed à nouveau.

```rust
fn check_double_free(func: &FunctionDecl) -> Vec<SafetyError> {
    // Même approche CFG que UAF
    // Si un free() est atteint quand l'état est déjà Freed → erreur
    let cfg = CfgBuilder::build_from_function(func);
    let mut errors = Vec::new();

    for (var, _) in find_all_pointer_vars(func) {
        let mut state = PointerState::Alive;

        for node in cfg.topological_order() {
            if frees_variable(cfg.node(node), &var) {
                if state == PointerState::Freed {
                    errors.push(SafetyError::DoubleFree {
                        variable: var.clone(),
                        first_free: find_first_free_span(func, &var),
                        second_free: cfg.node(node).span,
                    });
                }
                state = PointerState::Freed;
            }
        }
    }
    errors
}
```

---

## 6. Null Safety Flow Analysis

### Algorithme

Après un `if (x != null)`, dans le then-block, `x` est garanti non-null.

```rust
struct NullFlowAnalysis {
    // Pour chaque variable nullable, son état dans le scope courant
    null_states: HashMap<String, NullState>,
}

#[derive(Clone)]
enum NullState {
    MaybeNull,     // Pas encore vérifié
    NotNull,       // Vérifié non-null (dans un if branch)
    Null,          // Vérifié null
    Unknown,       // Après un merge de branches
}

fn check_null_safety(&mut self, stmt: &Statement) {
    match &stmt.kind {
        StatementKind::If { condition, then_block, else_block, .. } => {
            // Analyser la condition pour le null narrowing
            if let Some((var, is_not_null)) = extract_null_check(condition) {
                if is_not_null {
                    // Dans then_block, var est NotNull
                    self.null_states.insert(var.clone(), NullState::NotNull);
                    self.check_block(then_block);
                    // Restaurer l'état après le bloc
                    self.null_states.insert(var, NullState::MaybeNull);
                }
            }
        }
        _ => {
            // Vérifier les accès à des variables nullables
            visit_expressions(stmt, |expr| {
                if let ExpressionKind::FieldAccess { object, .. } = &expr.kind {
                    if let ExpressionKind::Identifier(name) = &object.kind {
                        if let Some(NullState::MaybeNull) = self.null_states.get(name) {
                            if is_nullable_type(&object.resolved_type) {
                                self.errors.push(SafetyError::NullAccess {
                                    variable: name.clone(),
                                    span: expr.span,
                                });
                            }
                        }
                    }
                }
            });
        }
    }
}

/// Extrait un null check : `x != null` → Some(("x", true))
/// `x == null` → Some(("x", false))
fn extract_null_check(expr: &Expression) -> Option<(String, bool)> {
    if let ExpressionKind::Binary { left, op, right } = &expr.kind {
        match (left.as_ref(), op, right.as_ref()) {
            (Expression { kind: ExpressionKind::Identifier(name), .. },
             BinaryOp::NotEq,
             Expression { kind: ExpressionKind::NullLiteral, .. })
                => Some((name.clone(), true)),  // x != null → not null in then
            (Expression { kind: ExpressionKind::Identifier(name), .. },
             BinaryOp::Eq,
             Expression { kind: ExpressionKind::NullLiteral, .. })
                => Some((name.clone(), false)), // x == null → null in then
            _ => None,
        }
    } else {
        None
    }
}
```

---

## 7. Bounds Checking Statique

### Algorithme

Si un index est une constante connue à la compilation et que la taille du tableau est connue, vérifier que l'index est dans les bornes.

```rust
fn check_bounds(expr: &Expression) -> Option<SafetyError> {
    if let ExpressionKind::IndexAccess { object, index } = &expr.kind {
        let array_size = get_static_array_size(object);  // None si taille dynamique
        let index_value = get_constant_value(index);      // None si pas constant

        if let (Some(size), Some(idx)) = (array_size, index_value) {
            if idx < 0 || idx >= size as i64 {
                return Some(SafetyError::OutOfBounds {
                    index: idx,
                    size,
                    span: expr.span,
                });
            }
        }
    }
    None
}
```

---

## 8. Data Race Detection

### Règle

**Toute variable `shared` accédée en écriture DOIT être protégée par un lock (Mutex, RWLock, ou synchronized).**

```rust
fn check_data_races(func: &FunctionDecl) -> Vec<SafetyError> {
    let mut errors = Vec::new();

    visit_expressions(&func.body, |expr, context| {
        match &expr.kind {
            // Écriture à une variable shared
            ExpressionKind::Assignment { target, .. } |
            ExpressionKind::CompoundAssignment { target, .. } => {
                if is_shared_variable(target) && !context.is_inside_lock() {
                    errors.push(SafetyError::DataRace {
                        variable: extract_var_name(target),
                        span: expr.span,
                        access_type: AccessType::Write,
                    });
                }
            }
            // Lecture d'une variable shared (aussi dangereux si autre thread écrit)
            ExpressionKind::Identifier(name) if is_shared(name) => {
                if !context.is_inside_lock() && used_in_expression_context(expr) {
                    errors.push(SafetyError::DataRace {
                        variable: name.clone(),
                        span: expr.span,
                        access_type: AccessType::Read,
                    });
                }
            }
            _ => {}
        }
    });
    errors
}
```

---

## 9. Architecture CFG

### Control Flow Graph

Le CFG est la fondation de toutes les analyses de safety. Chaque nœud = un basic block (séquence d'instructions sans branchement).

```rust
pub type BlockId = usize;

pub struct CFG {
    pub blocks: HashMap<BlockId, BasicBlock>,
    pub entry: BlockId,
    pub exit: BlockId,
}

pub struct BasicBlock {
    pub id: BlockId,
    pub statements: Vec<Statement>,
    pub successors: Vec<BlockId>,
    pub predecessors: Vec<BlockId>,
}

/// Construire le CFG depuis une fonction
impl CfgBuilder {
    pub fn build_from_function(func: &FunctionDecl) -> CFG {
        let mut builder = Self::new();

        let entry = builder.new_block();
        builder.set_current(entry);

        for stmt in &func.body.statements {
            builder.add_statement(stmt);

            match &stmt.kind {
                StatementKind::If { .. } => {
                    let then_block = builder.new_block();
                    let else_block = builder.new_block();
                    let merge_block = builder.new_block();
                    builder.add_edge(builder.current(), then_block);
                    builder.add_edge(builder.current(), else_block);
                    // Recurse into then/else, connect to merge
                    builder.add_edge(then_block, merge_block);
                    builder.add_edge(else_block, merge_block);
                    builder.set_current(merge_block);
                }
                StatementKind::While { .. } => {
                    let cond_block = builder.new_block();
                    let body_block = builder.new_block();
                    let exit_block = builder.new_block();
                    builder.add_edge(builder.current(), cond_block);
                    builder.add_edge(cond_block, body_block);
                    builder.add_edge(cond_block, exit_block);
                    builder.add_edge(body_block, cond_block); // Back edge
                    builder.set_current(exit_block);
                }
                StatementKind::Return(_) => {
                    builder.add_edge(builder.current(), builder.exit());
                }
                _ => {}
            }
        }

        builder.build()
    }
}
```

---

## 10. Critères de Validation

### Cette phase est terminée quand :

- [ ] Auto-defer insère `defer free()` pour les malloc locaux non-escapés
- [ ] Use-after-free détecté : `free(p); *p;` → erreur
- [ ] Double-free détecté : `free(p); free(p);` → erreur
- [ ] Null safety : `var x: T|null; x.field;` → erreur
- [ ] Null narrowing : `if (x != null) { x.field; }` → OK
- [ ] Bounds checking : `var a: i32[5]; a[10];` → erreur
- [ ] Data race : `shared var c; c++;` sans lock → erreur
- [ ] Tous les cas conditionnels (if/else) sont gérés via le CFG
- [ ] Tests : au moins 100 programmes compile_fail avec chaque type d'erreur safety

### Prochaine étape → `06-CODEGEN.md`
