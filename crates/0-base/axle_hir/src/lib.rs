//! Layer: L1 — Data / core — types and traits, no side effects.
//! Depends on: axle_common (L1), axle_diagnostics (L1), axle_hir_core (L1), axle_interval (L0), axle_sema_kernel (L0).
//!
//! High-level IR — the typed contract between `axle_sema` (producer)
//! and `axle_codegen` (consumer).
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
//! The vocabulary a node is typed by and stamped with (ids, [`HirType`],
//! operators, verdicts, stamps, the decision journal, the builtin tables, the
//! names) is `axle_hir_core`. This crate depends on it and re-exports none of
//! it: a reader names the crate that defines the thing.
//!
//! The tree, read bottom-up:
//!
//! - [`expr`] — [`HirExpr`], [`HirExprKind`], [`HirLValue`],
//!   [`HirCallTarget`], [`HirMatchArm`], [`HirFieldInit`] and the payload of
//!   each variant.
//! - [`stmt`] — [`HirStmt`], [`HirStmtKind`], [`HirBlock`], plus ancillary
//!   [`HirCatchClause`] / [`HirForPattern`] / [`NestedItemRef`].
//! - [`pattern`] — [`HirPattern`], the match-arm pattern model.
//! - [`program`] — [`HirProgram`] top-level container plus
//!   [`HirFunction`], [`HirParameter`], [`HirLocal`], [`HirLambda`],
//!   `HirField`, `HirTypeDef`, `HirTraitMethod`, `HirEnumVariant`, and the
//!   analysis side tables a program owns.
//!
//! What walks, rebuilds or reads it:
//!
//! - [`visitor`] — the traversal machinery: [`HirVisit`] / [`HirVisitMut`]
//!   traits with exhaustive `walk_hir_*` defaults.
//! - [`build`] — HIR construction: the [`NodeBuilder`] fresh-node maker, and the
//!   cast node an accepted implicit conversion becomes.
//! - [`query`] — read-only derivations that walk / interrogate the HIR:
//!   `local_collect` (read/write sets), `probes` (subtree shape probes),
//!   `control_flow` (predicates over `HirStmt`), `array_fill` (memset-shape
//!   predicate), `indices` ([`TypeIndices`]), `span_index` (LSP span lookup).
//! - [`pretty`] — the user-facing rendering of types and the `--emit=hir` dump:
//!   a read-only view of the program, so it sits beside the data it prints.
//! - [`integrity`] — what reads a finished program whole: the pass-effect
//!   fingerprint, the debug-only structural invariants and the node-id census.
//! - [`suspension`] — what a form does to the native **frame** running it
//!   (`await` gives it up and takes it back, `spawn` mints its own,
//!   `synchronized` parks it), exhaustive over each kind so a new form cannot
//!   read as non-parking in silence.
//! - [`stdlib_metadata`] — the serialised stdlib-export blob
//!   (`stdlib_meta.bin`) codec and lookup table.
//!
//! A node asks nothing of the program and the program nothing of what walks it:
//! the order above is held by the `hir-module-direction` lint rule.
//!
// === HIR modules ===
pub mod build;
pub mod expr;
pub mod integrity;
pub mod pattern;
pub mod pretty;
pub mod program;
pub mod query;
pub mod stdlib_metadata;
pub mod stmt;
pub mod suspension;
pub mod visitor;

// Module re-exports keep the `axle_hir::<module>::…` paths stable after
// the `query/` + `tables/` grouping, so external consumers are untouched.
pub use query::{array_fill, control_flow, span_index};

// === Re-exports: new HIR ===
pub use build::{
    refresh_block_ids, refresh_stmt_ids, refresh_stmt_ids_mapped, refresh_subtree_ids,
    refresh_subtree_ids_mapped, splice_expr, splice_stmts, HirTypeIdRewrite, LeafAction,
    LocalRename, NodeBuilder, NodeIdRemap, ParamRename, PositionalArgs, SpliceMap,
};
pub use expr::{
    AggregateFlow, ArgHandover, CallEffect, Capture, CaptureMode, CaptureSource, ClosureEnvLayout,
    ControlFlowRef, EnvTier, ExprWrite, FieldWrite, FoldedRoundTrip, HirAllocation,
    HirArenaAllocation, HirArithBinary, HirArrayLen, HirArraySegment, HirAssignExpr, HirAwait,
    HirAwaitTimeout, HirBitBinary, HirCallExpr, HirCallTarget, HirCastExpr, HirClosure,
    HirCmpBinary, HirCompoundExpr, HirConditional, HirCoroCreate, HirExpr, HirExprKind,
    HirFieldExpr, HirFieldInit, HirIncDecExpr, HirIndexExpr, HirJoinCreate, HirLValue,
    HirLayoutQuery, HirLogicBinary, HirMatch, HirMatchArm, HirMatchType, HirMatchTypeArm,
    HirMatchTypePattern, HirNewArray, HirNullCoalesce, HirRangeBinary, HirReallocSource, HirSpawn,
    HirStructInit, HirTryUnwrap, HirTypeCheck, HirUnaryExpr, LiteralRef, MutationRef, NodeEffect,
    ObjectAllocRef, OperatorRef, OwnedEnvField, PlaceRef, PlaceStep, PlaceSteps, RootBinding,
    SlotFill, StorageOrigin, UnwindCleanups, UnwindEdge, UnwindReplay, WithheldLevel, WriteReach,
};
pub use integrity::duplicate_node_ids;
pub use pattern::HirPattern;
pub use program::{
    AnnotationValue, ArrayFormWrite, CalleeReceiver, ClassFacts, ClauseInstalled, DeclaredKind,
    DeclaredNativeResult, FieldPayloadOwnership, GuardOperands, HirAccessor, HirClassInvariant,
    HirConstValue, HirEnumVariant, HirField, HirFieldTerm, HirFunction, HirGlobal, HirLambda,
    HirLocal, HirLoopGuardRanges, HirParameter, HirProgram, HirReturnBound, HirTraitMethod,
    HirTypeDef, ImplMethod, NodeIdAllocator, ObjectAddress, OwnedChild, TraitBoxRow, TraitCallArm,
    TraitCallSlot, TraitDefaultImpl, TraitEdgeArgs, TraitRowTooShort, WhenMethod,
};
pub use query::indices::TypeIndices;
pub use query::probes::{block_contains_arena_alloc, block_registers_arena_finalizer};
pub use query::trip_count::const_trip_count;
pub use query::{
    record_binding_write, value_escapes_block, BindingReads, BindingWrites, FieldSlotWrites,
    MemoryEffects, ParamCopy,
};
pub use stmt::{
    FillByte, HirArrayCopyStmt, HirArrayFillStmt, HirArrayMoveStmt, HirBlock, HirBoundsPrecheck,
    HirCatchClause, HirDoWhileStmt, HirElse, HirElseRef, HirForLoopStmt, HirForOfStmt,
    HirForPattern, HirIfStmt, HirLoop, HirLoopMeta, HirLoopMut, HirPrecheckLevel, HirStmt,
    HirStmtKind, HirSuperCall, HirSynchronizedStmt, HirThrowStmt, HirTryCatchStmt, HirVariableDecl,
    HirWhileStmt, InclusiveStep, NestedItemRef, StmtSideEffect,
};

// The one re-export of another crate's names, and the layer law is why: the
// ownership kernel's verdicts ride on `HirFunction` (`receiver_retention`,
// `result_alias`, `unwind_owner`), codegen reads them, and codegen may not
// depend on `axle_sema_kernel`.
pub use axle_sema_kernel::ownership::decide::{
    KeptAt, LeakReason, ResultAlias, Retention, UnwindOwner,
};
pub use visitor::{
    walk_block_rewrite, walk_hir_block, walk_hir_block_mut, walk_hir_catch_clause,
    walk_hir_catch_clause_mut, walk_hir_expr, walk_hir_expr_mut, walk_hir_field_init,
    walk_hir_field_init_mut, walk_hir_function, walk_hir_function_mut, walk_hir_lambda,
    walk_hir_lambda_mut, walk_hir_lvalue, walk_hir_lvalue_mut, walk_hir_match_arm,
    walk_hir_match_arm_mut, walk_hir_program, walk_hir_program_mut, walk_hir_stmt,
    walk_hir_stmt_mut, walk_stmt_rewrite, HirStmtRewrite, HirVisit, HirVisitMut,
};

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::{FunctionId, HirNodeId, HirType};

    use super::*;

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
