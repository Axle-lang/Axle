//! Indices and accesses: an index becomes a [`Recurrence`] over the induction,
//! and a buffer access carries what its scalar guard owed.
//!
//! Entry: the index expression of a load or a store. Exit: an
//! [`Access`], or `None` when the index is not built from the induction, a
//! loop-invariant name and literals by `+`, `-` and `*` — a form the engine has
//! no algebra for. The engine, not this file, decides whether the recurrence is
//! one lane per iteration a literal away.

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ops::ArithOp;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::stmt::{HirStmt, HirStmtKind};

use axle_sema_kernel::induction::{Poly, Recurrence};
use axle_sema_kernel::vectorize::{Access, AccessShape, GuardOwed, IndexKey, INDUCTION_LEVEL};

use super::describer::{id_of, Describer, KeyOwner};
use crate::hir_passes::loops::auto_vectorize::bounds::ScalarAccess;
use crate::hir_passes::loops::auto_vectorize::lane;

impl Describer<'_> {
    /// The access `receiver[idx]`, with its guard question answered.
    ///
    /// The length source is the one the access ends with, not the lowering
    /// stamp it carries now: the completion runs after this pass and gives a
    /// buffer with a declared count a guard its type did not, so a stamp read
    /// as `Unknown` here would leave the vector lanes unguarded where the
    /// scalar access traps.
    pub(super) fn access(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: BoundsCheckPolicy,
        len_source: HirLenSource,
    ) -> Option<Access> {
        let len_source = self
            .counts
            .len_source_of(&receiver.kind)
            .unwrap_or(len_source);
        let index = self.recurrence(idx)?;
        let buffer = self.buffer_of(receiver, len_source);
        let mut access = Access {
            buffer,
            index,
            guard: GuardOwed::Nothing,
        };

        // A refused shape is the engine's to refuse; the guard question only
        // needs a place to put the access against a constant count.
        let shape = access.shape().unwrap_or(AccessShape::Unit { offset: 0 });
        access.guard = ScalarAccess {
            check,
            len_source,
            receiver,
            stride: i64::from(shape.stride()),
            offset: shape.offset(),
        }
        .guard_owed(self.span, self.counts);

        if access.guard == GuardOwed::Precheck {
            self.prechecked.insert(idx.id);
        }

        Some(access)
    }

    /// The value of `idx` on iteration `j`, as `origin + stride · j` with the
    /// induction's first value as origin.
    ///
    /// A local that names an index (`let t = 3 * i`, which a common-subexpression
    /// pass leaves when several reads share it) is read as the recurrence it
    /// was bound to.
    fn recurrence(&mut self, idx: &HirExpr) -> Option<Recurrence<IndexKey>> {
        if let Some(local) = idx.reads_local() {
            return self.local_recurrence(local);
        }

        if let Some(param) = idx.reads_param() {
            return self.param_recurrence(param);
        }

        if let Some(value) = idx.as_int_literal() {
            return Poly::constant(value).map(Recurrence::invariant);
        }

        let HirExprKind::ArithBinary(binary) = &idx.kind else {
            return None;
        };

        // A checked operation traps on the iteration that overflows; the lanes
        // read the index through its recurrence and never form that value.
        if !binary.is_modular_safe() {
            return None;
        }

        let lhs = self.recurrence(&binary.lhs)?;
        let rhs = self.recurrence(&binary.rhs)?;
        match binary.op {
            ArithOp::Add => lhs.add(&rhs),
            ArithOp::Sub => lhs.sub(&rhs),
            ArithOp::Mul => lhs.mul(&rhs),
            ArithOp::Div | ArithOp::Mod => None,
        }
    }

    /// Whether `stmt` is `let t = <expression moving with the induction>`, and
    /// if so, record `t` as that index. Such a binding becomes no statement of
    /// the description: the lanes read the index through its recurrence. `t` is
    /// refused as a value (`local`), so nothing reads what the lanes never form.
    pub(super) fn binds_index_alias(&mut self, stmt: &HirStmt) -> bool {
        let HirStmtKind::VariableDecl(declaration) = &stmt.kind else {
            return false;
        };

        let Some(init) = declaration.init.as_ref() else {
            return false;
        };

        let integer = lane::of_type(&declaration.ty).is_some_and(|lane| lane.is_integer());
        if !integer || self.written.locals.contains(&declaration.local) {
            return false;
        }

        let Some(recurrence) = self.recurrence(init) else {
            return false;
        };

        if recurrence.strides().next().is_none() {
            return false;
        }
        self.index_aliases.insert(declaration.local, recurrence);
        true
    }

    fn local_recurrence(&mut self, local: LocalId) -> Option<Recurrence<IndexKey>> {
        if local == self.induction {
            return Some(Recurrence::counter(Poly::zero(), INDUCTION_LEVEL, 1));
        }

        if let Some(alias) = self.index_aliases.get(&local) {
            return Some(alias.clone());
        }

        let moves = self.temps.contains_key(&local)
            || self.accumulators.contains_key(&local)
            || self.written.locals.contains(&local);
        match moves {
            true => None,
            false => Some(self.invariant_key(KeyOwner::Local(local))),
        }
    }

    fn param_recurrence(&mut self, param: ParamId) -> Option<Recurrence<IndexKey>> {
        match self.written.params.contains(&param) {
            true => None,
            false => Some(self.invariant_key(KeyOwner::Param(param))),
        }
    }

    /// A loop-invariant term of an index: the same key for the same name.
    fn invariant_key(&mut self, owner: KeyOwner) -> Recurrence<IndexKey> {
        let next = IndexKey(id_of(self.keys.len()));
        let key = *self.keys.entry(owner).or_insert(next);
        Recurrence::invariant(Poly::key(key))
    }
}
