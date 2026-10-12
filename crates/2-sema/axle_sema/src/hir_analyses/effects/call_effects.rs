//! Per-call-site effect stamping.
//!
//! Mirrors the facts codegen reads at a `Call` node onto the node itself
//! (`HirCallExpr.effect`), so codegen reads the field instead of an
//! external `HirNodeId`-keyed program map or re-deriving the fact. Three
//! facts are stamped:
//!
//! - `tail_position`: copied from `tail_call`'s site set (the program map
//!   stays the source of truth; this is its read-side projection).
//! - `preserves_caller_locals`: whether the call can be reasoned about as
//!   alias-free, so codegen keeps its load / heap-pointer caches across
//!   it. A non-throwing `Function` target with all-by-value-scalar args,
//!   a side-effect-free builtin, or a pure vector builtin qualifies;
//!   everything else stays `false`.
//! - `site.escape`: what this site does with a failure its callee can
//!   leave. Codegen's post-call lowering reads the shape rather than
//!   re-deriving "can this callee raise, and does a `try` here catch it"
//!   from the callee's escaping set and the enclosing `catch` frames.
//!
//! Entry invariant: `error_numbering`, `tail_call::compute` and
//! `may_throw::compute` have run (`HirProgram::errors`, `tail_call_sites`,
//! `may_throw` and every `HirFunction::escapes` populated). Exit
//! invariant: every `Call` carries its final `effect`.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::expr::{EscapePlan, SiteShape};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    builtins, ErrorMask, FunctionId, HirCallTarget, HirCatchClause, HirExpr, HirExprKind,
    HirFunction, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirType, HirTypeDef, MethodId,
    TailPosition, TypeId,
};

/// Stamp `effect.tail_position`, `effect.preserves_caller_locals` and
/// `effect.site.escape` on every call.
pub(crate) fn run(program: &mut HirProgram) {
    // Detach every read the visitor makes, so it can hold them as context
    // while mutating `program.functions` through `&mut self`.
    let sites = mem::take(&mut program.tail_call_sites);
    let may_throw = mem::take(&mut program.may_throw);
    let callees: HashMap<FunctionId, CalleeSummary> = program
        .functions
        .iter()
        .map(|f| (f.id, CalleeSummary::of(f)))
        .collect();
    let methods = method_targets(program);
    let ctors = program.ctor_fid_by_class();
    let catch_ranks = catch_ranks(program);
    let mut pass = CallEffectPass {
        tail_sites: &sites,
        may_throw: &may_throw,
        callees: &callees,
        methods: &methods,
        ctors: &ctors,
        catch_ranks: &catch_ranks,
        frames: Vec::new(),
    };
    for f in program.functions.iter_mut() {
        pass.visit_block(&mut f.body);
    }
    program.tail_call_sites = sites;
    program.may_throw = may_throw;
}

/// What classifying a resolved callee needs: whether it can leave a failure,
/// and whether it raises through the hidden slot rather than through a value.
struct CalleeSummary {
    /// The classes its body can let out — the callee's `escapes` mask.
    escapes: ErrorMask,
    /// `extern "C"` in either direction: a body-less declaration, or a
    /// definition whose symbol something outside the program calls. A foreign
    /// callee cannot honour the value transport, so a site calling one keeps
    /// the poll whatever its escaping set says.
    foreign: bool,
}

impl CalleeSummary {
    fn of(f: &HirFunction) -> Self {
        Self {
            escapes: f.escapes.clone(),
            foreign: f.is_native || f.c_export,
        }
    }
}

/// The `(class, method) → FunctionId` table, indexed positionally as
/// `HirProgram::resolve_method` indexes it — precomputed so the visitor can
/// resolve a `Method` target without borrowing the type table it is walking
/// mutably. The variant set mirrors `resolve_method`'s own.
fn method_targets(program: &HirProgram) -> HashMap<(TypeId, MethodId), FunctionId> {
    let mut targets = HashMap::new();
    for (id, def) in program.types.iter() {
        let methods = match def {
            HirTypeDef::Class { methods, .. }
            | HirTypeDef::Exception { methods, .. }
            | HirTypeDef::Struct { methods, .. }
            | HirTypeDef::Enum { methods, .. } => methods,
            HirTypeDef::Trait { .. } | HirTypeDef::Alias { .. } => continue,
        };
        for (index, method) in methods.iter().enumerate() {
            targets.insert((*id, MethodId::new(index as u32)), *method);
        }
    }
    targets
}

/// For every exception class the program numbered, the union of the ranks of
/// its `catch_closure` — what a `catch e : Class` clause covers, computed from
/// the closure the coverage rule itself reads, so a clause here and a charge in
/// the checker cannot disagree about descent.
///
/// The class domain is `HirProgram::errors`: `error_numbering` numbers every
/// exception class, so a clause naming one always finds its entry. A clause
/// naming an unnumbered type covers nothing here, which keeps its callee's
/// failure visible rather than swallowing it.
fn catch_ranks(program: &HirProgram) -> HashMap<TypeId, ErrorMask> {
    (0..program.errors.len() as u32)
        .filter_map(|rank| program.errors.class_at(rank))
        .map(|class| {
            let mut covered = ErrorMask::default();
            for id in program.catch_closure(class) {
                if let Some(rank) = program.errors.rank_of(id) {
                    covered.insert(rank);
                }
            }
            (class, covered)
        })
        .collect()
}

/// A site whose callee cannot raise, so codegen neither polls nor branches.
fn cannot_raise() -> EscapePlan {
    EscapePlan {
        shape: SiteShape::CannotRaise,
        callee_escapes: ErrorMask::default(),
    }
}

/// A site whose callee can raise, with the classes unknown — the conservative
/// answer for a target this pass cannot resolve to a body (a vtable slot, a
/// link-time import, an Axle function value).
fn escapes_unnamed() -> EscapePlan {
    EscapePlan {
        shape: SiteShape::Escapes,
        callee_escapes: ErrorMask::unnamed(),
    }
}

struct CallEffectPass<'a> {
    tail_sites: &'a HashSet<HirNodeId>,
    may_throw: &'a HashSet<FunctionId>,
    callees: &'a HashMap<FunctionId, CalleeSummary>,
    methods: &'a HashMap<(TypeId, MethodId), FunctionId>,
    ctors: &'a HashMap<TypeId, FunctionId>,
    catch_ranks: &'a HashMap<TypeId, ErrorMask>,
    /// The `catch` frames the cursor sits inside, innermost last — the clauses
    /// that cover a site written in the `try` body they belong to. Maintained
    /// as `EdgeScan` maintains its own, so this classification and the taint
    /// relation cannot disagree about what a `try` catches.
    frames: Vec<ErrorMask>,
}

impl CallEffectPass<'_> {
    /// The union of every enclosing `catch` frame — what a callee's escaping
    /// set must fit inside to be caught at this site.
    fn covered_ranks(&self) -> ErrorMask {
        let mut covered = ErrorMask::default();
        for frame in &self.frames {
            covered.union_assign(frame);
        }
        covered
    }

    /// The ranks a `try`'s clauses cover — the union over every type of every
    /// clause of that type's `catch_closure`, so a clause covers its
    /// descendants.
    fn frame_ranks(&self, catches: &[HirCatchClause]) -> ErrorMask {
        let mut frame = ErrorMask::default();
        for clause in catches {
            for ty in &clause.exception_types {
                if let Some(class) = ty.peel_class_id() {
                    if let Some(ranks) = self.catch_ranks.get(&class) {
                        frame.union_assign(ranks);
                    }
                }
            }
        }
        frame
    }

    /// Classify one call site's failure.
    fn classify(&self, target: &HirCallTarget) -> EscapePlan {
        match target {
            HirCallTarget::Function(id) => self.resolved(*id),
            HirCallTarget::Method { class, method } => match self.methods.get(&(*class, *method)) {
                Some(id) => self.resolved(*id),
                None => escapes_unnamed(),
            },
            HirCallTarget::Constructor(class) => match self.ctors.get(class) {
                Some(id) => self.resolved(*id),
                None => escapes_unnamed(),
            },
            // A vtable slot or a link-time import names no body this pass can
            // read, so the classes it can leave are unknown.
            HirCallTarget::TraitMethod { .. } | HirCallTarget::Import(_) => escapes_unnamed(),
            // A builtin or a vector op lowers to an intrinsic; neither enters
            // an Axle body that could raise.
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => cannot_raise(),
            HirCallTarget::Indirect(callee) => match &callee.ty {
                // A value of the C ABI is a bare code address: no frame of its
                // own and no place to leave an Axle failure.
                HirType::Function(sig) if sig.abi.is_thin() => cannot_raise(),
                _ => escapes_unnamed(),
            },
        }
    }

    /// Classify a call whose target resolved to a body.
    fn resolved(&self, callee: FunctionId) -> EscapePlan {
        let Some(summary) = self.callees.get(&callee) else {
            // An id this program's table does not hold: its body, and so its
            // escaping set, is unknown.
            return escapes_unnamed();
        };
        if summary.escapes.is_empty() {
            return cannot_raise();
        }
        if summary.foreign {
            return EscapePlan {
                shape: SiteShape::Foreign,
                callee_escapes: summary.escapes.clone(),
            };
        }
        let shape = if summary.escapes.is_subset_of(&self.covered_ranks()) {
            SiteShape::CaughtHere
        } else {
            SiteShape::Escapes
        };
        EscapePlan {
            shape,
            callee_escapes: summary.escapes.clone(),
        }
    }
}

impl HirVisitMut for CallEffectPass<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        // The `try` body runs inside its clauses; its handlers and its
        // `finally` do not — a throw in a handler leaves past the clause that
        // caught it, not back into it — so the frame is pushed, popped before
        // the handlers, and the descent is by hand for exactly that order.
        if let HirStmtKind::TryCatch(tc) = &mut stmt.kind {
            let frame = self.frame_ranks(&tc.catches);
            self.frames.push(frame);
            self.visit_block(&mut tc.try_block);
            self.frames.pop();
            for clause in tc.catches.iter_mut() {
                self.visit_block(&mut clause.body);
            }
            if let Some(finally_block) = &mut tc.finally_block {
                self.visit_block(finally_block);
            }
            return;
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let id = expr.id;
        if let HirExprKind::Call(call) = &mut expr.kind {
            if self.tail_sites.contains(&id) {
                call.effect.tail_position = TailPosition::Tail;
            }
            call.effect.preserves_caller_locals =
                preserves_caller_locals(&call.target, &call.args, self.may_throw);
            call.effect.site_mut().escape = self.classify(&call.target);
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Whether the call cannot mutate caller-visible state codegen caches.
///
/// Only a non-throwing `Function` whose args are all by-value scalars is
/// alias-free (a pointer / heap / borrow / array / class arg could carry
/// an alias to a caller local the callee writes through). Builtins lower
/// to intrinsics / stdio FFI that don't touch the cached memory; vector
/// builtins are pure unless the op has a side effect (`Store`). Methods,
/// constructors, lambda and import targets are conservatively impure.
///
/// Soundness w.r.t. callee global writes: every cache this fact keeps
/// alive is keyed on a frame-local handle — `heap_ptr_cache` /
/// `heap_ptr_cache_fn` on `HeapPtrSlot::{Local, Param}`, `local_load_cache`
/// on a caller `LocalId`, `gep_value_cache` on an SSA GEP derived from one
/// of those frame bases. A callee can only clobber such memory if it holds
/// an alias to it, and the only channel for an alias is an argument; the
/// by-value-scalar gate means no pointer is handed to *this* call, so a
/// callee that merely writes a global it independently reaches cannot
/// reach the caller's cached frame storage. (A purity gate — restrict to
/// callees with `MemoryEffect::None`/`ArgMem*` — is intentionally NOT
/// added: `call_effects` runs before `purity` in `hir_analyses::run_all`,
/// so `program.purity` is empty here and reading it would silently force
/// every call to `false`, disabling the cache-keep with no safety gain.)
fn preserves_caller_locals(
    target: &HirCallTarget,
    args: &[HirExpr],
    may_throw: &HashSet<FunctionId>,
) -> bool {
    match target {
        HirCallTarget::Function(id) => {
            !may_throw.contains(id) && args.iter().all(|a| a.ty.is_by_value_scalar())
        }
        // Read the per-builtin effect off the SSOT table instead of trusting
        // the `Builtin` spelling: the `BUILTINS` table is append-only, so a
        // future builtin that writes caller memory must not be silently
        // classed as preserving it (a stale-cache miscompile).
        HirCallTarget::Builtin(id) => !builtins::builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => !op.has_side_effect(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
    use axle_hir::{
        CallEffect, HirCallExpr, HirType, LocalId, MethodId, TypeId, VectorElem, VectorOp,
        VectorShape,
    };

    use crate::tests::{analyze_code, user_fn};

    use super::*;

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn scalar_arg() -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(1))
    }

    #[test]
    fn test_preserves_caller_locals_nonthrowing_fn_scalar_args_is_true() {
        // No pointer crosses the call boundary and the callee cannot
        // unwind → codegen may keep its load / heap-pointer caches.
        let may_throw = HashSet::new();
        assert!(preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_throwing_fn_is_false() {
        let mut may_throw = HashSet::new();
        may_throw.insert(FunctionId::new(1));
        assert!(!preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_pointer_bearing_arg_is_false() {
        // A String arg can carry an alias to a caller local the callee
        // writes through — keeping the caches alive across the call
        // would read stale values.
        let may_throw = HashSet::new();
        let arg = expr(HirType::String, HirExprKind::Local(LocalId::new(0)));
        assert!(!preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[arg],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_method_target_is_false() {
        // Methods are conservatively impure even with no args — the
        // receiver itself is a pointer into caller-visible state.
        let may_throw = HashSet::new();
        assert!(!preserves_caller_locals(
            &HirCallTarget::Method {
                class: TypeId::new(1),
                method: MethodId::new(0),
            },
            &[],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_vector_store_is_false() {
        let may_throw = HashSet::new();
        assert!(!preserves_caller_locals(
            &HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 8),
                op: VectorOp::Store,
            },
            &[],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_pure_vector_builtin_is_true() {
        let may_throw = HashSet::new();
        assert!(preserves_caller_locals(
            &HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 8),
                op: VectorOp::Splat,
            },
            &[],
            &may_throw
        ));
    }

    fn call_expr(node: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(node),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn stamped_tail(e: &HirExpr) -> TailPosition {
        match &e.kind {
            HirExprKind::Call(c) => c.effect.tail_position,
            _ => panic!("expected Call"),
        }
    }

    /// The empty callee / method / ctor / catch context — what the tail-stamp
    /// tests need, since a call with no resolvable callee classifies
    /// conservatively without reading any of it.
    fn empty_context() -> (
        HashMap<FunctionId, CalleeSummary>,
        HashMap<(TypeId, MethodId), FunctionId>,
        HashMap<TypeId, FunctionId>,
        HashMap<TypeId, ErrorMask>,
    ) {
        Default::default()
    }

    #[test]
    fn test_call_effect_pass_stamps_tail_position_from_site_set() {
        let mut e = call_expr(7);
        let mut sites = HashSet::new();
        sites.insert(HirNodeId::new(7));
        let may_throw = HashSet::new();
        let (callees, methods, ctors, catch_ranks) = empty_context();
        let mut pass = CallEffectPass {
            tail_sites: &sites,
            may_throw: &may_throw,
            callees: &callees,
            methods: &methods,
            ctors: &ctors,
            catch_ranks: &catch_ranks,
            frames: Vec::new(),
        };
        pass.visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::Tail);
    }

    #[test]
    fn test_call_effect_pass_leaves_non_site_call_as_no() {
        // A call whose id is not in the tail-site set must stay `No`
        // — a spurious `tail` qualifier on a non-tail call is UB-adjacent
        // (the frame may still be live).
        let mut e = call_expr(8);
        let mut sites = HashSet::new();
        sites.insert(HirNodeId::new(7));
        let may_throw = HashSet::new();
        let (callees, methods, ctors, catch_ranks) = empty_context();
        let mut pass = CallEffectPass {
            tail_sites: &sites,
            may_throw: &may_throw,
            callees: &callees,
            methods: &methods,
            ctors: &ctors,
            catch_ranks: &catch_ranks,
            frames: Vec::new(),
        };
        pass.visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::No);
    }

    /// Every call site of one function, with its resolved callee name and its
    /// stamped escape classification.
    fn call_sites(program: &HirProgram, function: &str) -> Vec<(Option<String>, EscapePlan)> {
        struct Collect<'p> {
            program: &'p HirProgram,
            sites: Vec<(Option<String>, EscapePlan)>,
        }
        impl HirVisit for Collect<'_> {
            fn visit_expr(&mut self, expr: &HirExpr) {
                if let HirExprKind::Call(call) = &expr.kind {
                    let callee = self
                        .program
                        .resolve_call_fid(&call.target)
                        .map(|id| self.program.function(id).name.clone());
                    let plan = call
                        .effect
                        .site
                        .as_ref()
                        .map_or_else(EscapePlan::default, |facts| facts.escape.clone());
                    self.sites.push((callee, plan));
                }
                walk_hir_expr(self, expr);
            }
        }
        let f = user_fn(program, function);
        let mut collect = Collect {
            program,
            sites: Vec::new(),
        };
        walk_hir_block(&mut collect, &f.body);
        collect.sites
    }

    /// The escape plan stamped at the call to `callee` in `function`. The
    /// lookup panics when no such site exists: the site *is* the premise, and a
    /// test that silently found nothing would prove nothing.
    fn plan_at(program: &HirProgram, function: &str, callee: &str) -> EscapePlan {
        call_sites(program, function)
            .into_iter()
            .find(|(name, _)| name.as_deref() == Some(callee))
            .unwrap_or_else(|| panic!("`{function}` must call `{callee}`"))
            .1
    }

    const THROWER: &str = "\
exception Boom : RuntimeException {
    constructor(m : string) { super(m); }
}
fn risky() : i32 ! Boom { throw Boom(\"x\"); }
fn caught() : i32 {
    try { return risky(); } catch e : Boom { return 0; }
}
fn propagated() : i32 ! Boom { return risky(); }
";

    #[test]
    fn test_call_effects_call_inside_a_covering_try_is_caught_here() {
        let program = analyze_code(THROWER).expect("the fixture compiles");
        let plan = plan_at(&program, "caught", "risky");
        assert_eq!(plan.shape, SiteShape::CaughtHere);
        assert!(
            !plan.callee_escapes.is_empty(),
            "the callee's class is carried so the handler chain can be tested"
        );
    }

    #[test]
    fn test_call_effects_call_outside_any_try_escapes() {
        let program = analyze_code(THROWER).expect("the fixture compiles");
        let plan = plan_at(&program, "propagated", "risky");
        assert_eq!(plan.shape, SiteShape::Escapes);
        assert!(!plan.callee_escapes.is_empty());
    }

    const CLEAN: &str = "\
fn pure(x : i32) : i32 {
    if (x > 0) { return 1; }
    return 0;
}
fn uses() : i32 { return pure(2); }
";

    #[test]
    fn test_call_effects_call_to_a_nonthrowing_function_cannot_raise() {
        let program = analyze_code(CLEAN).expect("the fixture compiles");
        let plan = plan_at(&program, "uses", "pure");
        assert_eq!(plan.shape, SiteShape::CannotRaise);
        assert!(plan.callee_escapes.is_empty());
    }

    const NATIVE_METHOD: &str = "\
use std::net::Socket;
fn link(s : Socket) : i32 ! IOException {
    s.connect();
    return 0;
}
";

    #[test]
    fn test_call_effects_native_method_is_foreign() {
        let program = analyze_code(NATIVE_METHOD).expect("the fixture compiles");
        let sites = call_sites(&program, "link");
        assert!(
            !sites.is_empty(),
            "`link` must hold the `Socket.connect` site, else the test proves nothing"
        );
        assert!(
            sites
                .iter()
                .any(|(_, plan)| plan.shape == SiteShape::Foreign),
            "a native method raises through the slot, not a value: {sites:?}"
        );
    }
}
