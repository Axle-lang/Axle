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
//!   `HirCatchClause` / `HirResourceDecl` /
//!   `HirForPattern` / `NestedItemRef`.
//! - [`pattern`] — `HirPattern`, the match-arm pattern model.
//! - [`program`] — `HirProgram` top-level container plus
//!   `HirFunction`, `HirParameter`, `HirLocal`, `HirLambda`,
//!   `HirField`, `HirTypeDef`, `HirTraitMethod`,
//!   `HirEnumVariant`.
//! - [`analysis`] — result shapes for the sema analyses
//!   (`PurityInfo`, `TerminationInfo`, `LoopShapeInfo`, `MemoryEffect`)
//!   that `HirProgram` carries on typed fields.
//! - [`naming`] — HIR-internal name conventions (ctor/dtor keys,
//!   async-frame and temp labels) shared across the sema/codegen
//!   boundary.
//! - [`control_flow`] — control-flow predicates over `HirStmt`
//!   (`expr_can_break`, …) consumed by the sema walkers.
//! - [`array_fill`] — the shared memset-shape predicate, the
//!   anti-drift home read by both sema and codegen.
//! - [`builtins`] — the `BuiltinId` → name table for builtin calls.
//! - [`indices`] — `TypeIndices`, read-only derived indices over the
//!   program's types.
//! - [`span_index`] — span-keyed lookup acceleration for the LSP.
//! - [`stdlib_metadata`] — the serialised stdlib-export blob
//!   (`stdlib_meta.bin`) codec and lookup table.
//! - [`visitor`] — `HirVisit` / `HirVisitMut` traits with exhaustive
//!   `walk_hir_*` defaults.
//!
// === HIR modules ===
pub mod analysis;
pub mod array_fill;
pub mod build;
pub mod builtins;
pub mod control_flow;
pub mod expr;
pub mod ids;
pub mod indices;
pub mod naming;
pub mod ops;
pub mod pattern;
pub mod primitive_methods;
pub mod program;
pub mod query;
pub mod span_index;
pub mod stdlib_metadata;
pub mod stmt;
pub mod ty;
pub mod visitor;

// === Re-exports: new HIR ===
pub use build::NodeBuilder;
pub use expr::{
    AwaitRuntime, BoundsCheckPolicy, CallEffect, CompoundOp, ControlFlowRef, ExprFamily,
    HirAllocation, HirArenaAllocation, HirArithBinary, HirAssignExpr, HirAwait, HirAwaitTimeout,
    HirBitBinary, HirCallExpr, HirCallTarget, HirCastExpr, HirCmpBinary, HirCompoundExpr,
    HirConditional, HirCoroCreate, HirExpr, HirExprKind, HirFieldExpr, HirFieldInit, HirIncDecExpr,
    HirIndexExpr, HirLValue, HirLogicBinary, HirMallocArray, HirMatch, HirMatchArm, HirMatchType,
    HirMatchTypeArm, HirMatchTypePattern, HirNullCoalesce, HirRangeBinary, HirStructInit,
    HirTypeCheck, HirUnaryExpr, IncDecOp, IndexSignedness, LiteralRef, LoadAbiAttrs, MutationRef,
    OperatorRef, PlaceRef, RangeSignedness, TailPosition, VectorElem, VectorOp, VectorShape,
};
pub use ids::{
    ArenaId, BuiltinId, CrateId, FunctionId, GlobalId, HirNodeId, ImportId, LambdaId, LocalId,
    MethodId, ParamId, StringId, TypeId,
};
pub use indices::TypeIndices;
pub use ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
pub use pattern::HirPattern;
pub use program::{
    ContainerMove, FpMode, HirAllocStrategy, HirConstValue, HirEnumVariant, HirField, HirFunction,
    HirFunctionKind, HirGlobal, HirLambda, HirLocal, HirParameter, HirProgram, HirTraitMethod,
    HirTypeDef, ImplSelfMethod, InlineHint, IntrinsicLowering, MallocRuntimeCheck, NodeIdAllocator,
    ParamAbiAttrs, SlotClass, TraitBoxRow, TraitDefaultImpl, WhenMethod,
};
pub use query::probes::block_contains_arena_alloc;
pub use query::{collect_local_reads, collect_local_writes};
pub use stmt::{
    ArrayBulkMode, ArrayElementCleanup, HirArrayCopyStmt, HirArrayFillStmt, HirBlock,
    HirCatchClause, HirDoWhileStmt, HirElse, HirElseRef, HirForLoopStmt, HirForOfStmt,
    HirForPattern, HirIfStmt, HirResourceDecl, HirStmt, HirStmtKind, HirSuperCall,
    HirSynchronizedStmt, HirThrowStmt, HirTryCatchStmt, HirTryResourcesStmt, HirVariableDecl,
    HirWhileStmt, LoopUnrollDirective, NestedItemRef, StringElemOwnership,
};
pub use ty::{ArraySize, FunctionSig, HirType};

pub use axle_common::VectorizeHint;
pub use visitor::{
    walk_block_rewrite, walk_hir_block, walk_hir_block_mut, walk_hir_catch_clause,
    walk_hir_catch_clause_mut, walk_hir_expr, walk_hir_expr_mut, walk_hir_field_init,
    walk_hir_field_init_mut, walk_hir_function, walk_hir_function_mut, walk_hir_lambda,
    walk_hir_lambda_mut, walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_match_arm,
    walk_hir_match_arm_mut, walk_hir_program, walk_hir_program_mut, walk_hir_resource_decl,
    walk_hir_resource_decl_mut, walk_hir_stmt, walk_hir_stmt_mut, walk_stmt_rewrite,
    HirStmtRewrite, HirVisit, HirVisitMut,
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
            name: "main".into(),
            return_type: HirType::I32,
            body,
            ..Default::default()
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
            name: "main".into(),
            body,
            ..Default::default()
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

    /// The HIR node tree is serialisable end to end — the foundation for
    /// carrying a generic stdlib template's method bodies in the metadata
    /// so a user compilation can monomorphise them locally. Round-trips a
    /// `HirFunction` (signature + body) through bincode and checks the
    /// shape survives.
    #[test]
    fn hir_function_serde_round_trips_through_bincode() {
        let body_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(7),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Return(Some(body_expr)),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let f = HirFunction {
            name: "seven".into(),
            return_type: HirType::I32,
            body,
            ..Default::default()
        };

        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&f, cfg).expect("encode");
        let (back, _): (HirFunction, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");

        assert_eq!(back.name, "seven");
        assert_eq!(back.return_type, HirType::I32);
        assert_eq!(back.body.stmts.len(), 1);
        let HirStmtKind::Return(Some(e)) = &back.body.stmts[0].kind else {
            panic!("expected a return of an expression");
        };
        assert!(matches!(e.kind, HirExprKind::IntLiteral(7)));
    }
}
