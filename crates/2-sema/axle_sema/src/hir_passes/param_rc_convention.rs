//! Stamp the per-parameter refcount calling convention
//! ([`ParamRcConvention`]) for every strong-refcounted `Shared<T>`
//! (`HeapShared` / `Nullable<HeapShared>`) parameter.
//!
//! The default is `Consumes` — a callee is assumed to co-own its argument
//! (store it into a field / element, return it, spawn it, …), so every
//! `RefcountInc` the store side needs is emitted and the caller passes an
//! owned reference. This pass **downgrades** a parameter to `Borrows` only
//! when two proofs both hold, so the callee's would-be inc-on-retain /
//! dec-on-owning-path is net-zero and can be skipped on both sides:
//!
//! 1. **Non-retention** — the parameter's reference escapes through *no*
//!    channel. The shared
//!    [`captured_params`](axle_hir_facts::ownership::param::capture::captured_params)
//!    walk over the body marks the parameter *captured* the instant its bare
//!    value reaches any position that is not a pure read-through (a field /
//!    element / deref *read*, a comparison): a field / element / deref
//!    *store*, a `return`, a `throw`, a call argument (the callee may retain
//!    it), a `spawn`, a closure capture, an `own ↔ Shared` transition, an
//!    address-of, an aggregate element, a copy into a local. Any bare
//!    parameter reaching the generic descent is captured by the backstop arm,
//!    so an unmodelled leak defaults to *captured* — the sound
//!    over-approximation. This pass and `hir_analyses::param_ref_attrs` read
//!    the *same* walk (its escape half is that pass's `nocapture` fact); the
//!    unit is shared because this pass runs in the check phase (before
//!    `refcount_balance`), ahead of the analyses phase where `nocapture` is
//!    stamped, so the two cannot share a stamped HIR field.
//! 2. **Caller-dominance** — every observed call site passes, for that
//!    parameter slot, a reference that *dominates* the call: a place
//!    expression rooted at a stable caller binding (a `Local` / `Param` /
//!    `self`, or a field / element projection of one), which names storage
//!    that outlives the synchronous call. A fresh allocation, a transition,
//!    or a call result is not a place and is not dominating. Restricted to
//!    free-function (`HirCallTarget::Function`) call sites, where argument
//!    `i` aligns with parameter `i` unambiguously; a parameter with no such
//!    call site keeps `Consumes` (an external / trait / constructor caller
//!    the pass cannot see is conservatively assumed non-dominating).
//!
//! A wrong `Borrows` is a use-after-free — the skipped decrement frees a
//! block another owner still references — so both proofs must hold and the
//! stamp is applied on evidence, never on its absence. `extern "C"` / `async` /
//! carried-stdlib bodies are skipped (unanalysable here / already carry their
//! refcount statements): their parameters keep the `Consumes` default.
//!
//! Entry: the built HIR after ownership checking. Exit: every
//! `HirParameter.rc_convention` stamped. Read by `refcount_balance` (skips
//! the param-rooted co-ownership inc for a `Borrows` slot) and the codegen
//! refcount emitter (skips the inc/dec of a bare `Borrows`-param operand).

use std::collections::HashMap;

use axle_common::OwnershipKind;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirCallTarget, HirExpr, HirExprKind, HirProgram, ParamRcConvention};

use axle_hir_facts::ownership::param::capture::captured_params;

/// Stamp `rc_convention` on every strong-refcounted parameter of every
/// user function that provably borrows it and is dominated at every call
/// site. Every other parameter keeps the `Consumes` default.
pub fn run(program: &mut HirProgram) {
    // The caller-dominance verdict is folded across the whole program once,
    // into owned data, so it does not borrow `program` across the mutable
    // stamping loop below.
    let dominance = CallSiteDominance::compute(program);
    for f in program.functions.iter_mut() {
        // A foreign body could retain any argument; an async body is a
        // coroutine machine that heap-frames every argument; a carried
        // stdlib body already carries its refcount statements. None is
        // analysable here — leave every parameter on the `Consumes` floor.
        if f.is_native || f.is_async || f.async_frame.is_some() || f.carried_body {
            continue;
        }
        let self_id = f.receiver_param().map(|id| id.0);
        let captured = captured_params(&f.body, self_id);
        let fid = f.id.0;
        for (i, p) in f.params.iter_mut().enumerate() {
            // Only a strong-refcounted `Shared<T>` slot carries inc/dec
            // traffic — the same taxonomy `refcount_balance` increments and
            // `drop_insertion` decrements, so the convention never drifts
            // from the set of parameters it governs. An `own Shared` slot
            // carries genuine ownership-transfer semantics (the callee must
            // release it), never a borrow — excluded outright.
            let borrows = p.ty.is_strong_refcounted()
                && p.ownership != OwnershipKind::Owned
                && !captured.contains(&p.id.0)
                && dominance.is_dominated(fid, i);
            if borrows {
                p.rc_convention = ParamRcConvention::Borrows;
            }
        }
    }
}

/// Per-`(FunctionId, parameter index)` caller-dominance verdict, folded
/// across every free-function call site in the program. A slot's entry is
/// the AND of "the argument dominates the call" over all its call sites; a
/// slot with no recorded call site is absent (→ not dominated).
struct CallSiteDominance {
    /// `(FunctionId.0, param index)` → every observed call site passed a
    /// dominating argument. Absent when the callee has no free-function
    /// call site the pass can see.
    verdict: HashMap<(u32, usize), bool>,
}

impl CallSiteDominance {
    /// Fold the dominance verdict over every `HirCallTarget::Function` call
    /// site in the program.
    fn compute(program: &HirProgram) -> Self {
        let mut collector = DominanceCollector {
            verdict: HashMap::new(),
        };
        for f in &program.functions {
            collector.visit_block(&f.body);
        }
        Self {
            verdict: collector.verdict,
        }
    }

    /// `true` when parameter `i` of function `fid` is dominated at *every*
    /// observed call site. An unseen slot (no free-function caller) is
    /// `false` — the conservative default that keeps it `Consumes`.
    fn is_dominated(&self, fid: u32, i: usize) -> bool {
        matches!(self.verdict.get(&(fid, i)), Some(true))
    }
}

/// Program-wide walk folding the per-slot dominance verdict from every
/// free-function call site.
struct DominanceCollector {
    verdict: HashMap<(u32, usize), bool>,
}

impl HirVisit for DominanceCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Only a direct free-function target aligns argument `i` with
        // parameter `i` with no implicit `self` — the sole shape whose
        // dominance can be recorded without an index-alignment hazard. A
        // method / constructor / trait / builtin site records nothing, so
        // its parameters keep the conservative `Consumes` default.
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Function(fid) = &c.target {
                for (i, arg) in c.args.iter().enumerate() {
                    let dom = arg_dominates(arg);
                    self.verdict
                        .entry((fid.0, i))
                        .and_modify(|v| *v &= dom)
                        .or_insert(dom);
                }
            }
        }
        // Descend so nested call sites (an argument that is itself a call,
        // a call inside a branch) are folded too.
        walk_hir_expr(self, expr);
    }
}

/// `true` when `arg` names storage that dominates the synchronous call — a
/// place expression rooted at a stable caller binding (a `Local` / `Param`
/// / `self`, peeling casts, through field / element projections). The
/// storage a place names outlives the call, so a `Borrows` callee that
/// neither increments nor decrements it cannot free it out from under the
/// caller. A fresh allocation, a transition, a call result, or a computed
/// non-place value is **not** dominating (returns `false`) — the caller may
/// hold the only reference and hand it in expecting the callee to consume
/// it, so the pair cannot be elided.
fn arg_dominates(arg: &HirExpr) -> bool {
    match &arg.kind {
        // A stable binding read: the caller keeps the reference across the
        // call and releases it at its own scope exit.
        HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr => true,
        // A projection into a live container: the container co-owns the
        // reference and outlives the call, so the element / field storage
        // dominates it. Rooted at a stable binding (checked recursively).
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => arg_dominates(&f.receiver),
        HirExprKind::Index(i) => arg_dominates(&i.receiver),
        HirExprKind::Cast(c) => arg_dominates(&c.expr),
        // Anything else — a fresh `SharedAlloc`, a transition, a call
        // result, an arithmetic value — is not a stable place and is
        // conservatively non-dominating.
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirAssignExpr, HirBlock, HirCallExpr, HirFieldExpr, HirFunction,
        HirLValue, HirNodeId, HirParameter, HirStmt, HirStmtKind, HirType, LocalId, ParamId,
        TypeId,
    };

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))))
    }

    fn shared_param(id: u32) -> HirParameter {
        HirParameter::new(
            ParamId::new(id),
            format!("s{id}"),
            shared_ty(),
            OwnershipKind::Borrowed,
            sp(),
        )
    }

    fn param_read(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Param(ParamId::new(id)),
        )
    }

    fn field_of(recv: HirExpr, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Field(HirFieldExpr {
                receiver: Box::new(recv),
                index: 0,
                origin: TypeId::new(1),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
            }),
        )
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), sp())
    }

    /// A callee `callee(s)` whose body is `body`, and a caller `caller(a)`
    /// that calls it once with `caller_arg`. `callee` is `FunctionId(0)`,
    /// `caller` is `FunctionId(1)`. Run the pass and return `callee`'s
    /// stamped convention on its `Shared` parameter 0.
    fn stamp_callee(body: Vec<HirStmt>, caller_arg: HirExpr) -> ParamRcConvention {
        let callee = HirFunction {
            id: FunctionId::new(0),
            name: "callee".into(),
            params: vec![shared_param(0)],
            return_type: HirType::Unit,
            body: HirBlock::new(body, sp()),
            span: sp(),
            ..Default::default()
        };
        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![caller_arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let caller = HirFunction {
            id: FunctionId::new(1),
            name: "caller".into(),
            params: vec![shared_param(0)],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![expr_stmt(call)], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(callee);
        prog.push_function(caller);
        run(&mut prog);
        prog.functions[0].params[0].rc_convention
    }

    /// A read-only field access of the `Shared` param, called with a stable
    /// caller binding, earns `Borrows`: both non-retention and
    /// caller-dominance hold.
    #[test]
    fn test_stamp_read_only_field_access_dominated_is_borrows() {
        let body = vec![ret(field_of(param_read(0), HirType::I32))];
        assert_eq!(
            stamp_callee(body, param_read(0)),
            ParamRcConvention::Borrows,
            "a read-only, caller-dominated Shared param must be Borrows"
        );
    }

    /// Returning the `Shared` param hands it to the caller (an escape), so
    /// it stays `Consumes` even though the call site dominates.
    #[test]
    fn test_stamp_returned_param_is_consumes() {
        let body = vec![ret(param_read(0))];
        assert_eq!(
            stamp_callee(body, param_read(0)),
            ParamRcConvention::Consumes,
            "a returned Shared param retains and must stay Consumes"
        );
    }

    /// Storing the `Shared` param into a field (co-ownership) is an escape:
    /// the field's destructor decrements it, so eliding the store inc would
    /// double-free. Must stay `Consumes`.
    #[test]
    fn test_stamp_field_store_param_is_consumes() {
        // `local#0.f = param#0` — a store of the parameter into a place.
        let target_recv = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapOwned(Box::new(HirType::Unit)),
            HirExprKind::Local(LocalId::new(0)),
        );
        let store = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(target_recv),
                    index: 0,
                    origin: TypeId::new(1),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(param_read(0)),
            }),
        );
        assert_eq!(
            stamp_callee(vec![expr_stmt(store)], param_read(0)),
            ParamRcConvention::Consumes,
            "a Shared param co-owned into a field must stay Consumes"
        );
    }

    /// Passing the `Shared` param to another call retains it (the sub-callee
    /// may keep it), so it stays `Consumes`.
    #[test]
    fn test_stamp_forwarded_param_is_consumes() {
        let forward = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(2)),
                args: vec![param_read(0)],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        assert_eq!(
            stamp_callee(vec![expr_stmt(forward)], param_read(0)),
            ParamRcConvention::Consumes,
            "a Shared param forwarded to a call must stay Consumes"
        );
    }

    /// Spawning the `Shared` param moves it into a coroutine frame the
    /// caller's `Task` owns — an escape past return. Must stay `Consumes`.
    #[test]
    fn test_stamp_spawned_param_is_consumes() {
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Task(Box::new(HirType::Unit)),
            HirExprKind::Spawn(Box::new(param_read(0))),
        );
        assert_eq!(
            stamp_callee(vec![expr_stmt(spawn)], param_read(0)),
            ParamRcConvention::Consumes,
            "a spawned Shared param must stay Consumes"
        );
    }

    /// A read-only param whose sole call site passes a fresh `SharedAlloc`
    /// (no surviving caller owner) is not caller-dominated, so it stays
    /// `Consumes` — the caller may hand in its only reference expecting the
    /// callee to consume it.
    #[test]
    fn test_stamp_read_only_but_undominated_call_is_consumes() {
        let fresh = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(axle_hir::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ty: TypeId::new(1),
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        let body = vec![ret(field_of(param_read(0), HirType::I32))];
        assert_eq!(
            stamp_callee(body, fresh),
            ParamRcConvention::Consumes,
            "a read-only param passed a fresh allocation is not dominated → Consumes"
        );
    }

    /// A read-only param on a function with NO observed call site keeps
    /// `Consumes`: an external / trait caller the pass cannot see is
    /// conservatively assumed non-dominating.
    #[test]
    fn test_stamp_read_only_uncalled_is_consumes() {
        let callee = HirFunction {
            id: FunctionId::new(0),
            name: "callee".into(),
            params: vec![shared_param(0)],
            return_type: HirType::I32,
            body: HirBlock::new(vec![ret(field_of(param_read(0), HirType::I32))], sp()),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(callee);
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes,
            "an uncalled function's Shared param must stay Consumes"
        );
    }

    /// A non-`Shared` parameter is never stamped `Borrows` — the convention
    /// governs only strong-refcounted slots.
    #[test]
    fn test_stamp_non_shared_param_stays_consumes() {
        let mut int_param = shared_param(0);
        int_param.ty = HirType::I32;
        let callee = HirFunction {
            id: FunctionId::new(0),
            name: "callee".into(),
            params: vec![int_param],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![ret(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::Param(ParamId::new(0)),
                ))],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(callee);
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes,
            "a non-Shared param is never Borrows"
        );
    }
}
