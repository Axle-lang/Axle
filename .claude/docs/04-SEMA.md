# 04 — ANALYSE SÉMANTIQUE (axle_sema)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter la résolution de noms, le type checking, et la vérification des exceptions checked.
> **Prérequis** : Parser (03) + AST (02) complétés
> **Crate** : `crates/axle_sema/`
> **Layer** : L2 — Analysis
> **Dépendances** : `axle_common`, `axle_ast` uniquement (jamais axle_lexer ou axle_parser)
> **Estimation** : 3-4 semaines

---

## SOMMAIRE

1. [Vue d'ensemble des passes](#1-vue-densemble-des-passes)
2. [Interface publique](#2-interface-publique)
3. [Pass 1 : Collecte des déclarations](#3-pass-1--collecte-des-déclarations)
4. [Pass 2 : Type checking](#4-pass-2--type-checking)
5. [Pass 3 : Vérification des exceptions](#5-pass-3--vérification-des-exceptions)
6. [Table des symboles](#6-table-des-symboles)
7. [Règles de typage complètes](#7-règles-de-typage-complètes)
8. [Generics (monomorphisation)](#8-generics-monomorphisation)
9. [Règles spawn vs async](#9-règles-spawn-vs-async)
10. [Messages d'erreur](#10-messages-derreur)
11. [Critères de validation](#11-critères-de-validation)

---

## 1. Vue d'Ensemble des Passes

```
AST brut (du parser)
    │
    ▼ Pass 1 : Collecte des déclarations
    │  → Enregistrer tous les types, fonctions, classes dans la symbol table globale
    │  → Forward references autorisées
    │  → Erreurs : "duplicate declaration"
    │
    ▼ Pass 2 : Type checking
    │  → Résolution des noms (variables, fonctions, types)
    │  → Vérification des types de chaque expression
    │  → Annotation de chaque Expression.resolved_type
    │  → Vérification final/const, null safety, spawn vs async
    │  → Erreurs : "type mismatch", "undefined variable", "null dereference"
    │
    ▼ Pass 3 : Exception checking
    │  → Chaque appel throws X doit être catché ou propagé
    │  → Erreurs : "unhandled exception"
    │
    ▼ TypedProgram (AST annoté)
```

### Philosophie d'inférence

**Axle n'a PAS d'inférence de type générale.** Toutes les déclarations de variables sont explicites (`Type name = value`). La sémantique vérifie la cohérence, elle n'infère pas.

Exception : les lambdas peuvent avoir des paramètres sans type si le contexte le fournit (callback typé).

---

## 2. Interface Publique

```rust
//! Layer: L2 — Analysis
//! Crate axle_sema — Analyse sémantique du langage Axle.
//!
//! Fonction pure : même entrée → même sortie.
//! Aucun I/O, aucun état global, aucune dépendance vers axle_lexer ou axle_parser.
//! Les déclarations de la stdlib sont injectées par axle_cli.
//!
//! Depends on: axle_common, axle_ast

use axle_ast::{Program, Declaration};
use axle_common::{TypedProgram, SemanticError};

/// Point d'entrée principal.
///
/// # Arguments
/// * `program`      — AST brut produit par le parser
/// * `stdlib_decls` — Déclarations stdlib pré-parsées (fourni par axle_cli)
///
/// # Returns
/// `TypedProgram` avec tous les `Expression.resolved_type` remplis.
///
/// # Errors
/// Liste complète des erreurs sémantiques détectées (pas fail-fast).
pub fn analyze(
    program:      &Program,
    stdlib_decls: &[Declaration],
) -> Result<TypedProgram, Vec<SemanticError>> {
    let mut analyzer = SemanticAnalyzer::new(stdlib_decls);
    analyzer.run(program)
}
```

### TypedProgram (dans axle_common)

```rust
// axle_common/src/phase_contracts.rs

#[derive(Debug)]
pub struct TypedProgram {
    pub program:  Program,
    /// Map NodeKey → AxleType résolu pour chaque expression.
    /// Rempli par axle_sema. Utilisé par axle_safety et axle_codegen.
    pub type_map: HashMap<NodeKey, AxleType>,
}
```

---

## 3. Pass 1 : Collecte des Déclarations

Avant le type-checking, enregistrer tous les noms de types et fonctions dans la symbol table globale. Cela autorise les **forward references**.

```rust
fn collect_declarations(&mut self, program: &Program) -> Result<(), Vec<SemanticError>> {
    let mut errors = Vec::new();

    // D'abord : les types (struct, class, interface, enum)
    for decl in &program.declarations {
        if let Err(e) = self.collect_type_decl(decl) { errors.push(e); }
    }

    // Ensuite : les fonctions (leurs signatures dépendent des types)
    for decl in &program.declarations {
        if let Err(e) = self.collect_function_decl(decl) { errors.push(e); }
    }

    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

fn collect_type_decl(&mut self, decl: &Declaration) -> Result<(), SemanticError> {
    match &decl.kind {
        DeclarationKind::Struct(s) => {
            let fields = s.fields.iter().map(|f| (f.name.clone(), f.field_type.clone())).collect();
            self.symbols.define(Symbol {
                name: s.name.clone(),
                kind: SymbolKind::Struct { fields },
                symbol_type: AxleType::Named { name: s.name.clone(), generic_args: vec![] },
                span: s.span, mutability: Mutability::Mutable,
                is_shared: false, is_initialized: true,
            })
        }
        DeclarationKind::Class(c) => {
            let fields  = c.members.iter().filter_map(|m| {
                if let ClassMember::Field(f) = m { Some((f.name.clone(), f.field_type.clone())) } else { None }
            }).collect();
            let methods = c.members.iter().filter_map(|m| {
                if let ClassMember::Method(f) = m { Some(f.name.clone()) } else { None }
            }).collect();
            self.symbols.define(Symbol {
                name: c.name.clone(),
                kind: SymbolKind::Class { fields, methods, base: c.base_class.clone() },
                symbol_type: AxleType::Named { name: c.name.clone(), generic_args: vec![] },
                span: c.span, mutability: Mutability::Mutable,
                is_shared: false, is_initialized: true,
            })
        }
        DeclarationKind::Interface(i) => {
            let methods = i.methods.iter()
                .map(|m| (m.name.clone(), m.params.iter().map(|p| p.param_type.clone()).collect(), m.return_type.clone()))
                .collect();
            self.symbols.define(Symbol {
                name: i.name.clone(),
                kind: SymbolKind::Interface { methods },
                symbol_type: AxleType::Named { name: i.name.clone(), generic_args: vec![] },
                span: i.span, mutability: Mutability::Mutable,
                is_shared: false, is_initialized: true,
            })
        }
        DeclarationKind::Enum(e) => {
            let variants = e.variants.iter().map(|v| v.name.clone()).collect();
            self.symbols.define(Symbol {
                name: e.name.clone(),
                kind: SymbolKind::Enum { variants },
                symbol_type: AxleType::Named { name: e.name.clone(), generic_args: vec![] },
                span: e.span, mutability: Mutability::Mutable,
                is_shared: false, is_initialized: true,
            })
        }
        _ => Ok(())
    }
}

fn collect_function_decl(&mut self, decl: &Declaration) -> Result<(), SemanticError> {
    if let DeclarationKind::Function(f) = &decl.kind {
        let return_type = if f.is_async {
            AxleType::AsyncFuture(Box::new(f.return_type.clone()))
        } else {
            f.return_type.clone()
        };
        self.symbols.define(Symbol {
            name: f.name.clone(),
            kind: SymbolKind::Function {
                params: f.params.iter().map(|p| p.param_type.clone()).collect(),
                return_type,
                throws: f.throws.clone(),
                is_async: f.is_async,
            },
            symbol_type: AxleType::Function {
                params: f.params.iter().map(|p| p.param_type.clone()).collect(),
                return_type: Box::new(f.return_type.clone()),
                is_async: f.is_async,
            },
            span: f.span, mutability: Mutability::Const,
            is_shared: false, is_initialized: true,
        })?;
    }
    Ok(())
}
```

---

## 4. Pass 2 : Type Checking

### Structure de l'analyseur

```rust
pub struct SemanticAnalyzer {
    symbols:          SymbolTable,
    type_map:         HashMap<NodeKey, AxleType>,
    errors:           Vec<SemanticError>,
    current_function: Option<FunctionContext>,
    node_counter:     u32,
    expr_counter:     u32,
}

struct FunctionContext {
    return_type:     AxleType,
    is_async:        bool,
    declared_throws: HashSet<String>,
}
```

### check_expression

```rust
fn check_expression(&mut self, expr: &Expression) -> AxleType {
    let ty = match &expr.kind {
        // ─── Littéraux ───
        ExpressionKind::IntLiteral(_)                  => AxleType::Int,
        ExpressionKind::FloatLiteral(_)                => AxleType::Double,
        ExpressionKind::BoolLiteral(_)                 => AxleType::Boolean,
        ExpressionKind::CharLiteral(_)                 => AxleType::Char,
        ExpressionKind::StringLiteral(_)
        | ExpressionKind::StringInterpolation(_)       => AxleType::StringType,
        ExpressionKind::NullLiteral                    => AxleType::Nullable(Box::new(AxleType::Inferred)),

        // ─── Identifiants ───
        ExpressionKind::Identifier(name) => {
            match self.symbols.lookup(name) {
                Some(sym) => sym.symbol_type.clone(),
                None => { self.emit(SemanticError::UndefinedVariable { name: name.clone(), span: expr.span }); AxleType::Error }
            }
        }

        ExpressionKind::This => {
            match self.current_class_type() {
                Some(ty) => ty,
                None => { self.emit(SemanticError::ThisOutsideClass { span: expr.span }); AxleType::Error }
            }
        }

        // ─── Opérateurs binaires ───
        ExpressionKind::Binary { left, op, right } => {
            let lt = self.check_expression(left);
            let rt = self.check_expression(right);
            match self.check_binary_op(&lt, op, &rt, expr.span) {
                Ok(ty) => ty,
                Err(e) => { self.emit(e); AxleType::Error }
            }
        }

        // ─── Appel de fonction ───
        ExpressionKind::FunctionCall { callee, args, .. } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                if let Some(sym) = self.symbols.lookup(name).cloned() {
                    if let SymbolKind::Function { params, return_type, is_async, .. } = &sym.kind {
                        if args.len() != params.len() {
                            self.emit(SemanticError::WrongArgCount { expected: params.len(), found: args.len(), span: expr.span });
                        }
                        for (arg, param_ty) in args.iter().zip(params.iter()) {
                            let arg_ty = self.check_expression(arg);
                            if !self.is_assignable_to(&arg_ty, param_ty) {
                                self.emit(SemanticError::TypeMismatch { expected: param_ty.clone(), found: arg_ty, span: arg.span });
                            }
                        }
                        if *is_async {
                            if let Some(ctx) = &self.current_function {
                                if !ctx.is_async {
                                    self.emit(SemanticError::AsyncCallInSyncContext { name: name.clone(), span: expr.span });
                                }
                            }
                        }
                        return_type.clone()
                    } else {
                        self.emit(SemanticError::NotAFunction { name: name.clone(), span: expr.span }); AxleType::Error
                    }
                } else {
                    self.emit(SemanticError::UndefinedFunction { name: name.clone(), span: expr.span }); AxleType::Error
                }
            } else {
                self.emit(SemanticError::NotCallable { span: expr.span }); AxleType::Error
            }
        }

        // ─── spawn expr ───
        ExpressionKind::Spawn(inner) => {
            let inner_ty = self.check_expression(inner);
            // Vérifier que la fonction spawnée n'est pas async
            if let AxleType::AsyncFuture(_) = &inner_ty {
                self.emit(SemanticError::SpawnOnAsyncFunction {
                    name: "unknown".into(), span: expr.span,
                });
                return AxleType::Error;
            }
            AxleType::Future(Box::new(inner_ty))
        }

        // ─── await expr ───
        ExpressionKind::Await(inner) => {
            // Vérifier qu'on est dans une fonction async
            match &self.current_function {
                Some(ctx) if ctx.is_async => {}
                Some(_) => { self.emit(SemanticError::AwaitInSyncFunction { span: expr.span }); return AxleType::Error; }
                None    => { self.emit(SemanticError::AwaitOutsideFunction { span: expr.span }); return AxleType::Error; }
            }
            let inner_ty = self.check_expression(inner);
            match inner_ty {
                AxleType::AsyncFuture(inner) => *inner,
                AxleType::Future(_) => {
                    self.emit(SemanticError::AwaitOnNonAsyncFuture { found: inner_ty, span: expr.span });
                    AxleType::Error
                }
                other => {
                    self.emit(SemanticError::TypeMismatch { expected: AxleType::AsyncFuture(Box::new(AxleType::Inferred)), found: other, span: expr.span });
                    AxleType::Error
                }
            }
        }

        // ─── Assignation ───
        ExpressionKind::Assignment { target, value } => {
            let target_ty = self.check_expression(target);
            let value_ty  = self.check_expression(value);

            if let ExpressionKind::Identifier(name) = &target.kind {
                if let Some(sym) = self.symbols.lookup(name) {
                    match sym.mutability {
                        Mutability::Final if sym.is_initialized => {
                            self.emit(SemanticError::AssignToFinal { name: name.clone(), span: expr.span });
                        }
                        Mutability::Const => {
                            self.emit(SemanticError::AssignToConst { name: name.clone(), span: expr.span });
                        }
                        _ => {}
                    }
                }
            }

            if !self.is_assignable_to(&value_ty, &target_ty) {
                self.emit(SemanticError::TypeMismatch { expected: target_ty.clone(), found: value_ty, span: value.span });
            }
            target_ty
        }

        // ─── new ClassName(args) ───
        ExpressionKind::New { class_name, args, generic_args } => {
            match self.symbols.lookup(class_name) {
                Some(sym) if matches!(&sym.kind, SymbolKind::Class { .. }) => {
                    // Check constructor arguments
                    for arg in args { self.check_expression(arg); }
                    
                    // NEW: Ownership & Arena Detection
                    // Determine if this allocation should use arena or malloc
                    let alloc_strategy = self.determine_allocation_strategy(class_name, &expr.span)?;
                    
                    match alloc_strategy {
                        AllocationStrategy::Arena => {
                            // Transform to ArenaAllocate for codegen
                            expr.kind = ExpressionKind::ArenaAllocate {
                                class_name: class_name.clone(),
                                args: args.clone(),
                                generic_args: generic_args.clone(),
                            };
                        }
                        AllocationStrategy::Malloc => {
                            // Keep as New, codegen will use malloc
                        }
                    }
                    
                    AxleType::Named { name: class_name.clone(), generic_args: generic_args.clone() }
                }
                _ => {
                    self.emit(SemanticError::UndefinedType { name: class_name.clone(), span: expr.span });
                    AxleType::Error
                }
            }
        }

        /// NEW: Arena allocation (already transformed from New by sema)
        ExpressionKind::ArenaAllocate { class_name, args, generic_args } => {
            // Validation same as New
            for arg in args { self.check_expression(arg); }
            AxleType::Named { name: class_name.clone(), generic_args: generic_args.clone() }
        }

        /// NEW: Refcount increment (inserted when storing in collections)
        ExpressionKind::RefcountIncrement(value) => {
            self.check_expression(value)
        }

        /// NEW: Refcount decrement (inserted at cleanup)
        ExpressionKind::RefcountDecrement(value) => {
            self.check_expression(value)
        }

        // ─── Accès de champ ───
        ExpressionKind::FieldAccess { object, field } => {
            let obj_ty = self.check_expression(object);
            self.resolve_field_type(&obj_ty, field, true, expr.span)
        }

        // ─── Safe navigation (?.) ───
        ExpressionKind::SafeFieldAccess { object, field } => {
            let obj_ty = self.check_expression(object);
            let inner_ty = match &obj_ty {
                AxleType::Nullable(inner) => inner.as_ref().clone(),
                other => {
                    self.emit(SemanticError::SafeNavOnNonNullable { found: other.clone(), span: object.span });
                    return AxleType::Error;
                }
            };
            let field_ty = self.resolve_field_type(&inner_ty, field, false, expr.span);
            AxleType::Nullable(Box::new(field_ty))
        }

        // ─── Ternaire ───
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            let cond_ty = self.check_expression(condition);
            if !matches!(cond_ty, AxleType::Boolean) {
                self.emit(SemanticError::TypeMismatch { expected: AxleType::Boolean, found: cond_ty, span: condition.span });
            }
            let then_ty = self.check_expression(then_expr);
            let else_ty = self.check_expression(else_expr);
            if !self.is_assignable_to(&else_ty, &then_ty) {
                self.emit(SemanticError::TypeMismatch { expected: then_ty.clone(), found: else_ty, span: else_expr.span });
            }
            then_ty
        }

        // ─── Cast ───
        ExpressionKind::Cast { expr: inner, target_type } => {
            self.check_expression(inner);
            target_type.clone()
        }

        // ─── Type check ───
        ExpressionKind::TypeCheck { expr: inner, .. } => {
            self.check_expression(inner);
            AxleType::Boolean
        }

        // ─── malloc<T>(count) ───
        ExpressionKind::Malloc { element_type, count } => {
            self.check_expression(count);
            AxleType::Pointer(Box::new(element_type.clone()))
        }

        _ => AxleType::Inferred,
    };

    // Enregistrer le type résolu
    let key = self.make_node_key();
    self.type_map.insert(key, ty.clone());
    ty
}
```

### check_variable_decl

```rust
fn check_variable_decl(&mut self, var: &VariableDecl) -> Result<(), SemanticError> {
    self.verify_type_exists(&var.var_type, var.span)?;

    if let Some(init) = &var.initializer {
        // null ne peut être assigné qu'à un type nullable
        if matches!(init.kind, ExpressionKind::NullLiteral) {
            if !var.var_type.can_be_nullable() {
                return Err(SemanticError::NullAssignedToNonNullable {
                    type_name: format!("{:?}", var.var_type),
                    span: var.span,
                });
            }
        }

        let init_ty = self.check_expression(init);
        if !self.is_assignable_to(&init_ty, &var.var_type) {
            return Err(SemanticError::TypeMismatch {
                expected: var.var_type.clone(),
                found:    init_ty,
                span:     init.span,
            });
        }
    }

    self.symbols.define(Symbol {
        name:           var.name.clone(),
        kind:           SymbolKind::Variable,
        symbol_type:    var.var_type.clone(),
        span:           var.span,
        mutability:     var.mutability.clone(),
        is_shared:      var.is_shared,
        is_initialized: var.initializer.is_some(),
    })
}
```

---

## 5. Pass 3 : Vérification des Exceptions

### Règle Java-style

Si une fonction appelle une autre qui déclare `throws X`, elle DOIT soit :
1. Catcher X dans un `try/catch`
2. Déclarer `throws X` sur sa propre signature

Les **exceptions non-checked** (`RuntimeException` et sous-classes) ne nécessitent pas de déclaration.

```rust
fn check_exceptions_in_function(&mut self, func: &FunctionDecl) {
    let declared: HashSet<String> = func.throws.iter().cloned().collect();

    self.visit_function_calls(&func.body, &mut |call_name, call_span, catch_ctx| {
        if let Some(sym) = self.symbols.lookup(call_name) {
            if let SymbolKind::Function { throws, .. } = &sym.kind {
                for exc in throws {
                    if self.is_checked_exception(exc) {
                        let caught     = catch_ctx.iter().any(|cc| cc.catches(exc));
                        let propagated = declared.contains(exc);
                        if !caught && !propagated {
                            self.emit(SemanticError::UnhandledException {
                                exception: exc.clone(),
                                hint: format!("Wrap in try/catch or add 'throws {}' to this function", exc),
                                span: call_span,
                            });
                        }
                    }
                }
            }
        }
    });
}

fn is_checked_exception(&self, name: &str) -> bool {
    !name.contains("Runtime") && !matches!(name,
        "NullPointerException" | "IndexOutOfBoundsException"
        | "IllegalArgumentException" | "IllegalStateException"
        | "ArithmeticException"
    )
}
```

---

## 5.5 Ownership Inference & Arena Detection (NEW)

### Purpose

Pass 2 (Type Checking) is also responsible for:
1. **Ownership Inference**: Determine OwnershipKind from syntax (mut<T>, own<T>, shared<T>)
2. **Arena Detection**: Decide if `new` should allocate from arena or malloc
3. **Refcount Insertion**: Auto-wrap values stored in collections with refcount operations

### Allocation Strategy Detection

**Enum:**

```rust
#[derive(Debug, Clone, Copy)]
enum AllocationStrategy {
    Arena,   // Request-scoped, doesn't escape
    Malloc,  // Long-lived or escapes scope
}
```

**Detection Logic:**

```rust
fn determine_allocation_strategy(
    &self,
    class_name: &str,
    span: &Span,
) -> Result<AllocationStrategy, SemanticError> {
    // Check if we're in a request-scoped context (async HTTP handler)
    if !self.is_request_scoped() {
        return Ok(AllocationStrategy::Malloc);  // Global scope → always malloc
    }
    
    // Check if the object escapes this scope (stored in collections, returned, etc.)
    // This requires escape analysis - implemented via data flow analysis
    if self.will_escape_scope(class_name) {
        return Ok(AllocationStrategy::Malloc);  // Escapes → malloc + refcount
    }
    
    // Request-scoped + doesn't escape → use arena
    Ok(AllocationStrategy::Arena)
}

fn is_request_scoped(&self) -> bool {
    // Check if inside async request handler
    // (Would be tracked in context during type checking)
    self.current_context.is_async && self.current_context.is_http_handler
}

fn will_escape_scope(&self, var_name: &str) -> bool {
    // Simplified: does the variable get stored in a collection or returned?
    // In real implementation, this would be data flow analysis
    // For MVP: be conservative - assume all `new` objects might escape in collections
    false  // Conservative: assume arena allocation is safe
}
```

### Ownership Inference

**From Parser Output to Sema:**

The parser produces `Parameter { ownership: OwnershipKind::Borrowed }` by default. Sema validates and may transform:

```rust
fn infer_ownership_from_usage(
    &self,
    param: &Parameter,
    param_uses: &[Expression],
) -> OwnershipKind {
    match param.ownership {
        OwnershipKind::Mutable => {
            // Verify param is actually mutated
            if param_uses.iter().any(|e| is_mutation(e)) {
                OwnershipKind::Mutable
            } else {
                // Warning: param marked mut but not mutated
                OwnershipKind::Borrowed
            }
        }
        OwnershipKind::Owned => {
            // Verify param is not used after function call
            if param_uses.iter().count() > 1 {
                // Error: own<T> param used multiple times
                self.emit(SemanticError::OwnedParamUsedMultipleTimes { ... });
            }
            OwnershipKind::Owned
        }
        OwnershipKind::Shared | OwnershipKind::Borrowed => param.ownership
    }
}

fn is_mutation(&self, expr: &Expression) -> bool {
    matches!(expr.kind,
        ExpressionKind::MethodCall { .. } |  // Might mutate
        ExpressionKind::FieldAccess { .. }    // Might mutate via field
    )
}
```

### Refcount Auto-Insertion

**When storing in collection:**

```rust
fn check_collection_insertion(
    &mut self,
    collection_type: &AxleType,
    value: &Expression,
) {
    // If collection is ArrayList<shared<T>>, auto-insert refcount
    if let AxleType::Named { name, generic_args } = collection_type {
        if matches!(name.as_str(), "ArrayList" | "HashMap") {
            if let Some(AxleType::Shared(_)) = generic_args.first() {
                // Insert RefcountIncrement before storing
                // This is done by wrapping value expression:
                // value → Expression::RefcountIncrement(value)
                self.insert_refcount_increment(value);
            }
        }
    }
}

fn insert_refcount_increment(&mut self, value: &Expression) {
    // During codegen, a RefcountIncrement wrapper will be generated
    // This ensures refcount++ happens atomically when value is stored
}
```

---

## 6. Table des Symboles

```rust
pub struct SymbolTable {
    scopes:  Vec<Scope>,
    current: usize,
}

pub struct Scope {
    parent:  Option<usize>,
    symbols: HashMap<String, Symbol>,
    kind:    ScopeKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScopeKind {
    Global,
    Function { return_type: AxleType, is_async: bool },
    Block,
    Class    { name: String },
    Loop,
    TryCatch { catches: Vec<String> },
}

pub struct Symbol {
    pub name:           String,
    pub kind:           SymbolKind,
    pub symbol_type:    AxleType,
    pub span:           Span,
    pub mutability:     Mutability,
    pub is_shared:      bool,
    pub is_initialized: bool,
}

pub enum SymbolKind {
    Variable,
    Parameter,
    Function {
        params:      Vec<AxleType>,
        return_type: AxleType,
        throws:      Vec<String>,
        is_async:    bool,
    },
    Struct    { fields:  Vec<(String, AxleType)> },
    Class     { fields: Vec<(String, AxleType)>, methods: Vec<String>, base: Option<String> },
    Interface { methods: Vec<(String, Vec<AxleType>, AxleType)> },
    Enum      { variants: Vec<String> },
    TypeAlias { target: AxleType },
}

impl SymbolTable {
    pub fn enter_scope(&mut self, kind: ScopeKind) {
        let parent = self.current;
        self.scopes.push(Scope { parent: Some(parent), symbols: HashMap::new(), kind });
        self.current = self.scopes.len() - 1;
    }

    pub fn exit_scope(&mut self) {
        if let Some(parent) = self.scopes[self.current].parent {
            self.current = parent;
        }
    }

    pub fn define(&mut self, symbol: Symbol) -> Result<(), SemanticError> {
        if self.scopes[self.current].symbols.contains_key(&symbol.name) {
            return Err(SemanticError::DuplicateDeclaration { name: symbol.name.clone(), span: symbol.span });
        }
        self.scopes[self.current].symbols.insert(symbol.name.clone(), symbol);
        Ok(())
    }

    pub fn lookup(&self, name: &str) -> Option<&Symbol> {
        let mut idx = self.current;
        loop {
            if let Some(sym) = self.scopes[idx].symbols.get(name) { return Some(sym); }
            match self.scopes[idx].parent {
                Some(parent) => idx = parent,
                None         => return None,
            }
        }
    }

    pub fn is_in_loop(&self) -> bool {
        let mut idx = self.current;
        loop {
            if matches!(self.scopes[idx].kind, ScopeKind::Loop) { return true; }
            match self.scopes[idx].parent {
                Some(p) => idx = p,
                None    => return false,
            }
        }
    }

    pub fn current_function_context(&self) -> Option<(AxleType, bool)> {
        let mut idx = self.current;
        loop {
            if let ScopeKind::Function { return_type, is_async } = &self.scopes[idx].kind {
                return Some((return_type.clone(), *is_async));
            }
            match self.scopes[idx].parent {
                Some(p) => idx = p,
                None    => return None,
            }
        }
    }
}
```

---

## 7. Règles de Typage Complètes

### Assignabilité

```rust
fn is_assignable_to(&self, value: &AxleType, target: &AxleType) -> bool {
    match (value, target) {
        (a, b) if a == b => true,

        // Widening numérique implicite (Java-style)
        (AxleType::Short, AxleType::Int   | AxleType::Long | AxleType::Double) => true,
        (AxleType::Int,   AxleType::Long  | AxleType::Double)                  => true,
        (AxleType::Long,  AxleType::Double)                                    => true,
        (AxleType::Float, AxleType::Double)                                    => true,

        // null → T? (null a le type Nullable(Inferred))
        (AxleType::Nullable(inner), target) if matches!(**inner, AxleType::Inferred) => {
            target.can_be_nullable()
        }

        // T → T? (wrapping implicite)
        (value, AxleType::Nullable(target_inner)) => self.is_assignable_to(value, target_inner),

        // T? → T : INTERDIT sans null check
        (AxleType::Nullable(_), _) => false,

        // Héritage : Child extends Parent
        (AxleType::Named { name: child, .. }, AxleType::Named { name: parent, .. }) => {
            self.is_subtype_of(child, parent) || self.implements_interface(child, parent)
        }

        _ => false,
    }
}
```

### Opérateurs binaires

```rust
fn check_binary_op(&self, left: &AxleType, op: &BinaryOp, right: &AxleType, span: Span)
    -> Result<AxleType, SemanticError>
{
    match op {
        // Arithmétique → les deux numériques, résultat = le plus large
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            if left.is_numeric() && right.is_numeric() {
                Ok(self.wider_numeric(left, right))
            } else if matches!(op, BinaryOp::Add)
                && matches!((left, right), (AxleType::StringType, _) | (_, AxleType::StringType))
            {
                // Concaténation de string
                Ok(AxleType::StringType)
            } else {
                Err(SemanticError::InvalidOperands { op: format!("{:?}", op), left: left.clone(), right: right.clone(), span })
            }
        }

        // Comparaison → résultat boolean
        BinaryOp::Eq | BinaryOp::Ne |
        BinaryOp::Lt | BinaryOp::Gt | BinaryOp::Lte | BinaryOp::Gte => {
            Ok(AxleType::Boolean)
        }

        // Logique → les deux doivent être boolean
        BinaryOp::And | BinaryOp::Or => {
            if matches!((left, right), (AxleType::Boolean, AxleType::Boolean)) {
                Ok(AxleType::Boolean)
            } else {
                Err(SemanticError::InvalidOperands { op: format!("{:?}", op), left: left.clone(), right: right.clone(), span })
            }
        }

        // Bit-à-bit → les deux doivent être entiers
        BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor | BinaryOp::Shl | BinaryOp::Shr => {
            if left.is_integer() && right.is_integer() {
                Ok(self.wider_numeric(left, right))
            } else {
                Err(SemanticError::InvalidOperands { op: format!("{:?}", op), left: left.clone(), right: right.clone(), span })
            }
        }

        BinaryOp::Range => Ok(AxleType::Named { name: "Range".into(), generic_args: vec![left.clone()] }),
    }
}

fn wider_numeric(&self, a: &AxleType, b: &AxleType) -> AxleType {
    match (a, b) {
        (AxleType::Double, _) | (_, AxleType::Double) => AxleType::Double,
        (AxleType::Float,  _) | (_, AxleType::Float)  => AxleType::Float,
        (AxleType::Long,   _) | (_, AxleType::Long)   => AxleType::Long,
        _ => AxleType::Int,
    }
}
```

### Table des types littéraux

| Littéral | Type inféré |
|----------|-------------|
| `42` | `i32` |
| `42L` | `i64` |
| `3.14` | `f64` |
| `3.14f` | `f32` |
| `"hello"` | `string` |
| `true` / `false` | `boolean` |
| `'a'` | `char` |
| `null` dans `string \| null x = null` | `string \| null` |
| `spawn foo()` | `Future<ReturnTypeOfFoo>` |
| `await asyncFoo()` | `T` depuis `AsyncFuture<T>` |
| `malloc<i32>(10)` | `ptr<i32>` |

---

## 8. Generics (Monomorphisation)

Axle utilise la **monomorphisation** : chaque instanciation concrète génère une version spécialisée.

```axle
const list1: ArrayList<i32> = new ArrayList<i32>()      // Génère ArrayList_i32
const list2: ArrayList<string> = new ArrayList<string>() // Génère ArrayList_string
```

```rust
fn monomorphize(&mut self, generic_decl: &ClassDecl, concrete_args: &[AxleType]) -> ClassDecl {
    let mangled = format!("{}_{}",
        generic_decl.name,
        concrete_args.iter().map(|t| self.mangle_type(t)).collect::<Vec<_>>().join("_")
    );

    let mut specialized = generic_decl.clone();
    specialized.name = mangled.clone();
    self.substitute_generics(&mut specialized, &generic_decl.generic_params, concrete_args);

    self.symbols.define(Symbol {
        name: mangled.clone(),
        kind: SymbolKind::Class {
            fields:  self.extract_fields(&specialized),
            methods: self.extract_methods(&specialized),
            base:    generic_decl.base_class.clone(),
        },
        symbol_type: AxleType::Named { name: mangled, generic_args: concrete_args.to_vec() },
        span: generic_decl.span, mutability: Mutability::Mutable,
        is_shared: false, is_initialized: true,
    }).ok();

    specialized
}

fn mangle_type(&self, ty: &AxleType) -> String {
    match ty {
        AxleType::I8      => "i8".into(),     AxleType::I16     => "i16".into(),
        AxleType::I32     => "i32".into(),    AxleType::I64     => "i64".into(),
        AxleType::F32     => "f32".into(),    AxleType::F64     => "f64".into(),
        AxleType::Boolean => "boolean".into(),AxleType::Char    => "char".into(),
        AxleType::StringType => "string".into(),
        AxleType::Named { name, generic_args } if generic_args.is_empty() => name.clone(),
        AxleType::Named { name, generic_args } => format!("{}_{}",
            name, generic_args.iter().map(|a| self.mangle_type(a)).collect::<Vec<_>>().join("_")
        ),
        AxleType::Pointer(inner)  => format!("ptr_{}", self.mangle_type(inner)),
        AxleType::Nullable(inner) => format!("opt_{}", self.mangle_type(inner)),
        _ => "unknown".into(),
    }
}
```

---

## 9. Règles spawn vs async

Ces règles sont vérifiées pendant le type checking (Pass 2).

```axle
// ❌ E0240 : spawn sur une fonction async
async void doFetch() { ... }
Future<void> f = spawn doFetch();

// ❌ E0241 : await dans une fonction sync
public async fetchData(): string {
    const data: string = await http.get("url")
    return data
}

// ❌ E0243 : await sur un Future<T> (pas AsyncFuture<T>)
public compute(): i32 { return 42 }
const f: Future<i32> = spawn compute()
public async main(): void {
    const x: i32 = await f  // f est Future<T>, pas AsyncFuture<T>
}

// ❌ E0244 : .get() sur un AsyncFuture<T>
public async fetchData(): string { return "data" }
const result: string = fetchData().get()  // fetchData() retourne AsyncFuture<string>

// ✅ Correct
public compute(): void { ... }
const f: Future<void> = spawn compute()
f.get()

public async fetchData(): string { ... }
public async main(): void {
    const data: string = await fetchData()
}
```

---

## 10. Messages d'Erreur

### Format ariadne

```
error[E0210]: Type mismatch
  ┌─ src/main.axle:15:12
  │
15│     const x: i32 = "hello"
  │                    ^^^^^^^ Expected i32, found string
  │
  = help: Use an integer literal: const x: i32 = 42
```

### Catalogue

```rust
pub enum SemanticError {
    // E020x — Noms
    UndefinedVariable   { name: String, span: Span },           // E0200
    UndefinedFunction   { name: String, span: Span },           // E0201
    UndefinedType       { name: String, span: Span },           // E0202
    DuplicateDeclaration{ name: String, span: Span },           // E0203

    // E021x — Types
    TypeMismatch        { expected: AxleType, found: AxleType, span: Span }, // E0210
    WrongArgCount       { expected: usize, found: usize, span: Span },       // E0211
    NotAFunction        { name: String, span: Span },           // E0212
    NotCallable         { span: Span },                         // E0213
    UnknownField        { type_name: String, field: String, span: Span },    // E0214
    ReturnTypeMismatch  { expected: AxleType, found: AxleType, span: Span }, // E0215
    InvalidOperands     { op: String, left: AxleType, right: AxleType, span: Span }, // E0216

    // E022x — Null safety
    NullAssignedToNonNullable { type_name: String, span: Span }, // E0220
    NullableWithoutCheck      { variable: String, span: Span },  // E0221
    SafeNavOnNonNullable      { found: AxleType, span: Span },   // E0222

    // E023x — Mutabilité
    AssignToFinal { name: String, span: Span },  // E0230
    AssignToConst { name: String, span: Span },  // E0231

    // E024x — Concurrence
    SpawnOnAsyncFunction      { name: String, span: Span },   // E0240
    AwaitInSyncFunction       { span: Span },                 // E0241
    AwaitOutsideFunction      { span: Span },                 // E0242
    AwaitOnNonAsyncFuture     { found: AxleType, span: Span },// E0243
    GetOnNonFuture            { found: AxleType, span: Span },// E0244
    AsyncCallInSyncContext    { name: String, span: Span },   // E0245

    // E025x — Pointeurs / Tableaux
    DereferenceNonPointer { found: AxleType, span: Span },    // E0250
    IndexNonArray         { found: AxleType, span: Span },    // E0251

    // E026x — Exceptions
    UnhandledException { exception: String, hint: String, span: Span }, // E0260

    // E027x — Contrôle de flux
    BreakOutsideLoop      { span: Span },                     // E0270
    ContinueOutsideLoop   { span: Span },                     // E0271
    ThisOutsideClass      { span: Span },                     // E0272
    MissingReturnStatement{ func_name: String, span: Span },  // E0273

    // E028x — Ownership & Arena (NEW)
    OwnedParamUsedMultipleTimes { param_name: String, span: Span }, // E0280
    MutableRequired { param_name: String, span: Span },      // E0281 - param marked mut but not mutated
    InvalidRefcountOperation { type_name: String, span: Span }, // E0282 - refcount on non-heap type
}
```

---

## 11. Critères de Validation

### Core Semantic Analysis
- [ ] `cargo test -p axle_sema` — tous les tests passent
- [ ] Forward references OK : une fonction peut appeler une autre définie après elle
- [ ] Widening numérique : `i32` → `i64` → `f64`, `f32` → `f64`
- [ ] `string | null x = null` OK; `i32 x = null` → E0220
- [ ] Accès à `T | null` sans null check → E0221
- [ ] Null narrowing : dans `if (user != null) { user.method() }` → OK
- [ ] `final` réassigné → E0230; `const` assigné → E0231
- [ ] spawn sur async → E0240; await dans sync → E0241
- [ ] await sur `Future<T>` → E0243; `.get()` sur `AsyncFuture<T>` → E0244
- [ ] Exceptions checked sans try/catch ni throws → E0260
- [ ] Generics : `ArrayList<i32>`, `HashMap<string, i32>` fonctionnent

### Ownership & Arena (NEW)
- [ ] Parameter `ownership: OwnershipKind` parsed and validated
- [ ] `mut<User>` params allow method calls but don't change lifetime
- [ ] `own<User>` params consume object, error if used after function
- [ ] `shared<User>` params tracked for refcount operations
- [ ] `new` in request scope → `ExpressionKind::ArenaAllocate`
- [ ] `new` with escape → `ExpressionKind::New` (malloc)
- [ ] `ArrayList<T>` auto-wraps to `ArrayList<shared<T>>`
- [ ] Collection insertion triggers `RefcountIncrement` wrapper
- [ ] Collection removal triggers `RefcountDecrement` wrapper
- [ ] Refcount operations on non-refcounted types detected and error
- [ ] Owned parameter errors if used after ownership transfer

### Architecture
- [ ] `TypedProgram` est dans `axle_common`, pas dans `axle_sema`
- [ ] Zéro dépendance vers `axle_lexer` ou `axle_parser`
- [ ] 50+ programmes `compile_pass` et 50+ `compile_fail` testés

**Prochaine étape** → [05-SAFETY.md](05-SAFETY.md)

---

*Last Updated : 2026-04-07*
