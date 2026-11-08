//! Which `malloc<T>(k)` buffers the frame alone can reach.
//!
//! A buffer bound by its `let` to a local that the body never re-binds and only
//! indexes or measures is reachable from nowhere else: it is not passed, stored,
//! returned, captured, spawned, freed by hand or addressed. Such a buffer dies
//! with its frame, so sema may place it in the frame — see
//! [`axle_hir::HirMallocArray::lives_in_frame`] — and owes no release for it.
//!
//! Entry: the body after `factory_inline` and `ctor_inline`, so a buffer an
//! inlined factory or constructor made is judged in the frame it now lives in.
//! Exit: every `malloc<T>(k)` bound to such a local whose shape fits a frame slot
//! carries [`FrameConfinement::Confined`]; every other carries the default,
//! `Escapes`.
//!
//! # Why a stamp and not a rewrite
//!
//! Both consumers need the answer before any tier is chosen: `drop_insertion`
//! decides whether a free is owed, `alloc_routing` where the buffer lives, and
//! the two must come out of one fact. Written once here, on the node, they read
//! the same thing at every optimisation level.
//!
//! # Which bodies it declines
//!
//! A body that is not the author's synchronous one
//! ([`HirFunction::is_rewritable_body`]): a carried generic body arrives with its
//! releases already decided against the verdict it was serialised with, and an
//! `async` body keeps its locals in a frame that outlives every suspension,
//! which no stack slot does. For the same reason a declaration inside an `async`
//! block is left alone, though the function around it is synchronous.
//!
//! # Which way it errs
//!
//! Towards `Escapes`. A buffer this walk cannot prove confined stays on the heap
//! with its release, which costs the allocator round trip; a wrong `Confined`
//! would leave a pointer into a popped frame, so every doubt resolves the other
//! way.

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut};
use axle_hir::{
    FrameConfinement, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt, HirStmtKind,
    HirVariableDecl, HirVisitMut,
};
use axle_hir_facts::ownership::index_only::IndexOnlyLocals;

/// Stamp [`FrameConfinement`] on every `malloc<T>(k)` in the program that a frame
/// alone can reach.
pub(super) fn stamp_frame_confinement(program: &mut HirProgram) {
    for function in program
        .functions
        .iter_mut()
        .filter(|f| f.is_rewritable_body())
    {
        FrameConfiner::of(function).visit_block(&mut function.body);
    }
}

/// The walk over one body.
struct FrameConfiner {
    /// Which locals the body only indexes or measures and never re-binds.
    index_only: IndexOnlyLocals,
    /// How many `async` blocks enclose the node being visited. Above zero, a
    /// declaration lives in a coroutine frame and no stack slot can hold it.
    async_blocks_open: u32,
}

impl FrameConfiner {
    fn of(function: &HirFunction) -> Self {
        Self {
            index_only: IndexOnlyLocals::of(&function.body),
            async_blocks_open: 0,
        }
    }

    /// Stamp the buffer `decl` binds, when it is one a frame can hold.
    fn confine(&self, decl: &mut HirVariableDecl) {
        if self.async_blocks_open > 0
            || !decl.ty.is_dynamic_array()
            || !self.index_only.holds(decl.local)
        {
            return;
        }
        let Some(HirExprKind::MallocArray(buffer)) = decl.init.as_mut().map(|init| &mut init.kind)
        else {
            return;
        };
        if buffer.frame_region_bytes().is_some() {
            buffer.set_confinement(FrameConfinement::Confined);
        }
    }
}

impl HirVisitMut for FrameConfiner {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            self.confine(decl);
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let opens_coroutine = matches!(expr.kind, HirExprKind::AsyncBlock(_));
        if opens_coroutine {
            self.async_blocks_open += 1;
        }
        walk_hir_expr_mut(self, expr);
        if opens_coroutine {
            self.async_blocks_open -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArraySize, FunctionId, HirAllocStrategy, HirBlock, HirFunctionKind, HirIndexExpr,
        HirLenSource, HirMallocArray, HirNodeId, HirType, LocalId, MallocRuntimeCheck,
    };

    use super::*;

    /// The buffer the fixtures bind.
    const BUFFER: LocalId = LocalId(0);
    /// The element count the fixtures allocate.
    const SLOTS: i128 = 16;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn buffer_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        }
    }

    fn malloc(elem: HirType, count: i128) -> HirExpr {
        expr(
            buffer_ty(),
            HirExprKind::MallocArray(HirMallocArray {
                init: Default::default(),
                elem,
                count: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(count))),
                strategy: HirAllocStrategy::default(),
                runtime_check: MallocRuntimeCheck::default(),
                zero_data: false,
                supersedes: None,
                confinement: FrameConfinement::default(),
            }),
        )
    }

    fn declare(init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: BUFFER,
                name: "buf".into(),
                ty: buffer_ty(),
                init: Some(init),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        )
    }

    fn buffer() -> HirExpr {
        expr(buffer_ty(), HirExprKind::Local(BUFFER))
    }

    fn element() -> HirExpr {
        expr(
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(buffer()),
                idx: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(0))),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: HirLenSource::default(),
                bytes: Default::default(),
            }),
        )
    }

    fn function_of(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        }
    }

    /// The verdict on the buffer a block declares first.
    fn confinement_of_first_declaration(block: &HirBlock) -> FrameConfinement {
        let HirStmtKind::VariableDecl(decl) = &block.stmts[0].kind else {
            panic!("the fixture declares the buffer first");
        };
        let Some(HirExprKind::MallocArray(m)) = decl.init.as_ref().map(|i| &i.kind) else {
            panic!("the fixture initialises with a malloc");
        };
        m.confinement
    }

    fn stamped_program(function: HirFunction) -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(function);
        stamp_frame_confinement(&mut program);
        program
    }

    fn stamped(function: HirFunction) -> FrameConfinement {
        confinement_of_first_declaration(&stamped_program(function).functions[0].body)
    }

    fn use_element() -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(element()), Span::dummy())
    }

    #[test]
    fn test_stamp_confines_a_buffer_that_is_only_indexed() {
        let f = function_of(vec![declare(malloc(HirType::I64, SLOTS)), use_element()]);
        assert_eq!(stamped(f), FrameConfinement::Confined);
    }

    #[test]
    fn test_stamp_leaves_a_returned_buffer_on_the_heap() {
        let f = function_of(vec![
            declare(malloc(HirType::I64, SLOTS)),
            HirStmt::new(HirStmtKind::Return(Some(buffer())), Span::dummy()),
        ]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    #[test]
    fn test_stamp_leaves_a_hand_freed_buffer_on_the_heap() {
        let f = function_of(vec![
            declare(malloc(HirType::I64, SLOTS)),
            use_element(),
            HirStmt::new(HirStmtKind::Free(buffer()), Span::dummy()),
        ]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    #[test]
    fn test_stamp_leaves_a_misshapen_buffer_on_the_heap() {
        let owning = function_of(vec![declare(malloc(HirType::String, SLOTS)), use_element()]);
        assert_eq!(stamped(owning), FrameConfinement::Escapes);
        let huge = function_of(vec![declare(malloc(HirType::I64, 1 << 20)), use_element()]);
        assert_eq!(stamped(huge), FrameConfinement::Escapes);
    }

    #[test]
    fn test_stamp_declines_an_async_body() {
        let mut f = function_of(vec![declare(malloc(HirType::I64, SLOTS)), use_element()]);
        f.is_async = true;
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    #[test]
    fn test_stamp_declines_a_declaration_inside_an_async_block() {
        let inside = HirBlock::new(
            vec![declare(malloc(HirType::I64, SLOTS)), use_element()],
            Span::dummy(),
        );
        let block = expr(HirType::Unit, HirExprKind::AsyncBlock(Box::new(inside)));
        let f = function_of(vec![HirStmt::new(
            HirStmtKind::Expression(block),
            Span::dummy(),
        )]);
        let program = stamped_program(f);
        let HirStmtKind::Expression(block) = &program.functions[0].body.stmts[0].kind else {
            panic!("the fixture holds one expression statement");
        };
        let HirExprKind::AsyncBlock(inside) = &block.kind else {
            panic!("the fixture holds an async block");
        };
        assert_eq!(
            confinement_of_first_declaration(inside),
            FrameConfinement::Escapes
        );
    }
}
