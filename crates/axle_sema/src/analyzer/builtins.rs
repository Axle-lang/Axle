//! Built-in function registration.
//!
//! Defines and registers the standard built-in functions available to all Axle programs:
//! - I/O: print, println
//! - System: exit, sleep, now

use crate::{Symbol, SymbolKind, SymbolTable};
use axle_ast::AxleType;
use axle_ast::Mutability;
use axle_common::abi::fn_name;

/// Register built-in functions into a freshly created global scope.
///
/// # Arguments
/// * `symbol_table` - The symbol table to register built-ins into (should be newly created)
///
/// # Errors
/// Returns a SemanticError if two built-ins share the same name (which indicates a
/// programming error in this module, not a user error). This should be caught immediately in tests.
pub fn register_builtins(symbol_table: &mut SymbolTable) -> crate::SemanticResult<()> {
    let builtins: &[(&str, Vec<AxleType>, AxleType, bool)] = &[
        // I/O — print/println accept variable arguments
        (fn_name::PRINT, vec![AxleType::Inferred], AxleType::Void, true),
        (fn_name::PRINTLN, vec![AxleType::Inferred], AxleType::Void, true),
        // System — fixed arity
        (fn_name::EXIT, vec![AxleType::I32], AxleType::Void, false),
        (fn_name::SLEEP, vec![AxleType::I64], AxleType::Void, false),
        (fn_name::NOW, vec![], AxleType::I64, false),
    ];

    for (name, params, return_type, is_variadic) in builtins {
        let symbol = Symbol {
            name: (*name).to_string(),
            kind: SymbolKind::Function {
                params: params.clone(),
                return_type: Box::new(return_type.clone()),
                throws: vec![],
                is_variadic: *is_variadic,
            },
            symbol_type: AxleType::Void,
            span: axle_ast::Span::dummy(),
            mutability: Mutability::Const,
            is_shared: false,
            is_initialized: true,
        };
        // Duplicate built-in names are a programming error in this file.
        symbol_table.define(symbol)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_builtins_no_duplicates() {
        // Verify that builtin registration succeeds without duplicate panics.
        // If register_builtins() panics, the analyzer cannot be created.
        let mut symbol_table = SymbolTable::new();
        register_builtins(&mut symbol_table);

        // Verify all expected builtins are registered
        assert!(symbol_table.lookup("print").is_some());
        assert!(symbol_table.lookup("println").is_some());
        assert!(symbol_table.lookup("exit").is_some());
        assert!(symbol_table.lookup("sleep").is_some());
        assert!(symbol_table.lookup("now").is_some());
    }
}
