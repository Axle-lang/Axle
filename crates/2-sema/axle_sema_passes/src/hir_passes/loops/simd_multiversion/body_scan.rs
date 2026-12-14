//! What one walk over a function body finds: whether it holds work a v3 or a
//! v4 body runs faster, the calls that carry a wide vector into another body,
//! and the bodies called from inside a loop.
//!
//! Entry: a body of the program, read once by [`BodyScan::of`]. Exit: facts
//! only; `candidate::Selection` decides from them which functions are copied and
//! entered, and `outline` asks the same walk about one loop.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;
use axle_hir_core::ty::HirType;
use axle_hir_core::vector::VectorOp;

use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::pretty::pretty_type;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::stmt::HirStmt;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_common::limits;

use super::copyable::Candidate;
use super::journal::{CopyRefusal, CopyRule};

/// The vector width at which a call into another body needs that body copied
/// for the same level: the width the level passes in registers the level below
/// it passes differently.
#[derive(Debug, Clone, Copy)]
pub(super) enum CalleeWidth {
    /// More than 128 bits: where a v3 body parts from a build-level one.
    AboveBaseline,
    /// 512 bits and more: where a v4 body parts from a v3 one.
    Avx512,
}

impl CalleeWidth {
    /// The callees `scan` found that carry a vector of this width or wider.
    pub(super) fn callees<'s>(self, scan: &'s BodyScan<'_>) -> &'s [FunctionId] {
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

/// What one walk over a body finds: whether it holds work a v3 or a v4 body
/// runs faster, and the calls that carry a wide vector into another body.
pub(super) struct BodyScan<'a> {
    program: &'a HirProgram,
    pub(super) gains: bool,
    /// The first wide type the walk met: the evidence a verdict cites.
    first_wide: Option<HirType>,
    /// An exact `fma`: at the build's level a call into a CPU-selected kernel,
    /// which the copy turns into an instruction wherever the body runs it.
    fused: bool,
    /// A vector of 512 bits or more, bare or inside an aggregate: the one
    /// work a v4 copy exists for.
    pub(super) gains_avx512: bool,
    /// Free functions called with a vector wider than the baseline as an
    /// argument or result: a v3 copy can keep the call only if they are copied
    /// too.
    pub(super) wide_callees: Vec<FunctionId>,
    /// The subset of [`Self::wide_callees`] called with a vector of 512 bits or
    /// more: a v4 copy can keep the call only if they have a v4 copy.
    pub(super) avx512_callees: Vec<FunctionId>,
    /// A wide call into a body no copy can stand for (a method, a trait
    /// method, a constructor, a function value, an import).
    pub(super) opaque_wide_call: bool,
    /// How many loops enclose the statement being visited.
    loops_open: usize,
    /// The bodies called from inside a loop, a method call resolved to the
    /// body it names: what a loop pays the switch of, once per iteration, when
    /// the callee is entered through one.
    pub(super) looped_callees: Vec<FunctionId>,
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

/// The bodies `f` calls from inside a loop, a method call resolved to the body
/// it names, ids ascending.
pub(super) fn looped_callees(program: &HirProgram, f: &HirFunction) -> Vec<FunctionId> {
    BodyScan::of(f, program).looped_callees
}

/// The first of `entered` that a loop in `stmt` calls on every iteration, ids
/// ascending. Entered from inside the loop, such a callee pays its switch and
/// its call each pass, so the loop is worth a copy of its own whatever else it
/// holds.
pub(super) fn entered_in_a_loop(
    program: &HirProgram,
    stmt: &HirStmt,
    entered: &HashSet<FunctionId>,
) -> Option<FunctionId> {
    let mut scan = BodyScan::empty(program);
    scan.visit_stmt(stmt);
    scan.looped_callees
        .into_iter()
        .filter(|callee| entered.contains(callee))
        .min_by_key(|callee| callee.0)
}

impl<'a> BodyScan<'a> {
    /// A scan that has seen nothing yet.
    fn empty(program: &'a HirProgram) -> Self {
        BodyScan {
            program,
            gains: false,
            first_wide: None,
            fused: false,
            gains_avx512: false,
            wide_callees: Vec::new(),
            avx512_callees: Vec::new(),
            opaque_wide_call: false,
            loops_open: 0,
            looped_callees: Vec::new(),
        }
    }

    pub(super) fn of(f: &HirFunction, program: &'a HirProgram) -> Self {
        let mut scan = Self::empty(program);
        scan.visit_block(&f.body);
        for callees in [
            &mut scan.wide_callees,
            &mut scan.avx512_callees,
            &mut scan.looped_callees,
        ] {
            callees.sort_by_key(|id| id.0);
            callees.dedup();
        }
        scan
    }

    /// Whether a v3 copy of `f` runs faster than `f` does at the build's level
    /// by more than the call into it costs: an exact `fma` always, other wide
    /// work when the body loops or holds enough straight-line statements to
    /// spread the fixed cost over.
    pub(super) fn gains_v3(&self, f: &HirFunction) -> bool {
        self.gains && (self.fused || Self::amortises_the_call(f))
    }

    /// [`Self::gains_v3`] for a 512-bit vector at the v4 level.
    pub(super) fn gains_v4(&self, f: &HirFunction) -> bool {
        self.gains_avx512 && Self::amortises_the_call(f)
    }

    /// Whether `f` runs enough per call for a copy entered by a call that
    /// cannot be inlined to pay for it.
    fn amortises_the_call(f: &HirFunction) -> bool {
        f.body.holds_loop() || f.body.stmt_count() >= limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS
    }

    /// What a verdict on `f` rests on, in the program's own terms: the wide work
    /// found and what pays for the call into a copy.
    pub(super) fn evidence(&self, program: &HirProgram, f: &HirFunction) -> String {
        let mut found = Vec::new();
        if let Some(ty) = &self.first_wide {
            found.push(format!("holds `{}`", pretty_type(&program.types, ty)));
        }
        if self.fused {
            found.push("holds an exact `fma`".to_string());
        }
        found.push(match f.body.holds_loop() {
            true => "it loops".to_string(),
            false => format!(
                "no loop, {} statements against a floor of {}",
                f.body.stmt_count(),
                limits::SIMD_MULTIVERSION_MIN_LOOP_FREE_STMTS
            ),
        });
        found.join("; ")
    }

    /// The rule an entry was copied under, in the order the selection asks.
    pub(super) fn rule_of_entry(&self, f: &HirFunction) -> CopyRule {
        match (self.gains_v3(f), self.fused) {
            (true, true) => CopyRule::ExactFma,
            (true, false) => CopyRule::WideVectors,
            (false, _) => CopyRule::FloatLoops,
        }
    }

    /// The premise that kept a function holding wide work from a copy, in the
    /// order the selection asks: its own body, what it hands on, its signature,
    /// then the call cost.
    pub(super) fn refusal_of(
        &self,
        program: &HirProgram,
        f: &HirFunction,
        holds: bool,
    ) -> CopyRefusal {
        let candidate = Candidate { program, f };

        if let Some(clause) = candidate.refusal() {
            return CopyRefusal::Uncopyable(clause);
        }
        if self.opaque_wide_call || !holds {
            return CopyRefusal::WideCalleeUncopyable;
        }
        match candidate.has_narrow_signature() {
            false => CopyRefusal::NotEnteredByACopy,
            true => CopyRefusal::BelowCallCost,
        }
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

impl BodyScan<'_> {
    /// Record the body `expr` calls when a loop encloses it.
    fn record_looped_call(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(call) = &expr.kind else {
            return;
        };
        if self.loops_open == 0 {
            return;
        }
        self.looped_callees
            .extend(self.program.resolve_call_fid(&call.target));
    }
}

impl HirVisit for BodyScan<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        let is_loop = stmt.kind.as_loop().is_some();
        self.loops_open += usize::from(is_loop);
        walk_hir_stmt(self, stmt);
        self.loops_open -= usize::from(is_loop);
    }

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
        if wide && self.first_wide.is_none() {
            self.first_wide = Some(expr.ty.clone());
        }
        self.fused |= fused;
        self.record_wide_call(expr);
        self.record_looped_call(expr);
        walk_hir_expr(self, expr);
    }
}
