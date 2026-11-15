//! Tail-call analysis — collects every `Call` expression that occurs
//! directly as the payload of a `Return` statement AND whose arguments
//! are all by-value scalars, so codegen can stamp the LLVM `tail`
//! qualifier on its call site.
//!
//! The detector is intentionally conservative:
//!
//!   * Only `Return(Some(Call(_)))` is recognised. The block walker
//!     descends into `Block` / `If` / `While` / loop bodies so a
//!     return nested inside structured control flow still gets
//!     picked up.
//!   * Every argument's HIR type must be a by-value scalar. Passing
//!     a pointer into a caller alloca through a `tail` call lets LLVM
//!     deallocate that alloca before the jump — the callee's first
//!     stack push then clobbers the bytes. This gate is checked here
//!     so the set only holds sites codegen can stamp unconditionally.
//!   * The implicit-tail-result case (a block whose `result`
//!     expression is a call when the block sits at the function
//!     tail) is **not** tagged here. Generalising to it requires a
//!     position-aware walker that lands with the TCE rewriter.
//!
//! Codegen treats the qualifier as a hint that permits (but doesn't
//! force) tail-call optimisation. The strict `musttail` variant
//! requires matching ABIs and stack-frame discipline the frontend
//! does not verify, so it is the TCE rewriter's responsibility.

use std::collections::HashSet;

use axle_hir::{HirBlock, HirCallExpr, HirExprKind, HirNodeId, HirProgram, HirStmt, HirStmtKind};

/// Walk every function and publish `program.tail_call_sites`. The publish
/// replaces the set, so a repeated run cannot accumulate stale ids.
pub(crate) fn compute(program: &mut HirProgram) {
    let mut sites: HashSet<HirNodeId> = HashSet::new();
    for f in program.iter_user_functions() {
        scan_block(&f.body, &mut sites);
    }
    program.set_tail_call_sites(sites);
}

/// Scan a block for `Return(Some(Call(_)))` and recurse into nested
/// structured control flow. Doesn't differentiate "this block is at
/// the function tail"; any return-of-call is still a tail call from
/// LLVM's point of view because `ret <call>` is the next instruction.
fn scan_block(block: &HirBlock, out: &mut HashSet<HirNodeId>) {
    for stmt in &block.stmts {
        scan_stmt(stmt, out);
    }
}

fn scan_stmt(stmt: &HirStmt, out: &mut HashSet<HirNodeId>) {
    match &stmt.kind {
        HirStmtKind::Return(Some(expr)) => {
            if let HirExprKind::Call(call) = &expr.kind {
                if args_are_by_value_scalar(call) {
                    out.insert(expr.id);
                }
            }
        }
        HirStmtKind::If(stmt) => {
            scan_block(&stmt.then_block, out);
            if let Some(else_block) = stmt.else_block() {
                scan_block(else_block, out);
            }
            if let Some(else_if) = stmt.else_if() {
                scan_stmt(else_if, out);
            }
        }
        HirStmtKind::While(stmt) => scan_block(&stmt.body, out),
        HirStmtKind::DoWhile(stmt) => scan_block(&stmt.body, out),
        HirStmtKind::ForOf(stmt) => scan_block(&stmt.body, out),
        HirStmtKind::TryCatch(stmt) => {
            scan_block(&stmt.try_block, out);
            for c in &stmt.catches {
                scan_block(&c.body, out);
            }
            if let Some(fb) = &stmt.finally_block {
                scan_block(fb, out);
            }
        }
        // The remaining statement kinds are not descended into: a `return f()`
        // nested inside a `ForLoop` / `Block` … body stays untagged (the
        // position-aware TCE walker generalises that). Enumerated (no wildcard)
        // so a new `HirStmtKind` breaks compilation instead of being dropped.
        HirStmtKind::Return(None)
        | HirStmtKind::VariableDecl(_)
        | HirStmtKind::Expression(_)
        | HirStmtKind::ForLoop(_)
        | HirStmtKind::Break
        | HirStmtKind::Continue
        | HirStmtKind::Throw(_)
        | HirStmtKind::Synchronized(_)
        | HirStmtKind::Defer(_)
        | HirStmtKind::Free(_)
        | HirStmtKind::FreeArray { .. }
        | HirStmtKind::ReclaimSlot { .. }
        | HirStmtKind::StringFree(_)
        | HirStmtKind::MutexDestroy(_)
        | HirStmtKind::CloseStdlibHandle { .. }
        | HirStmtKind::CancelFutureHandle { .. }
        | HirStmtKind::StackDtor { .. }
        | HirStmtKind::DropOwnedObject { .. }
        | HirStmtKind::DropTraitObject { .. }
        | HirStmtKind::DropEnumPayload { .. }
        | HirStmtKind::DropArray { .. }
        | HirStmtKind::DropClosureEnv { .. }
        | HirStmtKind::SuperCall(_)
        | HirStmtKind::Block(_)
        | HirStmtKind::ArrayFill(_)
        | HirStmtKind::ArrayCopy(_)
        | HirStmtKind::ArrayMove(_)
        | HirStmtKind::NestedItem(_)
        | HirStmtKind::Error => {}
    }
}

/// `true` when every argument's HIR type is a by-value scalar.
/// Passing a pointer into a caller alloca through a `tail` call
/// violates LLVM's contract: the caller's allocas may be freed
/// before the jump, and the callee's first stack push clobbers the
/// bytes. Refuse the qualifier whenever any argument is pointer-shaped.
fn args_are_by_value_scalar(call: &HirCallExpr) -> bool {
    call.args.iter().all(|a| a.ty.is_by_value_scalar())
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirCatchClause, HirDoWhileStmt, HirElse,
        HirExpr, HirExprKind, HirForLoopStmt, HirFunction, HirIfStmt, HirNodeId, HirProgram,
        HirStmt, HirStmtKind, HirTryCatchStmt, HirType, HirWhileStmt, LocalId, TypeId,
    };

    use super::*;

    fn lit(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        )
    }

    fn call(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn fn_with_body(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::I32,
            body: HirBlock::new(stmts, Span::dummy()),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    #[test]
    fn return_of_call_is_tail() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![HirStmt::new(
            HirStmtKind::Return(Some(call(42))),
            Span::dummy(),
        )]));
        compute(&mut p);
        assert!(p.tail_call_sites.contains(&HirNodeId::new(42)));
    }

    #[test]
    fn return_of_literal_is_not_tail() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![HirStmt::new(
            HirStmtKind::Return(Some(lit(7))),
            Span::dummy(),
        )]));
        compute(&mut p);
        assert!(p.tail_call_sites.is_empty());
    }

    #[test]
    fn bare_return_does_not_pollute_set() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![HirStmt::new(
            HirStmtKind::Return(None),
            Span::dummy(),
        )]));
        compute(&mut p);
        assert!(p.tail_call_sites.is_empty());
    }

    #[test]
    fn idempotent_recompute() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![HirStmt::new(
            HirStmtKind::Return(Some(call(42))),
            Span::dummy(),
        )]));
        compute(&mut p);
        compute(&mut p);
        assert_eq!(p.tail_call_sites.len(), 1);
    }

    fn typed(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            ty,
            HirExprKind::IntLiteral(0),
        )
    }

    /// A pointer-shaped operand: the only argument kind a `tail` site may not carry.
    fn pointer_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::Ptr(None),
            HirExprKind::Local(LocalId::new(0)),
        )
    }

    fn call_with_args(id: u32, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn return_stmt(value: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(value)), Span::dummy())
    }

    fn bool_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        )
    }

    fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    fn is_tagged(p: &HirProgram, id: u32) -> bool {
        p.tail_call_sites.contains(&HirNodeId::new(id))
    }

    #[test]
    fn test_tail_call_all_scalar_arguments_is_tagged() {
        let mut p = HirProgram::new();
        let args = vec![typed(1, HirType::I64), typed(2, HirType::U8)];
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(42, args))]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_pointer_argument_is_not_tagged() {
        let mut p = HirProgram::new();
        let args = vec![pointer_local(1)];
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(42, args))]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    /// One pointer-shaped operand refuses the whole site: the callee's first
    /// stack push may still clobber bytes the caller's alloca holds.
    #[test]
    fn test_tail_call_one_pointer_among_scalars_refuses_the_site() {
        let mut p = HirProgram::new();
        let args = vec![typed(1, HirType::I64), pointer_local(2)];
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(42, args))]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_return_inside_a_while_body_is_tagged() {
        let looping = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_expr(),
                body: block_of(vec![return_stmt(call_with_args(42, vec![]))]),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![looping]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_return_inside_an_else_block_is_tagged() {
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: block_of(vec![]),
                else_arm: Some(HirElse::Block(block_of(vec![return_stmt(call_with_args(
                    42,
                    vec![],
                ))]))),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![branch]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    /// The `else if` chain is followed through its nested `if`, not dropped
    /// because it is not a block.
    #[test]
    fn test_tail_call_return_inside_an_else_if_arm_is_tagged() {
        let nested = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: block_of(vec![return_stmt(call_with_args(42, vec![]))]),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: block_of(vec![]),
                else_arm: Some(HirElse::ElseIf(Box::new(nested))),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![branch]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    /// This walker does not descend into a counted `for`. A return there is left
    /// untagged rather than tagged by a rule that does not see its position.
    #[test]
    fn test_tail_call_return_inside_a_counted_for_is_not_descended() {
        let counted = HirStmt::new(
            HirStmtKind::ForLoop(HirForLoopStmt {
                init: None,
                condition: None,
                update: None,
                body: block_of(vec![return_stmt(call_with_args(42, vec![]))]),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![counted]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_every_function_contributes_its_sites() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(42, vec![]))]));
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(43, vec![]))]));
        compute(&mut p);
        assert!(is_tagged(&p, 42) && is_tagged(&p, 43));
    }

    fn float_argument(id: u32) -> HirExpr {
        typed(id, HirType::F64)
    }

    fn user_struct_argument(id: u32) -> HirExpr {
        typed(id, HirType::User(TypeId::new(1)))
    }

    /// Floats are by-value scalars: a call passing only them is a valid `tail` site.
    #[test]
    fn test_tail_call_float_arguments_are_tagged() {
        let args = vec![float_argument(1), float_argument(2)];
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(42, args))]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    /// A user struct is passed by address under the ABI and never a by-value
    /// scalar, so one such operand refuses the site even beside a scalar.
    #[test]
    fn test_tail_call_user_struct_argument_is_not_tagged() {
        let args = vec![typed(1, HirType::I64), user_struct_argument(2)];
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![return_stmt(call_with_args(42, args))]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_return_inside_a_do_while_body_is_tagged() {
        let looping = HirStmt::new(
            HirStmtKind::DoWhile(HirDoWhileStmt {
                body: block_of(vec![return_stmt(call_with_args(42, vec![]))]),
                condition: bool_expr(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![looping]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    fn catch_clause(body: HirBlock) -> HirCatchClause {
        HirCatchClause {
            exception_types: Vec::new(),
            variable: LocalId::new(0),
            variable_name: "e".into(),
            body,
            span: Span::dummy(),
            frame_field: None,
            binding_owned: false,
        }
    }

    fn try_stmt(
        try_block: HirBlock,
        catches: Vec<HirCatchClause>,
        finally_block: Option<HirBlock>,
    ) -> HirStmt {
        HirStmt::new(
            HirStmtKind::TryCatch(HirTryCatchStmt {
                try_block,
                catches,
                finally_block,
                rethrow: Default::default(),
            }),
            Span::dummy(),
        )
    }

    /// The try block is a structured region the walker descends into.
    #[test]
    fn test_tail_call_return_inside_a_try_block_is_tagged() {
        let guarded = try_stmt(
            block_of(vec![return_stmt(call_with_args(42, vec![]))]),
            Vec::new(),
            None,
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![guarded]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_return_inside_a_catch_body_is_tagged() {
        let handler = catch_clause(block_of(vec![return_stmt(call_with_args(42, vec![]))]));
        let guarded = try_stmt(block_of(vec![]), vec![handler], None);
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![guarded]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    #[test]
    fn test_tail_call_return_inside_a_finally_block_is_tagged() {
        let cleanup = block_of(vec![return_stmt(call_with_args(42, vec![]))]);
        let guarded = try_stmt(block_of(vec![]), Vec::new(), Some(cleanup));
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![guarded]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    /// A plain nested block is not on the walker's list of descended statements:
    /// its return stays untagged, the documented limit of the position-blind scan.
    #[test]
    fn test_tail_call_return_inside_a_nested_block_statement_is_not_tagged() {
        let nested = HirStmt::new(
            HirStmtKind::Block(block_of(vec![return_stmt(call_with_args(42, vec![]))])),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![nested]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    /// The argument gate applies at every depth: a pointer operand refuses a site
    /// the walker reached through a loop.
    #[test]
    fn test_tail_call_pointer_argument_inside_a_while_body_is_not_tagged() {
        let looping = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: bool_expr(),
                body: block_of(vec![return_stmt(call_with_args(
                    42,
                    vec![pointer_local(1)],
                ))]),
                bounds_prechecks: Vec::new(),
                meta: Default::default(),
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![looping]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    /// An `if` whose then-block holds a further `if`: the scan recurses through
    /// both, not only the outermost structured statement.
    #[test]
    fn test_tail_call_return_inside_a_nested_if_then_block_is_tagged() {
        let inner = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: block_of(vec![return_stmt(call_with_args(42, vec![]))]),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let outer = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: bool_expr(),
                then_block: block_of(vec![inner]),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![outer]));
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }
}
