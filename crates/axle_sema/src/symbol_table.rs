use crate::{error::ErrorCode, SemanticError};
use axle_ast::{AxleType, Mutability, Span};
use std::collections::HashMap;

/// Kind of symbol in the symbol table
#[derive(Debug, Clone)]
pub enum SymbolKind {
    Variable,
    Parameter,
    Function {
        params: Vec<AxleType>,
        return_type: Box<AxleType>,
        throws: Vec<String>,
        is_variadic: bool,  // true if accepts variable arguments (print, println)
    },
    Struct {
        fields: Vec<(String, AxleType)>,
        implements: Vec<String>,
    },
    Class {
        fields: Vec<(String, AxleType)>,
        methods: Vec<String>,
        base: Option<String>,
        interfaces: Vec<String>,
    },
    Interface {
        methods: Vec<(String, Vec<AxleType>, AxleType)>,
    },
    Enum {
        variants: Vec<String>,
    },
    TypeAlias {
        target: Box<AxleType>,
    },
    Import {
        source: String,
    },
}

/// A symbol in the symbol table
#[derive(Debug, Clone)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub symbol_type: AxleType,
    pub span: Span,
    pub mutability: Mutability,
    pub is_shared: bool,
    pub is_initialized: bool,
}

impl Symbol {
    /// Create a new declaration symbol with standard defaults.
    ///
    /// Declaration symbols (functions, structs, types, imports) are immutable,
    /// non-shared, and assumed initialized at declaration.
    pub fn new_declaration(
        name: String,
        kind: SymbolKind,
        symbol_type: AxleType,
        span: Span,
    ) -> Self {
        Self {
            name,
            kind,
            symbol_type,
            span,
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        }
    }
}

/// Kind of scope
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    Global,
    Function,
    Block,
    Class,
    Loop,
}

/// A scope (local namespace)
#[derive(Debug, Clone)]
pub struct Scope {
    pub parent: Option<usize>,
    pub symbols: HashMap<String, Symbol>,
    pub kind: ScopeKind,
    pub function_name: Option<String>,
}

impl Scope {
    /// Create a new scope with given kind and parent
    pub fn new(kind: ScopeKind, parent: Option<usize>) -> Self {
        Self {
            parent,
            symbols: HashMap::new(),
            kind,
            function_name: None,
        }
    }

    /// Create a function scope with a name
    pub fn function_scope(name: String, parent: Option<usize>) -> Self {
        Self {
            parent,
            symbols: HashMap::new(),
            kind: ScopeKind::Function,
            function_name: Some(name),
        }
    }
}

/// Symbol table managing nested scopes
#[derive(Debug)]
pub struct SymbolTable {
    scopes: Vec<Scope>,
    current_scope_idx: usize,
}

impl SymbolTable {
    /// Create a new symbol table with global scope
    pub fn new() -> Self {
        let scopes = vec![Scope::new(ScopeKind::Global, None)];
        Self {
            scopes,
            current_scope_idx: 0,
        }
    }

    /// Define a symbol in the current scope, returning error if duplicate
    pub fn define(&mut self, symbol: Symbol) -> crate::SemanticResult<()> {
        let scope = &mut self.scopes[self.current_scope_idx];

        // Check for duplicate in current scope only
        if scope.symbols.contains_key(&symbol.name) {
            return Err(vec![SemanticError::duplicate_declaration(
                &symbol.name,
                symbol.span,
            )]);
        }

        scope.symbols.insert(symbol.name.clone(), symbol);
        Ok(())
    }

    /// Define a symbol if it doesn't already exist, silently ignoring if present.
    /// Used during Pass 3 when parameters are re-registered (already exists from Pass 2).
    pub fn define_if_absent(&mut self, symbol: Symbol) {
        let scope = &mut self.scopes[self.current_scope_idx];
        if !scope.symbols.contains_key(&symbol.name) {
            scope.symbols.insert(symbol.name.clone(), symbol);
        }
    }

    /// Lookup a symbol in current scope and parent scopes
    pub fn lookup(&self, name: &str) -> Option<Symbol> {
        let mut scope_idx = Some(self.current_scope_idx);

        while let Some(idx) = scope_idx {
            if let Some(symbol) = self.scopes[idx].symbols.get(name) {
                return Some(symbol.clone());
            }
            scope_idx = self.scopes[idx].parent;
        }

        None
    }

    /// Lookup in current scope only
    pub fn lookup_in_current_scope(&self, name: &str) -> Option<Symbol> {
        self.scopes[self.current_scope_idx]
            .symbols
            .get(name)
            .cloned()
    }

    /// Enter a new scope with the given kind
    pub fn enter_scope(&mut self, kind: ScopeKind) {
        let parent = Some(self.current_scope_idx);
        self.scopes.push(Scope::new(kind, parent));
        self.current_scope_idx = self.scopes.len() - 1;
    }

    /// Enter a function scope with a specific name
    pub fn enter_function_scope(&mut self, name: String) {
        let parent = Some(self.current_scope_idx);
        self.scopes.push(Scope::function_scope(name, parent));
        self.current_scope_idx = self.scopes.len() - 1;
    }

    /// Exit the current scope and return to parent
    pub fn exit_scope(&mut self) {
        if let Some(parent) = self.scopes[self.current_scope_idx].parent {
            self.current_scope_idx = parent;
        }
    }

    /// Check if currently in a loop scope (at any nesting level)
    pub fn is_in_loop(&self) -> bool {
        let mut scope_idx = Some(self.current_scope_idx);

        while let Some(idx) = scope_idx {
            if self.scopes[idx].kind == ScopeKind::Loop {
                return true;
            }
            scope_idx = self.scopes[idx].parent;
        }

        false
    }

    /// Get current function name if in a function scope
    pub fn current_function(&self) -> Option<String> {
        let mut scope_idx = Some(self.current_scope_idx);

        while let Some(idx) = scope_idx {
            if let Some(func_name) = &self.scopes[idx].function_name {
                return Some(func_name.clone());
            }
            scope_idx = self.scopes[idx].parent;
        }

        None
    }

    /// Mark a symbol as initialized, with proper error location information.
    ///
    /// TODO(phase-05): Called by safety pass when memory safety checks are implemented.
    #[allow(dead_code)]
    pub fn mark_initialized(&mut self, name: &str, span: Span) -> crate::SemanticResult<()> {
        let mut scope_idx = Some(self.current_scope_idx);

        while let Some(idx) = scope_idx {
            if let Some(symbol) = self.scopes[idx].symbols.get_mut(name) {
                symbol.is_initialized = true;
                return Ok(());
            }
            scope_idx = self.scopes[idx].parent;
        }

        Err(vec![SemanticError::new(
            ErrorCode::E0002,
            format!("Symbol not found: {}", name),
            span,
        )])
    }
}

impl Default for SymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_symbol_table_creation() {
        let st = SymbolTable::new();
        assert_eq!(st.scopes.len(), 1);
        assert_eq!(st.current_scope_idx, 0);
    }

    #[test]
    fn test_define_and_lookup() {
        let mut st = SymbolTable::new();
        let symbol = Symbol {
            name: "x".to_string(),
            kind: SymbolKind::Variable,
            symbol_type: AxleType::I32,
            span: Span::dummy(),
            mutability: Mutability::Mutable,
            is_shared: false,
            is_initialized: false,
        };

        st.define(symbol).unwrap();
        let found = st.lookup("x");
        assert!(found.is_some());
        assert_eq!(found.unwrap().name, "x");
    }

    #[test]
    fn test_duplicate_declaration() {
        let mut st = SymbolTable::new();
        let symbol = Symbol {
            name: "x".to_string(),
            kind: SymbolKind::Variable,
            symbol_type: AxleType::I32,
            span: Span::dummy(),
            mutability: Mutability::Mutable,
            is_shared: false,
            is_initialized: false,
        };

        st.define(symbol.clone()).unwrap();
        let result = st.define(symbol);
        assert!(result.is_err());
    }

    #[test]
    fn test_nested_scopes() {
        let mut st = SymbolTable::new();
        let symbol1 = Symbol {
            name: "x".to_string(),
            kind: SymbolKind::Variable,
            symbol_type: AxleType::I32,
            span: Span::dummy(),
            mutability: Mutability::Mutable,
            is_shared: false,
            is_initialized: false,
        };

        st.define(symbol1).unwrap();
        st.enter_scope(ScopeKind::Block);

        let found = st.lookup("x");
        assert!(found.is_some());
    }

    #[test]
    fn test_is_in_loop() {
        let mut st = SymbolTable::new();
        assert!(!st.is_in_loop());

        st.enter_scope(ScopeKind::Loop);
        assert!(st.is_in_loop());

        st.exit_scope();
        assert!(!st.is_in_loop());
    }
}
