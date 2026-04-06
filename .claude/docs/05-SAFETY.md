# 05 — MEMORY SAFETY (axle_safety)

> **Destinataire** : Agent Claude Code
> **Objectif** : Analyses de sûreté mémoire statiques à la compilation.
> **Prérequis** : Analyse sémantique (04) complétée
> **Crate** : `crates/axle_safety/`
> **Layer** : L2 — Analysis
> **Dépendances** : `axle_common` (TypedProgram, SafeProgram), `axle_ast`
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

Axle ne fait PAS d'analyse à l'exécution. Cela signifie :
- **Faux positifs possibles** — le compilateur peut rejeter du code correct (conservatif)
- **Zéro overhead runtime** — aucun coût en performance sur le binaire produit
- **Garantie partielle** — objectif 95% des erreurs détectées statiquement

### Contrat architectural

Ce crate est **L2 — Analysis**. Il :
- Reçoit un `TypedProgram` depuis `axle_common` (jamais depuis `axle_sema`)
- Produit un `SafeProgram` dans `axle_common`
- Ne fait aucun I/O, aucun état global

```rust
// axle_common/src/phase_contracts.rs
pub struct SafeProgram {
    pub typed: TypedProgram,
    pub defers_to_insert: Vec<DeferInstruction>,  // Auto-defer générés
}

pub struct DeferInstruction {
    pub function_name: String,
    pub variable: String,
    pub after_span: Span,  // Insérer le defer après cette position
}
```

### Interface publique

```rust
//! Layer: L2 — Analysis
//! Crate axle_safety — Analyses de sûreté mémoire.

pub fn analyze(typed: &TypedProgram) -> Result<SafeProgram, Vec<SafetyError>> {
    let mut analyzer = SafetyAnalyzer::new(typed);
    analyzer.run()
}
```

### Pipeline des analyses

```
TypedProgram (types résolus)
    │
    ▼ Construire le CFG pour chaque fonction
    │
    ├─▶ Auto-defer analysis     → Insère defer free() pour les malloc locaux
    ├─▶ Escape analysis         → Détermine quels pointeurs sortent du scope
    ├─▶ Use-after-free          → Vérifie qu'aucun pointeur freed n'est utilisé
    ├─▶ Double-free             → Vérifie qu'aucun pointeur n'est freed deux fois
    ├─▶ Null safety flow        → Vérifie accès aux nullables après null check
    ├─▶ Bounds check statique   → Vérifie indices constants sur tableaux statiques
    └─▶ Data race detection     → Vérifie accès aux shared sans lock
    │
    ▼ SafeProgram (AST vérifié + instructions de defer)
```

### Énumération SafetyError

```rust
#[derive(Debug, Clone)]
pub enum SafetyError {
    UseAfterFree { variable: String, span: Span },
    ConditionalUseAfterFree { variable: String, span: Span },
    DoubleFree { variable: String, span: Span },
    ConditionalDoubleFree { variable: String, span: Span },
    NullDereference { variable: String, span: Span },
    ConditionalNullDereference { variable: String, span: Span },
    OutOfBounds { index: i64, size: u64, span: Span },
    NegativeIndex { index: i64, span: Span },
    DataRace { variable: String, span: Span, access_type: AccessType },
    InvalidMemoryModel { reason: String, span: Span },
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
- N'est PAS partagée (shared)
- N'est PAS passée à une fonction externe inconnue

→ Le compilateur insère automatiquement `defer free(variable)` juste après la déclaration.

### Algorithme

```rust
pub struct AutoDeferAnalysis<'a> {
    typed: &'a TypedProgram,
    defers: Vec<DeferInstruction>,
}

impl<'a> AutoDeferAnalysis<'a> {
    pub fn analyze_function(&mut self, func: &FunctionDecl) {
        for stmt in &func.body.statements {
            if let StatementKind::VariableDecl(var) = &stmt.kind {
                if let Some(init) = &var.initializer {
                    if matches!(init.kind, ExpressionKind::Malloc { .. }) {
                        let escapes = self.does_escape(func, &var.name);
                        if !escapes {
                            self.defers.push(DeferInstruction {
                                function_name: func.name.clone(),
                                variable: var.name.clone(),
                                after_span: stmt.span,
                            });
                        }
                    }
                }
            }
        }
    }

    fn does_escape(&self, func: &FunctionDecl, var_name: &str) -> bool {
        let mut escapes = false;

        visit_all_expressions(&func.body, |expr| {
            match &expr.kind {
                // Cas 1 : retourné
                ExpressionKind::Identifier(name) if name == var_name => {
                    if self.is_in_return_context(expr) { escapes = true; }
                }
                // Cas 2 : stocké dans un champ (this.field = var)
                ExpressionKind::Assignment { target, value }
                    if references_var(value, var_name) && is_field_access(target) => {
                    escapes = true;
                }
                // Cas 3 : passé à une fonction (conservatif : on suppose escape)
                ExpressionKind::FunctionCall { args, .. }
                | ExpressionKind::MethodCall { args, .. } => {
                    if args.iter().any(|a| references_var(a, var_name)) {
                        // Conservatif : si passé comme argument, on assume escape
                        // Exception : si la fonction est connue et ne stocke pas (stdlib)
                        escapes = true;
                    }
                }
                // Cas 4 : assigné à une autre variable (alias)
                ExpressionKind::Assignment { target, value }
                    if references_var(value, var_name) => {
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
| `ptr<int> p = malloc<int>(1);` utilisation locale | ✅ Oui | N'échappe pas |
| `ptr<int> p = malloc<int>(1); return p;` | ❌ Non | Retourné |
| `ptr<int> p = malloc<int>(1); this.data = p;` | ❌ Non | Stocké dans champ |
| `shared ptr<int> p = malloc<int>(1);` | ❌ Non | Partagé |
| `ptr<int> p = malloc<int>(1); processData(p);` | ❌ Non | Passé à fonction (conservatif) |

---

## 3. Escape Analysis

L'escape analysis détermine si un pointeur "s'échappe" du scope courant.
Elle est utilisée par auto-defer et pour détecter les dangling pointers.

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum EscapeStatus {
    Local,      // Le pointeur reste local au scope courant
    Returned,   // Le pointeur est retourné
    Stored,     // Le pointeur est stocké dans un champ/struct
    Passed,     // Le pointeur est passé à une fonction
    Unknown,    // Statut inconnu (conservatif : traité comme Escaped)
}

fn compute_escape_status(func: &FunctionDecl, var_name: &str, type_map: &TypeMap) -> EscapeStatus {
    // Parcourir toutes les expressions de la fonction
    // Retourner le statut le plus "dangereux" trouvé
    // ...
}
```

---

## 4. Use-After-Free Detection

### Algorithme basé sur le CFG

Pour chaque variable de type `ptr<T>`, on maintient un état `PointerState` à travers le CFG :

```rust
#[derive(Debug, Clone, PartialEq)]
enum PointerState {
    Valid,    // malloc retourné, pas encore freed
    Freed,    // free() appelé
    Unset,    // unset() appelé (marqué invalide sans free)
    Unknown,  // Après merge de branches (conservatif)
}
```

Algorithme par basic block :

```rust
fn detect_use_after_free(func: &FunctionDecl, cfg: &CFG) -> Vec<SafetyError> {
    let mut errors = Vec::new();
    // États initiaux : tous les pointeurs sont Unknown
    let mut states: HashMap<String, PointerState> = HashMap::new();

    // Worklist algorithm sur le CFG
    let mut worklist: VecDeque<BlockId> = VecDeque::new();
    worklist.push_back(cfg.entry);
    let mut visited: HashSet<BlockId> = HashSet::new();

    while let Some(block_id) = worklist.pop_front() {
        if !visited.insert(block_id) { continue; }
        let block = &cfg.blocks[&block_id];

        for stmt in &block.statements {
            match &stmt.kind {
                // malloc → Valid
                StatementKind::VariableDecl(var) if is_malloc(&var.initializer) => {
                    states.insert(var.name.clone(), PointerState::Valid);
                }
                // free(p) → vérifier état, puis Freed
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
                // unset(p) → Unset
                StatementKind::Unset(name) => {
                    states.insert(name.clone(), PointerState::Unset);
                }
                // Utilisation de p → vérifier état
                _ => {
                    visit_expressions_in_stmt(stmt, |expr| {
                        if let ExpressionKind::Identifier(name) = &expr.kind {
                            match states.get(name) {
                                Some(PointerState::Freed) => {
                                    errors.push(SafetyError::UseAfterFree {
                                        variable: name.clone(), span: expr.span,
                                    });
                                }
                                Some(PointerState::Unset) => {
                                    errors.push(SafetyError::UseAfterFree {
                                        variable: name.clone(), span: expr.span,
                                    });
                                }
                                _ => {}
                            }
                        }
                    });
                }
            }
        }

        // Propager aux successeurs
        for &succ_id in &block.successors {
            worklist.push_back(succ_id);
        }
    }

    errors
}
```

---

## 5. Double-Free Detection

Intégrée dans `detect_use_after_free` (voir §4) : si `free(p)` est appelé quand l'état de `p` est déjà `Freed`, c'est un double-free.

Les branches if/else sont gérées via le CFG :

```rust
// Merge de deux branches : si un chemin a Freed et l'autre non → Unknown
fn merge_states(a: &PointerState, b: &PointerState) -> PointerState {
    match (a, b) {
        (PointerState::Valid, PointerState::Valid) => PointerState::Valid,
        (PointerState::Freed, PointerState::Freed) => PointerState::Freed,
        _ => PointerState::Unknown, // Conservatif
    }
}
```

---

## 6. Null Safety Flow Analysis

### Algorithme : null narrowing

Après un `if (x != null)`, dans le then-block, `x` est garanti non-null (type narrowing).

```rust
#[derive(Debug, Clone, PartialEq)]
enum NullState {
    MaybeNull,  // Valeur par défaut pour les T?
    NotNull,    // Garanti non-null (dans un if (x != null) { ... })
    Null,       // Garanti null (dans un if (x == null) { ... })
    Unknown,    // Après merge de branches if/else
}

struct NullFlowAnalysis {
    states: HashMap<String, NullState>,
    errors: Vec<SafetyError>,
}

impl NullFlowAnalysis {
    fn check_statement(&mut self, stmt: &Statement) {
        match &stmt.kind {
            StatementKind::VariableDecl(var) => {
                // Toute variable T? commence à MaybeNull
                if matches!(&var.var_type, AxleType::Nullable(_)) {
                    self.states.insert(var.name.clone(), NullState::MaybeNull);
                }
            }

            StatementKind::If { condition, then_block, else_block, .. } => {
                // Extraire le null check de la condition
                let null_check = extract_null_check(condition);

                match null_check {
                    // if (x != null) → x est NotNull dans then, Null dans else
                    Some((var_name, IsNullCheck::NotNull)) => {
                        // Then block : x est NotNull
                        let saved = self.states.get(&var_name).cloned();
                        self.states.insert(var_name.clone(), NullState::NotNull);
                        for s in &then_block.statements { self.check_statement(s); }

                        // Else block : x est Null
                        self.states.insert(var_name.clone(), NullState::Null);
                        if let Some(else_b) = else_block {
                            for s in &else_b.statements { self.check_statement(s); }
                        }

                        // Après le if : Unknown (on ne sait plus)
                        self.states.insert(var_name, NullState::Unknown);
                    }

                    // if (x == null) → x est Null dans then, NotNull dans else
                    Some((var_name, IsNullCheck::IsNull)) => {
                        let saved = self.states.get(&var_name).cloned();
                        self.states.insert(var_name.clone(), NullState::Null);
                        for s in &then_block.statements { self.check_statement(s); }

                        self.states.insert(var_name.clone(), NullState::NotNull);
                        if let Some(else_b) = else_block {
                            for s in &else_b.statements { self.check_statement(s); }
                        }

                        self.states.insert(var_name, NullState::Unknown);
                    }

                    None => {
                        // Pas de null check : analyser les deux branches sans narrowing
                        for s in &then_block.statements { self.check_statement(s); }
                        if let Some(else_b) = else_block {
                            for s in &else_b.statements { self.check_statement(s); }
                        }
                    }
                }
            }

            // Vérifier les accès de champ et les déréférencements
            _ => {
                visit_expressions_in_stmt(stmt, |expr| {
                    self.check_expression_access(expr);
                });
            }
        }
    }

    fn check_expression_access(&mut self, expr: &Expression) {
        match &expr.kind {
            // obj.field → obj ne doit pas être MaybeNull
            ExpressionKind::FieldAccess { object, .. }
            | ExpressionKind::MethodCall { object, .. } => {
                if let ExpressionKind::Identifier(name) = &object.kind {
                    if let Some(NullState::MaybeNull) | Some(NullState::Null) = self.states.get(name) {
                        self.errors.push(SafetyError::NullDereference {
                            variable: name.clone(),
                            span: object.span,
                        });
                    }
                }
            }
            // *p → p ne doit pas être null
            ExpressionKind::Dereference(inner) => {
                if let ExpressionKind::Identifier(name) = &inner.kind {
                    if let Some(NullState::MaybeNull) | Some(NullState::Null) = self.states.get(name) {
                        self.errors.push(SafetyError::NullDereference {
                            variable: name.clone(),
                            span: inner.span,
                        });
                    }
                }
            }
            _ => {}
        }
    }
}

fn extract_null_check(expr: &Expression) -> Option<(String, IsNullCheck)> {
    if let ExpressionKind::Binary { left, op, right } = &expr.kind {
        let var_name = if let ExpressionKind::Identifier(n) = &left.kind { n.clone() }
            else { return None; };
        if !matches!(right.kind, ExpressionKind::NullLiteral) { return None; }

        match op {
            BinaryOp::NotEq => Some((var_name, IsNullCheck::NotNull)),
            BinaryOp::Eq    => Some((var_name, IsNullCheck::IsNull)),
            _ => None,
        }
    } else {
        None
    }
}

enum IsNullCheck { IsNull, NotNull }
```

---

## 7. Bounds Checking Statique

Si et seulement si l'index ET la taille du tableau sont connus à la compilation :

```rust
fn check_bounds(expr: &Expression, type_map: &TypeMap) -> Option<SafetyError> {
    if let ExpressionKind::IndexAccess { object, index } = &expr.kind {
        // Taille statique connue ?
        let array_size = match type_map.get(&node_key(object)) {
            Some(AxleType::Array { size: Some(n), .. }) => *n,
            _ => return None, // Taille dynamique → pas de vérification statique
        };

        // Index constant ?
        let index_value = match &index.kind {
            ExpressionKind::IntLiteral(v) => *v,
            _ => return None, // Index dynamique → runtime check (si activé)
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

### Règle

Toute variable `shared` accédée en **écriture** DOIT être dans un bloc `synchronized` ou utiliser une primitive `Mutex`/`RWLock`.

Les lectures de variables `shared` hors lock sont signalées comme **warning** (pas erreur).

```rust
fn check_data_races(func: &FunctionDecl, symbols: &SymbolTable) -> Vec<SafetyError> {
    let mut errors = Vec::new();
    let mut lock_depth = 0i32;

    visit_statements_with_context(&func.body, |stmt, context| {
        match &stmt.kind {
            StatementKind::Synchronized { body, .. } => {
                lock_depth += 1;
                // Les statements dans le body sont analysés avec lock_depth > 0
            }
            _ => {
                visit_expressions_in_stmt(stmt, |expr| {
                    match &expr.kind {
                        // Écriture à une variable shared sans lock
                        ExpressionKind::Assignment { target, .. }
                        | ExpressionKind::CompoundAssignment { target, .. } => {
                            if let ExpressionKind::Identifier(name) = &target.kind {
                                if is_shared_variable(name, symbols) && lock_depth == 0 {
                                    errors.push(SafetyError::DataRace {
                                        variable: name.clone(),
                                        span: expr.span,
                                        access_type: AccessType::Write,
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

---

## 9. Architecture CFG

### Control Flow Graph

Le CFG est la fondation de toutes les analyses qui nécessitent un suivi d'état (use-after-free, null flow, data race).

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

pub struct CfgBuilder {
    blocks: HashMap<BlockId, BasicBlock>,
    current: BlockId,
    next_id: usize,
}

impl CfgBuilder {
    pub fn build_from_function(func: &FunctionDecl) -> CFG {
        let mut builder = Self::new();
        let entry = builder.new_block();
        builder.current = entry;

        for stmt in &func.body.statements {
            builder.process_stmt(stmt);
        }

        CFG {
            blocks: builder.blocks,
            entry,
            exit: builder.current,
        }
    }

    fn process_stmt(&mut self, stmt: &Statement) {
        match &stmt.kind {
            StatementKind::If { then_block, else_block, .. } => {
                let then_b = self.new_block();
                let merge_b = self.new_block();

                self.add_edge(self.current, then_b);

                // Then branch
                let saved = self.current;
                self.current = then_b;
                for s in &then_block.statements { self.process_stmt(s); }
                self.add_edge(self.current, merge_b);

                // Else branch (si présente)
                if let Some(else_b_ast) = else_block {
                    let else_b = self.new_block();
                    self.add_edge(saved, else_b);
                    self.current = else_b;
                    for s in &else_b_ast.statements { self.process_stmt(s); }
                    self.add_edge(self.current, merge_b);
                } else {
                    self.add_edge(saved, merge_b);
                }

                self.current = merge_b;
            }

            StatementKind::While { body, .. } => {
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
                self.blocks.get_mut(&self.current).unwrap()
                    .statements.push(stmt.clone());
                // Pas de successeur (fin de chemin)
                let dead = self.new_block(); // Bloc mort
                self.current = dead;
            }

            _ => {
                self.blocks.get_mut(&self.current).unwrap()
                    .statements.push(stmt.clone());
            }
        }
    }

    fn new_block(&mut self) -> BlockId {
        let id = self.next_id;
        self.next_id += 1;
        self.blocks.insert(id, BasicBlock {
            id, statements: vec![], successors: vec![], predecessors: vec![],
        });
        id
    }

    fn add_edge(&mut self, from: BlockId, to: BlockId) {
        self.blocks.get_mut(&from).unwrap().successors.push(to);
        self.blocks.get_mut(&to).unwrap().predecessors.push(from);
    }
}
```

---

## 10. Critères de Validation

- [ ] `cargo test -p axle_safety` — tous les tests passent
- [ ] Auto-defer : `ptr<int> p = malloc<int>(1);` sans return/escape → defer inséré
- [ ] Use-after-free : `free(p); *p;` → SafetyError::UseAfterFree
- [ ] Double-free : `free(p); free(p);` → SafetyError::DoubleFree
- [ ] Null safety : `string? x; x.length;` → SafetyError::NullDereference
- [ ] Null narrowing : `if (x != null) { x.length; }` → OK
- [ ] Bounds check : `int[5] arr; arr[10];` → SafetyError::OutOfBounds
- [ ] Data race : `shared int c; c++;` sans synchronized → SafetyError::DataRace
- [ ] Cas conditionnels (if/else) gérés via le CFG
- [ ] SafeProgram dans axle_common (pas dans axle_safety)
- [ ] Zéro dépendance vers axle_sema, axle_parser, axle_lexer
- [ ] Tests : 100+ programmes compile_fail avec chaque type d'erreur safety

**Prochaine étape** → [06-CODEGEN.md](06-CODEGEN.md)
