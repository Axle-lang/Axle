//! High-level IR — the typed contract between `axle_sema` (producer)
//! and `axle_codegen` / `axle_memory` (consumers).
//!
//! # Architecture
//!
//! The HIR is a fully-resolved typed representation of an Axle
//! program. Unlike the AST, every expression carries a concrete
//! type (no `Inferred` / `Error`), every call's target is resolved
//! (function, method, builtin, …), and every allocation's storage is
//! chosen (stack, arena, heap). Audit §3.1–§3.2 specifies the
//! complete shape.
//!
//! # Module layout
//!
//! - [`ids`] — typed newtypes for every domain
//!   (`TypeId`, `FunctionId`, `LocalId`, `ParamId`, `HirNodeId`,
//!   `ArenaId`, `StringId`, `MethodId`, `BuiltinId`, `ImportId`,
//!   `LambdaId`). `NodeId`/`SourceId` live in `axle_common`.
//! - [`ops`] — operator enums partitioned by family (`ArithOp`,
//!   `CmpOp`, `LogicOp`, `BitOp`, `UnaryOp`, `CastKind`).
//! - [`ty`] — `HirType` and its helpers (`ArraySize`,
//!   `FunctionSig`).
//! - [`expr`] — `HirExpr`, `HirExprKind`, `HirLValue`,
//!   `HirCallTarget`, `HirMatchArm`, `HirFieldInit`, `IncDecOp`.
//! - [`stmt`] — `HirStmt`, `HirStmtKind`, `HirBlock`, plus ancillary
//!   `HirCatchClause` / `HirSwitchCase` / `HirResourceDecl` /
//!   `HirForPattern` / `NestedItemRef`.
//! - [`program`] — `HirProgram` top-level container plus
//!   `HirFunction`, `HirParameter`, `HirLocal`, `HirLambda`,
//!   `HirField`, `HirTypeDef`, `HirInterfaceMethod`,
//!   `HirEnumVariant`.
//! - [`visitor`] — `HirVisit` / `HirVisitMut` traits with exhaustive
//!   `walk_hir_*` defaults.
//!
//! # Transitional: `TypedProgram`
//!
//! The [`TypedProgram`] struct plus its three NodeId-keyed maps
//! ([`CallGraph`], [`FieldResolution`], [`OwnershipMap`]) are the
//! **legacy** bundle that current sema produces and current codegen
//! consumes. They coexist with [`HirProgram`] while the migration
//! is in flight; future phases fold the legacy contract into HIR
//! proper. See audit §S1.3–S1.5 for the rationale and §5 / §7 for
//! the migration plan.

// === New HIR modules ===
pub mod builtins;
pub mod expr;
pub mod ids;
pub mod naming;
pub mod ops;
pub mod program;
pub mod stmt;
pub mod ty;
pub mod visitor;

// === Legacy contract modules (to be absorbed later) ===
pub mod call_graph;
pub mod field_resolution;
pub mod ownership_map;
pub mod stdlib_metadata;

// === Re-exports: new HIR ===
pub use expr::{
    HirCallTarget, HirExpr, HirExprKind, HirFieldInit, HirLValue, HirMatchArm, IncDecOp,
};
pub use ids::{
    ArenaId, BuiltinId, FunctionId, HirNodeId, ImportId, LambdaId, LocalId, MethodId, ParamId,
    StringId, TypeId,
};
pub use ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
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

// === Re-exports: legacy contract ===
pub use call_graph::{CallGraph, ResolvedCallTarget};
pub use field_resolution::{FieldResolution, ResolvedField};
pub use ownership_map::{OwnershipMap, Storage};

use axle_ast::Program;

/// Legacy type-annotated program (pre-HIR).
///
/// Produced by `axle_sema::analyze` today; consumed by
/// `axle_codegen::Compiler` and `axle_memory::SafetyAnalyzer`. Fields:
///
/// - `program` — the AST with `Expression.resolved_type` populated.
/// - `call_graph` — per-call resolution keyed by `NodeId`.
/// - `field_resolution` — per-FieldAccess resolution keyed by `NodeId`.
/// - `ownership_map` — Pass 5 allocation decisions keyed by `NodeId`.
///
/// This bundle will be replaced by [`HirProgram`] once the AST→HIR
/// conversion in sema lands.
#[derive(Debug, Clone)]
pub struct TypedProgram {
    pub program: Program,
    pub call_graph: CallGraph,
    pub field_resolution: FieldResolution,
    pub ownership_map: OwnershipMap,
    /// Newer AST→HIR lowering result, produced alongside the legacy
    /// maps during `axle_sema::analyze`. Optional for now — `None`
    /// means the HIR builder has not been run yet, or aborted with
    /// errors that are reported through the usual
    /// `Vec<SemanticError>` channel. Once every downstream consumer
    /// reads from here, the four legacy fields above will be
    /// retired.
    pub hir: Option<HirProgram>,
}

impl TypedProgram {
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
            hir: None,
        }
    }

    /// Attach a freshly-built `HirProgram` to this `TypedProgram`.
    pub fn with_hir(mut self, hir: HirProgram) -> Self {
        self.hir = Some(hir);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Span;

    #[test]
    fn legacy_typed_program_construction() {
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

    /// End-to-end construction of a minimal `HirProgram`:
    /// `fn main() { 42 }` as pure HIR.
    #[test]
    fn smoke_build_minimal_hir_program() {
        let mut p = HirProgram::new();

        // Body: single expression statement returning 42.
        let body_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(body_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );

        // Placeholder function id; push_function overwrites it.
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            params: Vec::new(),
            return_type: HirType::I32,
            body,
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            locals: Vec::new(),
            span: Span::dummy(),
        };
        let fid = p.push_function(f);
        assert_eq!(fid, FunctionId::new(0));
        assert_eq!(p.function(fid).name, "main");
        assert_eq!(p.functions.len(), 1);
    }

    /// The `HirVisit` trait walks an `HirProgram` end-to-end without
    /// dropping any nodes.
    #[test]
    fn smoke_visit_minimal_hir_program() {
        let mut p = HirProgram::new();
        let e1 = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        );
        let e2 = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(2),
        );
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(e1), Span::dummy()),
                HirStmt::new(HirStmtKind::Expression(e2), Span::dummy()),
            ],
            Span::dummy(),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            params: Vec::new(),
            return_type: HirType::Unit,
            body,
            throws: Vec::new(),
            is_async: false,
            is_native: false,
            locals: Vec::new(),
            span: Span::dummy(),
        });

        #[derive(Default)]
        struct StmtCounter {
            n: usize,
        }
        impl HirVisit for StmtCounter {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                self.n += 1;
                walk_hir_stmt(self, stmt);
            }
        }

        let mut counter = StmtCounter::default();
        counter.visit_program(&p);
        assert_eq!(counter.n, 2);
    }
}
