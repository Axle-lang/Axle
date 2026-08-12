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

use axle_hir::visitor::HirVisit;
use axle_hir::{BoundsCheckPolicy, HirExpr, HirExprKind, HirLValue};

use crate::hir_analyses::relational::cfg::shape::{CallEffectScan, Mode};
use crate::hir_analyses::relational::cfg::Cfg;
use crate::hir_analyses::relational::extract::{collect_writes, contains_field_barrier};
use crate::hir_analyses::relational::grow::scan_grow_calls;
use crate::hir_analyses::relational::record::build_rec;
use crate::hir_analyses::relational::terms::Term;

impl Cfg<'_> {
    /// Walk the unconditional spine recording (Build) / stamping (Stamp) each
    /// index access. A conditional / call / unordered node is a barrier: its
    /// inner accesses are left untouched.
    pub(super) fn spine(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Index(i) => {
                self.spine(&mut i.receiver);
                self.spine(&mut i.idx);
                self.note_access(&i.receiver, &i.idx, &mut i.check);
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
            // A call's *effects* are a barrier; the evaluation of its arguments
            // is not — an argument runs in the node's in-state, which is the
            // state accesses are discharged against. Walked in order and stopped
            // at the first argument that can rebind a field, since nothing after
            // it still runs in that state. A method's receiver is `args[0]`, so
            // it needs no separate case.
            HirExprKind::Call(c) => {
                let walkable = c
                    .args
                    .iter()
                    .take_while(|a| !contains_field_barrier(a, &self.self_aliases))
                    .count();
                for a in c.args.iter_mut().take(walkable) {
                    self.spine(a);
                }
            }
            _ => {}
        }
    }

    pub(super) fn spine_lvalue(&mut self, lv: &mut HirLValue) {
        match lv {
            HirLValue::Index {
                receiver,
                idx,
                check,
                ..
            } => {
                self.spine(receiver);
                self.spine(idx);
                self.note_access(receiver, idx, check);
            }
            HirLValue::Field { receiver, .. } => self.spine(receiver),
            HirLValue::Deref(inner) => self.spine(inner),
            HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => {}
        }
    }

    /// Record one index access (Build) or flip its guard when the elide set
    /// names its sequence number (Stamp). The counter advances in both phases
    /// so the numbering stays aligned even for an untrackable access.
    pub(super) fn note_access(
        &mut self,
        receiver: &HirExpr,
        idx: &HirExpr,
        check: &mut BoundsCheckPolicy,
    ) {
        match self.mode {
            Mode::Build => {
                if matches!(*check, BoundsCheckPolicy::Checked) {
                    let seq = self.access_ix;
                    if let Some(rec) = build_rec(&mut self.keys, receiver, idx, seq) {
                        self.cur.accesses.push(rec);
                    }
                }
            }
            Mode::Stamp => {
                if self.elide.contains(&self.access_ix) {
                    *check = BoundsCheckPolicy::Elided;
                }
            }
        }
        self.access_ix += 1;
    }

    /// Collect the bindings a statement's expression writes — assignment /
    /// compound / inc-dec targets and `&x` — into the node's kill list. Walks
    /// the whole subtree (even under a barrier): over-killing only keeps a
    /// check, never elides one wrongly.
    pub(super) fn note_writes(&mut self, expr: &HirExpr) {
        if let Mode::Stamp = self.mode {
            return;
        }
        let mut w: Vec<Term> = Vec::new();
        collect_writes(expr, &mut w, &self.self_aliases);
        self.cur.writes.extend(w);
        // A call / closure / async can mutate `self` (directly, through a
        // `Shared` alias, or later via a captured field) — conservatively kill
        // every field relation at such a node.
        if contains_field_barrier(expr, &self.self_aliases) {
            self.cur.has_call = true;
        }
        scan_grow_calls(expr, &mut self.cur.grows);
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
                };
                scan.visit_expr(expr);
                scan.any
            };
            if any {
                self.cur.cs_barrier = true;
                self.cur.size_effects.extend(effs);
                // A ceiling is a property of the *term*, not of this node — the
                // flow re-injects it everywhere, exactly like the `cs ≥ 0` floor.
                // Keep the tightest seen, so two accessors of differing width on
                // the same place cannot loosen it.
                for (k, cap) in caps {
                    let slot = self.cs_caps.entry(k).or_insert(cap);
                    *slot = (*slot).min(cap);
                }
                self.cur.calls.extend(calls);
            }
        }
    }
}
