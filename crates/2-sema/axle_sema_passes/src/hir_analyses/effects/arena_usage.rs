//! Per-function arena-usage analyses — two answers about one body.
//!
//! Stamps each non-native function with [`axle_hir::program::HirFunction::uses_arena`]
//! (the body holds a `HirExprKind::ArenaAlloc`, or a `new T[n]` that
//! [`axle_hir::expr::HirNewArray::lives_in_arena`]) and `uses_arena_finalizers`
//! (it registers an arena finalizer), and folds the answers into
//! [`axle_hir::program::HirProgram::uses_arena`] for the program-wide question codegen
//! asks at the entry point.
//!
//! The walk has no reachability model, so an allocation in dead code (after an
//! unconditional `return`/`throw`) counts. The over-approximation is safe: an
//! extra `axle_arena_reset` on an unused arena is a no-op.
//!
//! The buffer is asked for its verdict rather than its tier because this pass
//! runs ahead of `alloc_routing` (and again from `branch_outline`, earlier
//! still): the verdict is the stamp the tier is derived from, so the answer
//! does not depend on which of the two has run.
//!
//! Codegen reads the field at every exit path (return / throw / unwind) to
//! decide whether to emit that call — keeping the analysis here means every
//! codegen-side exit path is a one-line `if f.uses_arena` check instead of a
//! re-entrant HIR walker.

use axle_hir::program::HirProgram;

/// Run the arena-usage analysis over every function in `program`,
/// writing the result to each [`axle_hir::program::HirFunction::uses_arena`].
///
/// Idempotent — a second invocation overwrites the previous result
/// with the same value provided the HIR didn't change in between.
pub(crate) fn compute(program: &mut HirProgram) {
    let mut any = false;
    for f in program.functions.iter_mut() {
        if f.is_native {
            f.set_uses_arena(false);
            f.set_uses_arena_finalizers(false);
            continue;
        }
        f.set_uses_arena(axle_hir::query::probes::block_contains_arena_alloc(&f.body));
        // The narrower sibling, written here so the two answers come from one
        // walk of one body and cannot disagree about which arena a scope is.
        f.set_uses_arena_finalizers(axle_hir::query::probes::block_registers_arena_finalizer(
            &f.body,
        ));
        any |= f.uses_arena || f.uses_arena_finalizers;
    }
    program.set_uses_arena(any);
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirWhileStmt};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn make_fn(body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            body,
            span: sp(),
            ..Default::default()
        }
    }

    #[test]
    fn empty_body_does_not_use_arena() {
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(HirBlock::new(vec![], sp())));
        compute(&mut prog);
        assert!(!prog.functions[0].uses_arena);
    }

    #[test]
    fn arena_alloc_flips_flag() {
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::ArenaAlloc(axle_hir::expr::HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
                ctor: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
            sp(),
        );
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(body));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
    }

    /// A buffer bumped in the arena needs the frame's mark and rewind, and is
    /// counted before `alloc_routing` has stamped its tier; an escaping buffer
    /// of the same shape takes the heap and leaves the frame arena-free.
    #[test]
    fn test_arena_usage_counts_a_buffer_living_in_the_arena_before_routing() {
        use axle_hir_core::ids::LocalId;
        use axle_hir_core::verdict::FrameConfinement;

        use axle_hir::expr::HirNewArray;
        let buffer = |confinement| {
            let count = HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::Local(LocalId::new(0)),
            );
            let array = HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::Unit,
                HirExprKind::NewArray(HirNewArray {
                    elem: HirType::I64,
                    count: Box::new(count),
                    strategy: HirAllocStrategy::default(),
                    count_proof: Box::default(),
                    data_init: Default::default(),
                    supersedes: None,
                    confinement,
                }),
            );
            HirStmt::new(HirStmtKind::Expression(array), sp())
        };
        let mut prog = HirProgram::new();
        prog.push_function(make_fn(HirBlock::new(
            vec![buffer(FrameConfinement::Confined)],
            sp(),
        )));
        prog.push_function(make_fn(HirBlock::new(
            vec![buffer(FrameConfinement::Escapes)],
            sp(),
        )));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
        assert!(!prog.functions[0].uses_arena_finalizers);
        assert!(!prog.functions[1].uses_arena);
    }

    #[test]
    fn native_function_stays_arena_free() {
        let mut f = make_fn(HirBlock::new(vec![], sp()));
        f.is_native = true;
        f.uses_arena = true; // pre-set bogus value to confirm it gets reset
        let mut prog = HirProgram::new();
        prog.push_function(f);
        compute(&mut prog);
        assert!(!prog.functions[0].uses_arena);
    }

    /// An arena allocation with the given finalizer, or none.
    fn arena_alloc_expr(finalizer: Option<FunctionId>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::ArenaAlloc(axle_hir::expr::HirArenaAllocation {
                ty: TypeId::new(0),
                args: vec![],
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer,
                ctor_fid: None,
                ctor: Default::default(),
            }),
        )
    }

    fn arena_stmt(finalizer: Option<FunctionId>) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(arena_alloc_expr(finalizer)), sp())
    }

    fn bool_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn return_zero() -> HirStmt {
        HirStmt::new(
            HirStmtKind::Return(Some(HirExpr::new(
                HirNodeId::new(0),
                sp(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            ))),
            sp(),
        )
    }

    fn if_stmt(then_block: HirBlock, else_arm: Option<HirElse>) -> HirStmt {
        HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block,
                else_arm,
            }),
            sp(),
        )
    }

    fn function_with(stmts: Vec<HirStmt>) -> HirFunction {
        make_fn(HirBlock::new(stmts, sp()))
    }

    /// The walk reaches an allocation nested under a branch, not only the top
    /// statements of a body.
    #[test]
    fn test_arena_usage_alloc_under_if_then_flips_flag() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![if_stmt(
            HirBlock::new(vec![arena_stmt(None)], sp()),
            None,
        )]));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
    }

    #[test]
    fn test_arena_usage_alloc_under_else_arm_flips_flag() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![if_stmt(
            HirBlock::new(vec![], sp()),
            Some(HirElse::Block(HirBlock::new(vec![arena_stmt(None)], sp()))),
        )]));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
    }

    #[test]
    fn test_arena_usage_alloc_inside_a_while_body_flips_flag() {
        let looping = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_expr(),
                body: HirBlock::new(vec![arena_stmt(None)], sp()),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            sp(),
        );
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![looping]));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
    }

    /// Dead code after an unconditional return is still counted: the walk has no
    /// reachability model, and an unused arena reset is a no-op.
    #[test]
    fn test_arena_usage_alloc_after_a_return_still_flips_flag() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![return_zero(), arena_stmt(None)]));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
    }

    /// The program-wide answer is the disjunction over all functions: an arena in
    /// the first function must survive a pure function after it.
    #[test]
    fn test_arena_usage_program_flag_survives_a_later_pure_function() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![arena_stmt(None)]));
        prog.push_function(function_with(vec![return_zero()]));
        compute(&mut prog);
        assert!(
            prog.uses_arena,
            "one arena-using function makes the program use arenas"
        );
    }

    #[test]
    fn test_arena_usage_program_flag_clear_when_no_function_uses_arena() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![return_zero()]));
        prog.push_function(function_with(vec![return_zero()]));
        compute(&mut prog);
        assert!(!prog.uses_arena);
    }

    /// The finalizer flag is the narrower question: an allocation carrying a
    /// destructor sets both answers.
    #[test]
    fn test_arena_usage_finalizer_alloc_sets_finalizer_flag() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![arena_stmt(Some(FunctionId::new(5)))]));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena_finalizers);
        assert!(prog.functions[0].uses_arena);
    }

    /// A plain bump allocation uses the arena but registers no finalizer, so the
    /// narrower flag must stay clear.
    #[test]
    fn test_arena_usage_plain_alloc_leaves_finalizer_flag_clear() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![arena_stmt(None)]));
        compute(&mut prog);
        assert!(prog.functions[0].uses_arena);
        assert!(!prog.functions[0].uses_arena_finalizers);
    }

    /// A native body is foreign: a stale finalizer flag from an earlier stage is
    /// cleared, and the program-wide answer does not count it.
    #[test]
    fn test_arena_usage_native_clears_stale_finalizer_flag() {
        let mut f = make_fn(HirBlock::new(vec![], sp()));
        f.is_native = true;
        f.uses_arena_finalizers = true;
        let mut prog = HirProgram::new();
        prog.push_function(f);
        compute(&mut prog);
        assert!(!prog.functions[0].uses_arena_finalizers);
        assert!(!prog.uses_arena);
    }

    /// The answer is rewritten on every run, not accumulated: a body whose arena
    /// allocation was removed between two runs must read clear the second time.
    #[test]
    fn test_arena_usage_recompute_clears_a_stale_flag() {
        let mut prog = HirProgram::new();
        prog.push_function(function_with(vec![arena_stmt(None)]));
        compute(&mut prog);
        prog.functions[0].body = HirBlock::new(vec![return_zero()], sp());
        compute(&mut prog);
        assert!(!prog.functions[0].uses_arena);
        assert!(!prog.uses_arena);
    }
}
