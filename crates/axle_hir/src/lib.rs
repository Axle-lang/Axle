//! High-level IR — the typed contract between `axle_sema` (producer)
//! and `axle_codegen` / `axle_memory` (consumers).
//!
//! Today, the HIR is a thin bundle: the annotated AST plus three
//! NodeId-keyed maps produced by Pass 2 / Pass 5. A future phase will
//! grow this into a fully typed IR, removing the AST-mutation pattern
//! currently in sema (see audit §S1.3–S1.5).
//!
//! Extracted from `axle_sema::ir` so both producer and consumer
//! crates can depend on HIR types without codegen needing to depend
//! on sema (audit §S1.8).

pub mod call_graph;
pub mod expr;
pub mod field_resolution;
pub mod ids;
pub mod ops;
pub mod ownership_map;
pub mod program;
pub mod stmt;
pub mod ty;
pub mod visitor;

pub use call_graph::{CallGraph, ResolvedCallTarget};
pub use expr::{
    HirCallTarget, HirExpr, HirExprKind, HirFieldInit, HirLValue, HirMatchArm, IncDecOp,
};
pub use field_resolution::{FieldResolution, ResolvedField};
pub use ids::{
    ArenaId, BuiltinId, FunctionId, HirNodeId, ImportId, LambdaId, LocalId, MethodId, ParamId,
    StringId, TypeId,
};
pub use ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
pub use ownership_map::{OwnershipMap, Storage};
pub use program::{
    HirEnumVariant, HirField, HirFunction, HirInterfaceMethod, HirLambda, HirLocal, HirParameter,
    HirProgram, HirTypeDef,
};
pub use stmt::{
    HirBlock, HirCatchClause, HirForPattern, HirResourceDecl, HirStmt, HirStmtKind, HirSwitchCase,
    NestedItemRef,
};
pub use ty::{ArraySize, FunctionSig, HirType};
pub use visitor::{
    walk_hir_block, walk_hir_block_mut, walk_hir_catch_clause, walk_hir_catch_clause_mut,
    walk_hir_expr, walk_hir_expr_mut, walk_hir_field_init, walk_hir_field_init_mut,
    walk_hir_function, walk_hir_function_mut, walk_hir_lambda, walk_hir_lambda_mut,
    walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_match_arm, walk_hir_match_arm_mut,
    walk_hir_program, walk_hir_program_mut, walk_hir_resource_decl, walk_hir_resource_decl_mut,
    walk_hir_stmt, walk_hir_stmt_mut, walk_hir_switch_case, walk_hir_switch_case_mut, HirVisit,
    HirVisitMut,
};

use axle_ast::Program;

/// A type-annotated program after semantic analysis.
///
/// This is the output of a successful semantic analysis pass. It contains:
/// - The original AST with each `Expression.resolved_type` populated.
/// - A [`CallGraph`] mapping each call expression's `NodeId` to the
///   callable it resolved to.
/// - A [`FieldResolution`] mapping each FieldAccess `NodeId` to the
///   owning struct/class, field index, type, and inheritance origin.
/// - An [`OwnershipMap`] carrying Pass 5 allocation decisions.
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
    use axle_common::Span;

    #[test]
    fn typed_program_construction() {
        let program = Program::empty(Span::dummy());
        let tp = TypedProgram::new(
            program,
            CallGraph::new(),
            FieldResolution::new(),
            OwnershipMap::new(),
        );
        assert!(tp.call_graph.is_empty());
        assert!(tp.field_resolution.is_empty());
        assert!(tp.ownership_map.is_empty());
    }
}
