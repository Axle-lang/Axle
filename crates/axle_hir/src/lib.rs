//! High-level IR — the typed contract between `axle_sema` (producer)
//! and `axle_codegen` / `axle_memory` (consumers).
//!
//! # Architecture
//!
//! The HIR is a fully-resolved typed representation of an Axle
//! program. Unlike the AST, every expression carries a concrete
//! type (no `Inferred` / `Error`), every call's target is resolved
//! (function, method, builtin, …), and every allocation's storage is
//! chosen (stack, arena, heap).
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
// === HIR modules ===
pub mod analysis;
pub mod array_fill;
pub mod builtins;
pub mod expr;
pub mod ids;
pub mod indices;
pub mod naming;
pub mod ops;
pub mod program;
pub mod span_index;
pub mod stdlib_metadata;
pub mod stmt;
pub mod ty;
pub mod visitor;

// === Re-exports: new HIR ===
pub use expr::{
    CompoundOp, HirAllocation, HirArenaAllocation, HirArithBinary, HirAssignExpr, HirAwait,
    HirBitBinary, HirCallExpr, HirCallTarget, HirCastExpr, HirCmpBinary, HirCompoundExpr,
    HirConditional, HirExpr, HirExprKind, HirFieldExpr, HirFieldInit, HirIncDecExpr, HirIndexExpr,
    HirLValue, HirLogicBinary, HirMallocArray, HirMatch, HirMatchArm, HirNullCoalesce,
    HirRangeBinary, HirStructInit, HirTypeCheck, HirUnaryExpr, IncDecOp, LoadAbiAttrs, VectorElem,
    VectorOp, VectorShape,
};
pub use ids::{
    ArenaId, BuiltinId, FunctionId, GlobalId, HirNodeId, ImportId, LambdaId, LocalId, MethodId,
    ParamId, StringId, TypeId,
};
pub use indices::TypeIndices;
pub mod pattern;
pub use expr::{BoundsCheckPolicy, IndexSignedness, RangeSignedness};
pub use ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
pub use pattern::HirPattern;
pub use program::{
    FpMode, HirAllocStrategy, HirEnumVariant, HirField, HirFunction, HirFunctionKind, HirGlobal,
    HirInterfaceMethod, HirLambda, HirLocal, HirParameter, HirProgram, HirTypeDef, InlineHint,
    MallocRuntimeCheck, NodeIdAllocator, ParamAbiAttrs, SlotClass,
};
pub use stmt::{
    ArrayBulkMode, ArrayElementCleanup, HirArrayCopyStmt, HirArrayFillStmt, HirBlock,
    HirCatchClause, HirDoWhileStmt, HirForInStmt, HirForLoopStmt, HirForOfStmt, HirForPattern,
    HirIfStmt, HirResourceDecl, HirStmt, HirStmtKind, HirSuperCall, HirSwitchCase, HirSwitchStmt,
    HirSynchronizedStmt, HirThrowStmt, HirTryCatchStmt, HirTryResourcesStmt, HirVariableDecl,
    HirWhileStmt, LoopUnrollDirective, NestedItemRef,
};
pub use ty::{ArraySize, FunctionSig, HirType};

pub use axle_common::VectorizeHint;
pub use visitor::{
    walk_block_rewrite, walk_hir_block, walk_hir_block_mut, walk_hir_catch_clause,
    walk_hir_catch_clause_mut, walk_hir_expr, walk_hir_expr_mut, walk_hir_field_init,
    walk_hir_field_init_mut, walk_hir_function, walk_hir_function_mut, walk_hir_lambda,
    walk_hir_lambda_mut, walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_match_arm,
    walk_hir_match_arm_mut, walk_hir_program, walk_hir_program_mut, walk_hir_resource_decl,
    walk_hir_resource_decl_mut, walk_hir_stmt, walk_hir_stmt_mut, walk_hir_switch_case,
    walk_hir_switch_case_mut, walk_stmt_rewrite, HirStmtRewrite, HirVisit, HirVisitMut,
};

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;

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
            kind: crate::HirFunctionKind::Free,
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
            fp_mode: crate::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: InlineHint::None,
            link_name: None,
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
            kind: HirFunctionKind::Free,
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
            fp_mode: crate::FpMode::default(),
            may_throw: false,
            uses_arena: false,
            ctor_inits_all: false,
            effective_return_type: HirType::Unit,
            inline_hint: InlineHint::None,
            link_name: None,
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
