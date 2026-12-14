//! The expression spine walk — recording (Build) / stamping (Stamp) each index
//! access along the unconditional spine, and noting the bindings a statement
//! writes.
//!
//! A conditional / call / unordered node is a barrier: accesses inside it are
//! left untouched, because the node's own state is not the state they run under.
//!
//! Everything recorded here lands on the payload of the node currently being
//! described, which the builder has not minted yet — so nothing in this file
//! names a node id. A record takes the id the builder gives that payload, and a
//! payload the builder mints nothing for (unreachable code) takes its records
//! with it.

use axle_hir_core::stamp::{PassId, Reason, Stamped};
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource};
use axle_interval::{Interval, NEG_INF};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::HirBoundsPrecheck;
use axle_hir::visitor::HirVisit;

use super::shape::{CallEffectScan, Mode};
use super::Cfg;
use crate::hir_analyses::relational::container::grow::scan_grow_calls;
use crate::hir_analyses::relational::domain::terms::Overwrite;
use crate::hir_analyses::relational::graph::extract::collect_writes;
use crate::hir_analyses::relational::graph::field_barrier::contains_field_barrier;
use crate::hir_analyses::relational::graph::record::{build_precheck_rec, build_rec};

impl Cfg<'_> {
    /// Walk the unconditional spine recording (Build) / stamping (Stamp) each
    /// index access. A conditional / call / unordered node is a barrier: its
    /// inner accesses are left untouched.
    pub(super) fn spine(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                self.spine(&mut i.receiver);
                self.spine(&mut i.idx);

                if let Some(verdict) =
                    self.note_access(&i.receiver, &i.idx, i.len_source, i.check.value)
                {
                    i.set_check(verdict);
                }
            }
            HirExprKind::ArithBinary(b) => {
                self.spine(&mut b.lhs);
                self.spine(&mut b.rhs);
            }
            HirExprKind::CmpBinary(b) => {
                self.spine(&mut b.lhs);
                self.spine(&mut b.rhs);
            }
            HirExprKind::BitBinary(b) => {
                self.spine(&mut b.lhs);
                self.spine(&mut b.rhs);
            }
            HirExprKind::Unary(u) => self.spine(&mut u.operand),
            HirExprKind::Cast(c) => self.spine(&mut c.expr),
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => self.spine(&mut f.receiver),
            HirExprKind::TupleAccess { base, .. } => self.spine(base),
            HirExprKind::Deref(inner) => self.spine(inner),
            HirExprKind::ArrayLen(l) => self.spine(&mut l.receiver),
            HirExprKind::Assign(a) => {
                self.spine_lvalue(&mut a.target);
                self.spine(&mut a.value);
            }
            HirExprKind::Compound(c) => {
                self.spine_lvalue(&mut c.target);
                self.spine(&mut c.value);
            }
            HirExprKind::IncDec(d) => self.spine_lvalue(&mut d.target),
            // A call's *effects* are a barrier; evaluating its arguments is not —
            // an argument runs in the node's in-state, the state accesses are
            // discharged against, so stop at the first argument that can rebind a
            // field. A method's receiver is `args[0]`, needing no separate case.
            HirExprKind::Call(c) => {
                let walkable = c
                    .args
                    .iter()
                    .take_while(|a| {
                        !contains_field_barrier(
                            a,
                            &self.self_aliases,
                            self.receiver,
                            self.write_facts,
                        )
                    })
                    .count();
                for a in c.args.iter_mut().take(walkable) {
                    self.spine(a);
                }
            }
            // A barrier: an access under it runs in a state this node's payload
            // does not describe — a conditional (`Ternary` / `Match` / `&&` /
            // `??`), a value built off the unconditional spine, a hand-off, an
            // allocation whose operands are not evaluated on the spine, or a bare
            // name. Its inner accesses are left untouched, so their guards stay.
            //
            // Exhaustive, no wildcard: a new `HirExprKind` is a compile error here
            // until it is placed, so it can never become a silent barrier.
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_) => {}
            // The poisoned node is not a barrier but an absence of program:
            // refuse the whole function — every check kept — rather than model
            // around a hole.
            HirExprKind::Error => self.bailed = true,
        }
    }

    pub(super) fn spine_lvalue(&mut self, lv: &mut HirLValue) {
        match lv {
            HirLValue::Index {
                receiver,
                idx,
                check,
                len_source,
                ..
            } => {
                self.spine(receiver);
                self.spine(idx);

                if let Some(verdict) = self.note_access(receiver, idx, *len_source, check.value) {
                    lv.set_index_check(verdict);
                }
            }
            HirLValue::Field { receiver, .. } => self.spine(receiver),
            HirLValue::Deref(inner) => self.spine(inner),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }

    /// Record one index access (Build) or answer the elision of its guard when
    /// the elidable set names the node it sits on (Stamp), the verdict the
    /// caller writes through the access's door.
    ///
    /// Build advances the access counter so each recorded access carries its own
    /// sequence number; Stamp reads no counter, so the two phases need no shared
    /// numbering.
    #[must_use]
    pub(super) fn note_access(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        len_source: HirLenSource,
        check: BoundsCheckPolicy,
    ) -> Option<Stamped<BoundsCheckPolicy>> {
        match self.mode {
            Mode::Build => {
                if matches!(check, BoundsCheckPolicy::Checked) {
                    let seq = self.access_ix;

                    if let Some(rec) = build_rec(
                        &mut self.keys,
                        receiver,
                        idx,
                        len_source,
                        seq,
                        self.receiver,
                    ) {
                        self.cur.accesses.push(rec);
                    }
                }
                self.access_ix += 1;
                None
            }
            // Keyed by the receiver node, not a sequence number: the guard
            // falls only when *every* recorded visit of that node was proven
            // (see `begin_stamp`), and the real node is what the walk below
            // reaches — a clone would take the write with it.
            Mode::Stamp => self
                .elide_nodes
                .contains(&receiver.id)
                .then_some(Stamped::new(
                    BoundsCheckPolicy::Elided,
                    PassId::Relational,
                    Reason::RelationalUpperAndLower,
                )),
        }
    }

    /// Record the guards a loop restates before its first test, each posed as the
    /// access at the last index the loop reaches (Build only; Stamp drops them
    /// through [`Self::drop_discharged_prechecks`]).
    ///
    /// Every precheck takes a sequence number, recorded or not, as an access
    /// does, so the numbering never depends on which shapes were understood.
    pub(super) fn note_prechecks(&mut self, prechecks: &[HirBoundsPrecheck]) {
        if !self.mode.is_build() {
            return;
        }

        for precheck in prechecks {
            let seq = self.access_ix;
            if let Some(rec) = build_precheck_rec(&mut self.keys, precheck, seq, self.receiver) {
                self.cur.accesses.push(rec);
            }
            self.access_ix += 1;
        }
    }

    /// Remove the restated guards the solver proved, keyed by the receiver node
    /// like an access: one that sits on a path the solver never proved stays.
    pub(super) fn drop_discharged_prechecks(&self, prechecks: &mut Vec<HirBoundsPrecheck>) {
        if let Mode::Stamp = self.mode {
            prechecks.retain(|precheck| !self.elide_nodes.contains(&precheck.receiver.id));
        }
    }

    /// Collect the bindings a statement's expression writes — assignment /
    /// compound / inc-dec targets and `&x` — into the node's kill list. Walks
    /// the whole subtree (even under a barrier): over-killing only keeps a
    /// check, never elides one wrongly.
    pub(super) fn note_writes(&mut self, expr: &HirExpr) {
        if let Mode::Stamp = self.mode {
            return;
        }

        let mut w: Vec<Overwrite> = Vec::new();
        collect_writes(expr, &mut w, self.receiver);
        self.cur.writes.extend(w);

        // A call / closure / async can mutate `self` (directly, through a
        // `Shared` alias, or later via a captured field) — conservatively kill
        // every field relation at such a node.
        if contains_field_barrier(expr, &self.self_aliases, self.receiver, self.write_facts) {
            self.cur.is_field_barrier = true;
        }
        scan_grow_calls(expr, &mut self.cur.grows, self.receiver);

        // Record each call's `ContainerSize` size-effect and mark the node a
        // container-size barrier (any call forgets every `ContainerSize` term,
        // then the recorded effects re-assert the refined ones).
        if let Some(ctx) = self.size_ctx {
            let mut effs = Vec::new();
            let mut calls = Vec::new();
            let mut caps = Vec::new();
            let any = {
                let mut scan = CallEffectScan {
                    ctx,
                    keys: &mut self.keys,
                    out: &mut effs,
                    calls: &mut calls,
                    caps: &mut caps,
                    any: false,
                    recv: self.receiver,
                };
                scan.visit_expr(expr);
                scan.any
            };

            if any {
                self.cur.cs_barrier = true;
                self.cur.size_effects.extend(effs);

                // A ceiling is a property of the *term*, not of this node: the
                // flow re-injects it everywhere, like the `cs ≥ 0` floor.
                for (size, cap) in caps {
                    self.windows.note(size, Interval::range(NEG_INF, cap));
                }
                self.cur.calls.extend(calls);
            }
        }
    }
}
