/// Symbolic Intermediate Representation (IR)
///
/// Output of semantic analysis, input to code generation.

use axle_ast::Program;
use axle_common::NodeKey;
use axle_ast::AxleType;
use std::collections::HashMap;

/// A type-annotated program after semantic analysis.
///
/// This is the output of a successful semantic analysis pass. It contains:
/// - The original AST (unchanged from parser output)
/// - A type map keyed by span start offset, mapping expressions to their inferred types
///
/// **Validity by Construction**: A `TypedProgram` is guaranteed to be semantically valid
/// by its type alone. If `analyze()` returns `Ok(TypedProgram)`, all semantic checks have
/// passed. There is no need for an `is_valid()` method—the `Result` type itself is the
/// contract.
#[derive(Debug, Clone)]
pub struct TypedProgram {
    /// Original AST with all declarations intact
    pub program: Program,

    /// Type information keyed by span start offset (primary source of truth for codegen)
    pub type_map: HashMap<NodeKey, AxleType>,
}

impl TypedProgram {
    /// Create a new TypedProgram with the given program and type map.
    pub fn new(program: Program, type_map: HashMap<NodeKey, AxleType>) -> Self {
        Self { program, type_map }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_typed_program_creation() {
        let program = Program {
            declarations: vec![],
            span: axle_ast::Span::dummy(),
        };
        let typed = TypedProgram::new(program, HashMap::new());
        assert!(typed.type_map.is_empty());
    }

    #[test]
    fn test_typed_program_with_type_map() {
        let program = Program {
            declarations: vec![],
            span: axle_ast::Span::dummy(),
        };
        let mut type_map = HashMap::new();
        type_map.insert(NodeKey::new(0), AxleType::I32);
        let typed = TypedProgram::new(program, type_map);
        assert_eq!(typed.type_map.len(), 1);
    }
}
