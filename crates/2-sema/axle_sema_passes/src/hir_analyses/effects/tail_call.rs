//! Tail-call analysis — stamps `effect.tail_position` on every `Call`:
//! `Tail` when it occurs directly as the payload of a `Return` statement, its
//! arguments are all by-value scalars or this function's own read-only
//! parameters passed on whole, AND it cannot raise, so codegen puts the LLVM
//! `tail` qualifier on its call site, and `No` everywhere else. The sole writer
//! of the stamp.
//!
//! The detector is intentionally conservative:
//!
//!   * Only `Return(Some(Call(_)))` is recognised. The block walker
//!     descends into `If`, `While`, `DoWhile`, `ForOf` and `TryCatch`
//!     bodies so a return nested inside those still gets picked up; a
//!     counted `ForLoop` and a nested `Block` are not descended.
//!   * Every argument must be a by-value scalar, or the function's own read-only
//!     parameter handed on as the storage it was given
//!     (`HirCallExpr::argument_reaches`: `read_only_forwarding`'s stamp, kept
//!     only while the argument still is that parameter). Passing a pointer into
//!     a caller alloca through a `tail` call lets LLVM deallocate that alloca
//!     before the jump, so the callee's first stack push clobbers the bytes; a
//!     read-only parameter's storage belongs to the caller's caller, which the
//!     jump does not release.
//!   * The call must leave no exception to check for: the check, and the failure
//!     record a raising callee is handed, both live in this frame. `may_throw`
//!     answers for a named callee; a value of the C ABI cannot leave one, and a
//!     closure or a trait slot may.
//!   * Every gate is asked here, so codegen marks each stamped site
//!     unconditionally.
//!   * The implicit-tail-result case (a block whose `result`
//!     expression is a call when the block sits at the function
//!     tail) is **not** tagged here. Generalising to it requires a
//!     position-aware walker that lands with the TCE rewriter.
//!
//! Codegen treats the qualifier as a hint that permits (but doesn't
//! force) tail-call optimisation. The strict `musttail` variant
//! requires matching ABIs and stack-frame discipline the frontend
//! does not verify, so it is the TCE rewriter's responsibility.
//!
//! Every returned call the walk reaches files one decision-journal line: the
//! rule that allowed the qualifier, or what refused it ([`verdict`],
//! [`journal`]). The two schedule rows that run the walk file under
//! their own names, the later one being the verdict of the rewritten bodies.

use std::mem;

use axle_hir_core::verdict::TailPosition;

use axle_hir::expr::{HirCallExpr, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::{HirBlock, HirElse, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_facts::call::resolve::{resolve_target, CtorIndex};

use super::may_throw;

use verdict::{Raises, TailSite, TailVerdict};

mod journal;
#[cfg(test)]
mod journal_tests;
mod verdict;

/// The schedule row that first runs the walk, shared with the journal lines
/// it files.
pub(crate) const FIRST_ROUND: &str = "tail_call";

/// The schedule row that runs it again over the bodies the fault and
/// accessor rewrites rebuilt, shared with the journal lines it files.
pub(crate) const AFTER_REWRITES: &str = "tail_call_post_fault";

/// Stamp `effect.tail_position` on every call: `Tail` for a recognised site,
/// `No` for every other. Stamped both ways, so a rerun after the
/// analyses-phase rewrites clears a `Tail` from a call whose shape the rewrite changed.
///
/// The fact lives on the call it describes. A table keyed by node id would
/// lose every call a rewrite re-minted, which is what made the second run
/// necessary in the first place.
pub(crate) fn compute(program: &mut HirProgram) {
    stamp(program, FIRST_ROUND);
}

/// The second run of [`compute`], filed under the row that schedules it.
pub(crate) fn compute_after_rewrites(program: &mut HirProgram) {
    stamp(program, AFTER_REWRITES);
}

fn stamp(program: &mut HirProgram, pass: &'static str) {
    for f in program.functions.iter_mut() {
        ClearTails.visit_block(&mut f.body);
    }
    let ctors = CtorIndex::build(program);
    for index in 0..program.functions.len() {
        if !program.functions[index].holds_a_body() {
            continue;
        }

        // The body is walked apart from the program so the walk can read the
        // function's parameters and its callees while it stamps the body.
        let mut body = mem::take(&mut program.functions[index].body);
        TailMarker {
            pass,
            program,
            ctors: &ctors,
            function: &program.functions[index],
        }
        .mark_block(&mut body);
        program.functions[index].body = body;
    }
}

/// Resets every call's tail stamp to `No`.
struct ClearTails;

impl HirVisitMut for ClearTails {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let HirExprKind::Call(call) = &mut expr.kind {
            call.effect.set_tail_position(TailPosition::No);
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// The walk over one function's body, with the row and function its journal
/// lines are filed under.
struct TailMarker<'a> {
    pass: &'static str,
    /// The program the callees are read in.
    program: &'a HirProgram,
    /// The constructor each class runs, for resolving a callee.
    ctors: &'a CtorIndex,
    /// The function whose body is walked, taken out of it. An argument that
    /// passes on one of its read-only parameters holds storage of the caller's
    /// caller.
    function: &'a HirFunction,
}

impl TailMarker<'_> {
    /// Mark the tail calls of a block and recurse into nested structured
    /// control flow. Doesn't differentiate "this block is at the function tail":
    /// the qualifier is a hint LLVM may ignore, and codegen may place stores
    /// between the call and the `ret`.
    fn mark_block(&self, block: &mut HirBlock) {
        for stmt in &mut block.stmts {
            self.mark_stmt(stmt);
        }
    }

    fn mark_stmt(&self, stmt: &mut HirStmt) {
        match &mut stmt.kind {
            HirStmtKind::Return(Some(expr)) => self.mark_returned(expr),
            HirStmtKind::If(branch) => {
                self.mark_block(&mut branch.then_block);
                match &mut branch.else_arm {
                    Some(HirElse::Block(else_block)) => self.mark_block(else_block),
                    Some(HirElse::ElseIf(else_if)) => self.mark_stmt(else_if),
                    None => {}
                }
            }
            HirStmtKind::While(looped) => self.mark_block(&mut looped.body),
            HirStmtKind::DoWhile(looped) => self.mark_block(&mut looped.body),
            HirStmtKind::ForOf(looped) => self.mark_block(&mut looped.body),
            HirStmtKind::TryCatch(attempt) => {
                self.mark_block(&mut attempt.try_block);
                for c in &mut attempt.catches {
                    self.mark_block(&mut c.body);
                }
                if let Some(fb) = &mut attempt.finally_block {
                    self.mark_block(fb);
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
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
    }

    /// Stamp the value of a `return` when it is a call the verdict allows, and
    /// file the verdict either way.
    fn mark_returned(&self, value: &mut HirExpr) {
        let node = value.id;
        let HirExprKind::Call(call) = &mut value.kind else {
            return;
        };
        let verdict = TailVerdict::of(call, self.raises(call), |param| {
            self.function.takes_read_only_address(param)
        });
        match verdict {
            TailVerdict::Tail | TailVerdict::TailForwarding => {
                call.effect.set_tail_position(TailPosition::Tail);
            }
            TailVerdict::Refused(_) => {}
        }
        verdict.file(TailSite {
            pass: self.pass,
            function: self.function.id,
            call: node,
        });
    }

    /// Whether `call` may leave an exception to check for.
    fn raises(&self, call: &HirCallExpr) -> Raises {
        let edge = resolve_target(self.program, self.ctors, &call.target);
        match may_throw::leaves_a_check(self.program, &edge) {
            true => Raises::Maybe,
            false => Raises::Never,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{ParamPassing, ReadOnlyArgSource};

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter, HirProgram};
    use axle_hir::stmt::{
        HirBlock, HirCatchClause, HirDoWhileStmt, HirElse, HirForLoopStmt, HirIfStmt, HirStmt,
        HirStmtKind, HirTryCatchStmt, HirWhileStmt,
    };
    use axle_hir::visitor::{walk_hir_expr, HirVisit};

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

    /// The ids of every call `compute` stamped `Tail`.
    fn tail_ids(p: &HirProgram) -> HashSet<HirNodeId> {
        struct Tails {
            ids: HashSet<HirNodeId>,
        }
        impl HirVisit for Tails {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(c) = &e.kind {
                    if c.effect.tail_position == TailPosition::Tail {
                        self.ids.insert(e.id);
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut tails = Tails {
            ids: HashSet::new(),
        };
        for f in &p.functions {
            HirVisit::visit_block(&mut tails, &f.body);
        }
        tails.ids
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
        assert!(tail_ids(&p).contains(&HirNodeId::new(42)));
    }

    #[test]
    fn return_of_literal_is_not_tail() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![HirStmt::new(
            HirStmtKind::Return(Some(lit(7))),
            Span::dummy(),
        )]));
        compute(&mut p);
        assert!(tail_ids(&p).is_empty());
    }

    #[test]
    fn bare_return_does_not_pollute_set() {
        let mut p = HirProgram::new();
        p.push_function(fn_with_body(vec![HirStmt::new(
            HirStmtKind::Return(None),
            Span::dummy(),
        )]));
        compute(&mut p);
        assert!(tail_ids(&p).is_empty());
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
        assert_eq!(tail_ids(&p).len(), 1);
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
        tail_ids(p).contains(&HirNodeId::new(id))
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

    const FORWARDED_PARAM: ParamId = ParamId::new(0);
    const OTHER_PARAM: ParamId = ParamId::new(1);

    /// A struct-typed read of the parameter `param`: the shape a forwarded
    /// argument has, which the scalar gate alone refuses.
    fn struct_param(id: u32, param: ParamId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::User(TypeId::new(1)),
            HirExprKind::Param(param),
        )
    }

    /// `return callee(<struct parameter>)` in a function whose parameter 0 is
    /// taken as `passing`, the call stamped to forward `stamped`.
    fn forwarding_program(passing: ParamPassing, stamped: ParamId) -> HirProgram {
        let mut call = call_with_args(42, vec![struct_param(1, FORWARDED_PARAM)]);
        if let HirExprKind::Call(c) = &mut call.kind {
            c.effect
                .set_read_only_arg_sources(vec![ReadOnlyArgSource::CallersIncomingCopy(stamped)]);
        }
        let mut function = fn_with_body(vec![return_stmt(call)]);
        let mut param = HirParameter {
            id: FORWARDED_PARAM,
            ..Default::default()
        };
        param.set_passing(passing);
        function.params.push(param);
        let mut p = HirProgram::new();
        p.push_function(function);
        p
    }

    /// The caller's own read-only parameter, passed on, is storage of the
    /// caller's caller: the jump does not release it.
    #[test]
    fn test_tail_call_forwarded_read_only_parameter_is_tagged() {
        let mut p = forwarding_program(ParamPassing::ByReadOnlyAddress, FORWARDED_PARAM);
        compute(&mut p);
        assert!(is_tagged(&p, 42));
    }

    /// Without the stamp the same argument is a copy in this frame.
    #[test]
    fn test_tail_call_unstamped_struct_parameter_is_not_tagged() {
        let mut p = HirProgram::new();
        let call = call_with_args(42, vec![struct_param(1, FORWARDED_PARAM)]);
        p.push_function(fn_with_body(vec![return_stmt(call)]));
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    /// A stamp naming another parameter does not describe this argument.
    #[test]
    fn test_tail_call_stamp_for_another_parameter_is_not_tagged() {
        let mut p = forwarding_program(ParamPassing::ByReadOnlyAddress, OTHER_PARAM);
        compute(&mut p);
        assert!(!is_tagged(&p, 42));
    }

    /// A parameter passed by value is a slot of this frame whatever the stamp says.
    #[test]
    fn test_tail_call_forwarded_by_value_parameter_is_not_tagged() {
        let mut p = forwarding_program(ParamPassing::ByValue, FORWARDED_PARAM);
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

    /// Over the real pipeline, a `return f(x)` with scalar arguments is
    /// stamped `Tail` on the call itself, and a call used in an expression is
    /// not: the stamp survives the rewrites that re-mint node ids, since it
    /// travels with the call.
    #[test]
    fn test_compute_pipeline_stamps_the_returned_calls() {
        let src = "@inline(never)
fn leaf(n : i64) : i64 { return n + 1; }
@inline(never)
fn middle(n : i64) : i64 {
    if (n > 3) {
        return leaf(n);
    }
    return leaf(n * 2) + 1;
}
fn main() : i32 { return middle(4) as i32; }
";
        let program = crate::tests::analyze_code(src).expect("the fixture compiles");
        let middle = program
            .functions
            .iter()
            .find(|f| f.name == "middle")
            .expect("the fixture declares `middle`");
        let mut tails = Vec::new();
        struct Calls<'a> {
            stamps: &'a mut Vec<TailPosition>,
        }
        impl HirVisit for Calls<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(c) = &e.kind {
                    self.stamps.push(c.effect.tail_position);
                }
                walk_hir_expr(self, e);
            }
        }
        HirVisit::visit_block(&mut Calls { stamps: &mut tails }, &middle.body);
        assert!(tails.contains(&TailPosition::Tail), "{tails:?}");
        assert!(tails.contains(&TailPosition::No), "{tails:?}");
    }
}
