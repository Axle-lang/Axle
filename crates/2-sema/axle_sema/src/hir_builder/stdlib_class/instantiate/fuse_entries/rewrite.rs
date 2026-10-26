//! Re-point an instantiation's cloned bodies onto the fused `entries` array.
//!
//! Runs only after [`super::verify`] has cleared every use of the pair over the
//! **template**, so a shape reaching this file that it cannot rewrite is a real
//! inconsistency between the two — never a legitimate skip — and fails the
//! instantiation loudly rather than emitting a body naming a field that no
//! longer exists.
//!
//! # The load-bearing detail
//!
//! Both the field **index** and the expression's own `ty` move. Codegen takes
//! the element stride from the receiver's type, so a receiver left at `i64[]`
//! over an array of 16-byte entries addresses every other slot — which is how
//! this first showed up: the keys still compared equal often enough for the map
//! to look right, and the values came back from the wrong slots.

use std::collections::HashMap;
use std::mem;

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    visitor, AccessBytes, ArraySize, FunctionId, HirExpr, HirExprKind, HirFieldExpr, HirLValue,
    HirNodeId, HirStmt, HirStmtKind, HirType, LocalId, NodeBuilder,
};

use super::{Half, Plan};
use crate::hir_builder::ctx::LowerCtx;

/// Rewrite the instance's cloned bodies onto the fused layout.
///
/// `false` means a shape reached the rewriter that [`uses_are_rewritable`]
/// should have declined — the hard failure the module doc describes, not a skip.
pub(in crate::hir_builder::stdlib_class::instantiate) fn rewrite(
    ctx: &mut LowerCtx,
    plan: &Plan,
    instance_methods: &[FunctionId],
) -> bool {
    // Detach the function table so `ctx` stays available for node minting while
    // the bodies are mutated.
    let mut functions = mem::take(&mut ctx.program.functions);
    let mut ok = true;
    for &fid in instance_methods {
        let Some(f) = functions.get_mut(fid.0 as usize) else {
            ok = false;
            continue;
        };
        let mut rw = Rewrite {
            ctx,
            plan,
            alias: HashMap::new(),
            ok: true,
        };
        rw.visit_block(&mut f.body);
        if !rw.ok {
            ok = false;
        }
        // After the rewrite a local that held one of the pair holds the entry array.
        let entry_array = HirType::Array {
            elem: Box::new(HirType::User(plan.entry_ty)),
            size: ArraySize::Dynamic,
        };
        let aliased: Vec<u32> = {
            let mut rw2 = Rewrite {
                ctx,
                plan,
                alias: HashMap::new(),
                ok: true,
            };
            rw2.collect_aliases(&f.body);
            rw2.alias.keys().copied().collect()
        };
        for l in f.locals.iter_mut() {
            if aliased.contains(&l.id.0) {
                l.ty = entry_array.clone();
            }
        }
    }
    ctx.program.functions = functions;
    ok
}

struct Rewrite<'a, 'c> {
    ctx: &'a mut LowerCtx,
    plan: &'c Plan,
    /// Locals bound to one of the pair, and which half they project.
    alias: HashMap<u32, Half>,
    ok: bool,
}

impl NodeBuilder for Rewrite<'_, '_> {
    fn node_ids(&mut self) -> &mut axle_hir::NodeIdAllocator {
        self.ctx.node_ids()
    }
}

impl Rewrite<'_, '_> {
    /// Which half a `self.<field>` expression denotes, if it is one of the pair.
    fn half_of_self_field(&self, e: &HirExpr) -> Option<Half> {
        let HirExprKind::Field(f) = &e.kind else {
            return None;
        };
        if !matches!(f.receiver.kind, HirExprKind::SelfExpr) {
            return None;
        }
        if f.index == self.plan.key_idx {
            Some(Half::Key)
        } else if f.index == self.plan.val_idx {
            Some(Half::Value)
        } else {
            None
        }
    }

    /// Which half `e` denotes — one of the pair on `self`, or a local bound to
    /// one of them.
    fn half_of(&self, e: &HirExpr) -> Option<Half> {
        self.half_of_self_field(e).or_else(|| match &e.kind {
            HirExprKind::Local(l) => self.alias.get(&l.0).copied(),
            _ => None,
        })
    }

    /// The fused array's type.
    fn entry_array(&self) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::User(self.plan.entry_ty)),
            size: ArraySize::Dynamic,
        }
    }

    /// Re-point the receiver of an indexing at the fused array.
    ///
    /// Both the field index **and** the expression's own `ty` move, and the `ty`
    /// is the load-bearing half: codegen takes the element stride from the
    /// receiver's type, so a receiver left at `i64[]` over an array of 16-byte
    /// entries addresses every other slot. That is how this showed up — the keys
    /// still compared equal often enough for the map to look right, and the
    /// values came back from the wrong slots.
    ///
    /// A local bound to the whole array needs the same treatment at **every use
    /// site**, not just at its declaration: the declared type and the type on each
    /// `Local` expression node are two separate carriers.
    fn point_at_entries(&self, e: &mut HirExpr) {
        if let HirExprKind::Field(f) = &mut e.kind {
            f.index = self.plan.entry_idx;
        }
        e.ty = self.entry_array();
    }

    /// Retype an indexing's receiver — a `self.<fused>` field or an alias local —
    /// onto the fused array.
    fn retype_receiver(&mut self, recv: &mut HirExpr) {
        match &recv.kind {
            HirExprKind::Field(_) if self.half_of_self_field(recv).is_some() => {
                self.point_at_entries(recv)
            }
            HirExprKind::Local(l) if self.alias.contains_key(&l.0) => recv.ty = self.entry_array(),
            _ => {}
        }
    }

    /// Wrap `inner` (an indexing of the entry array) in the projection of `half`.
    fn project(&mut self, inner: HirExpr, half: Half, ty: HirType) -> HirExpr {
        let span = inner.span;
        self.build_expr(
            span,
            ty,
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(inner),
                half.field_index(),
                self.plan.entry_ty,
            )),
        )
    }

    /// Record the locals bound to one of the pair, without rewriting.
    fn collect_aliases(&mut self, block: &axle_hir::HirBlock) {
        for stmt in &block.stmts {
            if let HirStmtKind::VariableDecl(d) = &stmt.kind {
                if let Some(half) = d.init.as_ref().and_then(|i| self.half_of_self_field(i)) {
                    self.alias.insert(d.local.0, half);
                }
            }
        }
    }
}

/// What the fusion did to a statement that might allocate one half of the pair.
enum AllocationFate {
    /// The value half's allocation: the pair is one array now, so it goes.
    Dropped,
    /// The key half's allocation, re-pointed at the entry array.
    Repointed,
    /// Not an allocation of either half.
    Unrelated,
}

impl Rewrite<'_, '_> {
    /// `self.<half> = malloc<…>(n)`. The key half is re-pointed and its element
    /// type becomes the entry, which makes the stride the pair's.
    fn fuse_allocation(&self, stmt: &mut HirStmt) -> AllocationFate {
        let HirStmtKind::Expression(e) = &mut stmt.kind else {
            return AllocationFate::Unrelated;
        };
        let HirExprKind::Assign(a) = &mut e.kind else {
            return AllocationFate::Unrelated;
        };
        let HirLValue::Field {
            receiver, index, ..
        } = &mut a.target
        else {
            return AllocationFate::Unrelated;
        };
        if !matches!(receiver.kind, HirExprKind::SelfExpr) {
            return AllocationFate::Unrelated;
        }
        if *index == self.plan.val_idx {
            return AllocationFate::Dropped;
        }
        if *index != self.plan.key_idx {
            return AllocationFate::Unrelated;
        }
        *index = self.plan.entry_idx;
        if let HirExprKind::MallocArray(m) = &mut a.value.kind {
            m.elem = HirType::User(self.plan.entry_ty);
            // The node's type moves with its payload: both carry the element,
            // and a node typed `K` whose payload allocates `Entry` answers the
            // stride question two ways.
            a.value.ty = self.entry_array();
        }
        AllocationFate::Repointed
    }
}

impl HirVisitMut for Rewrite<'_, '_> {
    /// Statement level: drop the second allocation of the pair, and re-point the
    /// first — plus every whole-array bind — at the fused field.
    fn visit_block(&mut self, block: &mut axle_hir::HirBlock) {
        let mut out: Vec<HirStmt> = Vec::with_capacity(block.stmts.len());
        for mut stmt in mem::take(&mut block.stmts) {
            match self.fuse_allocation(&mut stmt) {
                AllocationFate::Dropped => continue,
                AllocationFate::Repointed => {
                    out.push(stmt);
                    continue;
                }
                AllocationFate::Unrelated => {}
            }
            // The value half's scope-exit release goes: both aliases share one
            // buffer, so releasing both is a double free. The key half's release
            // survives and frees the fused buffer, so its operand takes the entry
            // array's type, from which codegen sizes the release.
            if let HirStmtKind::FreeArray { ptr, .. } = &mut stmt.kind {
                if let HirExprKind::Local(l) = &ptr.kind {
                    match self.alias.get(&l.0) {
                        Some(Half::Value) => continue,
                        Some(Half::Key) => ptr.ty = self.entry_array(),
                        None => {}
                    }
                }
            }
            // `let x : T[] = self.<half>` — both halves keep their local and both
            // point at the same array; the projection happens at each indexing,
            // so no local has to be merged away.
            if let HirStmtKind::VariableDecl(d) = &mut stmt.kind {
                if let Some(half) = d.init.as_ref().and_then(|i| self.half_of_self_field(i)) {
                    self.alias.insert(d.local.0, half);
                    if let Some(init) = d.init.as_mut() {
                        self.point_at_entries(init);
                    }
                    d.ty = HirType::Array {
                        elem: Box::new(HirType::User(self.plan.entry_ty)),
                        size: ArraySize::Dynamic,
                    };
                    out.push(stmt);
                    continue;
                }
            }
            walk_hir_stmt_mut(self, &mut stmt);
            out.push(stmt);
        }
        if let Some(result) = block.result.as_mut() {
            self.visit_expr(result);
        }
        block.stmts = out;
    }

    /// **Pre-order** on the two shapes that consume a fused-field reference, then
    /// post-order for everything else.
    ///
    /// The order is the whole correctness of this: a post-order walk sees
    /// `self.<half>` bare, as the receiver child of the indexing that gives it
    /// meaning, and a bare fused reference is exactly what has no rewrite. So each
    /// shape is matched at its root, rewritten, and its remaining operands visited
    /// by hand — a rewritten subtree is never re-entered, which is also what keeps
    /// the field remap from firing a second time on an index it has already moved.
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // `self.<half>[i] = v` / `alias[i] = v` → `entries[i].<k|v> = v`.
        if let HirExprKind::Assign(a) = &mut expr.kind {
            let half = match &a.target {
                HirLValue::Index { receiver, .. } => self.half_of(receiver),
                _ => None,
            };
            if let Some(half) = half {
                let target = mem::replace(&mut a.target, HirLValue::Local(LocalId::new(0)));
                if let HirLValue::Index {
                    receiver,
                    mut idx,
                    idx_signedness,
                    check,
                    len_source,
                    ..
                } = target
                {
                    let mut recv = receiver;
                    self.retype_receiver(&mut recv);
                    self.visit_expr(&mut idx);
                    let span = recv.span;
                    let indexed = self.build_expr(
                        span,
                        HirType::User(self.plan.entry_ty),
                        HirExprKind::Index(axle_hir::HirIndexExpr {
                            receiver: recv,
                            idx,
                            idx_signedness,
                            check,
                            len_source,
                            bytes: AccessBytes::default(),
                        }),
                    );
                    a.target = HirLValue::Field {
                        receiver: Box::new(indexed),
                        index: half.field_index(),
                        origin: self.plan.entry_ty,
                        bytes: AccessBytes::default(),
                    };
                }
                let mut value = mem::replace(
                    &mut a.value,
                    Box::new(HirExpr::new(
                        HirNodeId::new(0),
                        expr.span,
                        HirType::Unit,
                        HirExprKind::SelfExpr,
                    )),
                );
                self.visit_expr(&mut value);
                if let HirExprKind::Assign(a) = &mut expr.kind {
                    a.value = value;
                }
                return;
            }
        }

        // `self.<half>[i]` / `alias[i]` → `entries[i].<k|v>`.
        let read_half = match &expr.kind {
            HirExprKind::Index(i) => self.half_of(&i.receiver),
            _ => None,
        };
        if let Some(half) = read_half {
            let ty = expr.ty.clone();
            let span = expr.span;
            let mut inner = mem::replace(
                expr,
                HirExpr::new(
                    HirNodeId::new(0),
                    span,
                    HirType::Unit,
                    HirExprKind::SelfExpr,
                ),
            );
            if let HirExprKind::Index(i) = &mut inner.kind {
                self.retype_receiver(&mut i.receiver);
                self.visit_expr(&mut i.idx);
            }
            inner.ty = HirType::User(self.plan.entry_ty);
            *expr = self.project(inner, half, ty);
            return;
        }

        walk_hir_expr_mut(self, expr);

        // Every other field of the instance shifted by the pair's removal.
        if let HirExprKind::Field(f) = &mut expr.kind {
            if matches!(f.receiver.kind, HirExprKind::SelfExpr) {
                match self.plan.remap.get(f.index as usize) {
                    Some(Some(new_idx)) => f.index = *new_idx,
                    // A fused field still reachable here is the inconsistency
                    // `uses_are_rewritable` exists to prevent.
                    Some(None) => self.ok = false,
                    None => {}
                }
            }
        }
    }

    fn visit_lvalue(&mut self, lvalue: &mut HirLValue) {
        if let HirLValue::Field {
            receiver, index, ..
        } = lvalue
        {
            if matches!(receiver.kind, HirExprKind::SelfExpr) {
                match self.plan.remap.get(*index as usize) {
                    Some(Some(new_idx)) => *index = *new_idx,
                    Some(None) => self.ok = false,
                    None => {}
                }
            }
        }
        visitor::walk_hir_lvalue_mut(self, lvalue);
    }
}
