//! A choice one of whose branches waits becomes the `if`s it means, so the wait
//! is an ordinary statement on the path that runs it.
//!
//! ```text
//! let x = c ? a : b;    let x;  if (c) { x = a; } else { x = b; }
//!
//! f(a && b)             let __ch;
//!                       if (a) { __ch = b; } else { __ch = false; }
//!                       f(__ch)
//!
//! let x = a ?? b;       let x;  let __op = a;
//!                       if (__op == null) { x = b; } else { x = __op; }
//!
//! let x = { s; v };     let x;  s;  x = v;
//! ```
//!
//! A `match` picks its arm first, then runs it ([`by_pattern`]).
//!
//! Entry: an expression of a machine's body, its releases already filed. Exit:
//! statements that evaluate the same parts in the same order, one level open: a
//! choice inside a branch is the whole value of a statement, which the caller
//! opens in turn. What a choice yields keeps the consumer it had, so the slot it
//! goes through owns nothing.

mod by_pattern;

use axle_common::Mutability;
use axle_diagnostics::Span;
use axle_hir_core::ids::LocalId;
use axle_hir_core::naming::machine_operand_temp_name;
use axle_hir_core::ops::{CastKind, CmpOp, LogicOp};
use axle_hir_core::ty::{HirType, ScalarSignedness};

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{
    HirAssignExpr, HirCastExpr, HirCmpBinary, HirConditional, HirExpr, HirExprKind, HirLValue,
    HirLogicBinary, HirNullCoalesce,
};
use axle_hir::program::NodeIdAllocator;
use axle_hir::stmt::{HirBlock, HirElse, HirIfStmt, HirStmt, HirStmtKind, HirVariableDecl};

use crate::hir_passes::concurrency::machine_lowering::synth;
use crate::hir_passes::LocalMinter;

pub(super) use by_pattern::ArmBinders;

/// A local that receives a value of type `ty`.
pub(super) struct Slot {
    pub(super) local: LocalId,
    pub(super) ty: HirType,
}

/// What becomes of the value a choice yields.
pub(super) enum Yield {
    /// The branch that runs stores it.
    Into(Slot),
    /// Nobody reads it: the branch runs for what it does.
    Dropped,
}

/// Opens choices, filing on [`Self::out`] the statements they mean.
pub(super) struct Choices<'a> {
    pub(super) ids: &'a mut NodeIdAllocator,
    pub(super) minter: &'a mut LocalMinter,
    /// The names the `match` arms of the body bind.
    pub(super) binders: &'a ArmBinders,
    pub(super) out: Vec<HirStmt>,
}

impl NodeBuilder for Choices<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl Choices<'_> {
    /// Open `choice`, what it yields going `into`.
    pub(super) fn open(&mut self, choice: HirExpr, into: &Yield) {
        let span = synth(choice.span);
        match choice.kind {
            HirExprKind::Ternary(ternary) => self.open_ternary(ternary, into, span),
            HirExprKind::LogicBinary(logic) => self.open_logic(logic, into, span),
            HirExprKind::NullCoalesce(coalesce) => self.open_coalesce(coalesce, into, span),
            HirExprKind::Match(matched) => self.open_match(matched, into, span),
            kind => {
                let value = HirExpr { kind, ..choice };
                let stmts = self.deliver(value, into);
                self.out.extend(stmts);
            }
        }
    }

    fn open_ternary(&mut self, ternary: HirConditional, into: &Yield, span: Span) {
        let then_block = self.branch(*ternary.then_expr, into, span);
        let else_block = self.branch(*ternary.else_expr, into, span);
        self.choose(*ternary.cond, then_block, else_block, span);
    }

    /// The side that does not run `rhs` yields what `lhs` already decided.
    fn open_logic(&mut self, logic: HirLogicBinary, into: &Yield, span: Span) {
        let decided = HirExprKind::BoolLiteral(logic.op == LogicOp::Or);
        let decided = self.build_expr(span, HirType::Bool, decided);
        let decided = self.branch(decided, into, span);
        let rhs = self.branch(*logic.rhs, into, span);
        let (then_block, else_block) = match logic.op {
            LogicOp::And => (rhs, decided),
            LogicOp::Or => (decided, rhs),
        };
        self.choose(*logic.lhs, then_block, else_block, span);
    }

    fn open_coalesce(&mut self, coalesce: HirNullCoalesce, into: &Yield, span: Span) {
        let tested = self.name(*coalesce.lhs, machine_operand_temp_name, span);
        let is_null = self.is_null(&tested, span);
        let present = self.present(&tested, into, span);
        let fallback = self.branch(*coalesce.rhs, into, span);
        let present = self.branch(present, into, span);
        self.choose(is_null, fallback, present, span);
    }

    /// `if (condition) { … } else { … }`
    fn choose(
        &mut self,
        condition: HirExpr,
        then_block: HirBlock,
        else_block: HirBlock,
        span: Span,
    ) {
        let choice = HirIfStmt {
            condition,
            then_block,
            else_arm: Some(HirElse::Block(else_block)),
        };
        self.out.push(HirStmt::new(HirStmtKind::If(choice), span));
    }

    fn branch(&mut self, value: HirExpr, into: &Yield, span: Span) -> HirBlock {
        HirBlock::new(self.deliver(value, into), span)
    }

    /// The statements that evaluate `value` and hand it over.
    ///
    /// A block gives its statements, then its own value. One without a value
    /// where one is wanted left on its own (`return`, `throw`, `break`), and so
    /// did a call that yields nothing there: neither has anything to store.
    fn deliver(&mut self, value: HirExpr, into: &Yield) -> Vec<HirStmt> {
        let span = synth(value.span);
        if let HirExprKind::Block(block) = value.kind {
            let HirBlock {
                mut stmts, result, ..
            } = *block;
            if let Some(result) = result {
                stmts.extend(self.deliver(*result, into));
            }
            return stmts;
        }
        let evaluated = match into {
            Yield::Into(slot) if value.ty != HirType::Unit => self.store(value, slot, span),
            Yield::Into(_) | Yield::Dropped => value,
        };
        vec![HirStmt::new(HirStmtKind::Expression(evaluated), span)]
    }

    /// `slot = value`, the value brought to the slot's type: a branch may be
    /// narrower than the choice, or the `T` of its `T | null`.
    fn store(&mut self, mut value: HirExpr, slot: &Slot, span: Span) -> HirExpr {
        let payload = match &slot.ty {
            HirType::Nullable(payload) => payload,
            whole => whole,
        };
        value.widen_into(self.ids, payload);
        value.lift_into_nullable(self.ids, &slot.ty);
        let store = HirAssignExpr {
            target: HirLValue::Local(slot.local),
            value: Box::new(value),
        };
        self.build_expr(span, HirType::Unit, HirExprKind::Assign(store))
    }

    /// `let __n = value;`, answering the slot it declares.
    fn name(&mut self, value: HirExpr, name_of: fn(u32) -> String, span: Span) -> Slot {
        let ty = value.ty.clone();
        let local = self.minter.fresh(|id| name_of(id.0), ty.clone(), span);
        let declared = HirVariableDecl {
            local,
            name: name_of(local.0),
            ty: ty.clone(),
            init: Some(value),
            mutability: Mutability::Mutable,
        };
        self.out
            .push(HirStmt::new(HirStmtKind::VariableDecl(declared), span));
        Slot { local, ty }
    }

    fn read(&mut self, slot: &Slot, span: Span) -> HirExpr {
        self.build_expr(span, slot.ty.clone(), HirExprKind::Local(slot.local))
    }

    /// `slot == null`
    fn is_null(&mut self, slot: &Slot, span: Span) -> HirExpr {
        let tested = self.read(slot, span);
        let absent = HirType::Nullable(Box::new(HirType::Unit));
        let null = self.build_expr(span, absent, HirExprKind::NullLiteral);
        let test = HirCmpBinary {
            op: CmpOp::Eq,
            lhs: Box::new(tested),
            rhs: Box::new(null),
            // A test against null compares no payload.
            unified_ty: HirType::Bool,
            signedness: ScalarSignedness::default(),
        };
        self.build_expr(span, HirType::Bool, HirExprKind::CmpBinary(test))
    }

    /// What `slot` holds once it is known not to be null, for a reader that may
    /// still want the `T | null` whole.
    fn present(&mut self, slot: &Slot, into: &Yield, span: Span) -> HirExpr {
        let whole = self.read(slot, span);
        let taken_whole = matches!(into, Yield::Into(target) if target.ty == slot.ty);
        let payload = match &slot.ty {
            HirType::Nullable(payload) if !taken_whole => payload.as_ref().clone(),
            _ => return whole,
        };
        let unwrapped = HirCastExpr {
            expr: Box::new(whole),
            to: payload.clone(),
            kind: CastKind::NullableUnwrap,
            signedness: ScalarSignedness::default(),
            narrowing_fit: Default::default(),
        };
        self.build_expr(span, payload, HirExprKind::Cast(unwrapped))
    }
}

#[cfg(test)]
mod tests;
