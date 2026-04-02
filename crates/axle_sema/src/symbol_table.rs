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
    },
    Struct {
        fields: Vec<(String, AxleType)>,
    },
    Class {
        fields: Vec<(String, AxleType)>,
        methods: Vec<String>,
        base: Option<String>,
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
}

impl Scope {
    pub fn new(kind: ScopeKind, parent: Option<usize>) -> Self {
        Self {
            parent,
            symbols: HashMap::new(),
            kind,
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
    pub fn new() -> Self {
        let scopes = vec![Scope::new(ScopeKind::Global, None)];
        Self {
            scopes,
            current_scope_idx: 0,
        }
    }

    /// Define a symbol in the current scope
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

    /// Enter a new scope
    pub fn enter_scope(&mut self, kind: ScopeKind) {
        let parent = Some(self.current_scope_idx);
        self.scopes.push(Scope::new(kind, parent));
        self.current_scope_idx = self.scopes.len() - 1;
    }

    /// Exit current scope
    pub fn exit_scope(&mut self) {
        if let Some(parent) = self.scopes[self.current_scope_idx].parent {
            self.current_scope_idx = parent;
        }
    }

    /// Check if currently in a loop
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
            if self.scopes[idx].kind == ScopeKind::Function {
                // Try to find a function symbol in parent scopes
                // This is a simplified version; full implementation would track function name
                return None; // TODO: Track function names properly
            }
            scope_idx = self.scopes[idx].parent;
        }

        None
    }

    /// Mark a symbol as initialized
    pub fn mark_initialized(&mut self, name: &str) -> crate::SemanticResult<()> {
        if let Some(symbol) = self.scopes[self.current_scope_idx].symbols.get_mut(name) {
            symbol.is_initialized = true;
            Ok(())
        } else {
            Err(vec![SemanticError::new(
                ErrorCode::E0002,
                format!("Symbol not found: {}", name),
                Span::dummy(),
            )])
        }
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
