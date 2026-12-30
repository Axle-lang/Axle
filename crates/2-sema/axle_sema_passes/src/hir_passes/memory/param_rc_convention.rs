//! Stamp the per-parameter refcount calling convention
//! ([`ParamRcConvention`]) for every strong-refcounted `Shared<T>`
//! (`HeapShared` / `Nullable<HeapShared>`) parameter.
//!
//! The convention has two verdicts. `Consumes` is the floor every parameter
//! starts on; `Borrows` is a **downgrade that requires a proof** — the callee
//! neither relinquishes nor keeps its own share, and the caller's binding
//! outlives the call, so the inc/dec pair on the operand can be elided.
//!
//! A wrong `Borrows` lets a callee free a buffer its caller still holds: a
//! use-after-free with no diagnostic. The stamp therefore applies on proof
//! alone, never on the absence of proof — a gate that cannot decide leaves
//! `Consumes`.
//!
//! Two independent gates must both hold:
//!
//! - **non-retention** — [`captured_params`]
//!   (`axle_sema_facts::ownership::param::capture`) reports the parameter is not
//!   captured by the body, i.e. it does not escape through a return, a field
//!   store, a forwarded call or a spawn;
//! - **caller dominance** — [`CallSiteDominance`] folds, over every
//!   `HirCallTarget::Function` call site, whether the argument is a stable place
//!   (`arg_dominates`: a `Local` / `Param` / `SelfExpr`, peeling casts, through
//!   field and index projections). A slot with no observed call site is *not*
//!   dominated — an external caller the pass cannot see keeps `Consumes`.
//!
//! Every strong-refcounted parameter files one verdict in the decision journal
//! ([`Subject::ParameterRefcountConvention`]): applied under
//! [`Reason::NonRetainingAndCallerDominated`], or declined for the first
//! premise that failed, in the order a reader would repair them — an opaque
//! body, an `own` slot, a retaining body (with the channel it retains through),
//! no visible call site, an argument that is not a stable place.
//!
//! Entry: the built HIR after ownership checking. Exit: every
//! `HirParameter.rc_convention` stamped; `Consumes` is the default and the
//! answer for a native, machine, carried or `own Shared` parameter, which carries
//! ownership-transfer semantics rather than a borrow.
//!
//! Read by `refcount_balance` alone, which emits no co-ownership inc rooted at
//! a `Borrows` slot. Codegen transcribes the count operations sema emitted and
//! does not read the stamp; `axle_sema/tests/refcount_borrows_agreement.rs`
//! holds that no count operation names a `Borrows` parameter.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::FunctionId;
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::ParamRcConvention;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::ownership::param::capture::{
    capture_channels, captured_params, CaptureChannel,
};

/// Stamp `rc_convention` on every strong-refcounted parameter of every
/// user function that provably borrows it and is dominated at every call
/// site. Every other parameter keeps the `Consumes` default.
pub fn run(program: &mut HirProgram) {
    // The caller-dominance verdict is folded across the whole program once,
    // into owned data, so it does not borrow `program` across the mutable
    // stamping loop below.
    let dominance = CallSiteDominance::compute(program);
    for f in program.functions.iter_mut() {
        // A foreign body could retain any argument; a machine is a
        // coroutine machine that heap-frames every argument; a carried
        // stdlib body already carries its refcount statements. None is
        // analysable here — leave every parameter on the `Consumes` floor.
        let analysable = !(f.is_native || f.is_machine() || f.carried_body);
        let self_id = f.receiver_param();
        let captured = if analysable {
            captured_params(&f.body, self_id)
        } else {
            HashSet::new()
        };

        // Only worded for a journal being kept: the channels are a second read of
        // the walk that produced `captured`.
        let channels = if analysable && recording() {
            capture_channels(&f.body, self_id)
        } else {
            HashMap::new()
        };
        for (i, p) in f.params.iter_mut().enumerate() {
            // Only a strong-refcounted `Shared<T>` slot carries inc/dec
            // traffic — the same taxonomy `refcount_balance` increments and
            // `drop_insertion` decrements, so the convention never drifts. An
            // `own Shared` slot transfers ownership (the callee releases it),
            // never a borrow — excluded.
            if !p.ty.is_strong_refcounted() {
                continue;
            }
            let refusal = if !analysable {
                Some(Refusal::BodyOpaque)
            } else if p.ownership == OwnershipKind::Owned {
                Some(Refusal::OwnsArgument)
            } else if captured.contains(&p.id) {
                Some(Refusal::Retains(
                    channels
                        .get(&p.id)
                        .copied()
                        .unwrap_or(CaptureChannel::Other),
                ))
            } else {
                dominance.refusal(f.id, i)
            };
            ParamSite {
                function: f.id,
                function_name: &f.name,
                param: &p.name,
            }
            .file(refusal.as_ref());
            if refusal.is_none() {
                p.set_rc_convention(ParamRcConvention::Borrows);
            }
        }
    }
}

/// The first premise a strong-refcounted parameter failed to meet.
enum Refusal {
    /// The body is native, machine or carried, so no read of it is trusted.
    BodyOpaque,
    /// The slot is `own`: it transfers a share rather than lending one.
    OwnsArgument,
    /// The body lets the reference escape through this channel.
    Retains(CaptureChannel),
    /// No direct call of the function pairs an argument with this slot.
    NoCallSite,
    /// A call passes something other than a stable place.
    UnstableArgument(UnstableSite),
}

/// A parameter slot, named for the journal line filed about it.
struct ParamSite<'a> {
    function: FunctionId,
    function_name: &'a str,
    param: &'a str,
}

impl ParamSite<'_> {
    /// File the verdict: `None` is the applied `Borrows`, a refusal names the
    /// premise it failed.
    fn file(&self, refusal: Option<&Refusal>) {
        record(|| {
            let (outcome, detail) = match refusal {
                None => (
                    Outcome::Applied(Reason::NonRetainingAndCallerDominated),
                    format!(
                        "`{}` of `{}` is not kept by the callee and every call passes a place the caller keeps",
                        self.param, self.function_name
                    ),
                ),
                Some(Refusal::BodyOpaque) => (
                    Outcome::Declined(Blocker::BodyNotAnalysable),
                    format!(
                        "`{}` is a native, machine or carried body, so what it does with `{}` is not read",
                        self.function_name, self.param
                    ),
                ),
                Some(Refusal::OwnsArgument) => (
                    Outcome::Declined(Blocker::ParameterOwnsItsArgument),
                    format!(
                        "`{}` of `{}` is `own`: it takes a share of the caller's reference rather than borrowing it",
                        self.param, self.function_name
                    ),
                ),
                Some(Refusal::Retains(channel)) => (
                    Outcome::Declined(Blocker::ParameterRetainsReference),
                    format!(
                        "`{}` of `{}` is {}, so the callee holds a share of its own",
                        self.param,
                        self.function_name,
                        channel.describe()
                    ),
                ),
                Some(Refusal::NoCallSite) => (
                    Outcome::Declined(Blocker::NoObservedCallSite),
                    format!(
                        "no direct call of `{}` by name is visible: a method, constructor, trait slot, function value or external caller is not paired with `{}`",
                        self.function_name, self.param
                    ),
                ),
                Some(Refusal::UnstableArgument(site)) => (
                    Outcome::Declined(Blocker::ArgumentNotStable),
                    format!(
                        "a call in `{}` passes {} for `{}` of `{}`, not a place the caller keeps across the call",
                        site.caller,
                        site.argument.describe(),
                        self.param,
                        self.function_name
                    ),
                ),
            };
            Decision {
                pass: "param_rc_convention",
                function: Some(self.function),
                node: None,
                subject: Subject::ParameterRefcountConvention,
                outcome,
                detail,
            }
        });
    }
}

/// The first call passing something other than a stable place, for the slot it
/// was passed to.
#[derive(Clone)]
struct UnstableSite {
    /// The function the call sits in.
    caller: String,
    argument: UnstableArgument,
}

/// Per-`(FunctionId, parameter index)` caller-dominance verdict, folded
/// across every free-function call site in the program. A slot's entry is
/// the AND of "the argument dominates the call" over all its call sites; a
/// slot with no recorded call site is absent (→ not dominated).
struct CallSiteDominance {
    /// `(FunctionId, param index)` → the first call that passed an
    /// unstable argument, or `None` when every observed call passed a
    /// dominating one. Absent when the callee has no free-function
    /// call site the pass can see.
    verdict: HashMap<(FunctionId, usize), Option<UnstableSite>>,
}

impl CallSiteDominance {
    /// Fold the dominance verdict over every `HirCallTarget::Function` call
    /// site in the program.
    fn compute(program: &HirProgram) -> Self {
        let mut collector = DominanceCollector {
            verdict: HashMap::new(),
            caller: String::new(),
        };
        for f in &program.functions {
            collector.caller.clone_from(&f.name);
            collector.visit_block(&f.body);
        }
        Self {
            verdict: collector.verdict,
        }
    }

    /// Why parameter `i` of function `fid` is not dominated at *every*
    /// observed call site, or `None` when it is. An unseen slot (no
    /// free-function caller) is refused — the conservative default that keeps it
    /// `Consumes`.
    fn refusal(&self, fid: FunctionId, i: usize) -> Option<Refusal> {
        match self.verdict.get(&(fid, i)) {
            None => Some(Refusal::NoCallSite),
            Some(Some(site)) => Some(Refusal::UnstableArgument(site.clone())),
            Some(None) => None,
        }
    }
}

/// Program-wide walk folding the per-slot dominance verdict from every
/// free-function call site.
struct DominanceCollector {
    verdict: HashMap<(FunctionId, usize), Option<UnstableSite>>,
    /// The function whose body is being walked.
    caller: String,
}

impl HirVisit for DominanceCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Only a direct free-function target aligns argument `i` with parameter
        // `i`, with no implicit `self` — the sole shape with no index-alignment
        // hazard. Every other target keeps the conservative `Consumes` default.
        if let HirExprKind::Call(c) = &expr.kind {
            if let HirCallTarget::Function(fid) = &c.target {
                for (i, arg) in c.args.iter().enumerate() {
                    let slot = self.verdict.entry((*fid, i)).or_insert(None);
                    if slot.is_none() {
                        *slot = UnstableArgument::of(arg).map(|argument| UnstableSite {
                            caller: self.caller.clone(),
                            argument,
                        });
                    }
                }
            }
        }
        // Descend so nested call sites (an argument that is itself a call,
        // a call inside a branch) are folded too.
        walk_hir_expr(self, expr);
    }
}

/// What an argument that does not name storage dominating the call is.
#[derive(Clone, Copy)]
enum UnstableShape {
    /// A value allocated for the call.
    FreshAllocation,
    /// The result of a call.
    CallResult,
    /// Any other non-place value: a transition, an arithmetic result.
    Computed,
}

/// An argument that is not a stable place, and how it is shaped.
#[derive(Clone, Copy)]
struct UnstableArgument {
    shape: UnstableShape,
    /// The unstable value is read through a field or an element.
    through_projection: bool,
}

impl UnstableArgument {
    /// `None` when `arg` names storage that dominates the synchronous call — a
    /// place expression rooted at a stable caller binding (a `Local` / `Param`
    /// / `self`, peeling casts, through field / element projections). The
    /// storage a place names outlives the call, so a `Borrows` callee that
    /// neither increments nor decrements it cannot free it out from under the
    /// caller.
    ///
    /// A fresh allocation, a transition, a call result, or a computed
    /// non-place value is **not** dominating — the caller may hold the only
    /// reference and hand it in expecting the callee to consume it, so the pair
    /// cannot be elided.
    fn of(arg: &HirExpr) -> Option<Self> {
        match &arg.kind {
            // A stable binding read: the caller keeps the reference across the
            // call and releases it at its own scope exit.
            HirExprKind::Local(_) | HirExprKind::Param(_) | HirExprKind::SelfExpr => None,
            // A projection into a live container: the container co-owns the
            // reference and outlives the call, so the element / field storage
            // dominates it. Rooted at a stable binding (checked recursively).
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                Self::of(&f.receiver).map(Self::read_through_projection)
            }
            HirExprKind::Index(i) => Self::of(&i.receiver).map(Self::read_through_projection),
            HirExprKind::Cast(c) => Self::of(&c.expr),
            HirExprKind::SharedAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::NewArray(_) => Some(Self::unprojected(UnstableShape::FreshAllocation)),
            HirExprKind::Call(_) => Some(Self::unprojected(UnstableShape::CallResult)),
            // Anything else — a transition, an arithmetic value — is not a
            // stable place and is conservatively non-dominating.
            _ => Some(Self::unprojected(UnstableShape::Computed)),
        }
    }

    fn unprojected(shape: UnstableShape) -> Self {
        Self {
            shape,
            through_projection: false,
        }
    }

    fn read_through_projection(self) -> Self {
        Self {
            through_projection: true,
            ..self
        }
    }

    /// The phrase a report uses for the argument.
    fn describe(self) -> &'static str {
        match (self.shape, self.through_projection) {
            (UnstableShape::FreshAllocation, false) => "a fresh allocation",
            (UnstableShape::FreshAllocation, true) => "a field or element of a fresh allocation",
            (UnstableShape::CallResult, false) => "a call result",
            (UnstableShape::CallResult, true) => "a field or element of a call result",
            (UnstableShape::Computed, false) => "a computed value",
            (UnstableShape::Computed, true) => "a field or element of a computed value",
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, MachineForm};

    use axle_hir::expr::{
        HirAssignExpr, HirCallExpr, HirCastExpr, HirFieldExpr, HirIndexExpr, HirLValue, HirSpawn,
    };
    use axle_hir::program::{HirFunction, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};

    use axle_sema_decisions::{Blocker, Decision, Outcome, Subject};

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
                index: FieldIndex::new(0),
                origin: TypeId::new(1),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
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
        let mut prog = program_calling_callee(body, caller_arg);
        run(&mut prog);
        prog.functions[0].params[0].rc_convention
    }

    /// The program [`stamp_callee`] runs the pass over.
    fn program_calling_callee(body: Vec<HirStmt>, caller_arg: HirExpr) -> HirProgram {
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
        prog
    }

    /// Run the pass over `prog` with a journal open and return what it filed
    /// about the callee's parameter 0.
    fn journal_for_callee(prog: &mut HirProgram) -> Decision {
        let recording = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        run(prog);
        recording
            .take()
            .into_iter()
            .find(|d| {
                d.subject == Subject::ParameterRefcountConvention
                    && d.function == Some(FunctionId::new(0))
            })
            .expect("a strong-refcounted parameter files one verdict")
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
                    index: FieldIndex::new(0),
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
    /// caller's `Future` owns — an escape past return. Must stay `Consumes`.
    #[test]
    fn test_stamp_spawned_param_is_consumes() {
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(param_read(0)))),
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
            HirExprKind::SharedAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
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

    /// A proven lend files the applied verdict, naming the parameter.
    #[test]
    fn test_journal_borrows_files_the_applied_rule() {
        let body = vec![ret(field_of(param_read(0), HirType::I32))];
        let mut prog = program_calling_callee(body, param_read(0));
        let d = journal_for_callee(&mut prog);
        assert_eq!(
            d.outcome,
            Outcome::Applied(Reason::NonRetainingAndCallerDominated)
        );
        assert!(d.detail.contains("`s0` of `callee`"), "got: {}", d.detail);
    }

    /// A retaining body is refused with the channel it retains through.
    #[test]
    fn test_journal_returned_param_names_the_return_channel() {
        let mut prog = program_calling_callee(vec![ret(param_read(0))], param_read(0));
        let d = journal_for_callee(&mut prog);
        assert_eq!(
            d.outcome,
            Outcome::Declined(Blocker::ParameterRetainsReference)
        );
        assert!(d.detail.contains("is returned"), "got: {}", d.detail);
    }

    #[test]
    fn test_journal_spawned_param_names_the_spawn_channel() {
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(param_read(0)))),
        );
        let mut prog = program_calling_callee(vec![expr_stmt(spawn)], param_read(0));
        let d = journal_for_callee(&mut prog);
        assert_eq!(
            d.outcome,
            Outcome::Declined(Blocker::ParameterRetainsReference)
        );
        assert!(d.detail.contains("spawned task"), "got: {}", d.detail);
    }

    /// An argument that is a fresh allocation is refused with its place kind.
    #[test]
    fn test_journal_fresh_argument_names_the_allocation() {
        let fresh = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        let body = vec![ret(field_of(param_read(0), HirType::I32))];
        let mut prog = program_calling_callee(body, fresh);
        let d = journal_for_callee(&mut prog);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::ArgumentNotStable));
        assert!(
            d.detail.contains("a fresh allocation") && d.detail.contains("`caller`"),
            "got: {}",
            d.detail
        );
    }

    /// A function nothing calls directly is refused for the missing call site.
    #[test]
    fn test_journal_uncalled_function_names_the_missing_call_site() {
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
        let d = journal_for_callee(&mut prog);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::NoObservedCallSite));
    }

    /// An `own Shared` slot is refused as an ownership transfer.
    #[test]
    fn test_journal_own_param_names_the_transfer() {
        let mut prog = program_calling_callee(vec![], param_read(0));
        prog.functions[0].params[0].ownership = OwnershipKind::Owned;
        let d = journal_for_callee(&mut prog);
        assert_eq!(
            d.outcome,
            Outcome::Declined(Blocker::ParameterOwnsItsArgument)
        );
    }

    /// Filing the journal reads the same premises as the stamp: with a recorder
    /// open or not, every fixture lands on the same convention.
    #[test]
    fn test_stamp_is_unchanged_by_recording() {
        let fixtures: Vec<(Vec<HirStmt>, HirExpr)> = vec![
            (
                vec![ret(field_of(param_read(0), HirType::I32))],
                param_read(0),
            ),
            (vec![ret(param_read(0))], param_read(0)),
            (
                vec![expr_stmt(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Future(Box::new(HirType::Unit)),
                    HirExprKind::Spawn(HirSpawn::task(Box::new(param_read(0)))),
                ))],
                param_read(0),
            ),
        ];
        for (body, arg) in fixtures {
            let quiet = stamp_callee(body.clone(), arg.clone());
            let recording =
                axle_sema_decisions::recorder().expect("a fresh thread is not recording");
            let noisy = stamp_callee(body, arg);
            drop(recording);
            assert_eq!(quiet, noisy);
        }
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

    /// The body every fixture below reads its `Shared` parameter through: a
    /// field read, which neither retains nor releases the reference.
    fn read_only_body() -> Vec<HirStmt> {
        vec![ret(field_of(param_read(0), HirType::I32))]
    }

    /// A fresh `share new` allocation, the argument shape that is not a place.
    fn fresh_allocation() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::SharedAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: TypeId::new(1),
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        )
    }

    /// `f(args…)` where `f` is `FunctionId(0)`, the callee of every fixture.
    fn call_to_callee(args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A `Shared` value returned by a call: its own count, not a place.
    fn call_result() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(9)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// A caller `caller{id}` whose body is one call of the callee passing `arg`.
    fn caller_passing(id: u32, arg: HirExpr) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: format!("caller{id}"),
            params: vec![shared_param(0)],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![expr_stmt(call_to_callee(vec![arg]))], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// A `Nullable<Shared>` parameter is a strong-refcounted slot too, so a
    /// read-only, dominated one earns the same `Borrows` verdict.
    #[test]
    fn test_stamp_nullable_shared_read_only_param_is_borrows() {
        let mut prog = program_calling_callee(read_only_body(), param_read(0));
        prog.functions[0].params[0].ty = HirType::Nullable(Box::new(shared_ty()));
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Borrows,
            "a Nullable<Shared> parameter is governed by the same proof"
        );
    }

    /// An `own` slot takes a share of the caller's reference, so it stays
    /// `Consumes` even when its body only reads through it.
    #[test]
    fn test_stamp_owned_shared_param_is_consumes_even_when_read_only() {
        let mut prog = program_calling_callee(read_only_body(), param_read(0));
        prog.functions[0].params[0].ownership = OwnershipKind::Owned;
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes,
            "an own Shared slot transfers a share and is never lent"
        );
    }

    /// A native body is not read, so nothing it does with the argument is
    /// known: the slot stays on the `Consumes` floor.
    #[test]
    fn test_stamp_native_callee_param_is_consumes() {
        let mut prog = program_calling_callee(read_only_body(), param_read(0));
        prog.functions[0].is_native = true;
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes
        );
    }

    /// A machine heap-frames its arguments.
    #[test]
    fn test_stamp_machine_callee_param_is_consumes() {
        let mut prog = program_calling_callee(read_only_body(), param_read(0));
        prog.functions[0].set_machine(MachineForm::Unlowered);
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes
        );
    }

    /// A carried stdlib body already holds its refcount statements, so the
    /// parameter's convention is not re-derived from it.
    #[test]
    fn test_stamp_carried_callee_param_is_consumes() {
        let mut prog = program_calling_callee(read_only_body(), param_read(0));
        prog.functions[0].carried_body = true;
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes
        );
    }

    /// A field of a call's result is a projection of a value the caller does
    /// not keep across the call, so it is not a stable place.
    #[test]
    fn test_stamp_field_of_call_result_argument_is_consumes() {
        let arg = field_of(call_result(), shared_ty());
        assert_eq!(
            stamp_callee(read_only_body(), arg),
            ParamRcConvention::Consumes,
            "a field read of a call result is not a place the caller keeps"
        );
    }

    /// An element of a fresh allocation is a projection of storage the call
    /// itself created, so it is not dominated by the caller.
    #[test]
    fn test_stamp_element_of_fresh_allocation_argument_is_consumes() {
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(fresh_allocation()),
                idx: Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::I32,
                    HirExprKind::IntLiteral(0),
                )),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        );
        assert_eq!(
            stamp_callee(read_only_body(), arg),
            ParamRcConvention::Consumes
        );
    }

    /// A cast of a stable binding is the same place: the cast peels to it.
    #[test]
    fn test_stamp_cast_of_a_place_argument_is_borrows() {
        let place = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Local(LocalId::new(0)),
        );
        let arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            shared_ty(),
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(place),
                to: shared_ty(),
                kind: CastKind::Reinterpret,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
        );
        assert_eq!(
            stamp_callee(read_only_body(), arg),
            ParamRcConvention::Borrows
        );
    }

    /// One call site passing a fresh allocation refuses the slot for every
    /// caller, whichever call the fold meets first.
    #[test]
    fn test_stamp_fresh_argument_at_one_call_site_consumes_the_slot() {
        let callee = HirFunction {
            id: FunctionId::new(0),
            name: "callee".into(),
            params: vec![shared_param(0)],
            return_type: HirType::Unit,
            body: HirBlock::new(read_only_body(), sp()),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(callee);
        prog.push_function(caller_passing(1, fresh_allocation()));
        prog.push_function(caller_passing(2, param_read(0)));
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes,
            "a later stable call must not overwrite an earlier unstable one"
        );
    }

    /// A `null` argument is not a place the caller keeps, so it is refused.
    #[test]
    fn test_stamp_null_argument_is_consumes() {
        let null = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Nullable(Box::new(shared_ty())),
            HirExprKind::NullLiteral,
        );
        let mut prog = program_calling_callee(read_only_body(), null);
        prog.functions[0].params[0].ty = HirType::Nullable(Box::new(shared_ty()));
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[0].rc_convention,
            ParamRcConvention::Consumes
        );
    }

    /// The refusal names the projection, not just the call result under it.
    #[test]
    fn test_journal_projected_call_result_names_the_projection() {
        let arg = field_of(call_result(), shared_ty());
        let mut prog = program_calling_callee(read_only_body(), arg);
        let d = journal_for_callee(&mut prog);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::ArgumentNotStable));
        assert!(
            d.detail.contains("a field or element of a call result"),
            "got: {}",
            d.detail
        );
    }

    /// A native callee is refused as an opaque body, not as a retaining one.
    #[test]
    fn test_journal_native_callee_names_the_opaque_body() {
        let mut prog = program_calling_callee(read_only_body(), param_read(0));
        prog.functions[0].is_native = true;
        let d = journal_for_callee(&mut prog);
        assert_eq!(d.outcome, Outcome::Declined(Blocker::BodyNotAnalysable));
    }

    /// Argument `i` of a direct call is parameter `i`: a `Shared` parameter at
    /// index 1 is judged by the second argument, not the first.
    #[test]
    fn test_stamp_argument_aligns_with_the_parameter_at_its_index() {
        let int_param = HirParameter::new(
            ParamId::new(0),
            "n".into(),
            HirType::I32,
            OwnershipKind::Borrowed,
            sp(),
        );
        let callee = HirFunction {
            id: FunctionId::new(0),
            name: "callee".into(),
            params: vec![int_param, shared_param(1)],
            return_type: HirType::Unit,
            body: HirBlock::new(vec![ret(field_of(param_read(1), HirType::I32))], sp()),
            span: sp(),
            ..Default::default()
        };
        let int_arg = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(0),
        );
        let caller = HirFunction {
            id: FunctionId::new(1),
            name: "caller".into(),
            params: vec![shared_param(0)],
            return_type: HirType::Unit,
            body: HirBlock::new(
                vec![expr_stmt(call_to_callee(vec![int_arg, param_read(0)]))],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        };
        let mut prog = HirProgram::new();
        prog.push_function(callee);
        prog.push_function(caller);
        run(&mut prog);
        assert_eq!(
            prog.functions[0].params[1].rc_convention,
            ParamRcConvention::Borrows
        );
    }

    /// `let b = p;` hands the reference to a second name the callee keeps, so
    /// the parameter is captured even though its body never escapes it again.
    #[test]
    fn test_stamp_shared_param_copied_into_local_is_consumes() {
        let bind = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "b".into(),
                ty: shared_ty(),
                init: Some(param_read(0)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        );
        assert_eq!(
            stamp_callee(vec![bind], param_read(0)),
            ParamRcConvention::Consumes
        );
    }
}
