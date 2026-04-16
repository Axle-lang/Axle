//! Symbolic Intermediate Representation (IR)
//!
//! Output of semantic analysis, input to code generation.

pub mod call_graph;
pub mod field_resolution;
pub mod ownership_map;

pub use call_graph::{CallGraph, ResolvedCallTarget};
pub use field_resolution::{FieldResolution, ResolvedField};
pub use ownership_map::{OwnershipMap, Storage};

use axle_ast::Program;

/// A type-annotated program after semantic analysis.
///
/// This is the output of a successful semantic analysis pass. It contains:
/// - The original AST with each `Expression.resolved_type` populated
/// - A [`CallGraph`] mapping each call expression's `NodeId` to the callable
///   it resolved to
/// - A [`FieldResolution`] mapping each FieldAccess `NodeId` to the owning
///   struct/class, field index, type, and inheritance origin
///
/// **Validity by Construction**: A `TypedProgram` is guaranteed to be
/// semantically valid by its type alone. If `analyze()` returns
/// `Ok(TypedProgram)`, all semantic checks have passed.
#[derive(Debug, Clone)]
pub struct TypedProgram {
    /// Original AST with `resolved_type` annotated on every expression.
    pub program: Program,
    /// Per-call resolution keyed by NodeId.
    pub call_graph: CallGraph,
    /// Per-FieldAccess resolution keyed by NodeId.
    pub field_resolution: FieldResolution,
    /// Pass 5 ownership decisions keyed by NodeId.
    pub ownership_map: OwnershipMap,
}

impl TypedProgram {
    /// Construct a TypedProgram from sema outputs.
    pub fn new(
        program: Program,
        call_graph: CallGraph,
        field_resolution: FieldResolution,
        ownership_map: OwnershipMap,
    ) -> Self {
        Self {
            program,
            call_graph,
            field_resolution,
            ownership_map,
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
        let typed = TypedProgram::new(
            program,
            CallGraph::new(),
            FieldResolution::new(),
            OwnershipMap::new(),
        );
        assert!(typed.call_graph.is_empty());
        assert!(typed.field_resolution.is_empty());
        assert!(typed.ownership_map.is_empty());
    }
}
