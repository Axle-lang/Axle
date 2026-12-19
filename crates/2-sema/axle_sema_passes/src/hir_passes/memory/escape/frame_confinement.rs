//! Which `new T[k]` buffers the frame alone can reach.
//!
//! A buffer bound by its `let` to a local that the body never re-binds and only
//! indexes, measures or **lends** is reachable from nowhere else once the frame
//! is gone: it is not kept by a callee, stored, returned, captured, spawned,
//! freed by hand or addressed. A lent argument is one at a call position
//! [`OwnershipFacts::lends_arg`] answers for — the callee keeps nothing of it
//! and the call's value cannot name it — so the buffer outlives the call and
//! not the frame. Such a buffer dies with its frame, so sema may place it there
//! — in a slot ([`axle_hir::expr::HirNewArray::lives_in_frame`]) or in the frame's
//! arena ([`axle_hir::expr::HirNewArray::lives_in_arena`]) — and owes no release for it.
//!
//! Entry: the body after `factory_inline` and `ctor_inline`, so a buffer an
//! inlined factory or constructor made is judged in the frame it now lives in.
//! Exit: every `new T[k]` bound to such a local whose shape admits one of the
//! two placements carries [`FrameConfinement::Confined`]; every other carries
//! the default, `Escapes`.
//!
//! # Which rewind reclaims an arena buffer
//!
//! A frame slot is one slot however many times its declaration runs. An arena
//! bump is a fresh block on every run, handed back only by a rewind, so the
//! arena shape is confined only where a rewind closes every run of the
//! declaration:
//!
//! | Declared | Reclaimed by | Confined when |
//! |---|---|---|
//! | outside every loop | the function's rewind | always |
//! | in the body of a loop the per-iteration descent reaches | that loop's rewind, at the end of each iteration | the iteration keeps its arena storage ([`IterationArena`]) |
//! | anywhere else under a loop (a `for` init, a block-valued expression) | nothing before the function returns | never: the heap frees it each iteration |
//!
//! The per-iteration rewind is stamped by `loop_arena_scope`, after the release
//! is decided, so this pass asks the same question first, of every allocation
//! that may still reach the arena ([`ArenaStorage::Placeable`]). That reading
//! refuses every body the late one refuses, so a buffer confined here sits in a
//! loop the late pass stamps; a body it refuses keeps the buffer on the heap.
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
//! ([`HirFunction::is_rewritable_body`](axle_hir::program::HirFunction::is_rewritable_body)):
//! a carried generic body arrives with its releases already decided against the
//! verdict it was serialised with, and an `async` body keeps its locals in a
//! frame that outlives every suspension, which no stack slot does.
//!
//! For the same reason a declaration inside an `async` block is left alone,
//! though the function around it is synchronous.
//!
//! # Which way it errs
//!
//! Towards `Escapes`. A buffer this walk cannot prove confined stays on the heap
//! with its release, which costs the allocator round trip; a wrong `Confined`
//! would leave a pointer into a popped frame, so every doubt resolves the other
//! way.

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::verdict::FrameConfinement;

use axle_hir::expr::{FramePlacement, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirLoopMeta, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_facts::ownership::index_only::IndexOnlyLocals;
use axle_sema_facts::ownership::retention::OwnershipFacts;

use crate::hir_analyses::loop_arena_scope::{
    walk_iteration_scopes, ArenaStorage, IterationArena, IterationScopes,
};

/// Stamp [`FrameConfinement`] on every `new T[k]` in the program that a frame
/// alone can reach.
pub(super) fn stamp_frame_confinement(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    for function in program
        .functions
        .iter_mut()
        .filter(|f| f.is_rewritable_body())
    {
        let reach = FrameReach {
            reached_only_in_frame: IndexOnlyLocals::lending(&function.body, &facts),
        };
        FrameConfiner::of(&reach).visit_block(&mut function.body);
        let mut iterations = IterationConfiner {
            reach: &reach,
            facts: &facts,
            open: Vec::new(),
        };
        walk_iteration_scopes(&mut function.body, &HashSet::new(), &mut iterations);
    }
}

/// Whether a rewind reclaims an arena bump made where a declaration runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArenaRewind {
    /// A rewind closes every run of the declaration: the function's, or the
    /// iteration's of the loop whose body declares it.
    Covers,
    /// The declaration runs again before any rewind: an arena bump would pile
    /// up one block per run.
    Missing,
}

/// Which locals of one body only that body's frame can reach, and the stamp it
/// puts on the buffer such a local is declared with.
struct FrameReach {
    /// Which locals the body only indexes, measures or lends, and never
    /// re-binds.
    reached_only_in_frame: IndexOnlyLocals,
}

impl FrameReach {
    /// Stamp the buffer `decl` binds, when it is one a frame can hold: in a
    /// slot whatever `rewind` says, in the arena only when a rewind covers it.
    fn confine(&self, decl: &mut HirVariableDecl, rewind: ArenaRewind) {
        if !decl.ty.is_dynamic_array() || !self.reached_only_in_frame.holds(decl.local) {
            return;
        }
        let Some(HirExprKind::NewArray(buffer)) = decl.init.as_mut().map(|init| &mut init.kind)
        else {
            return;
        };
        let held = match buffer.frame_placement() {
            FramePlacement::Slot => true,
            FramePlacement::Arena => rewind == ArenaRewind::Covers,
            FramePlacement::Refused(_) => false,
        };
        if held {
            buffer.set_confinement(FrameConfinement::Confined);
        }
    }
}

/// The walk over every declaration of one body, loops and expressions included.
struct FrameConfiner<'a> {
    reach: &'a FrameReach,
    /// How many `async` blocks enclose the node being visited. Above zero, a
    /// declaration lives in a coroutine frame and no frame placement holds it.
    async_blocks_open: u32,
    /// How many loops enclose the node being visited. Above zero, a declaration
    /// runs once per iteration, so only [`IterationConfiner`] may bump it in the
    /// arena.
    loops_open: u32,
}

impl<'a> FrameConfiner<'a> {
    fn of(reach: &'a FrameReach) -> Self {
        Self {
            reach,
            async_blocks_open: 0,
            loops_open: 0,
        }
    }

    fn confine(&self, decl: &mut HirVariableDecl) {
        if self.async_blocks_open > 0 {
            return;
        }
        let rewind = match self.loops_open {
            0 => ArenaRewind::Covers,
            _ => ArenaRewind::Missing,
        };
        self.reach.confine(decl, rewind);
    }
}

impl HirVisitMut for FrameConfiner<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            self.confine(decl);
        }
        let opens_loop = stmt.kind.as_loop().is_some();
        if opens_loop {
            self.loops_open += 1;
        }
        walk_hir_stmt_mut(self, stmt);
        if opens_loop {
            self.loops_open -= 1;
        }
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

/// The walk over the loop bodies a per-iteration rewind can bracket: a buffer
/// one of them declares is bumped in the arena when that loop's iteration keeps
/// its arena storage, which `loop_arena_scope` later stamps as its rewind.
///
/// The descent never enters an expression, so no declaration it hands over sits
/// in an `async` block.
struct IterationConfiner<'a> {
    reach: &'a FrameReach,
    facts: &'a OwnershipFacts,
    /// The verdict of every loop open around the declaration being visited,
    /// innermost last.
    open: Vec<IterationArena>,
}

impl IterationScopes for IterationConfiner<'_> {
    fn enter_loop(&mut self, _meta: &mut HirLoopMeta, body: &HirBlock, outer: &HashSet<LocalId>) {
        let iteration = IterationArena::of(body, outer, self.facts, ArenaStorage::Placeable);
        self.open.push(iteration);
    }

    fn leave_loop(&mut self) {
        self.open.pop();
    }

    /// Only the innermost loop's rewind matters: an enclosing loop rewinds once
    /// per its own iteration, after the inner declaration ran many times.
    fn declare(&mut self, decl: &mut HirVariableDecl) {
        if self
            .open
            .last()
            .is_some_and(|iteration| iteration.rewinds())
        {
            self.reach.confine(decl, ArenaRewind::Covers);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::{DataInit, Mutability};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::{HirAllocStrategy, HirFunctionKind, HirLenSource};

    use axle_hir::expr::{HirIndexExpr, HirNewArray};
    use axle_hir::program::HirFunction;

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
            HirExprKind::NewArray(HirNewArray {
                elem,
                count: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(count))),
                strategy: HirAllocStrategy::default(),
                count_proof: Box::default(),
                data_init: DataInit::default(),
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
        let Some(HirExprKind::NewArray(m)) = decl.init.as_ref().map(|i| &i.kind) else {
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
    fn test_stamp_leaves_a_buffer_of_owning_elements_on_the_heap() {
        let owning = function_of(vec![declare(malloc(HirType::String, SLOTS)), use_element()]);
        assert_eq!(stamped(owning), FrameConfinement::Escapes);
    }

    /// A region no frame slot holds is still the arena's shape, so the verdict
    /// confines it and the placement follows the shape.
    #[test]
    fn test_stamp_confines_a_buffer_past_the_stack_cap_for_the_arena() {
        let huge = function_of(vec![declare(malloc(HirType::I64, 1 << 20)), use_element()]);
        assert_eq!(stamped(huge), FrameConfinement::Confined);
    }

    fn dynamic_malloc() -> HirExpr {
        let mut m = malloc(HirType::I64, SLOTS);
        if let HirExprKind::NewArray(buffer) = &mut m.kind {
            *buffer.count = expr(HirType::I64, HirExprKind::Local(LocalId::new(9)));
        }
        m
    }

    #[test]
    fn test_stamp_confines_a_dynamic_count_buffer_for_the_arena() {
        let f = function_of(vec![declare(dynamic_malloc()), use_element()]);
        assert_eq!(stamped(f), FrameConfinement::Confined);
    }

    fn in_a_loop(stmts: Vec<HirStmt>) -> HirStmt {
        use axle_hir::stmt::HirWhileStmt;
        HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: expr(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: HirBlock::new(stmts, Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        )
    }

    /// The verdict on the buffer the first statement's loop body declares.
    fn stamped_in_a_loop(init: HirExpr) -> FrameConfinement {
        let program = stamped_program(function_of(vec![in_a_loop(vec![
            declare(init),
            use_element(),
        ])]));
        let HirStmtKind::While(w) = &program.functions[0].body.stmts[0].kind else {
            panic!("the fixture holds one loop");
        };
        confinement_of_first_declaration(&w.body)
    }

    /// A local declared before the loop, which an escaping fixture stores into.
    const OUTER: LocalId = LocalId(7);
    /// The object an escaping fixture allocates in the loop body.
    const OBJECT: LocalId = LocalId(8);

    /// The class every object fixture allocates.
    const OBJECT_CLASS: u32 = 0;

    fn object_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(OBJECT_CLASS))))
    }

    /// `let obj = new T(); outer = obj;` — an object that may still become an
    /// arena object, stored where the next iteration can read it.
    fn object_stored_outside() -> Vec<HirStmt> {
        use axle_hir::expr::{HirAllocation, HirAssignExpr, HirLValue};
        let object = expr(
            object_ty(),
            HirExprKind::HeapAlloc(HirAllocation {
                ty: TypeId::new(OBJECT_CLASS),
                args: Vec::new(),
                strategy: HirAllocStrategy::default(),
                ctor: Default::default(),
                escape: Default::default(),
                unwind: Default::default(),
                ctor_fid: None,
            }),
        );
        let bind = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: OBJECT,
                name: "obj".into(),
                ty: object_ty(),
                init: Some(object),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let store = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(OUTER),
                value: Box::new(expr(object_ty(), HirExprKind::Local(OBJECT))),
            }),
        );
        vec![bind, statement(store)]
    }

    /// `var outer : T;` ahead of the loop.
    fn declare_outer() -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: OUTER,
                name: "outer".into(),
                ty: object_ty(),
                init: None,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    /// The loop at `index` of `block`, as the fixture placed it.
    fn loop_body(block: &HirBlock, index: usize) -> &HirBlock {
        let HirStmtKind::While(w) = &block.stmts[index].kind else {
            panic!("the fixture puts a loop at {index}");
        };
        &w.body
    }

    /// A body that keeps its arena storage to itself rewinds every iteration, so
    /// the arena shape declared in it is bumped there and reclaimed each turn; a
    /// frame slot is one slot however often its declaration runs.
    #[test]
    fn test_stamp_confines_the_arena_shape_in_a_loop_whose_iteration_rewinds() {
        assert_eq!(
            stamped_in_a_loop(dynamic_malloc()),
            FrameConfinement::Confined
        );
        assert_eq!(
            stamped_in_a_loop(malloc(HirType::I64, SLOTS)),
            FrameConfinement::Confined
        );
    }

    /// An object that may still reach the arena and is stored outside the body
    /// keeps the loop from rewinding, so a bump per iteration would pile up: the
    /// buffer keeps the heap, which frees it each turn.
    #[test]
    fn test_stamp_keeps_the_arena_shape_on_the_heap_in_a_loop_that_cannot_rewind() {
        let mut body = vec![declare(dynamic_malloc()), use_element()];
        body.extend(object_stored_outside());
        let program = stamped_program(function_of(vec![declare_outer(), in_a_loop(body)]));
        assert_eq!(
            confinement_of_first_declaration(loop_body(&program.functions[0].body, 1)),
            FrameConfinement::Escapes
        );
    }

    /// The innermost loop's rewind is the one that closes every run of the
    /// declaration: an outer loop that cannot rewind does not matter, an inner
    /// one that cannot does.
    #[test]
    fn test_stamp_reads_the_innermost_loop_around_the_buffer() {
        let mut outer_escapes = object_stored_outside();
        outer_escapes.push(in_a_loop(vec![declare(dynamic_malloc()), use_element()]));
        let program = stamped_program(function_of(vec![declare_outer(), in_a_loop(outer_escapes)]));
        let outer = loop_body(&program.functions[0].body, 1);
        assert_eq!(
            confinement_of_first_declaration(loop_body(outer, 2)),
            FrameConfinement::Confined
        );

        let mut inner_escapes = vec![declare(dynamic_malloc()), use_element()];
        inner_escapes.extend(object_stored_outside());
        let program = stamped_program(function_of(vec![
            declare_outer(),
            in_a_loop(vec![in_a_loop(inner_escapes)]),
        ]));
        let outer = loop_body(&program.functions[0].body, 1);
        assert_eq!(
            confinement_of_first_declaration(loop_body(outer, 0)),
            FrameConfinement::Escapes
        );
    }

    /// A declaration inside a block-valued expression is one no per-iteration
    /// descent reaches, so no rewind would close its runs.
    #[test]
    fn test_stamp_keeps_the_arena_shape_on_the_heap_in_an_expression_block_in_a_loop() {
        let inside = HirBlock::new(
            vec![declare(dynamic_malloc()), use_element()],
            Span::dummy(),
        );
        let block = expr(HirType::Unit, HirExprKind::Block(Box::new(inside)));
        let program = stamped_program(function_of(vec![in_a_loop(vec![statement(block)])]));
        let body = loop_body(&program.functions[0].body, 0);
        let HirStmtKind::Expression(block) = &body.stmts[0].kind else {
            panic!("the fixture holds one expression statement");
        };
        let HirExprKind::Block(inside) = &block.kind else {
            panic!("the fixture holds a block");
        };
        assert_eq!(
            confinement_of_first_declaration(inside),
            FrameConfinement::Escapes
        );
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

    fn statement(expression: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(expression), Span::dummy())
    }

    /// A buffer handed to a callee nothing resolves may be kept by it; the
    /// lending positions are held end to end in `alloc_routing`'s front-end
    /// tests, which read a callee's real retention.
    #[test]
    fn test_stamp_leaves_a_buffer_passed_to_a_call_on_the_heap() {
        use axle_hir::expr::{HirCallExpr, HirCallTarget};
        let call = expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![buffer()],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let f = function_of(vec![declare(malloc(HirType::I64, SLOTS)), statement(call)]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    /// A copy of the buffer under another name is a second way to reach its storage.
    #[test]
    fn test_stamp_leaves_a_buffer_copied_into_another_name_on_the_heap() {
        let alias = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(1),
                name: "alias".into(),
                ty: buffer_ty(),
                init: Some(buffer()),
                mutability: Mutability::Immutable,
            }),
            Span::dummy(),
        );
        let f = function_of(vec![declare(malloc(HirType::I64, SLOTS)), alias]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    /// A field of some object taking the buffer keeps it beyond the frame.
    #[test]
    fn test_stamp_leaves_a_buffer_stored_into_a_field_on_the_heap() {
        use axle_hir_core::verdict::AccessBytes;

        use axle_hir::expr::{HirAssignExpr, HirLValue};
        let store = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(expr(HirType::I64, HirExprKind::Local(LocalId::new(1)))),
                    index: 0,
                    origin: TypeId::new(0),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(buffer()),
            }),
        );
        let f = function_of(vec![declare(malloc(HirType::I64, SLOTS)), statement(store)]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    /// Re-binding the buffer name means the declared allocation is no longer the
    /// only thing the name reaches, so the buffer is not confined.
    #[test]
    fn test_stamp_leaves_a_rebound_buffer_on_the_heap() {
        use axle_hir::expr::{HirAssignExpr, HirLValue};
        let rebind = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(BUFFER),
                value: Box::new(malloc(HirType::I64, SLOTS)),
            }),
        );
        let f = function_of(vec![
            declare(malloc(HirType::I64, SLOTS)),
            statement(rebind),
        ]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }

    /// An element store is a write through the buffer, not a re-binding of it.
    #[test]
    fn test_stamp_confines_a_buffer_that_is_only_written_through_an_index() {
        use axle_hir_core::verdict::AccessBytes;

        use axle_hir::expr::{HirAssignExpr, HirLValue};
        let store = expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Index {
                    receiver: Box::new(buffer()),
                    idx: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(0))),
                    idx_signedness: Default::default(),
                    check: Default::default(),
                    len_source: HirLenSource::default(),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(expr(HirType::I64, HirExprKind::IntLiteral(1))),
            }),
        );
        let f = function_of(vec![declare(malloc(HirType::I64, SLOTS)), statement(store)]);
        assert_eq!(stamped(f), FrameConfinement::Confined);
    }

    /// A task outlives the frame that launched it, so any buffer it is given
    /// escapes the frame.
    #[test]
    fn test_stamp_leaves_a_buffer_captured_by_a_launch_on_the_heap() {
        use axle_hir::expr::{HirCallExpr, HirCallTarget, HirSpawn};
        let call = expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![buffer()],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let launch = expr(
            HirType::Unit,
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        let f = function_of(vec![
            declare(malloc(HirType::I64, SLOTS)),
            statement(launch),
        ]);
        assert_eq!(stamped(f), FrameConfinement::Escapes);
    }
}
