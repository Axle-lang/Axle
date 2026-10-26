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
//! [`super::positivity`]). `__`-privacy makes the helper's call sites
//! fully enumerable; a mis-recognition can only *fail* to fire (keeping a check),
//! never assert a false bound: the `F_pre >= 1` guard and the "rebinds F once to a
//! param" check are both necessary conditions for the asserted `t < F'`.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{
    ArithOp, BitOp, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, MethodId, ParamId,
    TypeId,
};

use axle_sema_kernel::relational::{query_diff, Dbc, DiffKey, MaxBound};

use super::field_write::for_each_self_field_write;
use crate::hir_analyses::relational::domain::decompose::{is_self, self_field};
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::graph::field_barrier::body_has_field_barrier;
use crate::hir_analyses::relational::methods::MethodTable;

/// A validated grow-helper: the scalar field it rebinds, the parameter index
/// (mirrored by call `args[param]`) the new value comes from, and **every** field
/// it rebinds. The transfer proves `t < cap'` only for a `t` the helper leaves
/// unchanged — a field the helper *also* rebinds (`data = malloc(newCap)`, so
/// `data.length' == cap'`) would otherwise get the false `data.length < cap'`,
/// contradicting the re-injected `data.length == cap` and poisoning the state.
#[derive(Clone)]
pub(crate) struct GrowHelper {
    pub(crate) field: u32,
    pub(crate) param: u32,
    pub(crate) rebound: Vec<u32>,
}

/// A syntactic grow-call candidate found in a CFG node — a `Call` whose argument
/// `arg_pos` is `self.<field> * k`. Validated against the grow-helper set (the
/// callee must rebind exactly `field` from exactly `arg_pos`) before its transfer
/// is trusted.
#[derive(Clone, Copy)]
pub(crate) struct GrowRec {
    pub(crate) field: u32,
    pub(crate) arg_pos: usize,
    pub(crate) callee: GrowCallee,
}

/// The resolvable part of a call target (a grow-helper is never called
/// indirectly).
#[derive(Clone, Copy)]
pub(crate) enum GrowCallee {
    Method { class: TypeId, method: MethodId },
    Function(FunctionId),
}

/// Scan `expr` for grow-call candidates: a `Call` one of whose arguments is
/// `self.F * k` / `self.F << j`, pushing `(F, arg position, callee)` for each.
pub(crate) fn scan_grow_calls(expr: &HirExpr, out: &mut Vec<GrowRec>, recv: Option<ParamId>) {
    struct GrowCallScan<'a> {
        out: &'a mut Vec<GrowRec>,
        recv: Option<ParamId>,
    }
    impl HirVisit for GrowCallScan<'_> {
        fn visit_expr(&mut self, e: &HirExpr) {
            if let HirExprKind::Call(c) = &e.kind {
                let callee = match &c.target {
                    HirCallTarget::Method { class, method } => Some(GrowCallee::Method {
                        class: *class,
                        method: *method,
                    }),
                    HirCallTarget::Function(fid) => Some(GrowCallee::Function(*fid)),
                    HirCallTarget::TraitMethod { .. }
                    | HirCallTarget::Builtin(_)
                    | HirCallTarget::Constructor(_)
                    | HirCallTarget::VectorBuiltin { .. }
                    | HirCallTarget::Indirect(_)
                    | HirCallTarget::Import(_) => None,
                };
                // The transfer stamps `t < self.<F>'` — **self**'s grown field, sound
                // only when the call grows *self* (the receiver, `args[0]`, is `self`).
                // A same-class `victim.__growTo(...)` grows `victim`, not `self`;
                // without this guard it would falsely assert `t < self.cap'` (a reproduced OOB).
                let receiver_is_self = c.args.first().is_some_and(|a| is_self(a, self.recv));
                if let Some(callee) = callee {
                    if receiver_is_self {
                        for (arg_pos, arg) in c.args.iter().enumerate() {
                            if let Some(field) = scaled_self_field(arg, self.recv) {
                                self.out.push(GrowRec {
                                    field,
                                    arg_pos,
                                    callee,
                                });
                            }
                        }
                    }
                }
            }
            walk_hir_expr(self, e);
        }
    }
    GrowCallScan { out, recv }.visit_expr(expr);
}

/// The scaled field a grow-call candidate is sound for, or `None` — its callee
/// must be a validated grow-helper (in `helpers`) that rebinds *exactly* the
/// field the argument scales, from *exactly* the argument's position, so the
/// helper's post-value is `self.F * k` and the transfer on `F` is sound.
pub(crate) fn validated_helper<'a>(
    rec: &GrowRec,
    helpers: &'a HashMap<FunctionId, GrowHelper>,
    table: &MethodTable,
) -> Option<&'a GrowHelper> {
    let fid = match rec.callee {
        GrowCallee::Function(fid) => fid,
        GrowCallee::Method { class, method } => table.method(class, method)?,
    };
    let helper = helpers.get(&fid)?;
    (helper.field == rec.field && helper.param as usize == rec.arg_pos).then_some(helper)
}

/// One validated grow at a CFG node.
#[derive(Debug)]
pub(crate) struct GrowFact {
    /// The interned key of the field the call doubles — the `cap` every proved
    /// `t <= cap` becomes a `t < cap'` against.
    pub(crate) cap: u32,
    /// The keys of the fields the helper rebinds besides `cap` — their value
    /// moves with the capacity, so a `t <= cap_pre` they satisfy is no `t < cap'`.
    /// [`GrowHelper::rebound`] carries the soundness argument.
    pub(crate) excluded: Vec<u32>,
}

/// The grow fact of every call in every CFG node, index-aligned with the
/// payloads.
///
/// Two passes, because validating reads `payloads` while interning writes
/// `keys`, two borrows of one [`Cfg`] that cannot overlap. The first resolves
/// each candidate against `helpers` — never against the graph — so the second
/// owns `scan` alone.
pub(crate) fn node_grow_keys(
    scan: &mut Cfg,
    helpers: &HashMap<FunctionId, GrowHelper>,
    table: &MethodTable,
) -> Vec<Vec<GrowFact>> {
    let validated: Vec<Vec<(&GrowHelper, u32)>> = scan
        .payloads()
        .iter()
        .map(|p| {
            p.grows
                .iter()
                .filter_map(|r| validated_helper(r, helpers, table).map(|h| (h, r.field)))
                .collect()
        })
        .collect();
    validated
        .into_iter()
        .map(|facts| {
            facts
                .into_iter()
                .filter_map(|(h, field)| {
                    Some(GrowFact {
                        cap: scan.keys.intern(Term::Field(field))?,
                        excluded: h
                            .rebound
                            .iter()
                            .flat_map(|&i| [Term::Field(i), Term::FieldLen(i)])
                            .filter_map(|t| scan.keys.get(t))
                            .collect(),
                    })
                })
                .collect()
        })
        .collect()
}

/// The difference edges the capacity-doubling transfer proves at a grow node,
/// read from the **pre-kill** state: for each grown field `cap` the state proves
/// `cap >= 1`, every term `t <= cap` that the helper leaves unchanged becomes
/// `t < cap'` — because the helper rebinds `cap' = cap * k` with `k >= 2`, so
/// `cap' >= cap + 1` (given `cap >= 1`) and hence `t <= cap < cap'`. The caller
/// applies these after the node's kills, so they describe the post-grow capacity.
pub(crate) fn grow_edges(
    d: &Dbc,
    facts: &[GrowFact],
    all_keys: &[u32],
) -> Vec<(DiffKey, MaxBound)> {
    let mut edges = Vec::new();
    for fact in facts {
        // `cap >= 1` in the pre-state:  `0 - cap <= -1`.
        if query_diff(d, 0, fact.cap, limits::REL_MAX_HOPS) > -1 {
            continue;
        }
        for &t in all_keys {
            // `t <= cap` (`t - cap <= 0`) becomes `t < cap'` (`t - cap <= -1`) —
            // unless the helper also rebinds `t`.
            if t != fact.cap
                && !fact.excluded.contains(&t)
                && query_diff(d, t, fact.cap, limits::REL_MAX_HOPS) <= 0
            {
                edges.push((DiffKey::new(t, fact.cap), MaxBound { limit: -1 }));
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
pub(crate) fn grow_helpers(program: &HirProgram) -> HashMap<FunctionId, GrowHelper> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        let recv = f.receiver_param();
        // A helper whose body has a self-receiving call could rebind a field via that
        // callee which the direct-store scan never sees, leaving `rebound` incomplete
        // and the exclusion set unsound. Skip it — the set is trustworthy only barrier-free.
        if body_has_field_barrier(&f.body, recv) {
            continue;
        }
        // field -> (write count, the single param the value came from)
        let mut rebinds: HashMap<u32, (u32, Option<u32>)> = HashMap::new();
        for_each_self_field_write(&f.body, recv, |w| {
            let entry = rebinds.entry(w.field).or_insert((0, None));
            entry.0 += 1;
            // A clean `F' == arg` helper stores `self.F = <bare parameter>` on
            // the receiver itself. A write through a mere possible-self
            // (`on_self` false) or a read-modify-write (`value` `None`) cannot
            // certify it, so the field stays param-less and the helper is refused
            // — the transfer would assert `F' == arg` on a value the body does
            // not store.
            entry.1 = match (w.on_self, w.value) {
                (true, Some(v)) => match &v.kind {
                    HirExprKind::Param(p) => Some(p.0),
                    _ => None,
                },
                _ => None,
            };
        });
        let rebound: Vec<u32> = rebinds.keys().copied().collect();
        for (field, (count, param)) in &rebinds {
            if *count == 1 {
                if let Some(param) = param {
                    // A method may be a grow-helper for more than one field
                    // (`__rehashInto` sets `cap = newCap`); the first such field
                    // is enough — the transfer only needs the `F` the call's
                    // argument names, matched at the call site.
                    out.entry(f.id).or_insert(GrowHelper {
                        field: *field,
                        param: *param,
                        rebound: rebound.clone(),
                    });
                }
            }
        }
    }
    out
}

/// If `arg` is `self.<field> * k` / `self.<field> << j` (a doubling-style growth
/// argument, `k >= 2` / `j >= 1`), the field index it scales. The `>= 2`
/// multiplier is what guarantees `F * k >= F + 1` for `F >= 1`.
pub(crate) fn scaled_self_field(arg: &HirExpr, recv: Option<ParamId>) -> Option<u32> {
    match &arg.kind {
        HirExprKind::ArithBinary(b) if matches!(b.op, ArithOp::Mul) => {
            // `self.F * k` or `k * self.F`, k >= 2.
            self_field_scaled_by(&b.lhs, &b.rhs, recv)
                .or_else(|| self_field_scaled_by(&b.rhs, &b.lhs, recv))
        }
        HirExprKind::BitBinary(b) if matches!(b.op, BitOp::Shl) => {
            // `self.F << j`, j >= 1  ==  self.F * 2^j.
            let field = self_field(&b.lhs, recv)?;
            matches!(&b.rhs.kind, HirExprKind::IntLiteral(j) if *j >= 1).then_some(field)
        }
        _ => None,
    }
}

/// `self.F` scaled by a literal `>= 2` → the field index.
fn self_field_scaled_by(
    field_expr: &HirExpr,
    mult: &HirExpr,
    recv: Option<ParamId>,
) -> Option<u32> {
    let field = self_field(field_expr, recv)?;
    matches!(&mult.kind, HirExprKind::IntLiteral(k) if *k >= 2).then_some(field)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::analyze_code;

    /// Whether `__grow` — the sole writer of the one-field class `Box` — is
    /// recognised as a capacity grow-helper: `self.cap` rebound exactly once,
    /// from a bare parameter. `body` is spliced into the helper.
    ///
    /// Asked of *that* function, never of the whole table: the stdlib's own
    /// constructors are recognised helpers too (`Exception(msg)` stores one field
    /// from a parameter), so a whole-table query answers `true` whatever the
    /// fixture does.
    fn helper_recognised(body: &str) -> bool {
        let source = format!(
            r#"class Box {{
    cap : i64;
    constructor() {{ self.cap = 8; }}
    fn __grow(mut self, newCap : i64) : void {{
        {body}
    }}
    pub fn grow(mut self, n : i64) : void {{ self.__grow(n); }}
}}
fn main() : i32 {{
    let mut b : Box = new Box();
    b.grow(4);
    return 0;
}}
"#
        );
        let hir = analyze_code(&source).expect("analyze");
        let helpers = grow_helpers(&hir);
        let grow = hir
            .iter_user_functions()
            .find(|f| f.name.ends_with(".__grow"))
            .expect("the fixture declares `Box::__grow`");
        helpers.contains_key(&grow.id)
    }

    #[test]
    fn test_grow_helper_single_assign_is_recognised() {
        assert!(
            helper_recognised("self.cap = newCap;"),
            "a lone `self.cap = newCap` is the clean `cap' == newCap` helper"
        );
    }

    #[test]
    fn test_grow_helper_compound_rebind_is_refused() {
        assert!(
            !helper_recognised("self.cap = newCap; self.cap -= 1;"),
            "a `-=` write to `cap` is a second rebind, so the helper cannot \
             certify `cap' == newCap`"
        );
    }

    #[test]
    fn test_grow_helper_decrement_rebind_is_refused() {
        assert!(
            !helper_recognised("self.cap = newCap; self.cap--;"),
            "a `--` write to `cap` is a second rebind and must be refused"
        );
    }
}
