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

use axle_hir::{HirBlock, HirCallExpr, HirExprKind, HirNodeId, HirProgram, HirStmtKind};

/// Walk every function and populate `program.tail_call_sites`.
/// Idempotent: clears the set first so repeated runs don't
/// accumulate stale ids.
pub(crate) fn compute(program: &mut HirProgram) {
    program.tail_call_sites.clear();
    let mut sites: std::collections::HashSet<HirNodeId> = std::collections::HashSet::new();
    for f in program.iter_user_functions() {
        scan_block(&f.body, &mut sites);
    }
    program.tail_call_sites = sites;
}

/// Scan a block for `Return(Some(Call(_)))` and recurse into nested
/// structured control flow. Doesn't differentiate "this block is at
/// the function tail"; any return-of-call is still a tail call from
/// LLVM's point of view because `ret <call>` is the next instruction.
fn scan_block(block: &HirBlock, out: &mut std::collections::HashSet<HirNodeId>) {
    for stmt in &block.stmts {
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
                    if let HirStmtKind::If(_) = &else_if.kind {
                        // Wrap in a single-stmt block reuse path.
                        let nested = HirBlock::new(vec![else_if.clone()], else_if.span);
                        scan_block(&nested, out);
                    }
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
            // The remaining statement kinds are not descended into by
            // this conservative pass — a `return f()` nested inside a
            // `ForLoop` / `Block` / … body stays untagged
            // (the position-aware TCE walker is the one that
            // generalises that case). Enumerated explicitly (no
            // wildcard) so a new `HirStmtKind` breaks compilation here
            // instead of being silently dropped.
            HirStmtKind::Return(None)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryResources(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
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
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType,
    };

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
}
