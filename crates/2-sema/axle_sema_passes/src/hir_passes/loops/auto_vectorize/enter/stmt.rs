//! Statements: the loop body, one engine statement per HIR statement.
//!
//! Entry: the body block. Exit: the described statements, in order. A statement
//! the vocabulary has no form for becomes `Stmt::Unsupported`, so the engine's
//! refusal names it. The dispatcher names every `HirStmtKind` variant: a new kind
//! must be classified here before the workspace builds.

use axle_hir_core::ids::LocalId;
use axle_hir_core::ops::{ArithOp, BitOp, CompoundOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_hir::expr::{HirAssignExpr, HirCompoundExpr, HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

use axle_sema_kernel::vectorize::{
    AccumulatorId, BinaryOp, Expr, Lane, ReduceOp, Stmt, TrapRisk, Unsupported,
};

use super::describer::{id_of, Describer};
use super::fold::Fold;
use crate::hir_passes::loops::auto_vectorize::lane;
use crate::hir_passes::loops::auto_vectorize::site::AccumulatorSite;

impl Describer<'_> {
    /// Describe every statement of the loop body.
    pub(super) fn describe_body(&mut self, body: &HirBlock) {
        let writes_induction = self.written.locals.contains(&self.induction);
        if body.result.is_some() || writes_induction {
            self.stmts.push(Stmt::Unsupported(Unsupported::Statement));
            return;
        }

        for stmt in &body.stmts {
            if self.binds_index_alias(stmt) {
                continue;
            }

            let described = self.statement(stmt);
            self.stmts.push(described);
        }
    }

    fn statement(&mut self, stmt: &HirStmt) -> Stmt {
        match &stmt.kind {
            HirStmtKind::VariableDecl(declaration) => self.declaration(declaration),
            HirStmtKind::Expression(effect) => self.effect(effect),
            HirStmtKind::If(branch) => self.branch(branch),
            HirStmtKind::Return(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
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
            | HirStmtKind::Error => Stmt::Unsupported(Unsupported::Statement),
        }
    }

    /// `let m = test;` — a mask the loop names and reads as a condition.
    fn mask_declaration(&mut self, declaration: &HirVariableDecl) -> Stmt {
        let init = declaration
            .init
            .as_ref()
            .filter(|init| self.is_test(init))
            .filter(|_| !self.written.locals.contains(&declaration.local));
        let Some(init) = init else {
            self.unmasked_flags.insert(declaration.local);
            return Stmt::Unsupported(Unsupported::Flag);
        };

        let value = self.mask(init);
        let lane = self.lane_of(value);
        if lane == Lane::NONE {
            return Stmt::Unsupported(Unsupported::Expression);
        }

        let temp = self.define_temp(declaration.local);
        self.mask_lanes.insert(temp, lane);
        Stmt::Let { temp, value }
    }

    /// `let x = value;` — a temporary the loop defines and reads.
    fn declaration(&mut self, declaration: &HirVariableDecl) -> Stmt {
        if declaration.ty.is_bool() {
            return self.mask_declaration(declaration);
        }

        let (Some(init), Some(lane)) = (declaration.init.as_ref(), lane::of_type(&declaration.ty))
        else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        if self.written.locals.contains(&declaration.local) {
            return Stmt::Unsupported(Unsupported::Statement);
        }

        let value = self.expr(init);
        if self.lane_of(value) != lane {
            return Stmt::Unsupported(Unsupported::ElementType);
        }

        let temp = self.define_temp(declaration.local);
        Stmt::Let { temp, value }
    }

    /// An expression statement: only an assignment or a compound assignment is
    /// an effect the vocabulary has.
    fn effect(&mut self, effect: &HirExpr) -> Stmt {
        if let HirExprKind::Assign(assignment) = &effect.kind {
            return self.assignment(assignment);
        }

        if let HirExprKind::Compound(compound) = &effect.kind {
            return self.compound(compound);
        }
        Stmt::Unsupported(Unsupported::Statement)
    }

    fn assignment(&mut self, assignment: &HirAssignExpr) -> Stmt {
        match &assignment.target {
            HirLValue::Index {
                receiver,
                idx,
                check,
                len_source,
                ..
            } => self.store(receiver, idx, check.value, *len_source, &assignment.value),
            HirLValue::Local(local) => self.fold(*local, &assignment.value),
            HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => Stmt::Unsupported(Unsupported::Statement),
        }
    }

    /// A compound assignment: into an accumulator, a reduction; into an element
    /// at the induction, the store of that element combined with the value.
    fn compound(&mut self, compound: &HirCompoundExpr) -> Stmt {
        match &compound.target {
            HirLValue::Local(local) => self.compound_fold(*local, compound),
            HirLValue::Index {
                receiver,
                idx,
                check,
                len_source,
                ..
            } => self.update(receiver, idx, check.value, *len_source, compound),
            HirLValue::Param(_)
            | HirLValue::Field { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => Stmt::Unsupported(Unsupported::Statement),
        }
    }

    /// `buffer[idx] op= value`: what `buffer[idx] = buffer[idx] op value`
    /// describes, the element read and written at one access.
    ///
    /// A division is refused here rather than described: its trap risk is read
    /// off the divisor's stamps, which a compound operator does not carry.
    fn update(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: BoundsCheckPolicy,
        len_source: HirLenSource,
        compound: &HirCompoundExpr,
    ) -> Stmt {
        let op = match compound.op {
            CompoundOp::Arith(ArithOp::Add) => BinaryOp::Add,
            CompoundOp::Arith(ArithOp::Sub) => BinaryOp::Sub,
            CompoundOp::Arith(ArithOp::Mul) => BinaryOp::Mul,
            CompoundOp::Bit(BitOp::And) => BinaryOp::And,
            CompoundOp::Bit(BitOp::Or) => BinaryOp::Or,
            CompoundOp::Bit(BitOp::Xor) => BinaryOp::Xor,
            CompoundOp::Bit(BitOp::Shl) => BinaryOp::ShiftLeft,
            CompoundOp::Bit(BitOp::Shr) => BinaryOp::ShiftRight,
            CompoundOp::Bit(BitOp::Ushr) => BinaryOp::ShiftRightLogical,
            CompoundOp::Arith(ArithOp::Div | ArithOp::Mod) => {
                return Stmt::Unsupported(Unsupported::Operator)
            }
        };

        let Some(lane) = Self::store_lane(receiver) else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        let checked = matches!(compound.op, CompoundOp::Arith(_))
            && !(lane.is_float() || compound.exactness.permits_modular_rewrite());
        if checked {
            return Stmt::Unsupported(Unsupported::CheckedArithmetic);
        }

        let Some(access) = self.access(receiver, idx, check, len_source) else {
            return Stmt::Unsupported(Unsupported::Index);
        };

        let element = self.push(Expr::Load(access.clone()), lane);
        let operand = self.expr(&compound.value);
        if self.lane_of(operand) != lane {
            return Stmt::Unsupported(Unsupported::ElementType);
        }

        let value = self.push(
            Expr::Binary {
                op,
                lhs: element,
                rhs: operand,
                trap: TrapRisk::Cannot,
            },
            lane,
        );
        Stmt::Store { access, value }
    }

    /// `acc op= x` — a reduction spelled with a compound operator.
    fn compound_fold(&mut self, local: LocalId, compound: &HirCompoundExpr) -> Stmt {
        let op = match compound.op {
            CompoundOp::Arith(ArithOp::Add) => ReduceOp::Add,
            CompoundOp::Arith(ArithOp::Mul) => ReduceOp::Mul,
            CompoundOp::Bit(BitOp::And) => ReduceOp::And,
            CompoundOp::Bit(BitOp::Or) => ReduceOp::Or,
            CompoundOp::Bit(BitOp::Xor) => ReduceOp::Xor,
            CompoundOp::Arith(ArithOp::Sub | ArithOp::Div | ArithOp::Mod)
            | CompoundOp::Bit(BitOp::Shl | BitOp::Shr | BitOp::Ushr) => {
                return Stmt::Unsupported(Unsupported::Statement)
            }
        };

        let Some(ty) = self.local_type(local) else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        let checked = matches!(compound.op, CompoundOp::Arith(_))
            && !(ty.is_float() || compound.exactness.permits_modular_rewrite());
        if checked {
            return Stmt::Unsupported(Unsupported::CheckedArithmetic);
        }
        self.reduce(local, &ty, op, &compound.value)
    }

    /// `buffer[idx] = value` at the induction's own index.
    fn store(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: BoundsCheckPolicy,
        len_source: HirLenSource,
        value: &HirExpr,
    ) -> Stmt {
        let Some(lane) = Self::store_lane(receiver) else {
            return Stmt::Unsupported(Unsupported::Statement);
        };

        let Some(access) = self.access(receiver, idx, check, len_source) else {
            return Stmt::Unsupported(Unsupported::Index);
        };

        let value = self.expr(value);
        if self.lane_of(value) != lane {
            return Stmt::Unsupported(Unsupported::ElementType);
        }
        Stmt::Store { access, value }
    }

    /// The lane a store through `receiver` writes: a buffer addressed through a
    /// pointer — an owned or borrowed pointer, or a dynamic `T[]`, whose value is
    /// the pointer past its header. A fixed `T[N]` is the storage itself, and
    /// storing through a copy of it would store into the copy.
    pub(super) fn store_lane(receiver: &HirExpr) -> Option<Lane> {
        let through_a_pointer = receiver.ty.is_pointer_like() || receiver.ty.is_dynamic_array();

        if !through_a_pointer || !receiver.names_one_buffer() {
            return None;
        }
        lane::of_type(receiver.ty.peel_indexable()?)
    }

    /// `acc = acc op x`, or a running extremum assigned from a conditional.
    fn fold(&mut self, local: LocalId, value: &HirExpr) -> Stmt {
        match Fold::of_assignment(local, value) {
            Some(fold) if fold.traps_on_overflow => {
                Stmt::Unsupported(Unsupported::CheckedArithmetic)
            }
            Some(fold) => self.reduce(local, &value.ty, fold.op, fold.operand),
            None => Stmt::Unsupported(Unsupported::Statement),
        }
    }

    /// Record `local` as an accumulator and describe what it folds in.
    ///
    /// The accumulator is registered before the operand is described, so a read
    /// of it inside the operand becomes an `Accumulator` node the engine refuses.
    pub(super) fn reduce(
        &mut self,
        local: LocalId,
        ty: &HirType,
        op: ReduceOp,
        operand: &HirExpr,
    ) -> Stmt {
        let into_a_temporary = self.temps.contains_key(&local);

        if local == self.induction || into_a_temporary {
            return Stmt::Unsupported(Unsupported::Statement);
        }

        let Some(lane) = lane::of_type(ty) else {
            return Stmt::Unsupported(Unsupported::ElementType);
        };

        let accumulator = self.accumulator_of(local, ty);
        let operand = self.expr(operand);
        if self.lane_of(operand) != lane {
            return Stmt::Unsupported(Unsupported::ElementType);
        }
        Stmt::Reduce {
            accumulator,
            op,
            operand,
        }
    }

    fn accumulator_of(&mut self, local: LocalId, ty: &HirType) -> AccumulatorId {
        if let Some(known) = self.accumulators.get(&local) {
            return *known;
        }

        let id = AccumulatorId(id_of(self.accumulator_sites.len()));
        self.accumulator_sites.push(AccumulatorSite {
            local,
            ty: ty.clone(),
        });
        self.accumulators.insert(local, id);
        id
    }
}
