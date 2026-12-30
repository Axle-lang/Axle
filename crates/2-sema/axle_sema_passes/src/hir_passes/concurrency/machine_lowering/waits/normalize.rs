//! Await normalisation — hoist each eager-position `await` to its own statement.
//!
//! After this pass a machine's eager awaits read
//!
//! ```text
//! let __awN : T = await <future-expr>;
//! ```
//!
//! and every use site reads `__awN`. What the source evaluates before a hoisted
//! await still runs before it ([`super::operand_order`]). A choice one of whose
//! branches waits becomes the `if`s it means ([`super::waiting_choices`]), and
//! they are normalised in turn. The positions the walk does not descend (a
//! `Compound` value, a `match` guard, a `spawn` operand) keep their await inline,
//! where codegen lowers it.

use std::mem;

use axle_common::Mutability;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::{
    machine_await_temp_name, machine_choice_temp_name, machine_operand_temp_name,
};
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirAssignExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::query::BindingWrites;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor;
use axle_hir::visitor::{walk_stmt_rewrite, HirStmtRewrite};

use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use crate::hir_passes::LocalMinter;

use super::super::synth;
use super::operand_order::{eager_operands_mut, place_operands_mut, BeforeAWait};
use super::waiting_choices::{ArmBinders, Choices, Slot, Yield};

/// Hoist every await in `f`'s body into its own declaration
/// statement, registering the `__awN` temporaries in `f.locals`.
pub(in super::super) fn run(f: &mut HirFunction, ids: &mut NodeIdAllocator) {
    // A tail-expression body result is an implicit return — make it
    // explicit so the segmenter and the DONE-store rewrite see every
    // exit as a `Return` statement.
    if let Some(result) = f.body.result.take() {
        let span = result.span;
        f.body
            .stmts
            .push(HirStmt::new(HirStmtKind::Return(Some(*result)), span));
    }
    let address_taken = addr_taken::collect(&f.body);
    // The minter seeds its checked id counter once (O(1) per fresh temp) and
    // buffers the `__awN` temporaries; they append onto `f.locals` after the
    // walk, so no live-table rescan happens per mint.
    let mut hoister = Hoister {
        ids,
        minter: LocalMinter::for_function(f),
        address_taken,
        binders: ArmBinders::of(f),
    };
    hoister.rewrite_block(&mut f.body);
    hoister.minter.commit_to(f);
}

struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
    /// Detached `__awN` minter (checked `LocalId` bump + buffer) — drained
    /// onto `f.locals` after the walk, so a hoist run stays O(n) in temps.
    minter: LocalMinter,
    /// The names a wait can write through a pointer.
    address_taken: AddressTaken,
    /// The names the `match` arms of the body bind.
    binders: ArmBinders,
}

/// What a statement evaluates after a list of operands.
#[derive(Debug)]
enum Next {
    /// Something that waits, and writes these bindings on the way: the operands
    /// must be computed ahead of it.
    Waits(BindingWrites),
    /// Nothing that waits.
    Runs,
}

impl Next {
    fn of(e: &mut HirExpr) -> Self {
        match holds_an_eager_wait(e) {
            true => Self::Waits(e.binding_writes()),
            false => Self::Runs,
        }
    }
}

impl NodeBuilder for Hoister<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirStmtRewrite for Hoister<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        // The body builder parks a block's trailing expression in
        // `block.result`. In statement position — the only blocks this rewriter
        // descends into — that value is discarded, so materialise it as a
        // statement for the segmenter and frame rewrite, which walk `stmts`
        // alone. Block-expressions keep their result.
        if let Some(result) = block.result.take() {
            let span = result.span;
            block
                .stmts
                .push(HirStmt::new(HirStmtKind::Expression(*result), span));
        }
        visitor::walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) {
        let Some(mut stmt) = self.open_choice_of(stmt, out) else {
            return;
        };
        // Hoist awaits out of this statement's expressions FIRST so
        // the prepended declarations land before it; then descend
        // into nested blocks via the default walker.
        match &mut stmt.kind {
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = d.init.as_mut() {
                    self.hoist_keeping_top_await(init, out);
                }
            }
            HirStmtKind::Expression(e) => match &mut e.kind {
                HirExprKind::Assign(asg) => self.hoist_assignment(asg, out),
                _ => self.hoist_keeping_top_await(e, out),
            },
            HirStmtKind::Return(Some(e)) => {
                self.hoist_in_expr(e, out);
            }
            HirStmtKind::If(i) => self.hoist_in_expr(&mut i.condition, out),
            HirStmtKind::Throw(t) => self.hoist_in_expr(&mut t.value, out),
            // `waiting_loops` left no wait in a loop's own test or step. What
            // else holds an expression keeps its wait inline.
            HirStmtKind::Return(None)
            | HirStmtKind::SuperCall(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::LeaveTry(_)
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Error => {}
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

impl Hoister<'_> {
    /// Open the choice that waits `stmt` is made of, when it is one: a value
    /// declared, assigned to a local or dropped. Any other statement is given
    /// back.
    fn open_choice_of(&mut self, stmt: HirStmt, out: &mut Vec<HirStmt>) -> Option<HirStmt> {
        let span = stmt.span;
        match stmt.kind {
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name,
                ty,
                init: Some(choice),
                mutability,
            }) if choice.awaits_in_a_branch() => {
                let slot = Slot {
                    local,
                    ty: choice.ty.clone(),
                };
                let unset = HirVariableDecl {
                    local,
                    name,
                    ty,
                    init: None,
                    mutability,
                };
                out.push(HirStmt::new(HirStmtKind::VariableDecl(unset), span));
                self.open(choice, Yield::Into(slot), out);
                None
            }
            HirStmtKind::Expression(e) => self
                .open_choice_in(e, out)
                .map(|e| HirStmt::new(HirStmtKind::Expression(e), span)),
            kind => Some(HirStmt::new(kind, span)),
        }
    }

    /// [`Self::open_choice_of`] for the expression of a statement.
    fn open_choice_in(&mut self, e: HirExpr, out: &mut Vec<HirStmt>) -> Option<HirExpr> {
        if e.awaits_in_a_branch() {
            self.open(e, Yield::Dropped, out);
            return None;
        }
        match e.kind {
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(local),
                value,
            }) if value.awaits_in_a_branch() => {
                let slot = Slot {
                    local,
                    ty: value.ty.clone(),
                };
                self.open(*value, Yield::Into(slot), out);
                None
            }
            kind => Some(HirExpr { kind, ..e }),
        }
    }

    /// Put the statements `choice` means on `out`, their own waits hoisted.
    fn open(&mut self, choice: HirExpr, into: Yield, out: &mut Vec<HirStmt>) {
        let mut choices = Choices {
            ids: self.ids,
            minter: &mut self.minter,
            binders: &self.binders,
            out: Vec::new(),
        };
        choices.open(choice, &into);
        for stmt in choices.out {
            self.rewrite_stmt(stmt, out);
        }
    }

    /// Open the choice `e` ahead of its statement, and read there what it yields.
    fn yield_ahead(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        let span = synth(e.span);
        let ty = e.ty.clone();
        if ty == HirType::Unit {
            let nothing = HirExprKind::Block(Box::new(HirBlock::new(Vec::new(), span)));
            let nothing = self.build_expr(span, ty, nothing);
            self.open(mem::replace(e, nothing), Yield::Dropped, out);
            return;
        }
        let local = self
            .minter
            .fresh(machine_choice_temp_name, ty.clone(), span);
        let read = self.build_expr(span, ty.clone(), HirExprKind::Local(local));
        let choice = mem::replace(e, read);
        self.open(choice, Yield::Into(Slot { local, ty }), out);
    }

    /// [`Self::hoist_in_expr`] for the position of a statement's value, where
    /// `let r = await fut;`, `x = await fut;` and a bare `await fut;` are already
    /// the normal form: only awaits nested INSIDE the future are hoisted.
    fn hoist_keeping_top_await(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        match e.leaves_frame() {
            true => self.hoist_operands(e, out),
            false => self.hoist_in_expr(e, out),
        }
    }

    /// Replace every wait inside `e` (depth-first, left-to-right) with a fresh
    /// `Local(__awN)` read, pushing the hoisted `let __awN = await <fut>;` onto
    /// `out`. The waits its operands hold land ahead of it.
    fn hoist_in_expr(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        if e.awaits_in_a_branch() {
            self.yield_ahead(e, out);
            return;
        }
        self.hoist_operands(e, out);
        if e.leaves_frame() {
            self.name(e, machine_await_temp_name, out);
        }
    }

    /// The place is found before the value is computed, as in a body that does
    /// not wait.
    fn hoist_assignment(&mut self, assign: &mut HirAssignExpr, out: &mut Vec<HirStmt>) {
        let next = Next::of(&mut assign.value);
        self.hoist_in_order(place_operands_mut(&mut assign.target), next, out);
        self.hoist_keeping_top_await(&mut assign.value, out);
    }

    fn hoist_operands(&mut self, e: &mut HirExpr, out: &mut Vec<HirStmt>) {
        self.hoist_in_order(eager_operands_mut(e), Next::Runs, out);
    }

    /// Hoist the waits of `operands`, which run in this order and before `next`,
    /// each operand written before a wait being computed ahead of it.
    fn hoist_in_order(
        &mut self,
        mut operands: Vec<&mut HirExpr>,
        next: Next,
        out: &mut Vec<HirStmt>,
    ) {
        let (before_a_wait, beyond) = match next {
            Next::Waits(writes) => (operands.len(), writes),
            Next::Runs => {
                let last_wait = operands
                    .iter_mut()
                    .rposition(|operand| holds_an_eager_wait(operand));
                (last_wait.unwrap_or(0), BindingWrites::default())
            }
        };
        let later = BindingWrites::after_each(operands.iter().map(|e| &**e), beyond);
        for (position, (operand, later)) in operands.into_iter().zip(later).enumerate() {
            self.hoist_in_expr(operand, out);
            if position < before_a_wait {
                self.compute_ahead(operand, later, out);
            }
        }
    }

    /// Give `operand` what it needs to run before the wait that follows it, and
    /// before the stores `later` that wait takes along.
    fn compute_ahead(
        &mut self,
        operand: &mut HirExpr,
        later: BindingWrites,
        out: &mut Vec<HirStmt>,
    ) {
        match BeforeAWait::of(operand, &self.address_taken, &later) {
            BeforeAWait::Stays => {}
            BeforeAWait::Named => self.name(operand, machine_operand_temp_name, out),
            BeforeAWait::OperandsNamed => {
                let inner = eager_operands_mut(operand);
                let later = BindingWrites::after_each(inner.iter().map(|e| &**e), later);
                for (operand, later) in inner.into_iter().zip(later) {
                    self.compute_ahead(operand, later, out);
                }
            }
        }
    }

    /// Move `value` into a declaration of its own, and read it there.
    fn name(
        &mut self,
        value: &mut HirExpr,
        name_of: fn(LocalId) -> String,
        out: &mut Vec<HirStmt>,
    ) {
        let span = synth(value.span);
        let ty = value.ty.clone();
        let local = self.minter.fresh(name_of, ty.clone(), span);
        let read = self.build_expr(span, ty.clone(), HirExprKind::Local(local));
        let init = mem::replace(value, read);
        out.push(HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: name_of(local),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
        ));
    }
}

/// Whether `e` is taken ahead of its statement, whole or in part, because it
/// waits.
fn holds_an_eager_wait(e: &mut HirExpr) -> bool {
    e.leaves_frame()
        || e.awaits_in_a_branch()
        || eager_operands_mut(e).into_iter().any(holds_an_eager_wait)
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_hir_core::ids::{FunctionId, LocalId, TypeId};
    use axle_hir_core::ops::LogicOp;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::expr::{
        HirAwaitTimeout, HirCallTarget, HirConditional, HirFieldExpr, HirLValue, HirLogicBinary,
    };
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirThrowStmt};

    use super::super::super::test_hir::{
        assign, await_of, bool_expr, call_expr, expr, expr_stmt, future_call, int_expr, sp,
    };
    use super::*;

    const CALLER: u32 = 9;
    const FIRST_CALLEE: u32 = 1;
    const SECOND_CALLEE: u32 = 2;
    const SENTINEL: i128 = 7;

    /// A machine whose body is `stmts`.
    fn machine_with(stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".to_string(),
            machine: MachineForm::Unlowered,
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// Run the normaliser alone; the counter starts clear of the fixture's ids.
    fn normalize_body(f: &mut HirFunction) {
        run(f, &mut NodeIdAllocator::new(1000));
    }

    /// The function a `__aw` temporary's awaited call names, when `stmt` is one.
    fn hoisted_callee(stmt: &HirStmt) -> Option<FunctionId> {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return None;
        };
        let HirExprKind::Await(awaited) = &decl.init.as_ref()?.kind else {
            return None;
        };
        let HirExprKind::Call(call) = &awaited.future.kind else {
            return None;
        };
        match call.target {
            HirCallTarget::Function(fid) => Some(fid),
            _ => None,
        }
    }

    /// A tail expression is an implicit return: it becomes the body's last
    /// statement, so every exit the segmenter sees is a `return`.
    #[test]
    fn test_normalize_tail_expression_becomes_a_trailing_return() {
        let mut f = machine_with(Vec::new());
        f.body = HirBlock::with_result(Vec::new(), int_expr(SENTINEL), sp());
        normalize_body(&mut f);
        assert!(
            f.body.result.is_none(),
            "the tail is moved out of the block value"
        );
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
        assert!(matches!(f.body.stmts[0].kind, HirStmtKind::Return(Some(_))));
    }

    /// A nested block keeps its tail as a statement too: the segmenter walks
    /// `stmts` alone, so a block value parked in `result` would be dropped.
    #[test]
    fn test_normalize_nested_block_tail_becomes_an_expression_statement() {
        let nested = HirBlock::with_result(Vec::new(), int_expr(SENTINEL), sp());
        let mut f = machine_with(vec![HirStmt::new(HirStmtKind::Block(nested), sp())]);
        normalize_body(&mut f);
        let HirStmtKind::Block(block) = &f.body.stmts[0].kind else {
            panic!("the nested block stays a block");
        };
        assert!(block.result.is_none(), "the nested tail is materialised");
        assert_eq!(block.stmts.len(), 1, "{:?}", block.stmts);
        assert!(matches!(block.stmts[0].kind, HirStmtKind::Expression(_)));
    }

    /// An await in a call's argument is hoisted into its own declaration ahead
    /// of the statement, and the call reads the temporary.
    #[test]
    fn test_normalize_await_in_a_call_argument_is_hoisted_ahead_of_the_call() {
        let call = call_expr(
            CALLER,
            vec![await_of(future_call(FIRST_CALLEE))],
            HirType::I32,
        );
        let mut f = machine_with(vec![expr_stmt(call)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        let HirStmtKind::Expression(e) = &f.body.stmts[1].kind else {
            panic!("the call statement stays");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("the statement is still the call");
        };
        assert!(
            matches!(c.args[0].kind, HirExprKind::Local(_)),
            "the call reads the temporary"
        );
    }

    /// Two awaits in one call are hoisted in argument order: the first
    /// argument's suspension is the first one the machine takes.
    #[test]
    fn test_normalize_two_awaits_in_one_call_hoist_in_argument_order() {
        let call = call_expr(
            CALLER,
            vec![
                await_of(future_call(FIRST_CALLEE)),
                await_of(future_call(SECOND_CALLEE)),
            ],
            HirType::I32,
        );
        let mut f = machine_with(vec![expr_stmt(call)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 3, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        assert!(matches!(
            hoisted_callee(&f.body.stmts[1]),
            Some(fid) if fid == FunctionId::new(SECOND_CALLEE)
        ));
    }

    /// The two sides of the `if` a choice became.
    fn sides(stmt: &HirStmt) -> [&[HirStmt]; 2] {
        let HirStmtKind::If(choice) = &stmt.kind else {
            panic!("a choice that waits is an `if`: {stmt:?}");
        };
        let otherwise = choice.else_block().expect("a choice has two sides");
        [&choice.then_block.stmts, &otherwise.stmts]
    }

    /// The right operand of `&&` runs only when the left one holds, so its wait
    /// goes to that side alone.
    #[test]
    fn test_normalize_await_in_a_logic_right_operand_waits_on_its_side() {
        let logic = expr(
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(bool_expr(true)),
                rhs: Box::new(await_of(future_call(FIRST_CALLEE))),
            }),
            HirType::Bool,
        );
        let mut f = machine_with(vec![expr_stmt(logic)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
        let [held, not_held] = sides(&f.body.stmts[0]);
        assert!(held.iter().any(HirStmt::holds_an_await));
        assert!(!not_held.iter().any(HirStmt::holds_an_await));
    }

    /// `let r = true ? await g() : 0;` declares `r` first, and each side stores
    /// into it.
    #[test]
    fn test_normalize_await_in_a_ternary_branch_stores_from_its_side() {
        let ternary = expr(
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(bool_expr(true)),
                then_expr: Box::new(await_of(future_call(FIRST_CALLEE))),
                else_expr: Box::new(int_expr(0)),
            }),
            HirType::I32,
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(ternary),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let mut f = machine_with(vec![decl]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            &f.body.stmts[0].kind,
            HirStmtKind::VariableDecl(declared) if declared.init.is_none()
        ));
        for side in sides(&f.body.stmts[1]) {
            let [store] = side else {
                panic!("a side is one store: {side:?}");
            };
            let HirStmtKind::Expression(store) = &store.kind else {
                panic!("a side stores its value: {store:?}");
            };
            assert!(matches!(
                &store.kind,
                HirExprKind::Assign(HirAssignExpr {
                    target: HirLValue::Local(local),
                    ..
                }) if *local == LocalId::new(0)
            ));
        }
        assert!(
            f.locals.is_empty(),
            "no slot stands between `r` and its value"
        );
    }

    /// A returned await is hoisted, and the return reads the temporary.
    #[test]
    fn test_normalize_returned_await_is_hoisted_and_the_return_reads_it() {
        let ret = HirStmt::new(
            HirStmtKind::Return(Some(await_of(future_call(FIRST_CALLEE)))),
            sp(),
        );
        let mut f = machine_with(vec![ret]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        let HirStmtKind::Return(Some(value)) = &f.body.stmts[1].kind else {
            panic!("the return stays");
        };
        assert!(matches!(value.kind, HirExprKind::Local(_)));
    }

    /// `x = await g(await h())`: the inner await is hoisted, while the assignment
    /// keeps the outer await as its value, so the store still follows the resume.
    #[test]
    fn test_normalize_assignment_await_keeps_its_value_and_hoists_only_the_inner() {
        let outer = await_of(call_expr(
            FIRST_CALLEE,
            vec![await_of(future_call(SECOND_CALLEE))],
            HirType::Future(Box::new(HirType::I32)),
        ));
        let assign = assign(HirLValue::Local(LocalId::new(0)), outer);
        let mut f = machine_with(vec![expr_stmt(assign)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(SECOND_CALLEE)
        ));
        let HirStmtKind::Expression(e) = &f.body.stmts[1].kind else {
            panic!("the assignment stays");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("the assignment stays");
        };
        assert!(
            matches!(a.value.kind, HirExprKind::Await(_)),
            "the outer await remains the assigned value"
        );
    }

    /// `await f.timeout(ms)`, both operands given.
    fn timed_wait_of(future: HirExpr, deadline: HirExpr) -> HirExpr {
        expr(
            HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: Box::new(future),
                deadline: Box::new(deadline),
                unwind: Default::default(),
            }),
            HirType::I32,
        )
    }

    /// A bounded wait is cut like a plain one, so it gets a statement of its own.
    #[test]
    fn test_normalize_a_bounded_wait_in_a_call_argument_is_hoisted() {
        let wait = timed_wait_of(future_call(FIRST_CALLEE), int_expr(SENTINEL));
        let call = call_expr(CALLER, vec![wait], HirType::I32);
        let mut f = machine_with(vec![expr_stmt(call)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        let HirStmtKind::VariableDecl(decl) = &f.body.stmts[0].kind else {
            panic!("the wait is declared ahead of the call");
        };
        assert!(matches!(
            decl.init.as_ref().map(|init| &init.kind),
            Some(HirExprKind::AwaitTimeout(_))
        ));
    }

    /// In statement position it is already the normal form; a wait inside its
    /// deadline still comes first, behind the launch it bounds.
    #[test]
    fn test_normalize_a_bounded_wait_stays_behind_the_wait_in_its_deadline() {
        let wait = timed_wait_of(
            future_call(FIRST_CALLEE),
            await_of(future_call(SECOND_CALLEE)),
        );
        let mut f = machine_with(vec![expr_stmt(wait)]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 3, "{:?}", f.body.stmts);
        assert_eq!(
            hoisted_callee(&f.body.stmts[1]),
            Some(FunctionId::new(SECOND_CALLEE))
        );
        let HirStmtKind::Expression(kept) = &f.body.stmts[2].kind else {
            panic!("the bounded wait stays a statement");
        };
        let HirExprKind::AwaitTimeout(wait) = &kept.kind else {
            panic!("the statement is still the wait");
        };
        assert!(matches!(wait.deadline.kind, HirExprKind::Local(_)));
    }

    /// `let r = await g();` is already the normal form: the declaration keeps its
    /// own await, and only awaits nested inside its future are hoisted.
    #[test]
    fn test_normalize_declaration_await_is_kept_as_the_normal_form() {
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "r".to_string(),
                ty: HirType::I32,
                init: Some(await_of(future_call(FIRST_CALLEE))),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        let mut f = machine_with(vec![decl]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 1, "{:?}", f.body.stmts);
        let HirStmtKind::VariableDecl(d) = &f.body.stmts[0].kind else {
            panic!("the declaration stays");
        };
        assert!(matches!(
            d.init.as_ref().map(|init| &init.kind),
            Some(HirExprKind::Await(_))
        ));
    }

    // ── what is written before a wait ────────────────────────────────────

    /// The function each declaration ahead of the last statement calls, through
    /// the `await` that waits for it.
    fn order_of_calls(f: &HirFunction) -> Vec<u32> {
        let (_, ahead) = f.body.stmts.split_last().expect("the statement stays");
        ahead
            .iter()
            .map(|stmt| {
                let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
                    panic!("only declarations are put ahead: {stmt:?}");
                };
                let value = decl.init.as_ref().expect("a temporary is initialised");
                let computed = match &value.kind {
                    HirExprKind::Await(wait) => &wait.future,
                    _ => value,
                };
                match &computed.kind {
                    HirExprKind::Call(call) => match call.target {
                        HirCallTarget::Function(fid) => u32::from(fid),
                        _ => panic!("the fixture calls functions"),
                    },
                    _ => panic!("a name is given to a call: {computed:?}"),
                }
            })
            .collect()
    }

    fn acts(fid: u32) -> HirExpr {
        call_expr(fid, Vec::new(), HirType::I32)
    }

    fn waits(fid: u32) -> HirExpr {
        await_of(future_call(fid))
    }

    fn normalized(e: HirExpr) -> HirFunction {
        let mut f = machine_with(vec![expr_stmt(e)]);
        normalize_body(&mut f);
        f
    }

    /// `h(a(), await b(), c())`: `a` runs ahead of the wait, `c` stays behind it.
    #[test]
    fn test_normalize_an_acting_operand_before_a_wait_runs_before_it() {
        let f = normalized(call_expr(
            CALLER,
            vec![acts(1), waits(2), acts(3)],
            HirType::I32,
        ));
        assert_eq!(order_of_calls(&f), [1, 2]);
    }

    /// `h(a(), h(b(), await c()), await d())`: the source order at every depth.
    #[test]
    fn test_normalize_nested_operands_keep_the_source_order() {
        let inner = call_expr(CALLER, vec![acts(2), waits(3)], HirType::I32);
        let f = normalized(call_expr(
            CALLER,
            vec![acts(1), inner, waits(4)],
            HirType::I32,
        ));
        assert_eq!(order_of_calls(&f), [1, 2, 3, CALLER, 4]);
    }

    /// A constant and a name nobody writes are read where they are used.
    #[test]
    fn test_normalize_an_inert_operand_before_a_wait_gets_no_name() {
        let named = expr(HirExprKind::Local(LocalId::new(0)), HirType::I32);
        let f = normalized(call_expr(
            CALLER,
            vec![int_expr(SENTINEL), named, waits(1)],
            HirType::I32,
        ));
        assert_eq!(order_of_calls(&f), [1]);
    }

    /// Nothing waits after it, so it needs no name.
    #[test]
    fn test_normalize_an_operand_after_the_last_wait_gets_no_name() {
        let f = normalized(call_expr(CALLER, vec![waits(1), acts(2)], HirType::I32));
        assert_eq!(order_of_calls(&f), [1]);
    }

    /// The future of a bounded wait is launched before its deadline is computed.
    #[test]
    fn test_normalize_a_bounded_wait_launches_before_its_deadline_waits() {
        let f = normalized(timed_wait_of(future_call(1), waits(2)));
        assert_eq!(order_of_calls(&f), [1, 2]);
    }

    fn field_of(receiver: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: TypeId::new(CALLER),
            bytes: Default::default(),
        }
    }

    /// `a().field = await b();`: the place is found first, and the store keeps
    /// the wait as its value.
    #[test]
    fn test_normalize_the_place_of_a_store_is_found_before_its_value_waits() {
        let f = normalized(assign(field_of(acts(1)), waits(2)));
        assert_eq!(order_of_calls(&f), [1]);
        let HirStmtKind::Expression(store) = &f.body.stmts[1].kind else {
            panic!("the store stays");
        };
        let HirExprKind::Assign(store) = &store.kind else {
            panic!("the statement is still the store");
        };
        assert!(matches!(store.value.kind, HirExprKind::Await(_)));
    }

    /// `(await a()).field = 1;`: a wait in the place is cut like any other.
    #[test]
    fn test_normalize_a_wait_in_the_place_of_a_store_is_hoisted() {
        let f = normalized(assign(field_of(waits(1)), int_expr(SENTINEL)));
        assert_eq!(order_of_calls(&f), [1]);
    }

    /// `h(x.text, await b())`: a place that is no scalar stays the place, and
    /// what finds it runs first.
    #[test]
    fn test_normalize_a_place_before_a_wait_keeps_its_place() {
        let place = HirFieldExpr::new(Box::new(acts(1)), FieldIndex::new(0), TypeId::new(CALLER));
        let text = expr(HirExprKind::Field(place), HirType::String);
        let f = normalized(call_expr(CALLER, vec![text, waits(2)], HirType::I32));
        assert_eq!(order_of_calls(&f), [1, 2]);
        let HirStmtKind::Expression(host) = &f.body.stmts[2].kind else {
            panic!("the call stays");
        };
        let HirExprKind::Call(host) = &host.kind else {
            panic!("the statement is still the call");
        };
        assert!(matches!(host.args[0].kind, HirExprKind::Field(_)));
    }

    /// An `if` condition's await is hoisted above the `if`, so the branch tests
    /// the temporary.
    #[test]
    fn test_normalize_if_condition_await_is_hoisted_above_the_branch() {
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: await_of(future_call(FIRST_CALLEE)),
                then_block: HirBlock::new(Vec::new(), sp()),
                else_arm: None,
            }),
            sp(),
        );
        let mut f = machine_with(vec![branch]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        let HirStmtKind::If(ifs) = &f.body.stmts[1].kind else {
            panic!("the if stays");
        };
        assert!(matches!(ifs.condition.kind, HirExprKind::Local(_)));
    }

    /// A `throw` operand's await is hoisted ahead of the throw.
    #[test]
    fn test_normalize_throw_operand_await_is_hoisted_ahead_of_the_throw() {
        let thrown = call_expr(
            CALLER,
            vec![await_of(future_call(FIRST_CALLEE))],
            HirType::I32,
        );
        let throw = HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: thrown,
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        );
        let mut f = machine_with(vec![throw]);
        normalize_body(&mut f);
        assert_eq!(f.body.stmts.len(), 2, "{:?}", f.body.stmts);
        assert!(matches!(
            hoisted_callee(&f.body.stmts[0]),
            Some(fid) if fid == FunctionId::new(FIRST_CALLEE)
        ));
        assert!(matches!(f.body.stmts[1].kind, HirStmtKind::Throw(_)));
    }
}
