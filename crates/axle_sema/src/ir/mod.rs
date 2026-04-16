//! Symbolic Intermediate Representation (IR)
//!
//! Output of semantic analysis, input to code generation.

pub mod call_graph;
pub mod field_resolution;

pub use call_graph::{CallGraph, ResolvedCallTarget};
pub use field_resolution::{FieldResolution, ResolvedField};

use axle_ast::Program;
use axle_common::NodeKey;
use axle_ast::AxleType;
use std::collections::HashMap;

/// A type-annotated program after semantic analysis.
///
/// This is the output of a successful semantic analysis pass. It contains:
/// - The original AST with each `Expression.resolved_type` populated
/// - A type map keyed by span start offset (legacy, to be removed in Phase F)
/// - A [`CallGraph`] mapping each call expression's `NodeId` to the callable
///   it resolved to
///
/// **Validity by Construction**: A `TypedProgram` is guaranteed to be
/// semantically valid by its type alone. If `analyze()` returns
/// `Ok(TypedProgram)`, all semantic checks have passed.
#[derive(Debug, Clone)]
pub struct TypedProgram {
    /// Original AST with `resolved_type` annotated on every expression.
    pub program: Program,

    /// Legacy span-keyed type map (BUG-S1 workaround, removed in Phase F).
    pub type_map: HashMap<NodeKey, AxleType>,

    /// Per-call resolution keyed by NodeId.
    pub call_graph: CallGraph,

    /// Per-FieldAccess resolution keyed by NodeId.
    pub field_resolution: FieldResolution,
}

impl TypedProgram {
    /// Create a new TypedProgram with empty auxiliary maps.
    pub fn new(program: Program, type_map: HashMap<NodeKey, AxleType>) -> Self {
        Self {
            program,
            type_map,
            call_graph: CallGraph::new(),
            field_resolution: FieldResolution::new(),
        }
    }

    /// Create a TypedProgram with explicit auxiliary maps.
    pub fn with_aux(
        program: Program,
        type_map: HashMap<NodeKey, AxleType>,
        call_graph: CallGraph,
        field_resolution: FieldResolution,
    ) -> Self {
        Self {
            program,
            type_map,
            call_graph,
            field_resolution,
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
        let typed = TypedProgram::new(program, HashMap::new());
        assert!(typed.type_map.is_empty());
        assert!(typed.call_graph.is_empty());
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
