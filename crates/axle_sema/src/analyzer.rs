use crate::stdlib_loader::StdlibLoader;
use crate::{
    stdlib_loader::{StdlibDecl, StdlibDeclKind},
    NodeKey, ScopeKind, SemanticError, SemanticResult, Symbol, SymbolKind, SymbolTable,
    TypeChecker, TypedProgram,
};
use axle_ast::{
    AxleType, BinaryOp, Block, Declaration, DeclarationKind, Expression, ExpressionKind,
    Mutability, Program, Statement, StatementKind,
};
use once_cell::sync::Lazy;
use std::collections::HashMap;

/// Lazy-loaded stdlib declarations (cached after first load).
static STDLIB_CACHE: Lazy<HashMap<String, Vec<StdlibDecl>>> = Lazy::new(|| {
    let mut cache = HashMap::new();
    let mut loader = StdlibLoader::new();

    // Load all known stdlib modules once at first access
    let stdlib_modules = ["std/io", "std/concurrent", "std/collections"];
    for module in &stdlib_modules {
        if let Ok(program) = loader.load_module(module) {
            let decls = StdlibLoader::extract_declarations(program);
            cache.insert(module.to_string(), decls);
        }
    }
    cache
});

/// Get stdlib declarations for a module (cached).
fn get_stdlib_declarations(module: &str) -> Option<Vec<StdlibDecl>> {
    STDLIB_CACHE.get(module).cloned()
}

/// Semantic analyzer for the Axle compiler.
///
/// Performs four passes of semantic analysis:
/// 1. Declaration collection: gather all top-level declarations
/// 2. Type checking: verify type consistency
/// 3. Type inference: infer types for untyped declarations (`auto x = expr`)
/// 4. Exception checking: validate exception handling (currently a no-op stub)
///
/// Errors are accumulated across passes so multiple diagnostics can be
/// reported in a single compilation attempt. Call [`Analyzer::analyze`] to
/// run all passes and obtain a [`TypedProgram`] or the accumulated errors.
pub struct Analyzer {
    symbol_table: SymbolTable,
    /// Maps each visited expression node (by span start offset) to its inferred type.
    type_map: HashMap<NodeKey, AxleType>,
    errors: Vec<SemanticError>,
    /// Return type of the function currently being type-checked, or `None` at
    /// global scope.
    current_function_return_type: Option<AxleType>,
}

impl Analyzer {
    /// Create a new analyzer with built-in functions pre-registered.
    ///
    /// Registers the `print` built-in into the global scope. This is the only
    /// place where a define error would be catastrophic and impossible to handle
    /// gracefully — the global scope is always empty at construction, so a
    /// duplicate cannot occur. Any failure here is a programming error, not a
    /// user error.
    pub fn new() -> Self {
        let mut symbol_table = SymbolTable::new();
        Self::register_builtins(&mut symbol_table);
        Self {
            symbol_table,
            type_map: HashMap::new(),
            errors: Vec::new(),
            current_function_return_type: None,
        }
    }

    /// Register built-in functions into a freshly created global scope.
    ///
    /// # Panics
    /// Panics only if two built-ins share the same name, which is a
    /// compile-time programming error in this module, not a user error.
    fn register_builtins(symbol_table: &mut SymbolTable) {
        let builtins: &[(&str, Vec<AxleType>, AxleType)] = &[
            // I/O
            ("print", vec![AxleType::Inferred], AxleType::Void),
            ("println", vec![AxleType::Inferred], AxleType::Void),
            // System
            ("exit", vec![AxleType::I32], AxleType::Void),
            ("sleep", vec![AxleType::I64], AxleType::Void),
            ("now", vec![], AxleType::I64),
        ];

        for (name, params, return_type) in builtins {
            let symbol = Symbol {
                name: (*name).to_string(),
                kind: SymbolKind::Function {
                    params: params.clone(),
                    return_type: Box::new(return_type.clone()),
                    throws: vec![],
                },
                symbol_type: AxleType::Void,
                span: axle_ast::Span::new(0, 0),
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            // Panic is acceptable here: duplicate built-in names are a
            // programming error in this file, caught immediately in tests.
            symbol_table.define(symbol).unwrap_or_else(|_| {
                panic!(
                    "Built-in '{}' registered twice — fix register_builtins()",
                    name
                )
            });
        }
    }

    /// Perform complete semantic analysis on a program.
    ///
    /// Runs four passes in order:
    /// 1. Declaration collection — all top-level symbols registered
    /// 2. Type checking — statement and expression types verified
    /// 3. Type inference — `auto` variable types resolved (stub, phase 05)
    /// 4. Exception checking — throw/catch consistency (stub, phase 05)
    ///
    /// # Errors
    /// Returns all accumulated [`SemanticError`]s if any pass produced errors.
    /// Errors from different passes can be returned together.
    pub fn analyze(&mut self, program: &Program) -> SemanticResult<TypedProgram> {
        self.collect_declarations(program)?;
        self.check_types(program)?;
        self.infer_types(program)?;
        self.check_exceptions(program)?;

        if self.errors.is_empty() {
            // Clone is required: program is borrowed from the caller and must
            // remain valid independently; type_map is moved out to avoid a
            // second allocation.
            Ok(TypedProgram {
                program: program.clone(),
                type_map: std::mem::take(&mut self.type_map),
            })
        } else {
            Err(std::mem::take(&mut self.errors))
        }
    }

    /// Pass 1: collect all top-level declarations into the global symbol table.
    fn collect_declarations(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            self.collect_declaration(decl)?;
        }
        Ok(())
    }

    /// Dispatch a single top-level declaration to the appropriate collector.
    fn collect_declaration(&mut self, decl: &Declaration) -> SemanticResult<()> {
        match &decl.kind {
            DeclarationKind::Function(func) => self.collect_function(func, decl.span),
            DeclarationKind::Struct(s) => self.collect_struct(s, decl.span),
            DeclarationKind::Class(c) => self.collect_class(c, decl.span),
            DeclarationKind::Interface(i) => self.collect_interface(i, decl.span),
            DeclarationKind::Enum(e) => self.collect_enum(e, decl.span),
            DeclarationKind::TypeAlias(ta) => self.collect_type_alias(ta, decl.span),
            DeclarationKind::Import(imp) => self.collect_import(imp, decl.span),
            DeclarationKind::Variable(v) => self.collect_global_variable(v, decl.span),
            DeclarationKind::ImplBlock(_) => {
                // Impl blocks are handled separately during codegen
                // They don't introduce new symbols; they attach methods to existing types
                Ok(())
            }
            DeclarationKind::ExportList(_) => {
                // Export lists are a module-level annotation; they don't
                // introduce new symbols into the local scope.
                Ok(())
            }
        }
    }

    fn collect_function(
        &mut self,
        func: &axle_ast::FunctionDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Extract exception type names from the `throws` clause.
        let throws: Vec<String> = func
            .throws
            .iter()
            .filter_map(|t| {
                if let AxleType::Named { name, .. } = t {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .collect();

        let symbol = Symbol {
            name: func.name.clone(),
            kind: SymbolKind::Function {
                params: func.params.iter().map(|p| p.param_type.clone()).collect(),
                return_type: Box::new(func.return_type.clone()),
                throws,
            },
            symbol_type: AxleType::Void,
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_struct(
        &mut self,
        s: &axle_ast::StructDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let fields = s
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.field_type.clone()))
            .collect();
        let symbol = Symbol {
            name: s.name.clone(),
            kind: SymbolKind::Struct { fields },
            symbol_type: AxleType::Named {
                name: s.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_class(
        &mut self,
        c: &axle_ast::ClassDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let (fields, methods) =
            c.members
                .iter()
                .fold((Vec::new(), Vec::new()), |(mut fields, mut methods), m| {
                    match m {
                        axle_ast::ClassMember::Field(f) => {
                            fields.push((f.name.clone(), f.field_type.clone()));
                        }
                        axle_ast::ClassMember::Method(f) => {
                            methods.push(f.name.clone());
                        }
                        axle_ast::ClassMember::Constructor(_)
                        | axle_ast::ClassMember::Destructor(_) => {
                            // Constructors and destructors are not tracked in the symbol table
                        }
                    }
                    (fields, methods)
                });
        let symbol = Symbol {
            name: c.name.clone(),
            kind: SymbolKind::Class {
                fields,
                methods,
                base: c.base_class.clone(),
            },
            symbol_type: AxleType::Named {
                name: c.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_interface(
        &mut self,
        i: &axle_ast::InterfaceDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let methods = i
            .methods
            .iter()
            .map(|m| {
                (
                    m.name.clone(),
                    m.params.iter().map(|p| p.param_type.clone()).collect(),
                    m.return_type.clone(),
                )
            })
            .collect();
        let symbol = Symbol {
            name: i.name.clone(),
            kind: SymbolKind::Interface { methods },
            symbol_type: AxleType::Named {
                name: i.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_enum(&mut self, e: &axle_ast::EnumDecl, span: axle_ast::Span) -> SemanticResult<()> {
        let variants = e.variants.iter().map(|v| v.name.clone()).collect();
        let symbol = Symbol {
            name: e.name.clone(),
            kind: SymbolKind::Enum { variants },
            symbol_type: AxleType::Named {
                name: e.name.clone(),
                generic_args: vec![],
            },
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_type_alias(
        &mut self,
        ta: &axle_ast::TypeAliasDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol = Symbol {
            name: ta.name.clone(),
            kind: SymbolKind::TypeAlias {
                target: Box::new(ta.target.clone()),
            },
            symbol_type: ta.target.clone(),
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        self.symbol_table.define(symbol)
    }

    fn collect_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Check if this is a stdlib import (source starts with "std/")
        if imp.source.starts_with("std/") {
            return self.collect_stdlib_import(imp, span);
        }

        // Otherwise, use opaque import (current behavior)
        self.collect_opaque_import(imp, span)
    }

    /// Collect a stdlib import by loading the .axle file and extracting real declarations.
    fn collect_stdlib_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        // Load stdlib declarations (cached after first access)
        let decls = match get_stdlib_declarations(&imp.source) {
            Some(d) => d,
            None => {
                // Module not found; fall back to opaque import
                return self.collect_opaque_import(imp, span);
            }
        };

        for item in &imp.items {
            let resolved_name = item
                .alias
                .as_deref()
                .unwrap_or(item.name.as_str())
                .to_string();

            // Check if symbol already exists
            if let Some(existing) = self.symbol_table.lookup_in_current_scope(&resolved_name) {
                if matches!(existing.kind, SymbolKind::Function { .. }) {
                    // Skip builtins
                    continue;
                }
            }

            // Find the declaration in the loaded module
            if let Some(decl) = decls.iter().find(|d| d.name == item.name) {
                // Create a real symbol based on the declaration kind
                let kind = self.decl_to_symbol_kind(decl);
                let symbol = Symbol {
                    name: resolved_name,
                    kind,
                    symbol_type: AxleType::Named {
                        name: item.name.clone(),
                        generic_args: vec![],
                    },
                    span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            } else {
                // Item not found in stdlib module; define as opaque import
                let symbol = Symbol {
                    name: resolved_name,
                    kind: SymbolKind::Import {
                        source: imp.source.clone(),
                    },
                    symbol_type: AxleType::Inferred,
                    span,
                    mutability: Mutability::Const,
                    is_shared: false,
                    is_initialized: true,
                };
                self.symbol_table.define(symbol)?;
            }
        }
        Ok(())
    }

    /// Collect an opaque import (current behavior for non-stdlib imports).
    fn collect_opaque_import(
        &mut self,
        imp: &axle_ast::ImportDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        for item in &imp.items {
            let name = item
                .alias
                .as_deref()
                .unwrap_or(item.name.as_str())
                .to_string();

            // Check if symbol already exists - if it's a builtin function, allow re-import silently
            if let Some(existing) = self.symbol_table.lookup_in_current_scope(&name) {
                if matches!(existing.kind, SymbolKind::Function { .. }) {
                    // Skip only if it's a builtin (print, etc) that matches what we're importing
                    continue;
                }
                // Otherwise (e.g., duplicate import), define will fail appropriately
            }

            // Create Import symbol for all imports (builtin and stdlib)
            // These are resolved at link time
            let symbol = Symbol {
                name,
                kind: SymbolKind::Import {
                    source: imp.source.clone(),
                },
                symbol_type: AxleType::Inferred,
                span,
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            self.symbol_table.define(symbol)?;
        }
        Ok(())
    }

    /// Convert a StdlibDecl to a SymbolKind for injection into the symbol table.
    fn decl_to_symbol_kind(&self, decl: &StdlibDecl) -> SymbolKind {
        match &decl.kind {
            StdlibDeclKind::Class { method_names } => SymbolKind::Class {
                fields: vec![], // Fields will be resolved later if needed
                methods: method_names.clone(),
                base: None,
            },
            StdlibDeclKind::Interface { method_names } => SymbolKind::Interface {
                methods: method_names
                    .iter()
                    .map(|name| {
                        (
                            name.clone(),
                            vec![],             // param types unknown
                            AxleType::Inferred, // return type unknown
                        )
                    })
                    .collect(),
            },
            StdlibDeclKind::Struct => SymbolKind::Struct {
                fields: vec![], // Fields will be resolved later if needed
            },
            StdlibDeclKind::Function => SymbolKind::Function {
                params: vec![],
                return_type: Box::new(AxleType::Inferred),
                throws: vec![],
            },
        }
    }

    fn collect_global_variable(
        &mut self,
        v: &axle_ast::VariableDecl,
        span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);
        let symbol = Symbol {
            name: v.name.clone(),
            kind: SymbolKind::Variable,
            symbol_type,
            span,
            mutability: v.mutability.clone(),
            is_shared: v.is_shared,
            is_initialized: v.initializer.is_some(),
        };
        self.symbol_table.define(symbol)
    }

    /// Pass 2 — type-check all function bodies in the program.
    ///
    /// Global `Variable` declarations are collected in pass 1; their
    /// initializer types are not yet validated here (deferred to pass 3).
    fn check_types(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                self.check_function_body(func)?;
            }
        }
        Ok(())
    }

    /// Type-check a single function declaration: open a named scope, bind
    /// parameters, check the body, then restore the enclosing context.
    fn check_function_body(&mut self, func: &axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.current_function_return_type = Some(func.return_type.clone());
        // Use a named function scope so `current_function()` resolves correctly.
        self.symbol_table.enter_function_scope(func.name.clone());

        for param in &func.params {
            let param_symbol = Symbol {
                name: param.name.clone(),
                kind: SymbolKind::Variable,
                symbol_type: param.param_type.clone(),
                span: param.span,
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            self.symbol_table.define(param_symbol)?;
        }

        self.check_block(&func.body)?;

        self.symbol_table.exit_scope();
        self.current_function_return_type = None;
        Ok(())
    }

    /// Check all statements in a block inside a new block scope.
    fn check_block(&mut self, block: &Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &block.statements {
            self.check_statement(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Dispatch a single statement to its type-checking handler.
    fn check_statement(&mut self, stmt: &Statement) -> SemanticResult<()> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => self.check_variable_decl_stmt(v, stmt.span),
            StatementKind::Expression(expr) => {
                // Type-check the expression for its side effects (e.g., a call
                // that might produce an error). Accumulate errors instead of discarding.
                if let Err(e) = self.infer_expr_type(expr) {
                    self.errors.extend(e);
                }
                Ok(())
            }
            StatementKind::Return(expr_opt) => self.check_return(expr_opt, stmt.span),
            StatementKind::If {
                condition,
                then_block,
                else_block,
                else_if,
            } => self.check_if(condition, then_block, else_block, else_if),
            StatementKind::ForLoop {
                init,
                condition,
                update,
                body,
            } => self.check_for_loop(init, condition, update, body),
            StatementKind::ForOf {
                pattern,
                iterable,
                body,
            } => self.check_for_iter(pattern, iterable, body),
            StatementKind::ForIn {
                pattern,
                iterable,
                body,
            } => self.check_for_iter(pattern, iterable, body),
            StatementKind::Break => {
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::break_outside_loop(stmt.span));
                }
                Ok(())
            }
            StatementKind::Continue => {
                if !self.symbol_table.is_in_loop() {
                    self.errors
                        .push(SemanticError::continue_outside_loop(stmt.span));
                }
                Ok(())
            }
            StatementKind::Block(block) => self.check_block(block),
            StatementKind::While { .. }
            | StatementKind::DoWhile { .. }
            | StatementKind::Switch { .. }
            | StatementKind::Match { .. }
            | StatementKind::Defer(_)
            | StatementKind::Unset(_)
            | StatementKind::Free(_)
            | StatementKind::Throw(_)
            | StatementKind::TryCatch { .. }
            | StatementKind::TryResources { .. }
            | StatementKind::Synchronized { .. }
            | StatementKind::Declaration(_)
            | StatementKind::SuperCall { .. } => {
                // Statements not yet handled will be implemented in phase 05 (Safety analysis).
                Ok(())
            }
        }
    }

    /// Type-check a local variable declaration.
    ///
    /// Validates that the initializer type is compatible with the declared type
    /// (if present), then registers the variable in the current scope.
    fn check_variable_decl_stmt(
        &mut self,
        v: &axle_ast::VariableDecl,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        let mut symbol_type = v.var_type.clone().unwrap_or(AxleType::Inferred);

        if let Some(init) = &v.initializer {
            let init_type = self.infer_expr_type(init)?;
            if let Some(declared_type) = &v.var_type {
                if !TypeChecker::is_assignable(declared_type, &init_type) {
                    self.errors.push(SemanticError::type_mismatch(
                        format!(
                            "Type mismatch: expected {}, found {}",
                            TypeChecker::type_display(declared_type),
                            TypeChecker::type_display(&init_type)
                        ),
                        init.span,
                    ));
                }
            } else if symbol_type == AxleType::Inferred {
                // Use inferred type from initializer if no explicit type annotation
                symbol_type = init_type.clone();
            }

            // Add inferred type to type_map so codegen can find it.
            // Use initializer span if available, since codegen looks up types by expression span.
            if symbol_type != AxleType::Inferred {
                let key = NodeKey::new(
                    v.initializer.as_ref()
                        .map(|e| e.span.start)
                        .unwrap_or(v.span.start)
                );
                self.type_map.insert(key, symbol_type.clone());
            }
        }
        let symbol = Symbol {
            name: v.name.clone(),
            kind: SymbolKind::Variable,
            symbol_type,
            span: stmt_span,
            mutability: v.mutability.clone(),
            is_shared: v.is_shared,
            is_initialized: v.initializer.is_some(),
        };
        // Accumulate duplicate errors rather than aborting the pass.
        if let Err(e) = self.symbol_table.define(symbol) {
            self.errors.extend(e);
        }
        Ok(())
    }

    /// Type-check a return statement against the enclosing function's return type.
    fn check_return(
        &mut self,
        expr_opt: &Option<axle_ast::Expression>,
        stmt_span: axle_ast::Span,
    ) -> SemanticResult<()> {
        if let Some(expr) = expr_opt {
            let expr_type = self.infer_expr_type(expr)?;
            if let Some(return_type) = &self.current_function_return_type {
                if !TypeChecker::is_assignable(return_type, &expr_type) {
                    self.errors.push(SemanticError::return_type_mismatch(
                        TypeChecker::type_display(return_type),
                        TypeChecker::type_display(&expr_type),
                        expr.span,
                    ));
                }
            }
        } else if let Some(return_type) = &self.current_function_return_type {
            if *return_type != AxleType::Void {
                self.errors.push(SemanticError::new(
                    crate::error::ErrorCode::E0009,
                    "Missing return value",
                    stmt_span,
                ));
            }
        }
        Ok(())
    }

    /// Type-check an if/else-if/else statement.
    fn check_if(
        &mut self,
        condition: &axle_ast::Expression,
        then_block: &Block,
        else_block: &Option<Block>,
        else_if: &Option<Box<Statement>>,
    ) -> SemanticResult<()> {
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            self.errors.push(SemanticError::new(
                crate::error::ErrorCode::E0001,
                "If condition must be bool",
                condition.span,
            ));
        }
        self.check_block(then_block)?;
        if let Some(else_b) = else_block {
            self.check_block(else_b)?;
        }
        if let Some(else_if_stmt) = else_if {
            self.check_statement(else_if_stmt)?;
        }
        Ok(())
    }

    /// Type-check a C-style `for` loop.
    fn check_for_loop(
        &mut self,
        init: &Option<Box<Statement>>,
        condition: &Option<axle_ast::Expression>,
        update: &Option<axle_ast::Expression>,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);

        if let Some(init_stmt) = init {
            self.check_statement(init_stmt)?;
        }

        if let Some(cond) = condition {
            let cond_type = self.infer_expr_type(cond)?;
            if cond_type != AxleType::Boolean {
                self.errors.push(SemanticError::new(
                    crate::error::ErrorCode::E0001,
                    "For loop condition must be bool",
                    cond.span,
                ));
            }
        }

        self.check_block(body)?;

        // Update expression is type-checked for errors; its type is unused.
        if let Some(upd) = update {
            self.infer_expr_type(upd).map(|_| ())?;
        }

        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Type-check a `for-of` or `for-in` loop.
    fn check_for_iter(
        &mut self,
        pattern: &axle_ast::pattern::ForPattern,
        iterable: &axle_ast::Expression,
        body: &Block,
    ) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Loop);
        // Type-check iterable and infer element type
        let iterable_type = self.infer_expr_type(iterable)?;

        // Extract element type from iterable
        let element_type = match &iterable.kind {
            // For range expressions (e.g., 0..10), infer from the left operand
            axle_ast::ExpressionKind::Binary {
                left,
                op: axle_ast::BinaryOp::Range,
                ..
            } => self.infer_expr_type(left)?,
            // For arrays/collections, try to extract the element type
            _ => {
                // If the iterable type is a generic type like ArrayList<T> or  similar,
                // try to extract the generic parameter
                match &iterable_type {
                    AxleType::Named { generic_args, .. } if !generic_args.is_empty() => {
                        generic_args[0].clone()
                    }
                    _ => iterable_type,
                }
            }
        };

        // Bind loop variable(s) into scope
        match pattern {
            axle_ast::pattern::ForPattern::Identifier(name) => {
                let _ = self.symbol_table.define(Symbol {
                    name: name.clone(),
                    kind: SymbolKind::Variable,
                    symbol_type: element_type,
                    span: iterable.span,
                    mutability: axle_ast::Mutability::Mutable,
                    is_shared: false,
                    is_initialized: true,
                });
            }
            axle_ast::pattern::ForPattern::Destructure(names) => {
                for name in names {
                    let _ = self.symbol_table.define(Symbol {
                        name: name.clone(),
                        kind: SymbolKind::Variable,
                        symbol_type: element_type.clone(),
                        span: iterable.span,
                        mutability: axle_ast::Mutability::Mutable,
                        is_shared: false,
                        is_initialized: true,
                    });
                }
            }
        }

        self.check_block(body)?;
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Infer the type of an expression and record it in the type map.
    ///
    /// Returns the inferred [`AxleType`] for the expression, or a list of
    /// semantic errors if type inference fails. Stores the result in [`type_map`]
    /// using the expression's span start offset as the key, enabling later phases
    /// (safety analysis, code generation) to look up expression types without
    /// re-running full semantic analysis.
    ///
    /// Complex expressions (method calls, unresolved identifiers) return
    /// [`AxleType::Inferred`] as a placeholder pending full resolution in
    /// later phases.
    fn infer_expr_type(&mut self, expr: &Expression) -> SemanticResult<AxleType> {
        let ty = self.infer_expr_type_inner(expr)?;
        self.type_map
            .insert(NodeKey::new(expr.span.start), ty.clone());
        Ok(ty)
    }

    /// Inner dispatch for expression type inference (does not write type_map).
    fn infer_expr_type_inner(&mut self, expr: &Expression) -> SemanticResult<AxleType> {
        match &expr.kind {
            ExpressionKind::IntLiteral(_) => Ok(AxleType::I32),
            ExpressionKind::FloatLiteral(_) => Ok(AxleType::F64),
            ExpressionKind::StringLiteral(_) | ExpressionKind::StringInterpolation(_) => {
                Ok(AxleType::String)
            }
            ExpressionKind::BoolLiteral(_) => Ok(AxleType::Boolean),
            ExpressionKind::CharLiteral(_) => Ok(AxleType::Char),
            ExpressionKind::NullLiteral => Ok(AxleType::Nullable(Box::new(AxleType::Inferred))),
            ExpressionKind::Identifier(name) => self
                .symbol_table
                .lookup(name)
                .map(|s| s.symbol_type)
                .ok_or_else(|| vec![SemanticError::undefined_variable(name, expr.span)]),
            ExpressionKind::Binary { left, op, right } => {
                let left_type = self.infer_expr_type(left)?;
                let right_type = self.infer_expr_type(right)?;
                self.check_binary_op(&left_type, op, &right_type, expr.span)
            }
            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => self.infer_ternary(condition, then_expr, else_expr),
            ExpressionKind::FunctionCall { callee, args, .. } => {
                self.infer_function_call(callee, args, expr.span)
            }
            ExpressionKind::Assignment { target, value } => {
                self.infer_assignment(target, value, expr.span)
            }
            ExpressionKind::Unary { op, operand } => self.infer_unary(op, operand, expr.span),
            ExpressionKind::Match { value: _, arms } => self.infer_match(arms),
            ExpressionKind::ArrayInit(elements) => self.infer_array_init(elements, expr.span),
            ExpressionKind::Malloc { target_type, count } => self.infer_malloc(target_type, count),
            ExpressionKind::Await { future, .. } => {
                // Delegate to future's type; real async resolution deferred to phase 07.
                self.infer_expr_type(future)
            }
            _ => Ok(AxleType::Inferred),
        }
    }

    fn infer_ternary(
        &mut self,
        condition: &Expression,
        then_expr: &Expression,
        else_expr: &Expression,
    ) -> SemanticResult<AxleType> {
        let cond_type = self.infer_expr_type(condition)?;
        if cond_type != AxleType::Boolean {
            return Err(vec![SemanticError::new(
                crate::error::ErrorCode::E0001,
                "Ternary condition must be bool",
                condition.span,
            )]);
        }
        let then_type = self.infer_expr_type(then_expr)?;
        // Type-check the else branch for errors even though the result type
        // is taken from the then branch (full unification is phase 05).
        self.infer_expr_type(else_expr).map(|_| ())?;
        Ok(then_type)
    }

    fn infer_function_call(
        &mut self,
        callee: &Expression,
        args: &[Expression],
        call_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let ExpressionKind::Identifier(func_name) = &callee.kind {
            return self.infer_named_call(func_name, args, callee.span, call_span);
        }

        // Complex callee (method call, closure call, etc.): type-check args for
        // errors but defer callee resolution to phase 05 method resolution.
        for arg in args {
            self.infer_expr_type(arg).map(|_| ())?;
        }
        Ok(AxleType::Inferred)
    }

    fn infer_named_call(
        &mut self,
        func_name: &str,
        args: &[Expression],
        callee_span: axle_ast::Span,
        call_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let Some(symbol) = self.symbol_table.lookup(func_name) {
            if let SymbolKind::Function {
                return_type,
                params,
                ..
            } = symbol.kind
            {
                if args.len() != params.len() {
                    self.errors.push(SemanticError::wrong_argument_count(
                        params.len(),
                        args.len(),
                        call_span,
                    ));
                }
                for (i, arg) in args.iter().enumerate() {
                    let arg_type = self.infer_expr_type(arg)?;
                    if i < params.len() && !TypeChecker::is_assignable(&params[i], &arg_type) {
                        self.errors.push(SemanticError::type_mismatch(
                            format!(
                                "Argument {} type mismatch: expected {}, found {}",
                                i,
                                TypeChecker::type_display(&params[i]),
                                TypeChecker::type_display(&arg_type)
                            ),
                            arg.span,
                        ));
                    }
                }
                return Ok(*return_type);
            }
            // Imported symbol: callable with inferred return type (resolved at link time)
            if matches!(symbol.kind, SymbolKind::Import { .. }) {
                for arg in args {
                    self.infer_expr_type(arg).map(|_| ())?;
                }
                return Ok(AxleType::Inferred);
            }
        }
        Err(vec![SemanticError::undefined_variable(
            func_name,
            callee_span,
        )])
    }

    fn infer_assignment(
        &mut self,
        target: &Expression,
        value: &Expression,
        assign_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if let ExpressionKind::Identifier(name) = &target.kind {
            if let Some(symbol) = self.symbol_table.lookup(name) {
                if symbol.mutability == Mutability::Const {
                    return Err(vec![SemanticError::new(
                        crate::error::ErrorCode::E0004,
                        format!("Cannot assign to immutable variable '{}'", name),
                        assign_span,
                    )]);
                }
            }
        }
        self.infer_expr_type(value)
    }

    fn infer_unary(
        &mut self,
        op: &axle_ast::UnaryOp,
        operand: &Expression,
        expr_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        use axle_ast::UnaryOp;
        let operand_type = self.infer_expr_type(operand)?;
        match op {
            UnaryOp::LogicalNot => {
                let normalized = TypeChecker::normalize(&operand_type);
                if normalized != AxleType::Boolean && normalized != AxleType::Inferred {
                    return Err(vec![SemanticError::type_mismatch(
                        "Logical not requires bool type",
                        expr_span,
                    )]);
                }
                Ok(AxleType::Boolean)
            }
            UnaryOp::Negate => {
                if !TypeChecker::is_numeric(&operand_type) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Negation requires numeric type",
                        expr_span,
                    )]);
                }
                Ok(operand_type)
            }
            UnaryOp::BitNot => {
                if !TypeChecker::is_integer(&operand_type) {
                    return Err(vec![SemanticError::type_mismatch(
                        "Bitwise not requires integer type",
                        expr_span,
                    )]);
                }
                Ok(operand_type)
            }
        }
    }

    /// Infer the result type of a `match` expression from its arms.
    ///
    /// Returns the type of the first arm, and emits errors for any subsequent
    /// arms whose type does not unify with it. Empty match expressions return
    /// `Inferred` as a placeholder.
    fn infer_match(&mut self, arms: &[axle_ast::MatchArm]) -> SemanticResult<AxleType> {
        if arms.is_empty() {
            return Ok(AxleType::Inferred);
        }
        let first_arm_type = self.infer_expr_type(&arms[0].body)?;
        for arm in arms.iter().skip(1) {
            let arm_type = self.infer_expr_type(&arm.body)?;
            if !TypeChecker::is_assignable(&first_arm_type, &arm_type) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Match arm type mismatch: expected {}, found {}",
                        TypeChecker::type_display(&first_arm_type),
                        TypeChecker::type_display(&arm_type)
                    ),
                    arm.span,
                ));
            }
        }
        Ok(first_arm_type)
    }

    /// Infer the type of an array literal from its elements.
    fn infer_array_init(
        &mut self,
        elements: &[Expression],
        array_span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if elements.is_empty() {
            return Ok(AxleType::Array {
                element_type: Box::new(AxleType::Inferred),
                size: None,
            });
        }

        let elem_type = self.infer_expr_type(&elements[0])?;
        for elem in elements.iter().skip(1) {
            let ty = self.infer_expr_type(elem)?;
            if !TypeChecker::is_assignable(&elem_type, &ty) {
                self.errors.push(SemanticError::type_mismatch(
                    format!(
                        "Array element type mismatch: expected {}, found {}",
                        TypeChecker::type_display(&elem_type),
                        TypeChecker::type_display(&ty)
                    ),
                    elem.span,
                ));
            }
        }

        // `usize` can exceed `u64` only on hypothetical >64-bit targets.
        // `try_from` makes this explicit and avoids a truncating `as` cast.
        let size_u64 = u64::try_from(elements.len()).map_err(|_| {
            vec![SemanticError::type_mismatch(
                "Array size exceeds u64 range",
                array_span,
            )]
        })?;

        Ok(AxleType::Array {
            element_type: Box::new(elem_type),
            size: Some(size_u64),
        })
    }

    /// Infer the result type of a `malloc` expression.
    fn infer_malloc(
        &mut self,
        target_type: &AxleType,
        count: &Expression,
    ) -> SemanticResult<AxleType> {
        let count_type = self.infer_expr_type(count)?;
        if !TypeChecker::is_numeric(&count_type) {
            return Err(vec![SemanticError::type_mismatch(
                "Malloc count must be numeric",
                count.span,
            )]);
        }
        Ok(AxleType::Pointer(Box::new(target_type.clone())))
    }

    /// Check binary operator compatibility and return result type
    fn check_binary_op(
        &mut self,
        left: &AxleType,
        op: &BinaryOp,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        match op {
            BinaryOp::Add => self.check_arithmetic_op(left, right, span),
            BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                self.check_other_arithmetic_op(left, right, span)
            }
            BinaryOp::Eq | BinaryOp::NotEq => self.check_equality_op(left, right, span),
            BinaryOp::Less | BinaryOp::LessEq | BinaryOp::Greater | BinaryOp::GreaterEq => {
                self.check_comparison_op(left, right, span)
            }
            BinaryOp::And | BinaryOp::Or => self.check_logical_op(left, right, span),
            _ => Ok(AxleType::Inferred),
        }
    }

    fn check_arithmetic_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        let left_norm = TypeChecker::normalize(left);
        let right_norm = TypeChecker::normalize(right);

        // String + String = concatenation
        if left_norm == AxleType::String && right_norm == AxleType::String {
            return Ok(AxleType::String);
        }
        // Numeric addition (allow Inferred since it can be any type)
        let left_is_numeric =
            TypeChecker::is_numeric(&left_norm) || matches!(left_norm, AxleType::Inferred);
        let right_is_numeric =
            TypeChecker::is_numeric(&right_norm) || matches!(right_norm, AxleType::Inferred);
        if left_is_numeric && right_is_numeric {
            // Prefer the non-inferred type
            if matches!(left_norm, AxleType::Inferred) {
                return Ok(right_norm);
            }
            if matches!(right_norm, AxleType::Inferred) {
                return Ok(left_norm);
            }
            return Ok(TypeChecker::promote_numeric(&left_norm, &right_norm));
        }
        Err(vec![SemanticError::type_mismatch(
            "Arithmetic operator requires numeric or string types",
            span,
        )])
    }

    fn check_other_arithmetic_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        let left_is_numeric = TypeChecker::is_numeric(left) || matches!(left, AxleType::Inferred);
        let right_is_numeric =
            TypeChecker::is_numeric(right) || matches!(right, AxleType::Inferred);
        if !left_is_numeric || !right_is_numeric {
            return Err(vec![SemanticError::type_mismatch(
                "Arithmetic operator requires numeric types",
                span,
            )]);
        }
        // Prefer the non-inferred type
        if matches!(left, AxleType::Inferred) {
            return Ok(right.clone());
        }
        if matches!(right, AxleType::Inferred) {
            return Ok(left.clone());
        }
        Ok(TypeChecker::promote_numeric(left, right))
    }

    fn check_equality_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if !TypeChecker::are_comparable(left, right) {
            return Err(vec![SemanticError::type_mismatch(
                "Cannot compare incompatible types",
                span,
            )]);
        }
        Ok(AxleType::Boolean)
    }

    fn check_comparison_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        if !TypeChecker::is_ordered(left) || !TypeChecker::is_ordered(right) {
            return Err(vec![SemanticError::type_mismatch(
                "Comparison requires ordered types",
                span,
            )]);
        }
        Ok(AxleType::Boolean)
    }

    fn check_logical_op(
        &self,
        left: &AxleType,
        right: &AxleType,
        span: axle_ast::Span,
    ) -> SemanticResult<AxleType> {
        let left_norm = TypeChecker::normalize(left);
        let right_norm = TypeChecker::normalize(right);

        if left_norm != AxleType::Boolean || right_norm != AxleType::Boolean {
            return Err(vec![SemanticError::type_mismatch(
                "Logical operator requires bool types",
                span,
            )]);
        }
        Ok(AxleType::Boolean)
    }

    /// Pass 3 — Type inference for expressions without explicit type annotations.
    ///
    /// Walks the entire AST to infer and record types for expressions, especially
    /// variable initializers that lack explicit type annotations. Fills the `type_map`
    /// with inferred expression types so codegen can resolve types without errors.
    ///
    /// For MVP, infers types from initializers using the existing `infer_expr_type()` method.
    /// Flow-sensitive narrowing is not yet implemented (scheduled for phase 05).
    fn infer_types(&mut self, program: &Program) -> SemanticResult<()> {
        for decl in &program.declarations {
            if let DeclarationKind::Function(func) = &decl.kind {
                self.infer_function_types(func)?;
            }
        }
        Ok(())
    }

    /// Infer types in a function body: walk all statements and infer expression types.
    fn infer_function_types(&mut self, func: &axle_ast::FunctionDecl) -> SemanticResult<()> {
        self.symbol_table.enter_function_scope(func.name.clone());

        // Re-define parameters in function scope (same as check_function_body does)
        for param in &func.params {
            let param_symbol = Symbol {
                name: param.name.clone(),
                kind: SymbolKind::Variable,
                symbol_type: param.param_type.clone(),
                span: param.span,
                mutability: Mutability::Const,
                is_shared: false,
                is_initialized: true,
            };
            let _ = self.symbol_table.define(param_symbol); // Ignore duplicate errors from check_function_body
        }

        self.infer_block_types(&func.body)?;

        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Infer types in all statements within a block.
    fn infer_block_types(&mut self, block: &Block) -> SemanticResult<()> {
        self.symbol_table.enter_scope(ScopeKind::Block);
        for stmt in &block.statements {
            self.infer_statement_types(stmt)?;
        }
        self.symbol_table.exit_scope();
        Ok(())
    }

    /// Dispatch a single statement to its type inference handler.
    fn infer_statement_types(&mut self, stmt: &Statement) -> SemanticResult<()> {
        match &stmt.kind {
            StatementKind::VariableDecl(v) => {
                // If variable has an initializer, infer its type and populate type_map
                if let Some(initializer) = &v.initializer {
                    let _ = self.infer_expr_type(initializer);
                }
                Ok(())
            }
            StatementKind::Block(block) => self.infer_block_types(block),
            StatementKind::Expression(expr) => {
                let _ = self.infer_expr_type(expr);
                Ok(())
            }
            StatementKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    let _ = self.infer_expr_type(expr);
                }
                Ok(())
            }
            StatementKind::Throw(expr) => {
                let _ = self.infer_expr_type(expr);
                Ok(())
            }
            // Nested blocks and loops: recurse into their bodies to infer types within
            StatementKind::While { body, .. } |
            StatementKind::DoWhile { body, .. } => {
                self.infer_block_types(body)
            }
            StatementKind::If { then_block, else_block, .. } => {
                self.infer_block_types(then_block)?;
                if let Some(else_blk) = else_block {
                    self.infer_block_types(else_blk)?;
                }
                Ok(())
            }
            StatementKind::ForLoop { body, .. } |
            StatementKind::ForOf { body, .. } |
            StatementKind::ForIn { body, .. } => {
                self.infer_block_types(body)
            }
            StatementKind::Switch { cases, default, .. } => {
                for case in cases {
                    self.infer_block_types(&case.body)?;
                }
                if let Some(default_block) = default {
                    self.infer_block_types(default_block)?;
                }
                Ok(())
            }
            StatementKind::Match { .. } |
            StatementKind::TryCatch { .. } |
            StatementKind::TryResources { .. } |
            StatementKind::Synchronized { .. } => {
                // Complex structures: recursion into blocks requires better pattern matching
                // For now, these are deferred to phase 05 when full CFG is available
                Ok(())
            }
            // All other statements: no recursion needed
            _ => Ok(()),
        }
    }

    /// Pass 4 — Exception flow checking.
    ///
    /// Validates that every `throw` in a function body is either caught by an
    /// enclosing `try/catch` or declared in the function's `throws` clause.
    /// Not yet implemented; scheduled for phase 05.
    fn check_exceptions(&mut self, _program: &Program) -> SemanticResult<()> {
        Ok(())
    }
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_analyzer_creation() {
        let _analyzer = Analyzer::new();
    }
}
