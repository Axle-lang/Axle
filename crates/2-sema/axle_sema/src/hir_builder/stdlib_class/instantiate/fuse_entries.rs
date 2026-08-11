//! Fuse two parallel type-parameter arrays into one array of pairs, per
//! instantiation.
//!
//! A container written as struct-of-arrays — `keys : K[]` beside
//! `values : V[]` — keeps key and value at two addresses. That is the right shape
//! when the key array is *denser* than the alternative: for `K = string` its slot
//! is an 8-byte pointer where an inline `String` header would be 24, so halving
//! the key array pays for the extra array. For `K = V = i64` there is nothing to
//! halve.
//!
//! So when both element types are plain scalars, this replaces the pair of fields
//! with a single `entries : Entry[]`, where `Entry` is a two-field struct minted
//! for *this* instantiation — key and value in one slot, one cache line, and one
//! buffer where there were two.
//!
//! # What it actually buys, measured
//!
//! Not what the cache-line argument predicts. On **one long-lived map** the gain
//! is almost nothing, and it peaks in L3 rather than growing with size: 1.00× at
//! a 0.13 MB table, 1.08× at 1.05 MB, 1.06× at 4.19 MB, 1.01× at 16.8 MB, 1.02×
//! at 67 MB. Removing a cache line is worth little when that line comes from L2,
//! and past L3 the probe pays back what the hit saves — it now pulls a 16-byte
//! entry where it pulled 8 bytes of key.
//!
//! The win is **map churn**: one `malloc` and one `free` per map instead of two,
//! and one buffer to fill instead of two. A workload that creates and destroys
//! maps gains 1.14× (thousands of L2-sized maps) to 1.39× (thousands of ~1 MB
//! maps), and the single-map L2 case at 1.00× is the control that says so — same
//! cache regime, no churn, no gain.
//!
//! Which is worth stating plainly: the layout argument that motivated this is
//! real but small, and the allocation it removes is the part that pays.
//!
//! # Which way it declines
//!
//! Towards **not fusing**. Every step here is a recogniser, and anything it does
//! not recognise leaves the instantiation in its struct-of-arrays form, which is
//! what compiles today. A missed fusion costs a cache line; a wrong one reads the
//! wrong bytes, so the recognisers are narrow by construction and
//! [`verify_uses`] runs over the **template** — before anything is minted or
//! rewritten — rather than trusting a shape mid-rewrite.

use crate::hir_builder::ctx::LowerCtx;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirExpr, HirExprKind, HirField, HirFieldExpr, HirLValue, HirStmt, HirStmtKind,
    HirType, HirTypeDef, LocalId, NodeBuilder, TypeId, Visibility,
};
use std::collections::HashMap;

/// A type that fits in a scalar slot and needs no per-element release — the only
/// element pair this fusion handles.
///
/// A `string`, a class handle or a `Shared<U>` is deliberately excluded even
/// though it is also 8 bytes: its array carries a per-element cleanup
/// disposition, and a struct element would need one **per field inside** the
/// element, which the array walker does not model. Fusing those is a separate
/// piece of work; excluding them is not a compromise, because struct-of-arrays
/// is the measured-better layout for a pointer key anyway.
fn is_plain_scalar(ty: &HirType) -> bool {
    matches!(
        ty,
        HirType::I8
            | HirType::I16
            | HirType::I32
            | HirType::I64
            | HirType::F32
            | HirType::F64
            | HirType::Bool
            | HirType::Char
    )
}

/// The element type of a template field declared `T[]` over a type parameter,
/// or `None` for any other field shape.
///
/// Keying on "an array whose element is a type parameter" rather than on a field
/// *name* is what keeps this general: it is the property that makes two fields a
/// candidate pair, and it excludes the control-byte array (`meta : i8[]`, a
/// concrete element) without naming anything.
fn type_param_array(ty: &HirType) -> Option<u32> {
    match ty {
        HirType::Array { elem, .. } => match elem.as_ref() {
            HirType::TypeParam(i) => Some(*i),
            _ => None,
        },
        _ => None,
    }
}

/// The candidate pair: **exactly two** fields whose declared type is an array
/// over a type parameter, in declaration order.
///
/// Exactly two, not "the first two": a template with three such arrays is a
/// shape this pass has not been shown to handle, so it declines rather than
/// guessing which two travel together.
pub(super) fn candidate_pair(template_fields: &[HirField]) -> Option<(u32, u32)> {
    let mut found: Vec<u32> = Vec::new();
    for (idx, f) in template_fields.iter().enumerate() {
        if type_param_array(&f.ty).is_some() {
            found.push(idx as u32);
        }
    }
    match found.as_slice() {
        [a, b] => Some((*a, *b)),
        _ => None,
    }
}

/// `true` when both fused element types, after substitution, are plain scalars.
pub(super) fn args_qualify(substituted: &[HirField], key_idx: u32, val_idx: u32) -> bool {
    let elem = |i: u32| match substituted.get(i as usize).map(|f| &f.ty) {
        Some(HirType::Array { elem, .. }) => Some(elem.as_ref().clone()),
        _ => None,
    };
    match (elem(key_idx), elem(val_idx)) {
        (Some(k), Some(v)) => is_plain_scalar(&k) && is_plain_scalar(&v),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::Visibility;

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.into(),
            ty,
            span: Span::dummy(),
            visibility: Visibility::Private,
        }
    }
    fn arr(elem: HirType) -> HirType {
        HirType::Array {
            elem: Box::new(elem),
            size: axle_hir::ArraySize::Dynamic,
        }
    }

    /// The control-byte array has a concrete element, so the pair is the two
    /// type-parameter arrays and nothing else — no field name is consulted.
    #[test]
    fn test_candidate_pair_skips_the_concrete_element_array() {
        let fields = vec![
            field("meta", arr(HirType::I8)),
            field("keys", arr(HirType::TypeParam(0))),
            field("values", arr(HirType::TypeParam(1))),
            field("cap", HirType::I64),
        ];
        assert_eq!(candidate_pair(&fields), Some((1, 2)));
    }

    /// Three such arrays is a shape this pass has not been shown to handle:
    /// declining beats picking two of them.
    #[test]
    fn test_candidate_pair_declines_three_type_param_arrays() {
        let fields = vec![
            field("a", arr(HirType::TypeParam(0))),
            field("b", arr(HirType::TypeParam(1))),
            field("c", arr(HirType::TypeParam(2))),
        ];
        assert_eq!(candidate_pair(&fields), None);
    }

    /// A single one is not a pair either.
    #[test]
    fn test_candidate_pair_declines_a_lone_type_param_array() {
        let fields = vec![field("a", arr(HirType::TypeParam(0)))];
        assert_eq!(candidate_pair(&fields), None);
    }

    /// Two scalars qualify; a pointer-shaped element does not, because its array
    /// carries a per-element release this fusion does not model.
    #[test]
    fn test_args_qualify_scalars_yes_string_no() {
        let scalars = vec![
            field("meta", arr(HirType::I8)),
            field("keys", arr(HirType::I64)),
            field("values", arr(HirType::F64)),
        ];
        assert!(args_qualify(&scalars, 1, 2));
        let stringy = vec![
            field("meta", arr(HirType::I8)),
            field("keys", arr(HirType::String)),
            field("values", arr(HirType::I64)),
        ];
        assert!(!args_qualify(&stringy, 1, 2));
    }
}

/// The fusion decided for one instantiation.
pub(super) struct Plan {
    /// Template field index of the key array.
    key_idx: u32,
    /// Template field index of the value array.
    val_idx: u32,
    /// The `Entry` struct minted for this instantiation.
    entry_ty: TypeId,
    /// Instance field index the fused `entries` array lands at.
    entry_idx: u32,
    /// Template field index → instance field index. `None` for the two fused
    /// fields, which no longer exist on the instance and are reached through the
    /// entry projection instead.
    remap: Vec<Option<u32>>,
    /// The instance's field list, with the pair replaced by `entries`.
    pub(super) fields: Vec<HirField>,
}

/// Which half of an entry a rewritten access projects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Half {
    Key,
    Value,
}

impl Half {
    fn field_index(self) -> u32 {
        match self {
            Half::Key => 0,
            Half::Value => 1,
        }
    }
}

/// Decide the fusion for one instantiation, minting the entry struct and building
/// the instance's field list. `None` leaves the instantiation struct-of-arrays.
///
/// Runs **before** the mint, so a shape this pass cannot rewrite is declined
/// while the instantiation is still untouched.
pub(super) fn plan(
    ctx: &mut LowerCtx,
    template_fields: &[HirField],
    substituted: &[HirField],
    template_methods: &[FunctionId],
    pretty_name: &str,
    span: axle_diagnostics::Span,
) -> Option<Plan> {
    let (key_idx, val_idx) = candidate_pair(template_fields)?;
    if !args_qualify(substituted, key_idx, val_idx) {
        return None;
    }
    // Every use of either field, in every template body, must be one this pass
    // rewrites. Checked here rather than mid-rewrite: an unrecognised use after
    // the fields are gone would leave the instance referring to a field that no
    // longer exists.
    if !uses_are_rewritable(ctx, template_methods, key_idx, val_idx) {
        return None;
    }

    let key_elem = array_elem(substituted, key_idx)?;
    let val_elem = array_elem(substituted, val_idx)?;
    let entry_ty = ctx.program.push_type(HirTypeDef::Struct {
        name: format!("{pretty_name}::Entry"),
        fields: vec![
            HirField {
                name: "k".into(),
                ty: key_elem,
                span,
                visibility: Visibility::Public,
            },
            HirField {
                name: "v".into(),
                ty: val_elem,
                span,
                visibility: Visibility::Public,
            },
        ],
        implements: Vec::new(),
        methods: Vec::new(),
        // Concrete by construction: the fusion only fires once `K` and `V` are
        // resolved, so the entry needs no parameters of its own.
        type_params: Vec::new(),
        type_args: Vec::new(),
        template_id: None,
        span,
    });

    // Drop the pair, append `entries`. Appending rather than reusing the key's
    // slot keeps the remap a single forward shift.
    let mut fields: Vec<HirField> = Vec::with_capacity(substituted.len() - 1);
    let mut remap: Vec<Option<u32>> = Vec::with_capacity(substituted.len());
    for (idx, f) in substituted.iter().enumerate() {
        let idx = idx as u32;
        if idx == key_idx || idx == val_idx {
            remap.push(None);
            continue;
        }
        remap.push(Some(fields.len() as u32));
        fields.push(f.clone());
    }
    let entry_idx = fields.len() as u32;
    fields.push(HirField {
        name: "entries".into(),
        ty: HirType::Array {
            elem: Box::new(HirType::User(entry_ty)),
            size: axle_hir::ArraySize::Dynamic,
        },
        span,
        visibility: Visibility::Private,
    });

    Some(Plan {
        key_idx,
        val_idx,
        entry_ty,
        entry_idx,
        remap,
        fields,
    })
}

/// The substituted element type of field `idx`, when it is an array.
fn array_elem(fields: &[HirField], idx: u32) -> Option<HirType> {
    match fields.get(idx as usize).map(|f| &f.ty) {
        Some(HirType::Array { elem, .. }) => Some(elem.as_ref().clone()),
        _ => None,
    }
}

/// `true` when every use of the two fields, across every template body, is a
/// shape [`rewrite`] handles.
fn uses_are_rewritable(
    ctx: &LowerCtx,
    template_methods: &[FunctionId],
    key_idx: u32,
    val_idx: u32,
) -> bool {
    for &fid in template_methods {
        let Some(f) = ctx.program.functions.get(fid.0 as usize) else {
            return false;
        };
        let mut check = UseCheck {
            key_idx,
            val_idx,
            aliases: Vec::new(),
            ok: true,
        };
        check.visit_block_ref(&f.body);
        if !check.ok {
            return false;
        }
    }
    true
}

/// Counts the fused fields' uses and rejects any that is not an indexing, an
/// array allocation, or a whole-array bind to a local.
struct UseCheck {
    key_idx: u32,
    val_idx: u32,
    /// Locals bound to a whole fused array, so their scope-exit release is
    /// recognised rather than counted as an unhandled bare use.
    aliases: Vec<u32>,
    ok: bool,
}

impl UseCheck {
    fn is_fused_self_field(&self, e: &HirExpr) -> bool {
        matches!(&e.kind, HirExprKind::Field(f)
            if matches!(f.receiver.kind, HirExprKind::SelfExpr)
                && (f.index == self.key_idx || f.index == self.val_idx))
    }

    /// Walk statements, allowing the two statement-level shapes and descending
    /// into everything else with the expression rule.
    fn visit_block_ref(&mut self, block: &axle_hir::HirBlock) {
        for stmt in &block.stmts {
            self.visit_stmt_ref(stmt);
        }
        if let Some(result) = block.result.as_ref() {
            self.visit_expr_ref(result);
        }
    }

    fn visit_stmt_ref(&mut self, stmt: &HirStmt) {
        // `self.<fused> = malloc<T>(n)` and `let x : T[] = self.<fused>` are the
        // two statement shapes; their fused-field operand is consumed here so the
        // expression rule below never sees it bare.
        if let HirStmtKind::Expression(e) = &stmt.kind {
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Field {
                    receiver, index, ..
                } = &a.target
                {
                    if matches!(receiver.kind, HirExprKind::SelfExpr)
                        && (*index == self.key_idx || *index == self.val_idx)
                    {
                        if matches!(a.value.kind, HirExprKind::MallocArray(_)) {
                            return;
                        }
                        self.ok = false;
                        return;
                    }
                }
            }
        }
        if let HirStmtKind::VariableDecl(d) = &stmt.kind {
            if let Some(init) = d.init.as_ref() {
                if self.is_fused_self_field(init) {
                    self.aliases.push(d.local.0);
                    return;
                }
            }
        }
        // The scope-exit release of a whole-array alias. Both halves alias one
        // buffer after the fusion, so one of the two releases has to go — and it
        // is a shape the rewrite must be able to find, not one to trip over.
        if let HirStmtKind::FreeArray { ptr, .. } = &stmt.kind {
            if let HirExprKind::Local(l) = &ptr.kind {
                if self.aliases.contains(&l.0) {
                    return;
                }
            }
        }
        walk_stmt_ref(self, stmt);
    }

    fn visit_expr_ref(&mut self, e: &HirExpr) {
        // The only bare use allowed is as the receiver of an indexing.
        if let HirExprKind::Index(i) = &e.kind {
            if self.is_fused_self_field(&i.receiver) {
                self.visit_expr_ref(&i.idx);
                return;
            }
        }
        if let HirExprKind::Assign(a) = &e.kind {
            if let HirLValue::Index { receiver, idx, .. } = &a.target {
                if self.is_fused_self_field(receiver) {
                    self.visit_expr_ref(idx);
                    self.visit_expr_ref(&a.value);
                    return;
                }
            }
        }
        if self.is_fused_self_field(e) {
            self.ok = false;
            return;
        }
        walk_expr_ref(self, e);
    }
}

/// Minimal read-only descent. The canonical `HirVisit` would serve, but the
/// checker needs to *consume* a matched shape before its children are walked,
/// which a post-order visit cannot express.
fn walk_stmt_ref(c: &mut UseCheck, stmt: &HirStmt) {
    struct Bridge<'a>(&'a mut UseCheck);
    impl axle_hir::visitor::HirVisit for Bridge<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0.visit_expr_ref(e);
        }
        fn visit_stmt(&mut self, s: &HirStmt) {
            self.0.visit_stmt_ref(s);
        }
    }
    let mut b = Bridge(c);
    axle_hir::visitor::walk_hir_stmt(&mut b, stmt);
}

fn walk_expr_ref(c: &mut UseCheck, e: &HirExpr) {
    struct Bridge<'a>(&'a mut UseCheck);
    impl axle_hir::visitor::HirVisit for Bridge<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            self.0.visit_expr_ref(e);
        }
        fn visit_stmt(&mut self, s: &HirStmt) {
            self.0.visit_stmt_ref(s);
        }
    }
    let mut b = Bridge(c);
    axle_hir::visitor::walk_hir_expr(&mut b, e);
}

/// Rewrite the instance's cloned bodies onto the fused layout.
///
/// `false` means a shape reached the rewriter that [`uses_are_rewritable`] should
/// have declined — a real inconsistency between the two, never a legitimate skip,
/// so the caller fails the instantiation loudly rather than emitting a body that
/// names a field the instance no longer has.
pub(super) fn rewrite(ctx: &mut LowerCtx, plan: &Plan, instance_methods: &[FunctionId]) -> bool {
    // Detach the function table so `ctx` stays available for node minting while
    // the bodies are mutated.
    let mut functions = std::mem::take(&mut ctx.program.functions);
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
        // A local that used to hold one of the pair now holds the entry array.
        let entry_array = HirType::Array {
            elem: Box::new(HirType::User(plan.entry_ty)),
            size: axle_hir::ArraySize::Dynamic,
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
            size: axle_hir::ArraySize::Dynamic,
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

impl HirVisitMut for Rewrite<'_, '_> {
    /// Statement level: drop the second allocation of the pair, and re-point the
    /// first — plus every whole-array bind — at the fused field.
    fn visit_block(&mut self, block: &mut axle_hir::HirBlock) {
        let mut out: Vec<HirStmt> = Vec::with_capacity(block.stmts.len());
        for mut stmt in std::mem::take(&mut block.stmts) {
            // `self.<value half> = malloc<V>(n)` — the pair is one array now, so
            // the second allocation goes. The first is re-pointed and its element
            // type becomes the entry, which is what makes the stride the pair's.
            if let HirStmtKind::Expression(e) = &mut stmt.kind {
                if let HirExprKind::Assign(a) = &mut e.kind {
                    if let HirLValue::Field {
                        receiver, index, ..
                    } = &mut a.target
                    {
                        if matches!(receiver.kind, HirExprKind::SelfExpr) {
                            if *index == self.plan.val_idx {
                                continue;
                            }
                            if *index == self.plan.key_idx {
                                *index = self.plan.entry_idx;
                                if let HirExprKind::MallocArray(m) = &mut a.value.kind {
                                    m.elem = HirType::User(self.plan.entry_ty);
                                }
                                out.push(stmt);
                                continue;
                            }
                        }
                    }
                }
            }
            // The value half's scope-exit release. Both aliases point at one
            // buffer now, so releasing both is a double free — which is exactly
            // how this showed up: the single-`put` probe passed and the 2M-insert
            // bench aborted in the allocator, because only a rehash creates the
            // second alias.
            if let HirStmtKind::FreeArray { ptr, .. } = &stmt.kind {
                if let HirExprKind::Local(l) = &ptr.kind {
                    if self.alias.get(&l.0) == Some(&Half::Value) {
                        continue;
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
                        size: axle_hir::ArraySize::Dynamic,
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
                let target = std::mem::replace(&mut a.target, HirLValue::Local(LocalId::new(0)));
                if let HirLValue::Index {
                    receiver,
                    mut idx,
                    idx_signedness,
                    check,
                    len_source,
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
                        }),
                    );
                    a.target = HirLValue::Field {
                        receiver: Box::new(indexed),
                        index: half.field_index(),
                        origin: self.plan.entry_ty,
                    };
                }
                let mut value = std::mem::replace(
                    &mut a.value,
                    Box::new(HirExpr::new(
                        axle_hir::HirNodeId::new(0),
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
            let mut inner = std::mem::replace(
                expr,
                HirExpr::new(
                    axle_hir::HirNodeId::new(0),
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
        axle_hir::visitor::walk_hir_lvalue_mut(self, lvalue);
    }
}

/// Register the fused instance's field layout, which the access checks and the
/// relational class invariants read by index.
///
/// Built from the plan's own field list rather than cloned-and-remapped from the
/// template: the list is already the instance's, so there is one description of
/// the layout instead of two that must agree.
pub(super) fn install_field_layout(ctx: &mut LowerCtx, instance_id: TypeId, plan: &Plan) {
    let layout: Vec<_> = plan
        .fields
        .iter()
        .map(|f| crate::hir_builder::ctx::FieldLayoutEntry {
            name: f.name.clone(),
            ty: f.ty.clone(),
            visibility: axle_ast::Visibility::Private,
            is_readonly: false,
        })
        .collect();
    ctx.naming.sigs.field_layouts.insert(instance_id, layout);
}
