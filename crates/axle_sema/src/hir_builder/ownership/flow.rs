//! Flow-sensitive ownership tracker — vague 4 of the rearchitecture
//! (`AXLE_REARCHITECTURE.md` §3.7 / F-18).
//!
//! ## Lattice
//!
//! Each binding (local or parameter) follows:
//!
//! ```text
//!                   Live
//!                    │
//!        ┌───────────┼───────────┐
//!        │           │           │
//!     LiveOwned   LiveBorrow  LiveShared
//!        │           │           │
//!        └───────────┼───────────┘
//!                    │
//!                 Consumed         (own<T> passed / moved)
//!                    │
//!                 Dropped          (free(x) explicit)
//!
//!                 MaybeConsumed    (meet of two branches that disagree)
//! ```
//!
//! ## Diagnostics emitted
//!
//! - **E0501** — `own<T>` consumed multiple times along a path. Refines
//!   the counter-based [`super::consume`] with branch awareness.
//! - **E0504** — `own<T>` argument from a `LiveBorrow` binding.
//! - **E0505** — Conditional consume: one branch consumed, another
//!   didn't, and a later read merges into `MaybeConsumed`.
//! - **E0506** — Use after `free(x)`.
//! - **E0508** — Refcount imbalance — `__retain(x)` ≠ `__release(x)`.
//!
//! E0507 (free in unreachable branch) needs full reachability analysis
//! and is queued as a follow-up.
//!
//! ## Algorithm
//!
//! Linear walk with explicit `meet` at `if`/`if-else` joins. Loops walk
//! their body once with the entry state — sufficient for a first
//! iteration; full fixpoint is queued.
//!
//! For each statement / expression visited:
//!
//! - **Read** of `Local(id)` / `Param(id)`: check `state[key].is_readable()`.
//!   Errors fire E0501 / E0505 / E0506 depending on the variant.
//! - **Write** of `Local(id)`: re-bind, transition to `LiveOwned`.
//! - **Free(Local(id))**: transition to `Dropped`.
//! - **Call(target, args)**: for each `args[i]` that is a `Local`/`Param`,
//!   look up the callee's `params[i].ownership`. If `Owned`:
//!   - source state must be readable + transferable;
//!   - if `LiveBorrow`: fire E0504, do not transition;
//!   - if `LiveOwned` / `LiveShared`: transition to `Consumed`.
//! - **`__retain(x)` / `__release(x)`**: count per-binding, emit E0508
//!   on imbalance at function end.
//! - **`if(c) then T else E`**: clone the entry state, walk T with
//!   one clone, walk E with the other, then `meet` the two — bindings
//!   in different states become `MaybeConsumed`.

use crate::error::SemanticError;
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir::{
    HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram,
    HirStmt, HirStmtKind,
};
use std::collections::HashMap;

/// Run the flow-sensitive ownership tracker on a single function.
pub fn check_function(program: &HirProgram, f: &HirFunction, errors: &mut Vec<SemanticError>) {
    // Build (id → name) maps for nicer diagnostics.
    let local_names: HashMap<u32, String> =
        f.locals.iter().map(|l| (l.id.0, l.name.clone())).collect();
    let param_names: HashMap<u32, String> =
        f.params.iter().map(|p| (p.id.0, p.name.clone())).collect();

    let mut state = State::default();
    seed_params(&f.params, &mut state);

    let mut tracker = Tracker {
        program,
        local_names: &local_names,
        param_names: &param_names,
        retain_counts: HashMap::new(),
        release_counts: HashMap::new(),
        errors,
    };

    walk_block(&mut tracker, &f.body, &mut state);

    tracker.emit_refcount_imbalance(f);
}

// ── State ─────────────────────────────────────────────────────────────

/// Audit L.2 (P-OWN-04): typed key for the binding state map.
/// Replaces the prior `u64 = PARAM_BIAS + id` / `LOCAL_BIAS + id`
/// trick — the bias arithmetic crashed silently if the id space
/// ever exceeded the magic-number window, and the key's meaning
/// was invisible at every call site (`state.get(0x1_0000_0007)`
/// is unreadable). `BindingKey::{Local, Param}` carries the same
/// information at a fraction of the cognitive cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum BindingKey {
    Local(u32),
    Param(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingState {
    LiveOwned,
    LiveBorrow,
    LiveShared,
    Consumed {
        at: Span,
    },
    Dropped {
        at: Span,
    },
    /// Branch join where one path consumed and another didn't.
    /// Carries the consume span for diagnostic context.
    MaybeConsumed {
        at: Span,
    },
}

impl BindingState {
    fn is_readable(self) -> bool {
        matches!(
            self,
            BindingState::LiveOwned | BindingState::LiveBorrow | BindingState::LiveShared
        )
    }
}

#[derive(Default, Clone, PartialEq, Eq)]
struct State {
    binds: HashMap<BindingKey, BindingState>,
}

impl State {
    fn get(&self, key: BindingKey) -> Option<BindingState> {
        self.binds.get(&key).copied()
    }

    fn set(&mut self, key: BindingKey, s: BindingState) {
        self.binds.insert(key, s);
    }

    /// Branch-join meet. For every key present in either side, decide
    /// the merged state per the lattice. Bindings only present on one
    /// side keep their state.
    fn meet(&self, other: &State) -> State {
        let mut out = State::default();
        let keys = self
            .binds
            .keys()
            .chain(other.binds.keys())
            .copied()
            .collect::<std::collections::HashSet<_>>();
        for k in keys {
            let merged = match (self.get(k), other.get(k)) {
                (None, None) => continue,
                (Some(a), Some(b)) if a == b => a,
                // Consume on one side + readable on the other → MaybeConsumed.
                (Some(BindingState::Consumed { at }), Some(b)) if b.is_readable() => {
                    BindingState::MaybeConsumed { at }
                }
                (Some(a), Some(BindingState::Consumed { at })) if a.is_readable() => {
                    BindingState::MaybeConsumed { at }
                }
                // Drop on one side + anything else → Dropped takes
                // precedence (use-after-free already a known error).
                (Some(BindingState::Dropped { at }), _)
                | (_, Some(BindingState::Dropped { at })) => BindingState::Dropped { at },
                // MaybeConsumed sticks.
                (Some(BindingState::MaybeConsumed { at }), _)
                | (_, Some(BindingState::MaybeConsumed { at })) => {
                    BindingState::MaybeConsumed { at }
                }
                // One side missing, take the other.
                (None, Some(b)) => b,
                (Some(a), None) => a,
                // Both readable but distinct subtype (LiveOwned vs LiveBorrow):
                // pick the more conservative — Borrow wins so we don't
                // accidentally allow a transfer on a path that came in
                // borrowed.
                (Some(_), Some(_)) => BindingState::LiveBorrow,
            };
            out.set(k, merged);
        }
        out
    }
}

fn seed_params(params: &[axle_hir::HirParameter], state: &mut State) {
    for p in params {
        let s = match p.ownership {
            OwnershipKind::Owned => BindingState::LiveOwned,
            OwnershipKind::Mutable | OwnershipKind::Borrowed => BindingState::LiveBorrow,
            OwnershipKind::Shared => BindingState::LiveShared,
        };
        state.set(BindingKey::Param(p.id.0), s);
    }
}

// ── Tracker (carries the dependencies) ────────────────────────────────

struct Tracker<'a> {
    program: &'a HirProgram,
    local_names: &'a HashMap<u32, String>,
    param_names: &'a HashMap<u32, String>,
    retain_counts: HashMap<BindingKey, usize>,
    release_counts: HashMap<BindingKey, usize>,
    errors: &'a mut Vec<SemanticError>,
}

impl<'a> Tracker<'a> {
    fn name_of(&self, key: BindingKey) -> String {
        match key {
            BindingKey::Local(id) => self
                .local_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("local#{}", id)),
            BindingKey::Param(id) => self
                .param_names
                .get(&id)
                .cloned()
                .unwrap_or_else(|| format!("param#{}", id)),
        }
    }

    fn emit_refcount_imbalance(&mut self, f: &HirFunction) {
        let keys = self
            .retain_counts
            .keys()
            .chain(self.release_counts.keys())
            .copied()
            .collect::<std::collections::HashSet<_>>();
        for k in keys {
            let r = self.retain_counts.get(&k).copied().unwrap_or(0);
            let d = self.release_counts.get(&k).copied().unwrap_or(0);
            if r != d {
                let name = self.name_of(k);
                self.errors
                    .push(SemanticError::refcount_imbalance(&name, r, d, f.span));
            }
        }
    }
}

// ── Walk ──────────────────────────────────────────────────────────────

fn walk_block(t: &mut Tracker<'_>, block: &HirBlock, state: &mut State) {
    for s in &block.stmts {
        walk_stmt(t, s, state);
    }
    if let Some(result) = &block.result {
        walk_expr(t, result, state);
    }
}

/// Audit P5 Tâche H: walk a loop body to fixpoint.
///
/// Walking once with the entry state misses any binding that gets
/// consumed during iteration N and read on iteration N+1
/// (`while (cond) { consume(p); }` would let the second iteration's
/// read of `p` slip through silently). The fix iterates until the
/// state ceases to change — bindings that diverge across iterations
/// settle into `MaybeConsumed` via `meet`, which the existing
/// diagnostic path already flags.
///
/// Hard cap of `MAX_LOOP_ITERS = 8` so a malformed lattice can
/// never spin the analyser. The lattice has 6 reachable states per
/// binding, so 8 iterations is enough for any realistic program;
/// hitting the cap silently widens to the last computed state
/// (still sound — never UB).
///
/// **Diagnostic dedup**: a use-after-free inside the body fires
/// the same `(code, span)` once per iteration. We snapshot
/// `errors.len()` before iterating and dedupe the new tail by
/// `(code, span)` after convergence — keeps the user-facing
/// output to one diagnostic per real source location regardless
/// of how many iterations the lattice took to settle.
fn walk_loop_body_fixpoint(t: &mut Tracker<'_>, body: &HirBlock, state: &mut State) {
    const MAX_LOOP_ITERS: u32 = 8;
    let errors_before = t.errors.len();
    for _ in 0..MAX_LOOP_ITERS {
        let prev = state.clone();
        walk_block(t, body, state);
        // Branch-join the post-body state with the entry state, so
        // bindings that disagree across iterations widen to
        // `MaybeConsumed` (or `Dropped` / etc., per `meet`).
        *state = state.meet(&prev);
        if *state == prev {
            break;
        }
    }
    dedupe_errors_from(t.errors, errors_before);
}

/// Dedupe `errors[from..]` by `(code, span)`, preserving the
/// first occurrence. Used after the loop fixpoint so a diagnostic
/// emitted on every iteration only reaches the user once.
fn dedupe_errors_from(errors: &mut Vec<SemanticError>, from: usize) {
    if from >= errors.len() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    let mut write = from;
    for read in from..errors.len() {
        let key = (errors[read].code, errors[read].span);
        if seen.insert(key) {
            errors.swap(write, read);
            write += 1;
        }
    }
    errors.truncate(write);
}

fn walk_stmt(t: &mut Tracker<'_>, stmt: &HirStmt, state: &mut State) {
    match &stmt.kind {
        HirStmtKind::VariableDecl(v) => {
            if let Some(init) = &v.init {
                walk_expr(t, init, state);
            }
            state.set(BindingKey::Local(v.local.0), BindingState::LiveOwned);
        }
        HirStmtKind::Expression(e) => walk_expr(t, e, state),
        HirStmtKind::Return(Some(e)) => walk_expr(t, e, state),
        HirStmtKind::Return(None) => {}
        HirStmtKind::Free(target) => {
            walk_expr(t, target, state);
            if let Some(key) = key_of(target) {
                state.set(key, BindingState::Dropped { at: stmt.span });
            }
        }
        HirStmtKind::If(i) => {
            walk_expr(t, &i.condition, state);
            let mut then_state = state.clone();
            walk_block(t, &i.then_block, &mut then_state);
            let mut else_state = state.clone();
            if let Some(b) = &i.else_block {
                walk_block(t, b, &mut else_state);
            } else if let Some(ei) = &i.else_if {
                walk_stmt(t, ei, &mut else_state);
            }
            *state = then_state.meet(&else_state);
        }
        HirStmtKind::While(w) => {
            walk_expr(t, &w.condition, state);
            walk_loop_body_fixpoint(t, &w.body, state);
        }
        HirStmtKind::DoWhile(dw) => {
            walk_loop_body_fixpoint(t, &dw.body, state);
            walk_expr(t, &dw.condition, state);
        }
        HirStmtKind::ForLoop(fl) => {
            if let Some(init) = &fl.init {
                walk_stmt(t, init, state);
            }
            if let Some(c) = &fl.condition {
                walk_expr(t, c, state);
            }
            if let Some(u) = &fl.update {
                walk_expr(t, u, state);
            }
            walk_loop_body_fixpoint(t, &fl.body, state);
        }
        HirStmtKind::ForOf(fo) => {
            walk_expr(t, &fo.iterable, state);
            walk_loop_body_fixpoint(t, &fo.body, state);
        }
        HirStmtKind::ForIn(fi) => {
            walk_expr(t, &fi.iterable, state);
            walk_loop_body_fixpoint(t, &fi.body, state);
        }
        HirStmtKind::Switch(sw) => {
            walk_expr(t, &sw.value, state);
            // Each case walks from a clone, then we meet them all.
            let mut merged: Option<State> = None;
            for c in &sw.cases {
                let mut s = state.clone();
                walk_block(t, &c.body, &mut s);
                merged = Some(match merged {
                    None => s,
                    Some(m) => m.meet(&s),
                });
            }
            if let Some(d) = &sw.default {
                let mut s = state.clone();
                walk_block(t, d, &mut s);
                merged = Some(match merged {
                    None => s,
                    Some(m) => m.meet(&s),
                });
            }
            if let Some(m) = merged {
                *state = m;
            }
        }
        HirStmtKind::Block(b) => walk_block(t, b, state),
        // try/catch and other constructs — walk children without
        // tracking exception flow; out of scope for the minimal
        // tracker.
        _ => {}
    }
}

fn walk_expr(t: &mut Tracker<'_>, expr: &HirExpr, state: &mut State) {
    match &expr.kind {
        HirExprKind::Local(id) => {
            check_readable(t, BindingKey::Local(id.0), expr.span, state);
        }
        HirExprKind::Param(id) => {
            check_readable(t, BindingKey::Param(id.0), expr.span, state);
        }
        HirExprKind::Call(c) => {
            // Walk args first so reads on the args (themselves Local/
            // Param) get checked against the entry state.
            for a in &c.args {
                walk_expr(t, a, state);
            }
            apply_call_consume(t, c, expr.span, state);
        }
        HirExprKind::Assign(a) => {
            walk_expr(t, &a.value, state);
            apply_lvalue_write(&a.target, state);
        }
        HirExprKind::Compound(c) => {
            walk_expr(t, &c.value, state);
            // Compound is a read-then-write of the same target — keep
            // it readable.
            apply_lvalue_write(&c.target, state);
        }
        HirExprKind::IncDec(d) => {
            apply_lvalue_write(&d.target, state);
        }
        HirExprKind::RefcountInc(inner) => {
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                *t.retain_counts.entry(key).or_insert(0) += 1;
            }
        }
        HirExprKind::RefcountDec(inner) => {
            walk_expr(t, inner, state);
            if let Some(key) = key_of(inner) {
                *t.release_counts.entry(key).or_insert(0) += 1;
            }
        }
        // Recurse through compound shapes by visiting their children.
        HirExprKind::Field(f) => walk_expr(t, &f.receiver, state),
        HirExprKind::SafeField(f) => walk_expr(t, &f.receiver, state),
        HirExprKind::Index(i) => {
            walk_expr(t, &i.receiver, state);
            walk_expr(t, &i.idx, state);
        }
        HirExprKind::ArithBinary(a) => {
            walk_expr(t, &a.lhs, state);
            walk_expr(t, &a.rhs, state);
        }
        HirExprKind::CmpBinary(c) => {
            walk_expr(t, &c.lhs, state);
            walk_expr(t, &c.rhs, state);
        }
        HirExprKind::LogicBinary(l) => {
            walk_expr(t, &l.lhs, state);
            walk_expr(t, &l.rhs, state);
        }
        HirExprKind::BitBinary(b) => {
            walk_expr(t, &b.lhs, state);
            walk_expr(t, &b.rhs, state);
        }
        HirExprKind::RangeBinary(r) => {
            walk_expr(t, &r.lo, state);
            walk_expr(t, &r.hi, state);
        }
        HirExprKind::Unary(u) => walk_expr(t, &u.operand, state),
        HirExprKind::Cast(c) => walk_expr(t, &c.expr, state),
        HirExprKind::TypeCheck(c) => walk_expr(t, &c.expr, state),
        HirExprKind::If(c) | HirExprKind::Ternary(c) => {
            walk_expr(t, &c.cond, state);
            // Branch-clone — same shape as the if-stmt above.
            let mut then_s = state.clone();
            walk_expr(t, &c.then_expr, &mut then_s);
            let mut else_s = state.clone();
            walk_expr(t, &c.else_expr, &mut else_s);
            *state = then_s.meet(&else_s);
        }
        // Other variants either don't reference bindings or wrap the
        // recursion through the visitor we don't run here.
        _ => {}
    }
}

fn check_readable(t: &mut Tracker<'_>, key: BindingKey, span: Span, state: &State) {
    let Some(s) = state.get(key) else {
        return;
    };
    match s {
        BindingState::LiveOwned | BindingState::LiveBorrow | BindingState::LiveShared => {}
        BindingState::Consumed { .. } => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_consume(&name, span));
        }
        BindingState::Dropped { .. } => {
            let name = t.name_of(key);
            t.errors.push(SemanticError::use_after_free(&name, span));
        }
        BindingState::MaybeConsumed { .. } => {
            let name = t.name_of(key);
            t.errors
                .push(SemanticError::conditional_consume(&name, span));
        }
    }
}

fn apply_call_consume(t: &mut Tracker<'_>, c: &HirCallExpr, span: Span, state: &mut State) {
    let HirCallTarget::Function(fid) = c.target else {
        return;
    };
    let Some(callee) = t.program.functions.get(fid.0 as usize) else {
        return;
    };
    for (arg, callee_param) in c.args.iter().zip(callee.params.iter()) {
        if !matches!(callee_param.ownership, OwnershipKind::Owned) {
            continue;
        }
        let Some(key) = key_of(arg) else {
            continue;
        };
        match state.get(key) {
            Some(BindingState::LiveBorrow) => {
                let name = t.name_of(key);
                t.errors.push(SemanticError::own_from_borrow(&name, span));
            }
            Some(BindingState::Consumed { .. }) => {
                let name = t.name_of(key);
                t.errors.push(SemanticError::use_after_consume(&name, span));
            }
            Some(BindingState::LiveOwned) | Some(BindingState::LiveShared) => {
                state.set(key, BindingState::Consumed { at: span });
            }
            // Already error-flagged above — leave the state alone so we
            // don't cascade.
            _ => {}
        }
    }
}

fn apply_lvalue_write(lv: &HirLValue, state: &mut State) {
    match lv {
        HirLValue::Local(id) => {
            state.set(BindingKey::Local(id.0), BindingState::LiveOwned);
        }
        HirLValue::Param(id) => {
            // Writing to a param re-binds the local copy — restore Live.
            state.set(BindingKey::Param(id.0), BindingState::LiveOwned);
        }
        // Field / Index / Deref writes are mutations of an already-live
        // binding; they don't change the binding's lattice state.
        _ => {}
    }
}

fn key_of(expr: &HirExpr) -> Option<BindingKey> {
    match &expr.kind {
        HirExprKind::Local(id) => Some(BindingKey::Local(id.0)),
        HirExprKind::Param(id) => Some(BindingKey::Param(id.0)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirFunctionKind, HirLocal,
        HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
    };

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn fn_with(stmts: Vec<HirStmt>, locals: Vec<HirLocal>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            kind: HirFunctionKind::Free,
            params: vec![],
            return_type: HirType::Unit,
            body: HirBlock::new(stmts, sp()),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals,
            span: sp(),
        }
    }

    fn one_local(id: u32) -> Vec<HirLocal> {
        vec![HirLocal {
            id: LocalId::new(id),
            name: "x".into(),
            ty: HirType::I32,
            span: sp(),
        }]
    }

    #[test]
    fn use_after_free_emits_e0506() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0506);
    }

    /// Audit P5 maintenance M1: `walk_loop_body_fixpoint` runs the
    /// body up to 8 times. Without dedup, every iteration re-emits
    /// the same `(code, span)` diagnostic — the user sees 8 copies
    /// of one E0506. After `dedupe_errors_from`, exactly one
    /// diagnostic must reach the caller.
    #[test]
    fn loop_fixpoint_emits_each_diagnostic_once() {
        use axle_hir::HirWhileStmt;
        // while (cond) { free(x); read(x); }
        // The lattice converges in 2 iterations: iter 1 sets x=Dropped,
        // iter 2 reads x → E0506. Without dedup, iter 3..8 keep firing.
        let cond = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
                HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            ],
            sp(),
        );
        let stmts = vec![HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: cond,
                body,
            }),
            sp(),
        )];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        let e0506_count = errors
            .iter()
            .filter(|e| e.code == crate::error::ErrorCode::E0506)
            .count();
        assert_eq!(
            e0506_count, 1,
            "fixpoint must emit each (code, span) once; got {} copies of E0506: {:?}",
            e0506_count, errors,
        );
    }

    #[test]
    fn read_then_free_is_clean() {
        let stmts = vec![
            HirStmt::new(HirStmtKind::Expression(local_expr(0)), sp()),
            HirStmt::new(HirStmtKind::Free(local_expr(0)), sp()),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    #[test]
    fn refcount_imbalance_emits_e0508() {
        // __retain(x) ; __retain(x) ; __release(x)  → 2 retains, 1 release.
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountInc(Box::new(local_expr(0))),
                )),
                sp(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountInc(Box::new(local_expr(0))),
                )),
                sp(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountDec(Box::new(local_expr(0))),
                )),
                sp(),
            ),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, crate::error::ErrorCode::E0508);
    }

    #[test]
    fn balanced_refcount_is_clean() {
        let stmts = vec![
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountInc(Box::new(local_expr(0))),
                )),
                sp(),
            ),
            HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Unit,
                    HirExprKind::RefcountDec(Box::new(local_expr(0))),
                )),
                sp(),
            ),
        ];
        let f = fn_with(stmts, one_local(0));
        let mut errors = Vec::new();
        check_function(&HirProgram::new(), &f, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }
}
