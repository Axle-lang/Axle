# 04 — ANALYSE SÉMANTIQUE (axle_sema)

> **Destinataire** : Agent Claude Code
> **Objectif** : Implémenter la résolution de noms, le type checking, et la vérification des exceptions checked.
> **Prérequis** : Parser (03) + AST (02) complétés
> **Crate** : `crates/axle_sema/`
> **Layer** : L2 — Analysis
> **Dépendances** : `axle_common`, `axle_ast` uniquement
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

L'analyse sémantique s'exécute en **3 passes séquentielles** :

```
AST brut (du parser)
    │
    ▼ Pass 1 : Collecte des déclarations
    │  → Enregistrer toutes les fonctions, structs, classes, interfaces, enums
    │  → Forward references OK pour fonctions et types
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
    ▼ TypedProgram (AST annoté, types résolus sur chaque expression)
```

### Principe d'inférence

**Axle n'a PAS d'inférence de type générale.** Toutes les déclarations de variables sont explicites (`Type name = value`). La sémantique vérifie la cohérence, elle n'infère pas.

Exception unique : les lambdas peuvent avoir des paramètres sans type si le contexte le fournit (callback typé).

---

## 2. Interface Publique

```rust
//! Layer: L2 — Analysis
//! Crate axle_sema — Analyse sémantique du langage Axle.
//!
//! Fonction pure : même entrée → même sortie. Aucun I/O, aucun état global.
//! Les déclarations de la stdlib sont injectées par axle_cli.
//!
//! Depends on: axle_common, axle_ast

use axle_ast::{Program, Declaration};
use axle_common::{TypedProgram, SemanticError};

/// Point d'entrée principal de l'analyse sémantique.
///
/// # Arguments
/// * `program` — AST brut produit par le parser
/// * `stdlib_decls` — Déclarations de la stdlib pré-parsées (fourni par axle_cli)
///
/// # Returns
/// `TypedProgram` avec tous les `Expression.resolved_type` remplis.
///
/// # Errors
/// Liste complète des erreurs sémantiques détectées (pas fail-fast).
pub fn analyze(
    program: &Program,
    stdlib_decls: &[Declaration],
) -> Result<TypedProgram, Vec<SemanticError>> {
    let mut analyzer = SemanticAnalyzer::new(stdlib_decls);
    analyzer.run(program)
}
```

### TypedProgram (dans axle_common)

```rust
// axle_common/src/phase_contracts.rs

use axle_ast::{Program, AxleType};
use axle_ast::NodeKey;
use std::collections::HashMap;

/// Résultat de l'analyse sémantique.
/// Contient l'AST original plus la map des types résolus.
#[derive(Debug)]
pub struct TypedProgram {
    pub program: Program,
    /// Map NodeKey → AxleType résolu pour chaque expression.
    /// Rempli par axle_sema. Utilisé par axle_safety et axle_codegen.
    pub type_map: HashMap<NodeKey, AxleType>,
}
```

---

## 3. Pass 1 : Collecte des Déclarations

### Objectif

Avant de type-checker quoi que ce soit, enregistrer tous les noms de fonctions, structs, classes, interfaces, enums dans la symbol table globale. Cela autorise les **forward references** : une fonction peut appeler une autre définie plus loin dans le fichier.

```rust
fn collect_declarations(&mut self, program: &Program) -> Result<(), Vec<SemanticError>> {
    let mut errors = Vec::new();

    // D'abord : les types (struct, class, interface, enum) — nécessaires pour les signatures
    for decl in &program.declarations {
        if let Err(e) = self.collect_type_decl(decl) {
            errors.push(e);
        }
    }

    // Ensuite : les fonctions (leurs signatures dépendent des types)
    for decl in &program.declarations {
        if let Err(e) = self.collect_function_decl(decl) {
            errors.push(e);
        }
    }

    if errors.is_empty() { Ok(()) } else { Err(errors) }
}

fn collect_type_decl(&mut self, decl: &Declaration) -> Result<(), SemanticError> {
    match &decl.kind {
        DeclarationKind::Struct(s) => {
            let fields = s.fields.iter()
                .map(|f| (f.name.clone(), f.field_type.clone()))
                .collect();
            self.symbols.define(Symbol {
                name: s.name.clone(),
                kind: SymbolKind::Struct { fields },
                symbol_type: AxleType::Named { name: s.name.clone(), generic_args: vec![] },
                span: s.span,
                mutability: Mutability::Mutable,
                is_shared: false,
                is_initialized: true,
            })?;
        }
        DeclarationKind::Class(c) => {
            let fields = c.members.iter()
                .filter_map(|m| if let ClassMember::Field(f) = m {
                    Some((f.name.clone(), f.field_type.clone()))
                } else { None })
                .collect();
            let methods = c.members.iter()
                .filter_map(|m| if let ClassMember::Method(f) = m {
                    Some(f.name.clone())
                } else { None })
                .collect();
            self.symbols.define(Symbol {
                name: c.name.clone(),
                kind: SymbolKind::Class { fields, methods, base: c.base_class.clone() },
                symbol_type: AxleType::Named { name: c.name.clone(), generic_args: vec![] },
                span: c.span,
                mutability: Mutability::Mutable,
                is_shared: false,
                is_initialized: true,
            })?;
        }
        DeclarationKind::Interface(i) => {
            let methods = i.methods.iter()
                .map(|m| (m.name.clone(), m.params.iter().map(|p| p.param_type.clone()).collect(), m.return_type.clone()))
                .collect();
            self.symbols.define(Symbol {
                name: i.name.clone(),
                kind: SymbolKind::Interface { methods },
                symbol_type: AxleType::Named { name: i.name.clone(), generic_args: vec![] },
                span: i.span,
                mutability: Mutability::Mutable,
                is_shared: false,
                is_initialized: true,
            })?;
        }
        DeclarationKind::Enum(e) => {
            let variants = e.variants.iter().map(|v| v.name.clone()).collect();
            self.symbols.define(Symbol {
                name: e.name.clone(),
                kind: SymbolKind::Enum { variants },
                symbol_type: AxleType::Named { name: e.name.clone(), generic_args: vec![] },
                span: e.span,
                mutability: Mutability::Mutable,
                is_shared: false,
                is_initialized: true,
            })?;
        }
        _ => {}
    }
    Ok(())
}

fn collect_function_decl(&mut self, decl: &Declaration) -> Result<(), SemanticError> {
    if let DeclarationKind::Function(f) = &decl.kind {
        let params = f.params.iter().map(|p| p.param_type.clone()).collect();
        let return_type = if f.is_async {
            // async fn → retourne AsyncFuture<T>
            AxleType::AsyncFuture(Box::new(f.return_type.clone()))
        } else {
            f.return_type.clone()
        };
        self.symbols.define(Symbol {
            name: f.name.clone(),
            kind: SymbolKind::Function {
                params,
                return_type,
                throws: f.throws.clone(),
                is_async: f.is_async,
            },
            symbol_type: AxleType::Function {
                params: f.params.iter().map(|p| p.param_type.clone()).collect(),
                return_type: Box::new(f.return_type.clone()),
                is_async: f.is_async,
            },
            span: f.span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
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
    symbols: SymbolTable,
    type_map: HashMap<NodeKey, AxleType>,
    errors: Vec<SemanticError>,
    current_function: Option<FunctionContext>,
    node_counter: u32,
}

struct FunctionContext {
    return_type: AxleType,
    is_async: bool,
    declared_throws: HashSet<String>,
}
```

### Vérification d'une expression

```rust
fn check_expression(&mut self, expr: &Expression) -> AxleType {
    let ty = match &expr.kind {
        // ─── Littéraux ───
        ExpressionKind::IntLiteral(_)   => AxleType::Int,      // Par défaut int (32 bits)
        ExpressionKind::FloatLiteral(_) => AxleType::Double,   // Par défaut double (64 bits)
        ExpressionKind::StringLiteral(_)
        | ExpressionKind::StringInterpolation(_) => AxleType::StringType,
        ExpressionKind::BoolLiteral(_)  => AxleType::Boolean,
        ExpressionKind::CharLiteral(_)  => AxleType::Char,
        ExpressionKind::NullLiteral     => {
            // null seul n'a pas de type → erreur si pas de contexte
            // Le type sera résolu par le contexte (assignation, paramètre)
            AxleType::Nullable(Box::new(AxleType::Inferred))
        }

        // ─── Identifiant ───
        ExpressionKind::Identifier(name) => {
            match self.symbols.lookup(name) {
                Some(sym) => sym.symbol_type.clone(),
                None => {
                    self.error(SemanticError::UndefinedVariable {
                        name: name.clone(), span: expr.span,
                    });
                    AxleType::Error
                }
            }
        }

        ExpressionKind::This => {
            match self.current_class_type() {
                Some(ty) => ty,
                None => {
                    self.error(SemanticError::ThisOutsideClass { span: expr.span });
                    AxleType::Error
                }
            }
        }

        // ─── Opérateur binaire ───
        ExpressionKind::Binary { left, op, right } => {
            let lt = self.check_expression(left);
            let rt = self.check_expression(right);
            match self.check_binary_op(&lt, op, &rt, expr.span) {
                Ok(ty) => ty,
                Err(e) => { self.error(e); AxleType::Error }
            }
        }

        // ─── Appel de fonction ───
        ExpressionKind::FunctionCall { callee, args, .. } => {
            if let ExpressionKind::Identifier(name) = &callee.kind {
                match self.symbols.lookup(name) {
                    Some(sym) => {
                        if let SymbolKind::Function { params, return_type, throws, is_async } = &sym.kind.clone() {
                            // Vérifier nombre d'arguments
                            if args.len() != params.len() {
                                self.error(SemanticError::WrongArgCount {
                                    expected: params.len(), found: args.len(), span: expr.span,
                                });
                            }
                            // Vérifier types des arguments
                            for (arg, param_ty) in args.iter().zip(params.iter()) {
                                let arg_ty = self.check_expression(arg);
                                if !self.is_assignable_to(&arg_ty, param_ty) {
                                    self.error(SemanticError::TypeMismatch {
                                        expected: param_ty.clone(),
                                        found: arg_ty,
                                        span: arg.span,
                                    });
                                }
                            }
                            // Vérifier appel async dans contexte sync
                            if *is_async {
                                if let Some(ctx) = &self.current_function {
                                    if !ctx.is_async {
                                        self.error(SemanticError::AsyncCallInSyncContext {
                                            name: name.clone(), span: expr.span,
                                        });
                                    }
                                }
                            }
                            // Enregistrer les exceptions non catchées
                            for throw in throws {
                                self.record_uncaught_throw(throw.clone(), expr.span);
                            }
                            return_type.clone()
                        } else {
                            self.error(SemanticError::NotAFunction { name: name.clone(), span: expr.span });
                            AxleType::Error
                        }
                    }
                    None => {
                        self.error(SemanticError::UndefinedFunction { name: name.clone(), span: expr.span });
                        AxleType::Error
                    }
                }
            } else {
                let callee_ty = self.check_expression(callee);
                // Appel indirect via variable fonction
                if let AxleType::Function { params, return_type, .. } = callee_ty {
                    for (arg, param_ty) in args.iter().zip(params.iter()) {
                        let arg_ty = self.check_expression(arg);
                        if !self.is_assignable_to(&arg_ty, param_ty) {
                            self.error(SemanticError::TypeMismatch {
                                expected: param_ty.clone(), found: arg_ty, span: arg.span,
                            });
                        }
                    }
                    *return_type
                } else {
                    self.error(SemanticError::NotCallable { span: callee.span });
                    AxleType::Error
                }
            }
        }

        // ─── spawn expr → Future<T> ───
        ExpressionKind::Spawn(inner) => {
            let inner_ty = self.check_expression(inner);
            // Vérifier que l'expression spanwée n'est PAS une fonction async
            if let ExpressionKind::FunctionCall { callee, .. } | ExpressionKind::MethodCall { .. } = &inner.kind {
                if let ExpressionKind::Identifier(name) = &inner.as_ref().kind {
                    if let Some(sym) = self.symbols.lookup(name) {
                        if let SymbolKind::Function { is_async: true, .. } = &sym.kind {
                            self.error(SemanticError::SpawnOnAsyncFunction {
                                name: name.clone(), span: expr.span,
                            });
                        }
                    }
                }
            }
            AxleType::Future(Box::new(inner_ty))
        }

        // ─── await expr → T (depuis AsyncFuture<T>) ───
        ExpressionKind::Await(inner) => {
            // Vérifier qu'on est dans une fonction async
            if let Some(ctx) = &self.current_function {
                if !ctx.is_async {
                    self.error(SemanticError::AwaitInSyncFunction { span: expr.span });
                    return AxleType::Error;
                }
            } else {
                self.error(SemanticError::AwaitOutsideFunction { span: expr.span });
                return AxleType::Error;
            }
            let inner_ty = self.check_expression(inner);
            match inner_ty {
                AxleType::AsyncFuture(inner) => *inner,
                _ => {
                    self.error(SemanticError::AwaitOnNonAsyncFuture {
                        found: inner_ty, span: expr.span,
                    });
                    AxleType::Error
                }
            }
        }

        // ─── future.get() → T (depuis Future<T>) ───
        ExpressionKind::FutureGet { future, timeout_ms } => {
            let future_ty = self.check_expression(future);
            if let Some(timeout) = timeout_ms {
                let t = self.check_expression(timeout);
                if !self.is_assignable_to(&t, &AxleType::Long) {
                    self.error(SemanticError::TypeMismatch {
                        expected: AxleType::Long, found: t, span: timeout.span,
                    });
                }
            }
            match future_ty {
                AxleType::Future(inner) => *inner,
                _ => {
                    self.error(SemanticError::GetOnNonFuture {
                        found: future_ty, span: expr.span,
                    });
                    AxleType::Error
                }
            }
        }

        // ─── malloc<T>(n) → ptr<T>? ───
        ExpressionKind::Malloc { target_type, count } => {
            let count_ty = self.check_expression(count);
            if !self.is_assignable_to(&count_ty, &AxleType::Long) {
                self.error(SemanticError::TypeMismatch {
                    expected: AxleType::Long, found: count_ty, span: count.span,
                });
            }
            AxleType::Nullable(Box::new(AxleType::Pointer(Box::new(target_type.clone()))))
        }

        // ─── &expr → ptr<T> ───
        ExpressionKind::AddressOf(inner) => {
            let inner_ty = self.check_expression(inner);
            AxleType::Pointer(Box::new(inner_ty))
        }

        // ─── *expr → T (si ptr<T>) ───
        ExpressionKind::Dereference(inner) => {
            let inner_ty = self.check_expression(inner);
            match inner_ty {
                AxleType::Pointer(inner) => *inner,
                _ => {
                    self.error(SemanticError::DereferenceNonPointer {
                        found: inner_ty, span: expr.span,
                    });
                    AxleType::Error
                }
            }
        }

        // ─── Cast (expr as Type) ───
        ExpressionKind::Cast { expr: inner, target_type } => {
            let _ = self.check_expression(inner);
            // Le cast est autorisé entre types numériques et pointeurs (unsafe)
            target_type.clone()
        }

        // ─── TypeCheck (expr is Type) → boolean ───
        ExpressionKind::TypeCheck { expr: inner, .. } => {
            let _ = self.check_expression(inner);
            AxleType::Boolean
        }

        // ─── Accès de champ ───
        ExpressionKind::FieldAccess { object, field } => {
            let obj_ty = self.check_expression(object);
            self.resolve_field_type(&obj_ty, field, false, expr.span)
        }

        // ─── Safe navigation (?.) ───
        ExpressionKind::SafeFieldAccess { object, field } => {
            let obj_ty = self.check_expression(object);
            let inner_ty = match &obj_ty {
                AxleType::Nullable(inner) => inner.as_ref().clone(),
                other => {
                    self.error(SemanticError::SafeNavOnNonNullable {
                        found: other.clone(), span: object.span,
                    });
                    return AxleType::Error;
                }
            };
            let field_ty = self.resolve_field_type(&inner_ty, field, false, expr.span);
            // safe nav retourne Nullable(FieldType)
            if field_ty.can_be_nullable() {
                AxleType::Nullable(Box::new(field_ty))
            } else {
                field_ty
            }
        }

        // ─── Accès tableau ───
        ExpressionKind::IndexAccess { object, index } => {
            let obj_ty = self.check_expression(object);
            let idx_ty = self.check_expression(index);
            if !self.is_assignable_to(&idx_ty, &AxleType::Int)
                && !self.is_assignable_to(&idx_ty, &AxleType::Long) {
                self.error(SemanticError::TypeMismatch {
                    expected: AxleType::Int, found: idx_ty, span: index.span,
                });
            }
            match obj_ty {
                AxleType::Array { element_type, .. } => *element_type,
                AxleType::Named { name, .. } => {
                    // ArrayList, HashMap, etc. → appel de get()
                    // Le type est résolu via la symbol table
                    self.resolve_index_type(&name, expr.span)
                }
                _ => {
                    self.error(SemanticError::IndexNonArray { found: obj_ty, span: expr.span });
                    AxleType::Error
                }
            }
        }

        // ─── Assignation ───
        ExpressionKind::Assignment { target, value } => {
            let target_ty = self.check_expression(target);
            let value_ty  = self.check_expression(value);

            // Vérifier immutabilité
            if let ExpressionKind::Identifier(name) = &target.kind {
                if let Some(sym) = self.symbols.lookup(name) {
                    if sym.mutability == Mutability::Final && sym.is_initialized {
                        self.error(SemanticError::AssignToFinal { name: name.clone(), span: expr.span });
                    }
                    if sym.mutability == Mutability::Const {
                        self.error(SemanticError::AssignToConst { name: name.clone(), span: expr.span });
                    }
                }
            }

            // Vérifier type compatible
            if !self.is_assignable_to(&value_ty, &target_ty) {
                self.error(SemanticError::TypeMismatch {
                    expected: target_ty.clone(), found: value_ty, span: value.span,
                });
            }

            target_ty
        }

        // ─── Ternaire ───
        ExpressionKind::Ternary { condition, then_expr, else_expr } => {
            let cond_ty = self.check_expression(condition);
            if !matches!(cond_ty, AxleType::Boolean) {
                self.error(SemanticError::TypeMismatch {
                    expected: AxleType::Boolean, found: cond_ty, span: condition.span,
                });
            }
            let then_ty = self.check_expression(then_expr);
            let else_ty = self.check_expression(else_expr);
            if !self.is_assignable_to(&else_ty, &then_ty) {
                self.error(SemanticError::TypeMismatch {
                    expected: then_ty.clone(), found: else_ty, span: else_expr.span,
                });
            }
            then_ty
        }

        // ─── New ───
        ExpressionKind::New { class_name, args, generic_args } => {
            // Vérifier que la classe existe
            match self.symbols.lookup(class_name) {
                Some(sym) if matches!(&sym.kind, SymbolKind::Class { .. }) => {
                    AxleType::Named { name: class_name.clone(), generic_args: generic_args.clone() }
                }
                _ => {
                    self.error(SemanticError::UndefinedType { name: class_name.clone(), span: expr.span });
                    AxleType::Error
                }
            }
        }

        // ─── Struct init ───
        ExpressionKind::StructInit { name, fields, generic_args } => {
            match self.symbols.lookup(name) {
                Some(sym) => {
                    if let SymbolKind::Struct { fields: struct_fields } = sym.kind.clone() {
                        for field_init in fields {
                            let expected = struct_fields.iter()
                                .find(|(n, _)| n == &field_init.name)
                                .map(|(_, ty)| ty.clone());
                            if let Some(expected_ty) = expected {
                                let actual_ty = self.check_expression(&field_init.value);
                                if !self.is_assignable_to(&actual_ty, &expected_ty) {
                                    self.error(SemanticError::TypeMismatch {
                                        expected: expected_ty, found: actual_ty, span: field_init.value.span,
                                    });
                                }
                            } else {
                                self.error(SemanticError::UnknownField {
                                    type_name: name.clone(),
                                    field: field_init.name.clone(),
                                    span: field_init.value.span,
                                });
                            }
                        }
                    }
                    AxleType::Named { name: name.clone(), generic_args: generic_args.clone() }
                }
                None => {
                    self.error(SemanticError::UndefinedType { name: name.clone(), span: expr.span });
                    AxleType::Error
                }
            }
        }

        _ => AxleType::Inferred, // Cas non encore implémentés
    };

    // Enregistrer le type résolu dans la map
    let key = NodeKey { node_id: self.current_node_id(), expr_index: self.next_expr_index() };
    self.type_map.insert(key, ty.clone());

    ty
}
```

### Vérification d'une déclaration de variable

```rust
fn check_variable_decl(&mut self, var: &VariableDecl) -> Result<(), SemanticError> {
    // Vérifier que le type déclaré existe
    self.verify_type_exists(&var.var_type, var.span)?;

    // Vérifier qu'on n'assigne pas null à un type non-nullable
    if let Some(init) = &var.initializer {
        if matches!(init.kind, ExpressionKind::NullLiteral) {
            if !var.var_type.can_be_nullable() {
                return Err(SemanticError::NullAssignedToNonNullable {
                    type_name: format!("{:?}", var.var_type),
                    span: var.span,
                });
            }
        }

        let init_ty = self.check_expression(init);

        // const/final doivent avoir un initialiseur du bon type
        if !self.is_assignable_to(&init_ty, &var.var_type) {
            return Err(SemanticError::TypeMismatch {
                expected: var.var_type.clone(),
                found: init_ty,
                span: init.span,
            });
        }
    }

    // Enregistrer dans la symbol table
    self.symbols.define(Symbol {
        name: var.name.clone(),
        kind: SymbolKind::Variable,
        symbol_type: var.var_type.clone(),
        span: var.span,
        mutability: var.mutability.clone(),
        is_shared: var.is_shared,
        is_initialized: var.initializer.is_some(),
    })?;

    Ok(())
}
```

---

## 5. Pass 3 : Vérification des Exceptions

### Règle Java

Si une fonction appelle une autre fonction qui déclare `throws X`, elle DOIT soit :
1. **Catcher** X dans un `try/catch` qui l'englobe
2. **Déclarer** `throws X` sur sa propre signature

Les **exceptions non-checked** (héritant de `RuntimeException`) ne nécessitent pas de déclaration.

```rust
fn check_exceptions_in_function(&mut self, func: &FunctionDecl) {
    let declared_throws: HashSet<String> = func.throws.iter().cloned().collect();
    let mut uncaught: Vec<(String, Span)> = Vec::new();

    // Parcourir les appels de fonctions dans le body
    self.visit_function_calls(&func.body, &mut |call_name, call_span, catch_context| {
        if let Some(sym) = self.symbols.lookup(call_name) {
            if let SymbolKind::Function { throws, .. } = &sym.kind {
                for exc in throws {
                    if self.is_checked_exception(exc) {
                        let caught = catch_context.iter().any(|cc| cc.catches(exc));
                        let propagated = declared_throws.contains(exc);
                        if !caught && !propagated {
                            uncaught.push((exc.clone(), call_span));
                        }
                    }
                }
            }
        }
    });

    for (exc, span) in uncaught {
        self.errors.push(SemanticError::UnhandledException {
            exception: exc.clone(),
            hint: format!("Wrap in try/catch or add 'throws {}' to this function", exc),
            span,
        });
    }
}

/// Les exceptions checked sont celles qui héritent directement de Exception
/// (pas de RuntimeException). Convention Java.
/// Par défaut : IOException, SQLException, ParseException sont checked.
/// NullPointerException, IndexOutOfBoundsException, etc. sont non-checked.
fn is_checked_exception(&self, name: &str) -> bool {
    // Look up dans la symbol table si l'exception est définie
    // Par convention : les exceptions se terminant par "Exception" sans "Runtime" sont checked
    // Les classes explicitement annotées @Unchecked sont non-checked
    !name.contains("Runtime") && !matches!(name,
        "NullPointerException" | "IndexOutOfBoundsException"
        | "IllegalArgumentException" | "IllegalStateException"
        | "UnsupportedOperationException" | "ArithmeticException"
    )
}
```

---

## 6. Table des Symboles

```rust
pub struct SymbolTable {
    scopes: Vec<Scope>,
    current: usize,
}

pub struct Scope {
    parent: Option<usize>,
    symbols: HashMap<String, Symbol>,
    kind: ScopeKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScopeKind {
    Global,
    Function { return_type: AxleType, is_async: bool },
    Block,
    Class { name: String },
    Loop,   // Pour valider break/continue
    TryCatch { catches: Vec<String> }, // Exceptions catchées dans ce bloc
}

pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub symbol_type: AxleType,
    pub span: Span,
    pub mutability: Mutability,
    pub is_shared: bool,
    pub is_initialized: bool,
}

pub enum SymbolKind {
    Variable,
    Parameter,
    Function {
        params: Vec<AxleType>,
        return_type: AxleType,
        throws: Vec<String>,
        is_async: bool,
    },
    Struct { fields: Vec<(String, AxleType)> },
    Class {
        fields: Vec<(String, AxleType)>,
        methods: Vec<String>,
        base: Option<String>,
    },
    Interface { methods: Vec<(String, Vec<AxleType>, AxleType)> },
    Enum { variants: Vec<String> },
    TypeAlias { target: AxleType },
    Import { source: String },
}

impl SymbolTable {
    pub fn new() -> Self {
        let global = Scope { parent: None, symbols: HashMap::new(), kind: ScopeKind::Global };
        Self { scopes: vec![global], current: 0 }
    }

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
        // Vérifier la redéclaration dans le scope courant
        if self.scopes[self.current].symbols.contains_key(&symbol.name) {
            return Err(SemanticError::DuplicateDeclaration {
                name: symbol.name.clone(),
                span: symbol.span,
            });
        }
        self.scopes[self.current].symbols.insert(symbol.name.clone(), symbol);
        Ok(())
    }

    /// Cherche dans le scope courant puis remonte jusqu'au global.
    pub fn lookup(&self, name: &str) -> Option<&Symbol> {
        let mut idx = self.current;
        loop {
            if let Some(sym) = self.scopes[idx].symbols.get(name) {
                return Some(sym);
            }
            match self.scopes[idx].parent {
                Some(parent) => idx = parent,
                None => return None,
            }
        }
    }

    pub fn is_in_loop(&self) -> bool {
        let mut idx = self.current;
        loop {
            if matches!(self.scopes[idx].kind, ScopeKind::Loop) { return true; }
            match self.scopes[idx].parent {
                Some(parent) => idx = parent,
                None => return false,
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
                Some(parent) => idx = parent,
                None => return None,
            }
        }
    }
}
```

---

## 7. Règles de Typage Complètes

### Assignabilité (is_assignable_to)

```rust
fn is_assignable_to(&self, value: &AxleType, target: &AxleType) -> bool {
    match (value, target) {
        // Identité
        (a, b) if a == b => true,

        // Widening numérique implicite (Java-style)
        // short → int → long
        (AxleType::Short, AxleType::Int)   => true,
        (AxleType::Short, AxleType::Long)  => true,
        (AxleType::Int,   AxleType::Long)  => true,
        // int → double (utile pour les litéraux entiers dans un contexte double)
        (AxleType::Int,   AxleType::Double) => true,
        (AxleType::Long,  AxleType::Double) => true,
        // float → double
        (AxleType::Float, AxleType::Double) => true,

        // null peut être assigné à tout type Nullable
        (AxleType::Nullable(inner), target) if matches!(**inner, AxleType::Inferred) => {
            target.can_be_nullable()
        }

        // T est assignable à T? (wrapping)
        (value, AxleType::Nullable(target_inner)) => {
            self.is_assignable_to(value, target_inner)
        }

        // T? N'EST PAS assignable à T sans null check (sécurité null)
        (AxleType::Nullable(_), _) => false,

        // Héritage : Child assignable à Parent
        (AxleType::Named { name: child_name, .. }, AxleType::Named { name: parent_name, .. }) => {
            self.is_subtype_of(child_name, parent_name)
        }

        // Implémentation d'interface : T implements I → T assignable à I
        (AxleType::Named { name, .. }, AxleType::Named { name: iface_name, .. }) => {
            self.implements_interface(name, iface_name)
        }

        _ => false,
    }
}
```

### Table de compatibilité des opérateurs binaires

```rust
fn check_binary_op(&self, left: &AxleType, op: &BinaryOp, right: &AxleType, span: Span)
    -> Result<AxleType, SemanticError>
{
    match op {
        // Arithmétique : les deux opérandes doivent être numériques
        BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
            if !left.is_numeric() || !right.is_numeric() {
                // Exception : Add permet string + anything (concaténation)
                if *op == BinaryOp::Add && matches!(left, AxleType::StringType) {
                    return Ok(AxleType::StringType);
                }
                return Err(SemanticError::InvalidOperands {
                    op: format!("{:?}", op), left: left.clone(), right: right.clone(), span,
                });
            }
            // Type résultant : le plus large des deux
            Ok(wider_numeric(left, right))
        }

        // Comparaison : types compatibles → boolean
        BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
            if !left.is_numeric() && !matches!(left, AxleType::Char | AxleType::StringType) {
                return Err(SemanticError::InvalidOperands {
                    op: format!("{:?}", op), left: left.clone(), right: right.clone(), span,
                });
            }
            Ok(AxleType::Boolean)
        }

        // Égalité : types compatibles → boolean
        BinaryOp::Eq | BinaryOp::NotEq => {
            // null == T? et T? == null sont valides
            Ok(AxleType::Boolean)
        }

        // Logique : boolean && boolean → boolean
        BinaryOp::And | BinaryOp::Or => {
            if !matches!(left, AxleType::Boolean) || !matches!(right, AxleType::Boolean) {
                return Err(SemanticError::InvalidOperands {
                    op: format!("{:?}", op), left: left.clone(), right: right.clone(), span,
                });
            }
            Ok(AxleType::Boolean)
        }

        // Bit-à-bit : entiers uniquement
        BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor
        | BinaryOp::ShiftLeft | BinaryOp::ShiftRight => {
            if !left.is_integer() || !right.is_integer() {
                return Err(SemanticError::InvalidOperands {
                    op: format!("{:?}", op), left: left.clone(), right: right.clone(), span,
                });
            }
            Ok(wider_numeric(left, right))
        }
    }
}

/// Retourne le type numérique le plus large entre deux types numériques.
fn wider_numeric(a: &AxleType, b: &AxleType) -> AxleType {
    let rank = |t: &AxleType| match t {
        AxleType::Short  => 1,
        AxleType::Int    => 2,
        AxleType::Long   => 3,
        AxleType::Float  => 4,
        AxleType::Double => 5,
        _ => 0,
    };
    if rank(a) >= rank(b) { a.clone() } else { b.clone() }
}
```

### Table des types (résumé)

| Expression | Type inféré |
|------------|-------------|
| `42` | `int` |
| `42L` ou dans un contexte `long` | `long` |
| `3.14` | `double` |
| `"hello"` | `string` |
| `true` / `false` | `boolean` |
| `'a'` | `char` |
| `null` dans `string? x = null` | `string?` |
| `null` seul | Erreur (besoin de contexte) |
| `spawn foo()` | `Future<ReturnTypeOfFoo>` |
| `await asyncFoo()` | `T` (T de `AsyncFuture<T>`) |
| `malloc<int>(10)` | `ptr<int>?` |
| `[1, 2, 3]` | `int[3]` |
| `User { id: 1 }` | `User` |

---

## 8. Generics (Monomorphisation)

### Principe

Axle utilise la **monomorphisation** (comme C++ templates, Rust generics) : chaque instanciation concrète d'un type générique génère une version spécialisée.

```axle
class ArrayList<T> {
    ptr<T> data;
    long size;
    long capacity;
}

ArrayList<int> list1;    // Génère ArrayList_int
ArrayList<string> list2; // Génère ArrayList_string
```

### Implémentation dans axle_sema

```rust
fn monomorphize(&mut self, generic_decl: &ClassDecl, concrete_args: &[AxleType]) -> ClassDecl {
    let mangled = format!("{}_{}",
        generic_decl.name,
        concrete_args.iter().map(|t| self.mangle_type(t)).collect::<Vec<_>>().join("_")
    );

    // Créer une copie avec substitution T → concrete_type
    let mut specialized = generic_decl.clone();
    specialized.name = mangled.clone();
    self.substitute_generics(&mut specialized, &generic_decl.generic_params, concrete_args);

    // Enregistrer le type spécialisé
    self.symbols.define(Symbol {
        name: mangled.clone(),
        kind: SymbolKind::Class {
            fields: self.extract_fields(&specialized),
            methods: self.extract_methods(&specialized),
            base: generic_decl.base_class.clone(),
        },
        symbol_type: AxleType::Named { name: mangled, generic_args: concrete_args.to_vec() },
        span: generic_decl.span,
        mutability: Mutability::Mutable,
        is_shared: false,
        is_initialized: true,
    }).ok(); // Peut déjà exister si instancié plusieurs fois

    specialized
}

fn mangle_type(&self, ty: &AxleType) -> String {
    match ty {
        AxleType::Int     => "int".into(),
        AxleType::Long    => "long".into(),
        AxleType::Short   => "short".into(),
        AxleType::Float   => "float".into(),
        AxleType::Double  => "double".into(),
        AxleType::Boolean => "boolean".into(),
        AxleType::Char    => "char".into(),
        AxleType::StringType => "string".into(),
        AxleType::Named { name, generic_args } if generic_args.is_empty() => name.clone(),
        AxleType::Named { name, generic_args } => {
            format!("{}_{}",
                name,
                generic_args.iter().map(|a| self.mangle_type(a)).collect::<Vec<_>>().join("_")
            )
        }
        AxleType::Pointer(inner) => format!("ptr_{}", self.mangle_type(inner)),
        AxleType::Nullable(inner) => format!("opt_{}", self.mangle_type(inner)),
        _ => "unknown".into(),
    }
}
```

---

## 9. Règles spawn vs async

Ces règles sont vérifiées pendant le type checking (Pass 2).

### Règle 1 : spawn ne peut pas appeler une fonction async

```rust
// ❌ ERREUR
async void doFetch() { ... }
Future<void> f = spawn doFetch();  // E0300: Cannot spawn an async function

// ✅ OK
void doCompute() { ... }
Future<void> f = spawn doCompute();  // OK: spawn sur fonction sync
```

### Règle 2 : await uniquement dans une fonction async

```rust
// ❌ ERREUR
void main() {
    string data = await http.get("url");  // E0301: await outside async function
}

// ✅ OK
async void main() {
    string data = await http.get("url");  // OK
}
```

### Règle 3 : future.get() uniquement sur Future<T> (spawn)

```rust
// ❌ ERREUR
async string fetchData() { return "data"; }
string result = fetchData().get();  // E0302: .get() on AsyncFuture, use await instead

// ✅ OK sur Future<T> de spawn
void compute() { ... }
Future<void> f = spawn compute();
f.get(); // OK
```

### Règle 4 : await uniquement sur AsyncFuture<T>

```rust
// ❌ ERREUR
void compute() { return 42; }
Future<int> f = spawn compute();
async void main() {
    int x = await f;  // E0303: await on Future<T>, use future.get() instead
}

// ✅ OK sur AsyncFuture<T>
async int fetchInt() { return await http.getInt("url"); }
async void main() {
    int x = await fetchInt(); // OK
}
```

### Implémentation dans check_expression

Ces règles sont appliquées dans les branches `Spawn` et `Await` de `check_expression` (voir §4 ci-dessus).

---

## 10. Messages d'Erreur

### Format (affiché par ariadne dans axle_cli)

```
error[E0201]: Type mismatch
  ┌─ src/main.axle:15:12
  │
15│     int x = "hello";
  │             ^^^^^^^ Expected int, found string
  │
  = help: Use an integer literal: int x = 42;
```

### Catalogue des erreurs sémantiques

```rust
pub enum SemanticError {
    // E0200 — Noms
    UndefinedVariable { name: String, span: Span },          // E0200
    UndefinedFunction { name: String, span: Span },          // E0201
    UndefinedType { name: String, span: Span },              // E0202
    DuplicateDeclaration { name: String, span: Span },       // E0203

    // E0210 — Types
    TypeMismatch { expected: AxleType, found: AxleType, span: Span }, // E0210
    WrongArgCount { expected: usize, found: usize, span: Span },      // E0211
    NotAFunction { name: String, span: Span },                        // E0212
    NotCallable { span: Span },                                       // E0213
    UnknownField { type_name: String, field: String, span: Span },   // E0214
    ReturnTypeMismatch { expected: AxleType, found: AxleType, span: Span }, // E0215
    InvalidOperands { op: String, left: AxleType, right: AxleType, span: Span }, // E0216

    // E0220 — Null safety
    NullAssignedToNonNullable { type_name: String, span: Span }, // E0220
    NullableWithoutCheck { variable: String, span: Span },       // E0221
    SafeNavOnNonNullable { found: AxleType, span: Span },        // E0222

    // E0230 — Mutabilité
    AssignToFinal { name: String, span: Span },  // E0230
    AssignToConst  { name: String, span: Span }, // E0231

    // E0240 — Concurrence spawn/async
    SpawnOnAsyncFunction { name: String, span: Span },     // E0240
    AwaitInSyncFunction { span: Span },                    // E0241
    AwaitOutsideFunction { span: Span },                   // E0242
    AwaitOnNonAsyncFuture { found: AxleType, span: Span }, // E0243
    GetOnNonFuture { found: AxleType, span: Span },        // E0244
    AsyncCallInSyncContext { name: String, span: Span },   // E0245

    // E0250 — Pointeurs
    DereferenceNonPointer { found: AxleType, span: Span }, // E0250
    IndexNonArray { found: AxleType, span: Span },         // E0251

    // E0260 — Exceptions
    UnhandledException { exception: String, hint: String, span: Span }, // E0260

    // E0270 — Contrôle de flux
    BreakOutsideLoop { span: Span },               // E0270
    ContinueOutsideLoop { span: Span },            // E0271
    ThisOutsideClass { span: Span },               // E0272
    MissingReturnStatement { func_name: String, span: Span }, // E0273
}
```

---

## 11. Critères de Validation

- [ ] `cargo test -p axle_sema` — tous les tests passent
- [ ] Forward references OK : une fonction peut appeler une autre définie après
- [ ] Types primitifs Java-style correctement vérifiés (`int`, `long`, `boolean`, etc.)
- [ ] Widening numérique implicite : `int` → `long` → `double`, `float` → `double`
- [ ] Null safety : `string? x = null` OK, `int x = null` → E0220
- [ ] Null safety : accès à `T?` sans null check → E0221
- [ ] `final` : réassignation après init → E0230
- [ ] `const` : assignation quelconque → E0231
- [ ] spawn sur fonction async → E0240
- [ ] await dans fonction sync → E0241
- [ ] await sur `Future<T>` (pas `AsyncFuture<T>`) → E0243
- [ ] `.get()` sur `AsyncFuture<T>` → E0244
- [ ] Exceptions checked : appel sans try/catch ni throws → E0260
- [ ] Generics basiques : `ArrayList<int>`, `HashMap<string, int>` fonctionnent
- [ ] Aucun appel à axle_lexer ou axle_parser
- [ ] TypedProgram dans axle_common (pas dans axle_sema)
- [ ] Tests : 50+ programmes compile_pass et 50+ compile_fail

**Prochaine étape** → [05-SAFETY.md](05-SAFETY.md)
