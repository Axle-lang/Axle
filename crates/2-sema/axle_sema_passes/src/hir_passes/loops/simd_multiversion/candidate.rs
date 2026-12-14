//! Which functions get an `x86-64-v3` copy, which an `x86-64-v4` copy, and
//! which of those the switches enter.
//!
//! Two kinds of copy per level, one rule between them: no call crosses two
//! levels with a vector the levels pass in different registers. A v3 body
//! passes a 256-bit vector in one `ymm` where a build-level body expects two
//! `xmm` halves ([`HirProgram::passes_wide_vector`]); a v4 body passes a
//! 512-bit one in one `zmm` where a v3 body uses two `ymm`
//! ([`HirProgram::passes_avx512_vector`]). A 256-bit vector is a `ymm` at v3 and
//! v4 alike, so a v4 body may call a v3 copy with one.
//!
//! | Copy | Entered from | Signature |
//! |---|---|---|
//! | entry | the switches at the head of its original | carries no wide vector |
//! | inner | other copies only, never a switch | may carry one |
//!
//! A function that hands a wide vector to another body is copied only if that
//! body is copied too, so the call stays within one level. That is a
//! conjunctive greatest fixpoint (`dataflow::conjunctive::Requirements`): a
//! function holds when it can be copied at all and every wide callee it needs
//! holds. Whether a function holds does not depend on the level, so the one
//! fixpoint serves both; what differs is the width that makes a callee needed
//! ([`CalleeWidth`]) and what makes an entry gain. The v3 copies made are the
//! entries that gain and the wide callees they reach (`dataflow::propagate`),
//! so a held function nothing enters costs nothing. The v4 copies are the
//! entries that hold a 512-bit vector and the 512-bit callees they reach: a
//! subset of the v3 copies, which every v4 function keeps beside it.

use std::collections::HashSet;

use axle_common::{limits, OwnershipKind};
use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorOp;
use axle_hir_core::verdict::{HirFunctionKind, ParamPassing};

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use axle_sema_kernel::dataflow;
use axle_sema_kernel::dataflow::conjunctive::Requirements;

use super::gaining::GainingLoops;

/// The functions to copy for one level, split by how their copy is entered.
#[derive(Debug, Default)]
pub(super) struct TierSelection {
    /// Copied and opened with the switch; their signature carries no wide
    /// vector.
    pub(super) entries: Vec<FunctionId>,
    /// Copied without a switch, called only from other copies of the level.
    pub(super) inner: Vec<FunctionId>,
}

/// What both levels copy. Every function of `v4` is also in `v3`: the original
/// switch tests v4 first and falls through to v3, and a v4 body reaches the v3
/// copy of a callee that takes a 256-bit vector.
#[derive(Debug, Default)]
pub(super) struct Selection {
    /// The `x86-64-v3` copies.
    pub(super) v3: TierSelection,
    /// The `x86-64-v4` copies.
    pub(super) v4: TierSelection,
}

/// The vector width at which a call into another body needs that body copied
/// for the same level: the width the level passes in registers the level below
/// it passes differently.
#[derive(Debug, Clone, Copy)]
enum CalleeWidth {
    /// More than 128 bits: where a v3 body parts from a build-level one.
    AboveBaseline,
    /// 512 bits and more: where a v4 body parts from a v3 one.
    Avx512,
}

impl CalleeWidth {
    /// The callees `scan` found that carry a vector of this width or wider.
    fn callees<'s>(self, scan: &'s BodyScan<'_>) -> &'s [FunctionId] {
        match self {
            CalleeWidth::AboveBaseline => &scan.wide_callees,
            CalleeWidth::Avx512 => &scan.avx512_callees,
        }
    }

    /// Whether `ty` carries a vector of this width or wider.
    fn carried_by(self, program: &HirProgram, ty: &HirType) -> bool {
        match self {
            CalleeWidth::AboveBaseline => program.passes_wide_vector(ty),
            CalleeWidth::Avx512 => program.passes_avx512_vector(ty),
        }
    }
}

impl TierSelection {
    /// `entries` and the held callees of `width` they reach, ids ascending.
    fn reaching(
        entries: Vec<FunctionId>,
        scans: &[BodyScan<'_>],
        holds: &impl Fn(usize) -> bool,
        width: CalleeWidth,
    ) -> Self {
        let reached = dataflow::propagate(entries.iter().map(|id| id.0), |index| {
            scans
                .get(index as usize)
                .into_iter()
                .flat_map(move |scan| width.callees(scan).iter())
                .map(|callee| callee.0)
                .filter(move |callee| holds(*callee as usize))
        });
        let entry_set: HashSet<FunctionId> = entries.iter().copied().collect();
        let mut inner: Vec<FunctionId> = reached
            .into_iter()
            .map(FunctionId::new)
            .filter(|id| !entry_set.contains(id))
            .collect();
        inner.sort_by_key(|id| id.0);
        Self { entries, inner }
    }
}

impl Selection {
    /// The selection for `program`, ids in ascending order. `gaining` answers
    /// for what a v3 copy executes: a loop the vectoriser rewrites on float
    /// lanes at that level is gain enough for a function that is little more than its
    /// loops. A larger function's loops gain only once `outline` has moved them
    /// out. A v4 copy has no such gain: it is made for a 512-bit vector the
    /// body already holds.
    pub(super) fn of(program: &HirProgram, gaining: &mut GainingLoops) -> Self {
        let scans: Vec<BodyScan> = program
            .functions
            .iter()
            .map(|f| BodyScan::of(f, program))
            .collect();
        let mut requirements = Requirements::over(scans.len());

        for (index, (f, scan)) in program.functions.iter().zip(&scans).enumerate() {
            if !(Candidate { program, f }).is_copyable() || scan.opaque_wide_call {
                requirements.refute(index);
            }

            for callee in &scan.wide_callees {
                requirements.require(index, callee.index());
            }
        }

        let holding = requirements.holding();
        let holds = |index: usize| holding.get(index).copied().unwrap_or(false);

        let enterable = |index: &usize, f: &HirFunction| {
            holds(*index) && (Candidate { program, f }).has_narrow_signature()
        };

        let v3_entries: Vec<FunctionId> = program
            .functions
            .iter()
            .zip(&scans)
            .enumerate()
            .filter(|(index, (f, scan))| {
                enterable(index, f) && (scan.gains || gaining.make_up_most_of(f))
            })
            .map(|(_, (f, _))| f.id)
            .collect();
        let v4_entries: Vec<FunctionId> = program
            .functions
            .iter()
            .zip(&scans)
            .enumerate()
            .filter(|(index, (f, scan))| enterable(index, f) && scan.gains_avx512)
            .map(|(_, (f, _))| f.id)
            .collect();
        Self {
            v3: TierSelection::reaching(v3_entries, &scans, &holds, CalleeWidth::AboveBaseline),
            v4: TierSelection::reaching(v4_entries, &scans, &holds, CalleeWidth::Avx512),
        }
    }

    /// Whether nothing is copied. Every v4 copy has a v3 sibling, so the v3
    /// half answers for both.
    pub(super) fn is_empty(&self) -> bool {
        self.v3.entries.is_empty() && self.v3.inner.is_empty()
    }
}

/// One function of the program, asked whether a copy of it can be made and
/// entered.
#[derive(Clone, Copy)]
pub(super) struct Candidate<'p> {
    pub(super) program: &'p HirProgram,
    pub(super) f: &'p HirFunction,
}

impl Candidate<'_> {
    /// Whether a second body of the function can exist at all.
    ///
    /// A copy is entered by an ordinary call that passes every parameter on and
    /// hands back the answer, so a parameter it owned would be handed over twice
    /// and a result needing a release decision would be decided twice; a throwing
    /// body, an arena frame, an async state machine and a closure carry an exit
    /// protocol a second body would have to share. The program entry is copyable:
    /// its prologue runs before the switch, and its exit is the original's, which
    /// returns what the copy answered.
    pub(super) fn is_copyable(self) -> bool {
        let f = self.f;
        self.has_enterable_kind()
        && !f.is_native
        && !f.c_export
        && !f.is_async
        && f.async_frame.is_none()
        && f.closure_env.is_none()
        && !f.is_template_body
        && !f.carried_body
        && !f.uses_arena
        && !f.may_throw()
        && f.params.iter().all(|p| p.ownership != OwnershipKind::Owned)
        // A by-address slot holds the caller's pointer, and the switch forwards
        // a bare parameter: nothing lends a call synthesized after `param_passing`.
        && f.params
            .iter()
            .all(|p| p.passing != ParamPassing::ByAddress)
        && self.result_needs_no_release()
        && f.body.stmt_count() <= limits::SIMD_MULTIVERSION_MAX_STMTS
    }

    /// A free function, a static method, or a method whose receiver is its first
    /// parameter: the copy is a free function that keeps the receiver's ABI
    /// (`self_abi`), the shape `branch_outline` gives a method's moved tail, so the
    /// switch passes the receiver on as its first argument. A constructor and a
    /// destructor are tied to the object's lifecycle and stay single.
    fn has_enterable_kind(self) -> bool {
        let f = self.f;

        match f.kind {
            HirFunctionKind::Free | HirFunctionKind::StaticMethod { .. } => true,
            HirFunctionKind::Method { self_param, .. } => {
                f.params.first().is_some_and(|p| p.id == self_param)
            }
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. } => false,
        }
    }

    /// A result the switch can hand back as it is: nothing, a `bool`, a number, a
    /// vector, or a value with no teardown (a struct of numbers, a nullable over
    /// one), whose copy duplicates nothing anyone must release. A result carrying
    /// a wide vector is still refused, by [`Self::has_narrow_signature`].
    fn result_needs_no_release(self) -> bool {
        let ty = &self.f.return_type;
        matches!(ty, HirType::Unit | HirType::Bool | HirType::Vec { .. })
            || ty.is_numeric()
            || self.program.is_inert_value_ty(ty)
    }

    /// Whether the switch, a call from the build's level into the copy, can carry
    /// every parameter and the result in the same registers on both sides.
    fn has_narrow_signature(self) -> bool {
        let Self { program, f } = self;
        !f.params.iter().any(|p| program.passes_wide_vector(&p.ty))
            && !program.passes_wide_vector(&f.return_type)
    }
}

/// What one walk over a body finds: whether it holds work a v3 or a v4 body
/// runs faster, and the calls that carry a wide vector into another body.
struct BodyScan<'a> {
    program: &'a HirProgram,
    gains: bool,
    /// A vector of 512 bits or more, bare or inside an aggregate: the one
    /// work a v4 copy exists for.
    gains_avx512: bool,
    /// Free functions called with a vector wider than the baseline as an
    /// argument or result: a v3 copy can keep the call only if they are copied
    /// too.
    wide_callees: Vec<FunctionId>,
    /// The subset of [`Self::wide_callees`] called with a vector of 512 bits or
    /// more: a v4 copy can keep the call only if they have a v4 copy.
    avx512_callees: Vec<FunctionId>,
    /// A wide call into a body no copy can stand for (a method, a trait
    /// method, a constructor, a function value, an import).
    opaque_wide_call: bool,
}

/// Whether `f`'s body holds wide work anywhere: what makes a function a
/// candidate before any loop is asked about.
pub(super) fn body_holds_wide_work(program: &HirProgram, f: &HirFunction) -> bool {
    BodyScan::of(f, program).gains
}

/// Whether `stmt` holds work a v3 body runs faster: a vector of 256 bits or
/// more, or an exact `fma`. The one definition of gain the selection and the
/// loop outlining share.
pub(super) fn holds_wide_work(program: &HirProgram, stmt: &HirStmt) -> bool {
    let mut scan = BodyScan::empty(program);
    scan.visit_stmt(stmt);
    scan.gains
}

impl<'a> BodyScan<'a> {
    /// A scan that has seen nothing yet.
    fn empty(program: &'a HirProgram) -> Self {
        BodyScan {
            program,
            gains: false,
            gains_avx512: false,
            wide_callees: Vec::new(),
            avx512_callees: Vec::new(),
            opaque_wide_call: false,
        }
    }

    fn of(f: &HirFunction, program: &'a HirProgram) -> Self {
        let mut scan = Self::empty(program);
        scan.visit_block(&f.body);
        for callees in [&mut scan.wide_callees, &mut scan.avx512_callees] {
            callees.sort_by_key(|id| id.0);
            callees.dedup();
        }
        scan
    }

    /// Whether `call`, whose result is `expr`, moves a vector of `width` or
    /// wider across the call, as an argument or as its result.
    fn moves_vector(&self, expr: &HirExpr, call: &HirCallExpr, width: CalleeWidth) -> bool {
        width.carried_by(self.program, &expr.ty)
            || call
                .args
                .iter()
                .any(|arg| width.carried_by(self.program, &arg.ty))
    }

    /// Record a call that moves a wide vector. A builtin is lowered in line,
    /// or through pointers for the dispatched `fma`, so it has no register
    /// convention to disagree on.
    fn record_wide_call(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(call) = &expr.kind else {
            return;
        };

        if !self.moves_vector(expr, call, CalleeWidth::AboveBaseline) {
            return;
        }

        match call.target {
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => {}
            HirCallTarget::Function(callee) => {
                self.wide_callees.push(callee);
                if self.moves_vector(expr, call, CalleeWidth::Avx512) {
                    self.avx512_callees.push(callee);
                }
            }
            HirCallTarget::Method { .. }
            | HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Indirect(_)
            | HirCallTarget::Import(_) => self.opaque_wide_call = true,
        }
    }
}

impl HirVisit for BodyScan<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // A wide vector held in a struct, a tuple or a fixed array is wide work
        // too: the state a hash or a transform threads through its rounds is
        // such an aggregate, and its fields are what the copy widens.
        let wide = self.program.passes_wide_vector(&expr.ty);
        self.gains_avx512 |= self.program.passes_avx512_vector(&expr.ty);
        let fused = matches!(
            &expr.kind,
            HirExprKind::Call(call) if matches!(
                call.target,
                HirCallTarget::VectorBuiltin { op: VectorOp::Fma, .. }
            )
        );
        self.gains |= wide || fused;
        self.record_wide_call(expr);
        walk_hir_expr(self, expr);
    }
}
