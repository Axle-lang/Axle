//! Abstract Syntax Tree definitions for Axle language.
//!
//! This crate defines all AST node types and fundamental types used throughout
//! the compiler pipeline.

/// Represents the root of a parsed program.
#[derive(Debug, Clone)]
pub struct Program {
    pub declarations: Vec<Declaration>,
}

/// Top-level declarations in a program.
#[derive(Debug, Clone)]
pub enum Declaration {
    Function(FunctionDecl),
    Struct(StructDecl),
}

/// Function declaration.
#[derive(Debug, Clone)]
pub struct FunctionDecl {
    pub name: String,
    pub return_type: Type,
}

/// Structure declaration.
#[derive(Debug, Clone)]
pub struct StructDecl {
    pub name: String,
}

/// Type representations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    I32,
    I64,
    F32,
    F64,
    Boolean,
    String,
    Void,
    Custom(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_program_creation() {
        let program = Program {
            declarations: vec![],
        };
        assert!(program.declarations.is_empty());
    }

    #[test]
    fn test_type_equality() {
        assert_eq!(Type::I32, Type::I32);
        assert_ne!(Type::I32, Type::I64);
    }
}
