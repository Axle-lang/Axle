/// Symbolic Intermediate Representation (IR)
///
/// Output of semantic analysis, input to code generation.
/// The new architecture provides a richer type of `TypedProgram` that includes
/// node registry information alongside the traditional type map.

use crate::NodeRegistry;
use axle_ast::Program;
use axle_common::NodeKey;
use axle_ast::AxleType;
use std::collections::HashMap;

/// A type-annotated program after semantic analysis (v2 — enhanced with NodeRegistry).
///
/// This is the output of a successful semantic analysis pass. It contains:
/// - The original AST (unchanged from parser output)
/// - A registry of all expression nodes with their inferred types
/// - (temporarily) The legacy type_map for backward compatibility
///
/// **Validity by Construction**: A `TypedProgram` is guaranteed to be semantically valid
/// by its type alone. If `analyze()` returns `Ok(TypedProgram)`, all semantic checks have
/// passed. There is no need for an `is_valid()` method—the `Result` type itself is the
/// contract.
///
/// The registry is the primary source of truth going forward. The type_map
/// is retained temporarily to support gradual migration to the new architecture.
#[derive(Debug, Clone)]
pub struct TypedProgram {
    /// Original AST with all declarations intact
    pub program: Program,

    /// All expression nodes and their inferred types (primary source of truth)
    pub node_registry: NodeRegistry,

    /// Type information keyed by span start offset
    ///
    /// Retained for compatibility with codegen during the transition to node_registry.
    /// New code should use `node_registry` instead.
    pub type_map: HashMap<NodeKey, AxleType>,
}

impl TypedProgram {
    /// Create a new TypedProgram with the given program and node registry.
    pub fn new(program: Program, node_registry: NodeRegistry) -> Self {
        Self {
            program,
            node_registry,
            type_map: HashMap::new(),
        }
    }

    /// Create a TypedProgram with both registry and legacy type_map (for compat).
    pub fn with_type_map(
        program: Program,
        node_registry: NodeRegistry,
        type_map: HashMap<NodeKey, AxleType>,
    ) -> Self {
        Self {
            program,
            node_registry,
            type_map,
        }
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
        let registry = NodeRegistry::new();
        let typed = TypedProgram::new(program, registry);

        assert_eq!(typed.node_registry.len(), 0);
        assert!(typed.type_map.is_empty());
    }

    #[test]
    fn test_typed_program_with_type_map() {
        let program = Program {
            declarations: vec![],
            span: axle_ast::Span::dummy(),
        };
        let registry = NodeRegistry::new();
        let mut type_map = HashMap::new();
        type_map.insert(NodeKey::new(0), AxleType::I32);

        let typed = TypedProgram::with_type_map(program, registry, type_map);
        assert_eq!(typed.type_map.len(), 1);
    }
}
