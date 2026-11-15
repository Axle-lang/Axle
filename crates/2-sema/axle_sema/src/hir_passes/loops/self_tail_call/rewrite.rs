//! The mutating half of the self-tail-recursion → loop transform.
//!
//! [`Tre`] carries the fresh-id sources and the parameter → shadow-local
//! map, and exposes the two rewrites the driver in [`super`] runs in
//! order: [`Tre::swap_params`] rewrites every `Param(i)` read/write in the
//! body to its shadow `Local`, and [`Tre::expand_block`] turns each
//! rewritable tail self-return into the simultaneous-update + `continue`
//! sequence that loops instead of recursing.
//!
//! Entry invariant: the driver has already proved the function eligible
//! (free/static, shadowable params, terminating body, ≥1 rewritable
//! site).
//! Exit invariant: the body reads its parameters only through shadow
//! locals, and every top-level / `if`-nested tail self-return has become
//! `let t_k = arg_k; … shadow_k = t_k; … continue;`.

use std::collections::HashMap;

use axle_ast::Mutability;
use axle_diagnostics::{Span, SyntheticReason};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_lvalue_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirAssignExpr, HirBlock, HirCallTarget, HirElse, HirExpr, HirExprKind, HirIfStmt,
    HirLValue, HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, NodeBuilder,
    NodeIdAllocator, ParamId,
};

use crate::hir_passes::LocalMinter;

/// Mutating context for one function's TRE rewrite.
pub(super) struct Tre<'a> {
    pub ids: &'a mut NodeIdAllocator,
    /// Detached `tre.tmp` minter — seeded past the shadows `prepare_shadows`
    /// already appended, and drained onto `f.locals` after the walk.
    pub minter: LocalMinter,
    /// Shadow local per parameter position (`shadows[k]` shadows the
    /// `k`-th parameter). Indexed by the tail-call argument position.
    pub shadows: Vec<LocalId>,
    /// `ParamId` → shadow `LocalId`, for the read/write swap.
    pub map: HashMap<ParamId, LocalId>,
}

impl NodeBuilder for Tre<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl Tre<'_> {
    /// Register a fresh `Alloca`-backed temporary of type `ty` and return
    /// its id (see [`crate::hir_passes::LocalMinter`]).
    fn fresh_local(&mut self, ty: &HirType, span: Span) -> LocalId {
        self.minter
            .fresh(|_| "tre.tmp".to_string(), ty.clone(), span)
    }

    /// Replace every `Param` read / write whose id is in [`Self::map`]
    /// with its shadow `Local`, in place across the whole block.
    pub(super) fn swap_params(&mut self, body: &mut HirBlock) {
        let mut swap = ParamSwap { map: &self.map };
        swap.visit_block(body);
    }

    /// Expand the rewritable tail self-returns in `stmts`, returning the
    /// rebuilt statement list. Recurses through `If` branches only — a
    /// tail self-return inside a loop / `try` / `Block` is left as a real
    /// call (its `continue` would target the wrong construct, or skip
    /// finalisation), so those statement kinds are re-emitted verbatim.
    pub(super) fn expand_block(
        &mut self,
        stmts: Vec<HirStmt>,
        self_id: FunctionId,
        arity: usize,
    ) -> Vec<HirStmt> {
        let mut out = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            self.expand_stmt(stmt, self_id, arity, &mut out);
        }
        out
    }

    fn expand_stmt(
        &mut self,
        stmt: HirStmt,
        self_id: FunctionId,
        arity: usize,
        out: &mut Vec<HirStmt>,
    ) {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::Return(Some(e)) if is_tail_self(&e, self_id, arity) => {
                // `e.kind` is a self `Call` (checked by `is_tail_self`);
                // route its args through the simultaneous-update sequence.
                if let HirExprKind::Call(call) = e.kind {
                    self.emit_continue_seq(call.args, span, out);
                }
            }
            HirStmtKind::If(ifs) => out.push(HirStmt::new(
                HirStmtKind::If(self.expand_if(ifs, self_id, arity)),
                span,
            )),
            // Every other statement (including a non-tail `Return`, a
            // self-call nested in a loop / try / block) is re-emitted
            // unchanged. Enumerated with no wildcard so a new
            // `HirStmtKind` breaks the build until it is classified.
            k @ (HirStmtKind::Return(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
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
            | HirStmtKind::Error) => out.push(HirStmt::new(k, span)),
        }
    }

    /// Recurse the expansion into an `if`'s branches — the only structured
    /// statement a `continue` for the synthesised `while(true)` may sit
    /// inside without changing its target.
    fn expand_if(&mut self, ifs: HirIfStmt, self_id: FunctionId, arity: usize) -> HirIfStmt {
        let then_block = self.expand_inner(ifs.then_block, self_id, arity);
        let else_arm = ifs.else_arm.map(|arm| match arm {
            HirElse::Block(b) => HirElse::Block(self.expand_inner(b, self_id, arity)),
            HirElse::ElseIf(s) => {
                HirElse::ElseIf(Box::new(self.expand_else_if(*s, self_id, arity)))
            }
        });
        HirIfStmt {
            condition: ifs.condition,
            then_block,
            else_arm,
        }
    }

    /// The `else if` chain link is itself an `if` statement; recurse into
    /// it. Any other shape (defensive — the parser only ever produces an
    /// `if` here) is left verbatim, enumerated with no wildcard so a new
    /// `HirStmtKind` forces a decision.
    fn expand_else_if(&mut self, s: HirStmt, self_id: FunctionId, arity: usize) -> HirStmt {
        let span = s.span;
        match s.kind {
            HirStmtKind::If(inner) => {
                HirStmt::new(HirStmtKind::If(self.expand_if(inner, self_id, arity)), span)
            }
            k @ (HirStmtKind::Return(_)
            | HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::Throw(_)
            | HirStmtKind::TryCatch(_)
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
            | HirStmtKind::Error) => HirStmt::new(k, span),
        }
    }

    fn expand_inner(&mut self, block: HirBlock, self_id: FunctionId, arity: usize) -> HirBlock {
        let span = block.span;
        let stmts = self.expand_block(block.stmts, self_id, arity);
        HirBlock {
            stmts,
            result: block.result,
            span,
        }
    }

    /// `let t_k = arg_k; … shadow_k = t_k; … continue;` — evaluate every
    /// new argument into a temp first (reading the *old* shadow values),
    /// then commit, so interdependent updates (`fact(n-1, acc*n)`) stay
    /// simultaneous.
    fn emit_continue_seq(&mut self, args: Vec<HirExpr>, span: Span, out: &mut Vec<HirStmt>) {
        let syn = Span::inherited_from(span, SyntheticReason::TailCallElim);
        let mut commits: Vec<(LocalId, LocalId, HirType)> = Vec::with_capacity(args.len());
        for (k, arg) in args.into_iter().enumerate() {
            let ty = arg.ty.clone();
            let temp = self.fresh_local(&ty, syn);
            out.push(var_decl(temp, &ty, arg, syn));
            commits.push((self.shadows[k], temp, ty));
        }
        for (shadow, temp, ty) in commits {
            let value = self.local_ref(temp, &ty, syn);
            out.push(self.assign(shadow, value, syn));
        }
        out.push(HirStmt::new(HirStmtKind::Continue, syn));
    }

    fn assign(&mut self, target: LocalId, value: HirExpr, span: Span) -> HirStmt {
        let assign = self.build_expr(
            span,
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(target),
                value: Box::new(value),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), span)
    }

    fn local_ref(&mut self, id: LocalId, ty: &HirType, span: Span) -> HirExpr {
        self.build_expr(span, ty.clone(), HirExprKind::Local(id))
    }
}

/// Build `let tre.tmp = <init>;` for a tail-call argument temporary
/// (stateless — the temporary id is minted by the caller).
fn var_decl(local: LocalId, ty: &HirType, init: HirExpr, span: Span) -> HirStmt {
    HirStmt::new(
        HirStmtKind::VariableDecl(HirVariableDecl {
            local,
            name: "tre.tmp".to_string(),
            ty: ty.clone(),
            init: Some(init),
            mutability: Mutability::Mutable,
        }),
        span,
    )
}

/// `true` when `e` is a direct call to `self_id` with exactly `arity`
/// arguments — the shape a tail `return` may loop instead of recurse.
pub(super) fn is_tail_self(e: &HirExpr, self_id: FunctionId, arity: usize) -> bool {
    if let HirExprKind::Call(call) = &e.kind {
        if let HirCallTarget::Function(id) = call.target {
            return id == self_id && call.args.len() == arity;
        }
    }
    false
}

/// Visitor that swaps `Param` for its shadow `Local` everywhere.
struct ParamSwap<'m> {
    map: &'m HashMap<ParamId, LocalId>,
}

impl HirVisitMut for ParamSwap<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Param(p) = expr.kind {
            if let Some(local) = self.map.get(&p) {
                expr.kind = HirExprKind::Local(*local);
                return;
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Param(p) = lvalue {
            if let Some(local) = self.map.get(p) {
                *lvalue = HirLValue::Local(*local);
                return;
            }
        }
        walk_hir_lvalue_mut(self, lvalue);
    }
}
