//! Growth-helper recognition + the "grow transfer" — crossing the difference
//! domain's one blind spot for the `ArrayList` `size <= cap` tier.
//!
//! `ArrayList` doubles its capacity: `__growTo(self.cap * 2)` sets `self.cap =
//! newCap`. A **difference-bound** domain tracks only `x - y <= c` (a *constant*
//! difference), so it cannot represent `cap' = cap * 2` — a multiplication whose
//! result differs from the old value by `cap` (a variable), not a constant. Every
//! `cap`-involving invariant (`len <= cap`) is therefore lost across the grow,
//! and the write / scan accesses that rest on it keep their checks.
//!
//! This module recovers exactly the one fact that survives the doubling, as a
//! **state-checked** transfer: at a call `self.__m(self.F * k)` (k >= 2) where the
//! private helper `__m` rebinds `self.F = <that parameter>`, the post-value is
//! `F' = F_pre * k`. Given `F_pre >= 1` (proven in the pre-state — the positivity
//! tier), `F' = F_pre * k >= F_pre + 1`, so **every term `t <= F_pre` becomes
//! `t < F'`**. That is all `len <= cap` needs: `len <= cap_pre < cap'`.
//!
//! # Soundness
//! The transfer fires only when (1) the callee is a validated grow-helper —
//! rebinds `F` *exactly once*, to a bare parameter, so `F' == arg` holds — and
//! (2) the pre-state actually proves `F_pre >= 1`. An overflowing double makes
//! `arg` huge/negative, but the helper allocates `malloc(arg)` from it before the
//! caller reaches any elided access, and that allocation traps first — so the
//! fact is exactly as strong as the container's own growth (mirrors
//! [`crate::hir_analyses::relational::positivity`]). `__`-privacy (E0519) makes the helper's call sites
//! fully enumerable; a mis-recognition can only *fail* to fire (keeping a check),
//! never assert a false bound: the `F_pre >= 1` guard and the "rebinds F once to a
//! param" check are both necessary conditions for the asserted `t < F'`.

use std::collections::HashMap;

use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    ArithOp, BitOp, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirProgram,
    HirTypeDef, MethodId, TypeId,
};
use axle_sema_kernel::relational::{query_diff, Dbc, DiffKey, MaxBound};

use crate::hir_analyses::relational::cfg::Cfg;
use crate::hir_analyses::relational::decompose::is_self;
use crate::hir_analyses::relational::extract::body_has_field_barrier;
use crate::hir_analyses::relational::grow_monotone::monotone_locals;
use crate::hir_analyses::relational::terms::Term;
use crate::hir_analyses::relational::MAX_HOPS;

/// A validated grow-helper: the scalar field it rebinds, the parameter index
/// (mirrored by call `args[param]`) the new value comes from, and **every** field
/// it rebinds. The transfer proves `t < cap'` only for a `t` the helper leaves
/// unchanged — a field the helper *also* rebinds (`data = malloc(newCap)`, so
/// `data.length' == cap'`) would otherwise get the false `data.length < cap'`,
/// contradicting the re-injected `data.length == cap` and poisoning the state.
#[derive(Clone)]
pub(super) struct GrowHelper {
    pub(super) field: u32,
    pub(super) source: GrowSource,
    pub(super) rebound: Vec<u32>,
}

/// Where a grow-helper's new capacity comes from — the two places a container
/// writes the same growth.
///
/// A caller can only constrain what crosses the interface, so a helper taking
/// the new capacity as a parameter is proven at its call sites
/// (`__growTo(self.cap * 2)`). A helper that computes it internally
/// (`while (newcap < need) { newcap = newcap * 2; }`, the shape one allocation
/// must use to cover an arbitrary request) exposes nothing to constrain — the
/// growth has to be read from its own body instead. Both end at the same
/// transfer, because both establish the same thing: the field's new value is at
/// least its old one.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GrowSource {
    /// `self.F = <parameter p>` — the caller supplies the new value, and the
    /// transfer fires only where that argument is `self.F * k`.
    Param(u32),
    /// `self.F = L`, where `L` starts at `self.F` and every write to it only
    /// grows it. The helper is the whole evidence; no argument is read.
    MonotoneLocal,
}

/// A syntactic grow-call candidate found in a CFG node — a `Call` whose argument
/// `arg_pos` is `self.<field> * k`. Validated against the grow-helper set (the
/// callee must rebind exactly `field` from exactly `arg_pos`) before its transfer
/// is trusted.
#[derive(Clone, Copy)]
pub(super) struct GrowRec {
    pub(super) evidence: Evidence,
    pub(super) callee: GrowCallee,
}

/// What a call site offers a grow-helper's validation.
#[derive(Clone, Copy)]
pub(super) enum Evidence {
    /// An argument spelled `self.<field> * k` at `arg_pos`.
    ScaledArg { field: u32, arg_pos: usize },
    /// Nothing but the call itself — enough for a helper whose growth is
    /// internal, and rejected for one whose growth is its argument.
    CallItself,
}

/// The resolvable part of a call target (a grow-helper is never called
/// indirectly).
#[derive(Clone, Copy)]
pub(super) enum GrowCallee {
    Method { class: TypeId, method: MethodId },
    Function(FunctionId),
}

/// Scan `expr` for grow-call candidates: a `Call` one of whose arguments is
/// `self.F * k` / `self.F << j`, pushing `(F, arg position, callee)` for each.
pub(super) fn scan_grow_calls(expr: &HirExpr, out: &mut Vec<GrowRec>) {
    struct W<'a>(&'a mut Vec<GrowRec>);
    impl HirVisit for W<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                let callee = match &c.target {
                    HirCallTarget::Method { class, method } => Some(GrowCallee::Method {
                        class: *class,
                        method: *method,
                    }),
                    HirCallTarget::Function(fid) => Some(GrowCallee::Function(*fid)),
                    _ => None,
                };
                // The transfer stamps `t < self.<F>'` — the grown field of
                // **self**. That is sound only when the call grows *self*, i.e.
                // the receiver (`args[0]`, the lowered method self) is `self`. A
                // same-class `victim.__growTo(self.cap * 2)` (legal under E0519)
                // grows `victim`, not `self`; without this guard the transfer
                // would falsely assert `t < self.cap'` (a reproduced-class OOB).
                let receiver_is_self = c.args.first().is_some_and(is_self);
                if let Some(callee) = callee {
                    if receiver_is_self {
                        for (arg_pos, arg) in c.args.iter().enumerate() {
                            if let Some(field) = scaled_self_field(arg) {
                                self.0.push(GrowRec {
                                    evidence: Evidence::ScaledArg { field, arg_pos },
                                    callee,
                                });
                            }
                        }
                        // The call on its own, for a helper that carries its own
                        // evidence. Validation refuses it for every other kind,
                        // so recording it costs one entry and admits nothing.
                        self.0.push(GrowRec {
                            evidence: Evidence::CallItself,
                            callee,
                        });
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    W(out).visit_expr(expr);
}

/// The scaled field a grow-call candidate is sound for, or `None` — its callee
/// must be a validated grow-helper (in `helpers`) that rebinds *exactly* the
/// field the argument scales, from *exactly* the argument's position, so the
/// helper's post-value is `self.F * k` and the transfer on `F` is sound.
pub(super) fn validated_helper<'a>(
    rec: &GrowRec,
    helpers: &'a HashMap<FunctionId, GrowHelper>,
    table: &MethodTable,
) -> Option<&'a GrowHelper> {
    let fid = match rec.callee {
        GrowCallee::Function(fid) => fid,
        GrowCallee::Method { class, method } => *table.get(&(class, method))?,
    };
    let h = helpers.get(&fid)?;
    match (h.source, rec.evidence) {
        // The caller's argument is the evidence, so it must name exactly the
        // field this helper rebinds, from exactly the position it reads.
        (GrowSource::Param(p), Evidence::ScaledArg { field, arg_pos }) => {
            (h.field == field && p as usize == arg_pos).then_some(h)
        }
        // The helper's own body is the evidence; any self-receiving call to it
        // grows the field it names.
        (GrowSource::MonotoneLocal, _) => Some(h),
        _ => None,
    }
}

/// The validated grow cap-key list per CFG node: the interned key of each field a
/// validated grow-call at that node doubles. Two sequential passes — validate
/// against `payloads` (immutable), then intern into `keys` (mutable) — so the
/// borrows never overlap.
/// One validated grow at a node: the interned key of the doubled field, and the
/// keys of every field the helper *also* rebinds (excluded from the transfer, as
/// their post-value equals `cap'`, not `< cap'`).
pub(super) type GrowFact = (u32, Vec<u32>);

pub(super) fn node_grow_keys(
    scan: &mut Cfg,
    helpers: &HashMap<FunctionId, GrowHelper>,
    table: &MethodTable,
) -> Vec<Vec<GrowFact>> {
    // Pass 1: validate against the payloads (immutable borrow, released here) —
    // collect `(doubled field, rebound-field indices)` per node.
    let per_node: Vec<Vec<(u32, Vec<u32>)>> = scan
        .payloads()
        .iter()
        .map(|p| {
            p.grows
                .iter()
                .filter_map(|r| {
                    validated_helper(r, helpers, table).map(|h| (h.field, h.rebound.clone()))
                })
                .collect()
        })
        .collect();
    // Pass 2: intern the doubled field; resolve the excluded rebound fields to
    // their (already-interned) `Field` / `FieldLen` keys.
    per_node
        .into_iter()
        .map(|facts| {
            facts
                .into_iter()
                .filter_map(|(field, rebound)| {
                    let cap = scan.keys.intern(Term::Field(field))?;
                    let excluded: Vec<u32> = rebound
                        .iter()
                        .flat_map(|&i| {
                            [
                                scan.keys.get(Term::Field(i)),
                                scan.keys.get(Term::FieldLen(i)),
                            ]
                        })
                        .flatten()
                        .collect();
                    Some((cap, excluded))
                })
                .collect()
        })
        .collect()
}

/// The difference edges the capacity-doubling transfer proves at a grow node,
/// read from the **pre-kill** state: for each grown field `cap` the state proves
/// `cap >= 1`, every term `t <= cap` that the helper leaves unchanged becomes
/// `t < cap'` — because the helper rebinds `cap' = cap * k` with `k >= 2`, so
/// `cap' >= cap + 1` (given `cap >= 1`) and hence `t <= cap < cap'`. A field the
/// helper *also* rebinds (`data.length' == cap'`) is excluded — asserting
/// `data.length < cap'` would contradict the re-injected `data.length == cap`.
/// The caller applies these after the node's kills, so they describe the
/// post-grow capacity.
pub(super) fn grow_edges(
    d: &Dbc,
    facts: &[GrowFact],
    all_keys: &[u32],
) -> Vec<(DiffKey, MaxBound)> {
    let mut edges = Vec::new();
    for (cap, excluded) in facts {
        // `cap >= 1` in the pre-state:  `0 - cap <= -1`.
        if query_diff(d, 0, *cap, MAX_HOPS) > -1 {
            continue;
        }
        for &t in all_keys {
            // `t <= cap` (`t - cap <= 0`) becomes `t < cap'` (`t - cap <= -1`) —
            // unless the helper also rebinds `t`.
            if t != *cap && !excluded.contains(&t) && query_diff(d, t, *cap, MAX_HOPS) <= 0 {
                edges.push((DiffKey::new(t, *cap), MaxBound(-1)));
            }
        }
    }
    edges
}

/// Every function that is a grow-helper: it rebinds some scalar field `F`
/// **exactly once**, and that single rebind is `self.F = <a bare parameter>`.
/// Keyed by `FunctionId` so a call site can be validated by resolving its target.
/// (A field rebound twice, or to a non-parameter, is not a clean `F' == arg`
/// helper and is excluded — the transfer would be unsound.)
pub(super) fn grow_helpers(program: &HirProgram) -> HashMap<FunctionId, GrowHelper> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        // A helper whose body has a self-receiving call could rebind a field via
        // that callee (`self.__reallocData(n)`) which the direct-store scan below
        // never sees — leaving `rebound` incomplete and the transfer's exclusion
        // set unsound. Skip it: the direct-store rebind set is trustworthy only
        // when no barrier can rebind behind it.
        if body_has_field_barrier(&f.body) {
            continue;
        }
        let monotone = monotone_locals(&f.body);
        // field -> (rebind count, where its single new value came from)
        let mut rebinds: HashMap<u32, (u32, Option<GrowSource>)> = HashMap::new();
        for_each_self_field_store(&f.body, |field, rhs| {
            let entry = rebinds.entry(field).or_insert((0, None));
            entry.0 += 1;
            entry.1 = match &rhs.kind {
                HirExprKind::Param(p) => Some(GrowSource::Param(p.0)),
                HirExprKind::Local(l) if monotone.get(&l.0) == Some(&field) => {
                    Some(GrowSource::MonotoneLocal)
                }
                _ => None,
            };
        });
        let rebound: Vec<u32> = rebinds.keys().copied().collect();
        for (field, (count, source)) in &rebinds {
            if *count == 1 {
                if let Some(source) = source {
                    // A method may be a grow-helper for more than one field
                    // (`__rehashInto` sets `cap = newCap`); the first such field
                    // is enough — the transfer only needs the `F` the call's
                    // argument names, matched at the call site.
                    out.entry(f.id).or_insert(GrowHelper {
                        field: *field,
                        source: *source,
                        rebound: rebound.clone(),
                    });
                }
            }
        }
    }
    out
}

/// A `(class, method-slot) -> FunctionId` resolution table, built once from the
/// program's class definitions so a call site can be resolved without borrowing
/// the whole program (the elision loop holds `program` mutably).
pub(super) type MethodTable = HashMap<(TypeId, MethodId), FunctionId>;

/// Build the [`MethodTable`] from every class's method list.
pub(super) fn method_table(program: &HirProgram) -> MethodTable {
    let mut table = HashMap::new();
    for (id, def) in &program.types {
        if let HirTypeDef::Class { methods, .. } = def {
            for (slot, &fid) in methods.iter().enumerate() {
                table.insert((*id, MethodId::new(slot as u32)), fid);
            }
        }
    }
    table
}

/// If `arg` is `self.<field> * k` / `self.<field> << j` (a doubling-style growth
/// argument, `k >= 2` / `j >= 1`), the `(field, )` it scales. The `>= 2`
/// multiplier is what guarantees `F * k >= F + 1` for `F >= 1`.
pub(super) fn scaled_self_field(arg: &HirExpr) -> Option<u32> {
    match &arg.kind {
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            // `self.F * k` or `k * self.F`, k >= 2.
            self_field_scaled_by(&b.lhs, &b.rhs).or_else(|| self_field_scaled_by(&b.rhs, &b.lhs))
        }
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            // `self.F << j`, j >= 1  ==  self.F * 2^j.
            let field = self_field(&b.lhs)?;
            matches!(&b.rhs.kind, HirExprKind::IntLiteral(j) if *j >= 1).then_some(field)
        }
        _ => None,
    }
}

/// `self.F` scaled by a literal `>= 2` → the field index.
fn self_field_scaled_by(field_expr: &HirExpr, mult: &HirExpr) -> Option<u32> {
    let field = self_field(field_expr)?;
    matches!(&mult.kind, HirExprKind::IntLiteral(k) if *k >= 2).then_some(field)
}

/// The field index of a `self.<field>` scalar read.
pub(super) fn self_field(e: &HirExpr) -> Option<u32> {
    match &e.kind {
        HirExprKind::Field(fa) if is_self(&fa.receiver) => Some(fa.index),
        _ => None,
    }
}

/// Invoke `f(field_index, rhs)` for every `self.<field_index> = rhs` store in
/// `body` (a plain scalar/buffer rebind; an element store `self.buf[i] = v` is
/// not one).
fn for_each_self_field_store(body: &axle_hir::HirBlock, mut f: impl FnMut(u32, &HirExpr)) {
    struct W<F> {
        f: F,
    }
    impl<F: FnMut(u32, &HirExpr)> HirVisit for W<F> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Assign(a) = &e.kind {
                if let HirLValue::Field {
                    receiver, index, ..
                } = &a.target
                {
                    if is_self(receiver) {
                        (self.f)(*index, &a.value);
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    let mut w = W { f: &mut f };
    for stmt in &body.stmts {
        walk_hir_stmt(&mut w, stmt);
    }
    if let Some(result) = &body.result {
        w.visit_expr(result);
    }
}
