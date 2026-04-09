# 05 — MEMORY SAFETY (axle_safety)

> **Destinataire** : Agent Claude Code
> **Objectif** : Analyses de sûreté mémoire statiques à la compilation.
> **Prérequis** : Analyse sémantique (04) complétée
> **Crate** : `crates/axle_safety/`
> **Layer** : L2 — Analysis
> **Dépendances** : `axle_common` (TypedProgram, SafeProgram), `axle_ast`
> **Estimation** : 6-10 semaines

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

- **Faux positifs possibles** — le compilateur est conservatif
- **Zéro overhead runtime** — aucun coût sur le binaire produit
- **Garantie partielle** — objectif 95% des erreurs détectées statiquement

### Contrat architectural

Ce crate est **L2 — Analysis**. Il :
- Reçoit un `TypedProgram` depuis `axle_common` (jamais depuis `axle_sema` directement)
- Produit un `SafeProgram` dans `axle_common`
- Ne fait aucun I/O, aucun état global
- Ne dépend jamais de `axle_sema`, `axle_parser`, `axle_lexer`

```rust
// axle_common/src/phase_contracts.rs
pub struct SafeProgram {
    pub typed:            TypedProgram,
    pub defers_to_insert: Vec<DeferInstruction>,
}

pub struct DeferInstruction {
    pub function_name: String,
    pub variable:      String,
    pub after_span:    Span,
}
```

### Interface publique

```rust
//! Layer: L2 — Analysis
//! Crate axle_safety — Analyses de sûreté mémoire.
//! Depends on: axle_common, axle_ast

pub fn analyze(typed: &TypedProgram) -> Result<SafeProgram, Vec<SafetyError>> {
    let mut analyzer = SafetyAnalyzer::new(typed);
    analyzer.run()
}
```

### Pipeline

```
TypedProgram
    ├─▶ Auto-defer analysis     → Insère defer free() pour les malloc locaux
    ├─▶ Escape analysis         → Détermine quels pointeurs sortent du scope
    ├─▶ Use-after-free          → Vérifie qu'aucun pointeur freed n'est utilisé
    ├─▶ Double-free             → Vérifie qu'aucun pointeur n'est freed deux fois
    ├─▶ Null safety flow        → Vérifie accès aux nullables après null check
    ├─▶ Bounds check statique   → Vérifie indices constants sur tableaux statiques
    └─▶ Data race detection     → Vérifie accès aux shared sans lock
    ▼
SafeProgram
```

### SafetyError

```rust
#[derive(Debug, Clone)]
pub enum SafetyError {
    UseAfterFree            { variable: String, span: Span },
    ConditionalUseAfterFree { variable: String, span: Span },
    DoubleFree              { variable: String, span: Span },
    ConditionalDoubleFree   { variable: String, span: Span },
    NullDereference         { variable: String, span: Span },
    ConditionalNullDereference { variable: String, span: Span },
    OutOfBounds             { index: i64, size: u64, span: Span },
    NegativeIndex           { index: i64, span: Span },
    DataRace                { variable: String, span: Span, access_type: AccessType },
    InvalidMemoryModel      { reason: String, span: Span },
}

#[derive(Debug, Clone)]
pub enum AccessType { Read, Write }
```

---

## 2. Auto-Defer Analysis

### Règle

Si une variable locale est allouée avec `malloc`, et qu'elle :
- N'est PAS retournée par la fonction
- N'est PAS stockée dans un champ d'objet
- N'est PAS `shared`
- N'est PAS passée à une fonction externe inconnue

→ Le compilateur insère automatiquement `defer free(variable)`.

### Interaction avec le système de possession

**Allocation stratégies** — Le compilateur choisit entre deux stratégies :

1. **Arena allocation** (recommandé pour les valeurs locales)
   - Les ArenaAllocate (insertés par sémantique) ne nécessitent PAS de defer
   - La mémoire est libérée automatiquement quand l'arena sort du scope
   - Zéro overhead de defer insertion pour les allocations locales courtes

2. **Malloc allocation** (pour les valeurs qui échappent)
   - Nécessite auto-defer pour éviter les fuites
   - Utilisé quand escape analysis détecte qu'une valeur échappe le scope
   - L'analyse de possession (ownership) détermine si l'allocation échappe

**Paramètres possédés** — Les paramètres `own<T>` :
- Sont **consommés** à la fin de la fonction (propriété transférée)
- N'ont **pas besoin de defer** si le paramètre lui-même était malloc'd
- La responsabilité du free revient à **l'appelant** qui a transféré la possession
- L'analyse de possession (sémantique) enregistre que la variable est consumée

```rust
pub struct AutoDeferAnalysis<'a> {
    typed:  &'a TypedProgram,
    defers: Vec<DeferInstruction>,
}

impl<'a> AutoDeferAnalysis<'a> {
    pub fn analyze_function(&mut self, func: &FunctionDecl) {
        // Paramètres own<T> sont excédés de l'analyse auto-defer
        let owned_params: HashSet<String> = func.parameters.iter()
            .filter(|p| p.ownership == OwnershipKind::Owned)
            .map(|p| p.name.clone())
            .collect();

        for stmt in &func.body.statements {
            if let StatementKind::VariableDecl(var) = &stmt.kind {
                if let Some(init) = &var.initializer {
                    match &init.kind {
                        // Arena allocations n'ont pas besoin de defer
                        ExpressionKind::ArenaAllocate { .. } => {
                            // Rien à faire : freed automatiquement
                        }
                        // Malloc allocations : insérer defer si ne pas échapper
                        ExpressionKind::Malloc { .. } => {
                            if !owned_params.contains(&var.name)
                                && !self.does_escape(func, &var.name)
                            {
                                self.defers.push(DeferInstruction {
                                    function_name: func.name.clone(),
                                    variable:      var.name.clone(),
                                    after_span:    stmt.span,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn does_escape(&self, func: &FunctionDecl, var_name: &str) -> bool {
        let mut escapes = false;

        visit_all_expressions(&func.body, |expr| {
            match &expr.kind {
                ExpressionKind::Identifier(name) if name == var_name => {
                    if self.is_in_return_context(expr) { escapes = true; }
                }
                ExpressionKind::Assignment { target, value }
                    if references_var(value, var_name) && is_field_access(target) => {
                    escapes = true;
                }
                ExpressionKind::FunctionCall { args, .. }
                | ExpressionKind::MethodCall { args, .. } => {
                    // Vérifier l'ownership du paramètre correspondant
                    // Si le param est own<T>, la variable échappe
                    if args.iter().enumerate().any(|(i, a)| {
                        references_var(a, var_name) && {
                            func.parameters.get(i)
                                .map(|p| p.ownership == OwnershipKind::Owned)
                                .unwrap_or(true) // Conservatif si param inconnu
                        }
                    }) {
                        escapes = true;
                    }
                }
                ExpressionKind::Assignment { value, .. } if references_var(value, var_name) => {
                    escapes = true;
                }
                _ => {}
            }
        });

        escapes
    }
}
```

### Cas particuliers

| Situation | Auto-defer | Raison |
|-----------|-----------|--------|
| `const u: User = arena_new User()` | ❌ Non | Arena allocation — freed auto |
| `const p: ptr<i32> = malloc<i32>(1)` utilisation locale | ✅ Oui | Malloc local → defer inséré |
| `const p: ptr<i32> = malloc<i32>(1); return p` | ❌ Non | Échappe (retourné) |
| `const p: ptr<i32> = malloc<i32>(1); this.data = p` | ❌ Non | Échappe (stocké dans champ) |
| `let shared p: ptr<i32> = malloc<i32>(1)` | ❌ Non | Partagé → responsabilité appelant |
| `fn process(user: own<User>) { ... }` appel avec `process(u)` | ❌ Non | Possession transférée → libre à l'appelant |
| `const p: ptr<i32> = malloc<i32>(1); process(p)` où `process` prend `own<ptr<i32>>` | ❌ Non | Paramètre owned → libre dans callee |

---

## 3. Escape Analysis

### Détermine la stratégie d'allocation

L'escape analysis est exécutée **en sémantique** pour décider si une nouvelle allocation doit être :
- **Arena** — si la valeur reste locale (n'échappe pas)
- **Malloc** — si la valeur échappe (retournée, stockée, ou passée à `own<T>`)

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum EscapeStatus {
    Local,    // Reste local au scope → peut utiliser Arena
    Returned, // Retourné → doit utiliser Malloc
    Stored,   // Stocké dans un champ/struct → doit utiliser Malloc
    Passed,   // Passé à une fonction → dépend du ownership du param
    Unknown,  // Conservatif : traité comme Escaped → Malloc
}

#[derive(Debug, Clone, PartialEq)]
pub enum AllocationStrategy {
    Arena,   // Allouée sur l'arena de la requête, freed auto
    Malloc,  // Allouée sur le heap, necessité defer ou ownership transfer
}
```

### Interaction avec la possession

Quand une valeur est passée à une fonction :
- Si le paramètre est `own<T>` → la valeur **échappe** (possession transférée)
- Si le paramètre est `mut<T>` → la valeur **n'échappe pas** (peut rester arena)
- Si le paramètre est `shared<T>` → la valeur **échappe** (enregistrée dans refcount)
- Si le paramètre est `borrowed` (défaut) → la valeur **n'échappe pas** (reference only)

```rust
// Exemple : allocation strategy
fn new_user(name: &str) -> User {
    // Escape analysis : return User → ESCAPES
    // Stratégie : MALLOC (parce que retourné)
    let user: User = malloc<User>(); // Devient ExpressionKind::Malloc
    user.name = name;
    return user; // Possession transférée à l'appelant
}

fn process_user(mut<user>: User) {
    // Escape analysis : mut<user> dans param → NE PEUT PAS ÉCHAPPER
    // Le param lui-même peut être Arena si interne au scope
    let id: i64 = user.id;
    // Fin de scope : ownership mutable retourne à l'appelant
}

fn store_user(user: User) {
    // Paramètre implicite borrowed → pas d'ownership transfer
    let shared users: ArrayList<User> = []; // Wraps en ArrayList<shared<User>>
    users.add(user); // Copie + RefcountIncrement inséré
}
```

---

## 4. Use-After-Free Detection

```rust
#[derive(Debug, Clone, PartialEq)]
enum PointerState { Valid, Freed, Unset, Unknown }

fn detect_use_after_free(func: &FunctionDecl, cfg: &CFG) -> Vec<SafetyError> {
    let mut errors = Vec::new();
    let mut states: HashMap<String, PointerState> = HashMap::new();
    let mut worklist: VecDeque<BlockId> = VecDeque::from([cfg.entry]);
    let mut visited: HashSet<BlockId>   = HashSet::new();

    while let Some(block_id) = worklist.pop_front() {
        if !visited.insert(block_id) { continue; }
        let block = &cfg.blocks[&block_id];

        for stmt in &block.statements {
            match &stmt.kind {
                StatementKind::VariableDecl(var) if is_malloc(&var.initializer) => {
                    states.insert(var.name.clone(), PointerState::Valid);
                }
                StatementKind::Free(expr) => {
                    if let ExpressionKind::Identifier(name) = &expr.kind {
                        match states.get(name) {
                            Some(PointerState::Freed) => {
                                errors.push(SafetyError::DoubleFree { variable: name.clone(), span: stmt.span });
                            }
                            Some(PointerState::Unset) => {
                                errors.push(SafetyError::UseAfterFree { variable: name.clone(), span: stmt.span });
                            }
                            _ => {}
                        }
                        states.insert(name.clone(), PointerState::Freed);
                    }
                }
                StatementKind::Unset(name) => {
                    states.insert(name.clone(), PointerState::Unset);
                }
                _ => {
                    visit_expressions_in_stmt(stmt, |expr| {
                        if let ExpressionKind::Identifier(name) = &expr.kind {
                            match states.get(name) {
                                Some(PointerState::Freed | PointerState::Unset) => {
                                    errors.push(SafetyError::UseAfterFree { variable: name.clone(), span: expr.span });
                                }
                                _ => {}
                            }
                        }
                    });
                }
            }
        }

        for &succ in &block.successors { worklist.push_back(succ); }
    }

    errors
}

fn merge_states(a: &PointerState, b: &PointerState) -> PointerState {
    match (a, b) {
        (PointerState::Valid, PointerState::Valid) => PointerState::Valid,
        (PointerState::Freed, PointerState::Freed) => PointerState::Freed,
        _ => PointerState::Unknown,
    }
}
```

---

## 5. Double-Free Detection

Intégrée dans `detect_use_after_free` — si `free(p)` est appelé quand l'état de `p` est déjà `Freed`.

---

## 6. Null Safety Flow Analysis

```rust
#[derive(Debug, Clone, PartialEq)]
enum NullState { MaybeNull, NotNull, Null, Unknown }

struct NullFlowAnalysis {
    states: HashMap<String, NullState>,
    errors: Vec<SafetyError>,
}

impl NullFlowAnalysis {
    fn check_expression(&mut self, expr: &Expression) {
        match &expr.kind {
            // Accès de champ sur une variable nullable sans null check
            ExpressionKind::FieldAccess { object, .. }
            | ExpressionKind::MethodCall { object, .. } => {
                if let ExpressionKind::Identifier(name) = &object.kind {
                    if let Some(NullState::MaybeNull | NullState::Null) = self.states.get(name) {
                        self.errors.push(SafetyError::NullDereference {
                            variable: name.clone(), span: object.span,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn process_if(&mut self, condition: &Expression, then_block: &Block, else_block: Option<&Block>) {
        // Extraire le null check : if (x != null) ou if (x == null)
        if let Some((var_name, check)) = extract_null_check(condition) {
            // Then branch : appliquer narrowing
            let then_state = match check {
                IsNullCheck::NotNull => NullState::NotNull,
                IsNullCheck::IsNull  => NullState::Null,
            };
            let saved_state = self.states.get(&var_name).cloned();
            self.states.insert(var_name.clone(), then_state);
            for stmt in &then_block.statements { self.check_statement(stmt); }

            // Else branch : état opposé
            if let Some(else_b) = else_block {
                let else_state = match check {
                    IsNullCheck::NotNull => NullState::MaybeNull,
                    IsNullCheck::IsNull  => NullState::NotNull,
                };
                self.states.insert(var_name.clone(), else_state);
                for stmt in &else_b.statements { self.check_statement(stmt); }
            }

            // Après le if : restaurer à Unknown (merge)
            self.states.insert(var_name, saved_state.unwrap_or(NullState::Unknown));
        }
    }
}

fn extract_null_check(expr: &Expression) -> Option<(String, IsNullCheck)> {
    if let ExpressionKind::Binary { left, op, right } = &expr.kind {
        let var_name = match (&left.kind, &right.kind) {
            (ExpressionKind::Identifier(name), ExpressionKind::NullLiteral)
            | (ExpressionKind::NullLiteral, ExpressionKind::Identifier(name)) => name.clone(),
            _ => return None,
        };
        match op {
            BinaryOp::Ne => Some((var_name, IsNullCheck::NotNull)),
            BinaryOp::Eq => Some((var_name, IsNullCheck::IsNull)),
            _ => None,
        }
    } else { None }
}

enum IsNullCheck { IsNull, NotNull }
```

---

## 7. Bounds Checking Statique

Uniquement si l'index ET la taille sont connus à la compilation.

```rust
fn check_bounds(expr: &Expression, type_map: &TypeMap) -> Option<SafetyError> {
    if let ExpressionKind::IndexAccess { object, index } = &expr.kind {
        let array_size = match type_map.get(&node_key(object)) {
            Some(AxleType::Array { size: Some(n), .. }) => *n,
            _ => return None,
        };
        let index_value = match &index.kind {
            ExpressionKind::IntLiteral(v) => *v,
            _ => return None,
        };
        if index_value < 0 {
            return Some(SafetyError::NegativeIndex { index: index_value, span: expr.span });
        }
        if index_value >= array_size as i64 {
            return Some(SafetyError::OutOfBounds { index: index_value, size: array_size, span: expr.span });
        }
    }
    None
}
```

---

## 8. Data Race Detection

### Règles fondamentales

Toute variable `shared` écrite **hors d'un bloc `synchronized`** est une data race.

```axle
let shared counter: i64 = 0

// ❌ E0303 — data race
public increment(): void {
    counter++  // Hors synchronized
}

// ✅ OK
public increment(): void {
    synchronized (lockObj) { counter++ }
}

// ✅ OK aussi — atomic n'a pas besoin de lock
let atomic requests: i64 = 0
public handle(): void {
    requests++  // Atomic → OK
}
```

### Refcount operations avec shared<T>

Collections qui contiennent `shared<T>` doivent synchroniser les opérations de refcount :

```axle
let shared users: ArrayList<User> = []

// ✅ RefcountIncrement est implicite et synchronisé
public addUser(user: User): void {
    synchronized (users) {
        users.add(user)  // Insère RefcountIncrement sous lock
    }
}

// ✅ RefcountDecrement est implicite et synchronisé lors du removal
public removeUser(idx: i64): void {
    synchronized (users) {
        users.removeAt(idx)  // Insère RefcountDecrement sous lock
    }
}
```

### Implémentation

```rust
fn check_data_races(func: &FunctionDecl, symbols: &SymbolTable) -> Vec<SafetyError> {
    let mut errors = Vec::new();
    let mut lock_depth = 0i32;

    visit_statements_recursive(&func.body, |stmt| {
        match &stmt.kind {
            StatementKind::Synchronized { .. } => { lock_depth += 1; }
            _ => {
                visit_expressions_in_stmt(stmt, |expr| {
                    match &expr.kind {
                        // Vérifier les écritures non synchronisées
                        ExpressionKind::Assignment { target, .. }
                        | ExpressionKind::CompoundAssignment { target, .. } => {
                            if let ExpressionKind::Identifier(name) = &target.kind {
                                if is_shared_variable(name, symbols)
                                    && !is_atomic_variable(name, symbols)
                                    && lock_depth == 0
                                {
                                    errors.push(SafetyError::DataRace {
                                        variable:    name.clone(),
                                        span:        expr.span,
                                        access_type: AccessType::Write,
                                    });
                                }
                            }
                        }
                        // RefcountIncrement/Decrement : vérifier contexte synchronized
                        ExpressionKind::RefcountIncrement { object, .. }
                        | ExpressionKind::RefcountDecrement { object, .. } => {
                            // Ces opérations accèdent à la refcount du shared<T>
                            // Vérifier que le conteneur (ArrayList, etc.) est sous lock
                            if let ExpressionKind::Identifier(name) = &object.kind {
                                if is_shared_variable(name, symbols) && lock_depth == 0 {
                                    errors.push(SafetyError::DataRace {
                                        variable:    name.clone(),
                                        span:        expr.span,
                                        access_type: AccessType::Write, // Modifie refcount
                                    });
                                }
                            }
                        }
                        _ => {}
                    }
                });
            }
        }
    });

    errors
}
```

**Notes** :
- Les variables `atomic` ne nécessitent pas de `synchronized` — leurs opérations sont atomiques
- Les `RefcountIncrement` et `RefcountDecrement` modifient la refcount (écritures) → doivent être synchronisées
- Les collections qui contiennent `shared<T>` s'auto-wrappent, donc `add` et `remove` insèrent implicitement ces opérations
- La sémantique insère `RefcountIncrement` quand `shared<T>` est stocké, et `RefcountDecrement` quand retiré

---

## 9. Architecture CFG

```rust
pub type BlockId = usize;

pub struct CFG {
    pub blocks: HashMap<BlockId, BasicBlock>,
    pub entry:  BlockId,
    pub exit:   BlockId,
}

pub struct BasicBlock {
    pub id:           BlockId,
    pub statements:   Vec<Statement>,
    pub successors:   Vec<BlockId>,
    pub predecessors: Vec<BlockId>,
}

impl CfgBuilder {
    pub fn build_from_function(func: &FunctionDecl) -> CFG {
        let mut builder = Self::new();
        let entry = builder.new_block();
        builder.current = entry;
        for stmt in &func.body.statements { builder.process_stmt(stmt); }
        CFG { blocks: builder.blocks, entry, exit: builder.current }
    }

    fn process_stmt(&mut self, stmt: &Statement) {
        match &stmt.kind {
            StatementKind::If { then_block, else_block, .. } => {
                let then_b  = self.new_block();
                let merge_b = self.new_block();
                self.add_edge(self.current, then_b);

                let saved = self.current;
                self.current = then_b;
                for s in &then_block.statements { self.process_stmt(s); }
                self.add_edge(self.current, merge_b);

                if let Some(else_ast) = else_block {
                    let else_b = self.new_block();
                    self.add_edge(saved, else_b);
                    self.current = else_b;
                    for s in &else_ast.statements { self.process_stmt(s); }
                    self.add_edge(self.current, merge_b);
                } else {
                    self.add_edge(saved, merge_b);
                }
                self.current = merge_b;
            }

            StatementKind::While { body, .. }
            | StatementKind::ForEach { body, .. }
            | StatementKind::ForIn  { body, .. } => {
                let cond_b = self.new_block();
                let body_b = self.new_block();
                let exit_b = self.new_block();
                self.add_edge(self.current, cond_b);
                self.add_edge(cond_b, body_b);
                self.add_edge(cond_b, exit_b);
                self.current = body_b;
                for s in &body.statements { self.process_stmt(s); }
                self.add_edge(self.current, cond_b); // Back edge
                self.current = exit_b;
            }

            StatementKind::Return(_) => {
                self.blocks.get_mut(&self.current).unwrap().statements.push(stmt.clone());
                let dead = self.new_block();
                self.current = dead;
            }

            _ => {
                self.blocks.get_mut(&self.current).unwrap().statements.push(stmt.clone());
            }
        }
    }
}
```

---

## 10. Critères de Validation

### Analyses de mémoire

- [ ] `cargo test -p axle_safety` — tous les tests passent
- [ ] Auto-defer : `const p: ptr<i32> = malloc<i32>(1)` sans escape → defer inséré
- [ ] Arena allocation : `const u: User = arena_new User()` → aucun defer inséré
- [ ] Use-after-free : `free(p); *p` → `SafetyError::UseAfterFree`
- [ ] Double-free : `free(p); free(p)` → `SafetyError::DoubleFree`
- [ ] Null safety : `let x: string | null; x.length()` → `SafetyError::NullDereference`
- [ ] Null narrowing : `if (x != null) { x.length() }` → OK
- [ ] Bounds check : `const arr: i32[5]; arr[10]` → `SafetyError::OutOfBounds`

### Système de possession

- [ ] Paramètres `own<T>` ne nécessitent pas auto-defer (possession transférée)
- [ ] Escape analysis considère ownership qualifiers des paramètres
- [ ] Valeurs passées à `own<T>` marquées comme Escaped
- [ ] Valeurs passées à `mut<T>` ou `borrowed` ne marquées comme Escaped
- [ ] Collections auto-wrap en `ArrayList<shared<T>>`

### Data race avec refcount

- [ ] Data race : `let shared c: i64; c++` sans synchronized → `SafetyError::DataRace`
- [ ] `let atomic requests: i64` : `requests++` sans synchronized → OK (pas d'erreur)
- [ ] RefcountIncrement dans collections synchronized → OK
- [ ] RefcountIncrement hors synchronized → `SafetyError::DataRace`
- [ ] RefcountDecrement hors synchronized → `SafetyError::DataRace`

### Intégrité générale

- [ ] Branches if/else gérées via CFG avec merge des états
- [ ] `SafeProgram` dans `axle_common` (pas dans `axle_safety`)
- [ ] Zéro dépendance vers `axle_sema`, `axle_parser`, `axle_lexer`
- [ ] Tous les ExpressionKind (malloc, arena_allocate, refcount_*) gérés
- [ ] Validation critères de 04-SEMA satisfaits (allocation strategy, ownership types)

**Prochaine étape** → [06-CODEGEN.md](06-CODEGEN.md)

---

*Last Updated : 2026-04-09*
