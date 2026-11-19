//! Per-call-site effect stamping.
//!
//! Mirrors the facts codegen reads at a `Call` node onto the node itself
//! (`HirCallExpr.effect`), so codegen reads the field instead of an
//! external `HirNodeId`-keyed program map or re-deriving the fact. Two
//! facts are stamped on calls, and one on each `try`:
//!
//! - `tail_position`: copied from `tail_call`'s site set (the program map
//!   stays the source of truth; this is its read-side projection). Stamped
//!   both ways, so the rerun after the analyses-phase rewrites clears a `Tail`
//!   the fresh set no longer holds.
//! - `preserves_caller_locals`: whether the call can be reasoned about as
//!   alias-free, so codegen keeps its load / heap-pointer caches across
//!   it. A non-throwing `Function` target with all-by-value-scalar args, a
//!   non-throwing `Function` or resolved `Method` whose write summary is
//!   `Nothing` (arguments of any type), a side-effect-free builtin, or a pure
//!   vector builtin qualifies; everything else stays `false`. The summary is
//!   stamped by the `callee_writes` row; before it runs every function reads
//!   `Anything`, which is the scalar-argument rule alone.
//! - `rethrow` on each `try`: whether a class that can reach its dispatch chain
//!   is left uncovered by every clause. The walk that classifies sites already
//!   maintains the `catch` frames, so the same descent collects what arrives at
//!   each one — a raise belongs to the innermost open `try`, and what a `try`
//!   does not cover is what it passes to the next one out.
//!
//! Entry invariant: `error_numbering`, `tail_call::compute` and
//! `may_throw::compute` have run (`HirProgram::errors`, `tail_call_sites`
//! and every `HirFunction::escapes` populated). Exit
//! invariant: every `Call` carries its final `effect` and every `try` its
//! `rethrow` verdict.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    builtins, ErrorMask, ErrorRanks, FunctionId, HirCallTarget, HirCatchClause, HirExpr,
    HirExprKind, HirNodeId, HirProgram, HirStmt, HirStmtKind, HirTryCatchStmt, HirType, MethodId,
    Rethrow, TailPosition, TypeId,
};

/// Stamp `effect.tail_position` and `effect.preserves_caller_locals` on every
/// call, and `rethrow` on every `try`.
pub(crate) fn run(program: &mut HirProgram) {
    let callees: HashMap<FunctionId, ErrorMask> = program
        .functions
        .iter()
        .map(|f| (f.id, f.escapes.clone()))
        .collect();
    let methods: HashMap<(TypeId, MethodId), FunctionId> = program.method_functions().collect();
    let ctors = inherited_ctors(program);
    let catch_ranks = catch_ranks(program);
    let handle_ctors = handle_ctors(program);
    let errors = program.errors.clone();
    let writes_nothing: HashSet<FunctionId> = program
        .functions
        .iter()
        .filter(|f| f.writes_when_called.is_nothing())
        .map(|f| f.id)
        .collect();
    let mut pass = CallEffectPass {
        tail_sites: &program.tail_call_sites,
        callees: &callees,
        writes_nothing: &writes_nothing,
        methods: &methods,
        ctors: &ctors,
        catch_ranks: &catch_ranks,
        handle_ctors: &handle_ctors,
        errors: &errors,
        frames: Vec::new(),
    };
    for f in program.functions.iter_mut() {
        pass.visit_block(&mut f.body);
    }
}

/// For every exception class the program numbered, the ranks a
/// `catch e : Class` clause covers: the class itself and every class whose base
/// chain reaches it.
///
/// Read off the base chains rather than `HirProgram::catch_closure`, which is
/// stamped by `subclass_closure` further down the schedule and answers only the
/// class itself until then. The two describe the same relation — codegen tests
/// the closure, this pass the chain — so a clause here and a comparison there
/// accept the same classes.
///
/// The class domain is `HirProgram::errors`: `error_numbering` numbers every
/// exception class, so a clause naming one always finds its entry. A clause
/// naming an unnumbered type covers nothing here, which keeps its callee's
/// failure visible rather than swallowing it.
fn catch_ranks(program: &HirProgram) -> HashMap<TypeId, ErrorMask> {
    let mut covered: HashMap<TypeId, ErrorMask> = HashMap::new();
    for rank in 0..program.errors.len() as u32 {
        let Some(class) = program.errors.class_at(rank) else {
            continue;
        };
        for ancestor in program.base_chain(class) {
            covered.entry(ancestor).or_default().insert(rank);
        }
    }
    covered
}

/// The constructor an allocation of each class runs when its site stamped none:
/// the class's own, or the nearest ancestor's — the walk codegen's
/// `resolve_ctor` makes — so a subclass that declares no constructor is not read
/// as one that runs no body.
fn inherited_ctors(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    let own = program.ctor_fid_by_class();
    program
        .types
        .iter()
        .filter_map(|(class, _)| {
            program
                .base_chain(*class)
                .find_map(|ancestor| own.get(&ancestor).copied())
                .map(|ctor| (*class, ctor))
        })
        .collect()
}

/// Each stdlib handle class's nominated native constructor — the body a
/// `new` of that class runs, which no constructor index names.
fn handle_ctors(program: &HirProgram) -> HashMap<TypeId, FunctionId> {
    program
        .types
        .iter()
        .filter_map(|(class, def)| {
            def.class_facts()
                .and_then(|facts| facts.handle_ctor)
                .map(|ctor| (*class, ctor))
        })
        .collect()
}

struct CallEffectPass<'a> {
    tail_sites: &'a HashSet<HirNodeId>,
    callees: &'a HashMap<FunctionId, ErrorMask>,
    /// The functions whose write summary is `Nothing`: a call to one cannot
    /// store through any argument, whatever its type.
    writes_nothing: &'a HashSet<FunctionId>,
    methods: &'a HashMap<(TypeId, MethodId), FunctionId>,
    ctors: &'a HashMap<TypeId, FunctionId>,
    catch_ranks: &'a HashMap<TypeId, ErrorMask>,
    handle_ctors: &'a HashMap<TypeId, FunctionId>,
    errors: &'a ErrorRanks,
    /// The `try` bodies the cursor sits inside, innermost last. The same shape
    /// `EdgeScan` keeps for the taint relation, holding ranks and what has
    /// arrived so far instead of class ids.
    frames: Vec<CatchFrame>,
}

/// One open `try` body: what its clauses cover, and what has been raised
/// inside it so far.
struct CatchFrame {
    covered: ErrorMask,
    inflow: ErrorMask,
}

impl CallEffectPass<'_> {
    /// Record what the construct under the cursor can raise: it reaches the
    /// innermost open `try`, or leaves the function when none is open.
    fn raises(&mut self, mask: &ErrorMask) {
        if let Some(frame) = self.frames.last_mut() {
            frame.inflow.union_assign(mask);
        }
    }

    /// What a `throw` of `class` puts in flight: its rank, or the unnamed
    /// escape when the statement names no class the program numbered.
    fn thrown(&self, class: Option<TypeId>) -> ErrorMask {
        match class.and_then(|class| self.errors.rank_of(class)) {
            Some(rank) => ErrorMask::of(rank),
            None => ErrorMask::unnamed(),
        }
    }

    /// What running the body of `callee` can leave; the unnamed escape for an id
    /// this program holds no summary for.
    fn escapes_of(&self, callee: FunctionId) -> ErrorMask {
        self.callees
            .get(&callee)
            .cloned()
            .unwrap_or_else(ErrorMask::unnamed)
    }

    /// What the constructor an allocation runs can leave. A site that stamped
    /// one is exact; a class with a constructor of its own, or a stdlib handle
    /// with a nominated native, is read through that; a class with neither
    /// runs no body. `None` for an expression that is not an allocation.
    fn constructed(&self, alloc: &HirExpr) -> Option<ErrorMask> {
        let class = alloc.allocation_ctor_type()?;
        let ctor = alloc
            .allocation_ctor_fid()
            .or_else(|| self.ctors.get(&class).copied())
            .or_else(|| self.handle_ctors.get(&class).copied());
        Some(ctor.map_or_else(ErrorMask::default, |ctor| self.escapes_of(ctor)))
    }

    /// The ranks a `try`'s clauses cover — the union over every type of every
    /// clause of the ranks that type covers, so a clause covers its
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

    /// What a statement other than a `try` can let out: a `throw` puts its class
    /// in flight, and `super(...)` runs the base constructor.
    fn raised_by_statement(&self, kind: &HirStmtKind) -> Option<ErrorMask> {
        match kind {
            HirStmtKind::Throw(throw) => Some(self.thrown(throw.thrown_class)),
            HirStmtKind::SuperCall(call) => Some(
                call.base_ctor
                    .map_or_else(ErrorMask::unnamed, |ctor| self.escapes_of(ctor)),
            ),
            HirStmtKind::VariableDecl(_)
            | HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Synchronized(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::ReclaimSlot { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill { .. }
            | HirStmtKind::ArrayCopy { .. }
            | HirStmtKind::ArrayMove { .. }
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => None,
        }
    }

    /// What an expression other than a call can let out: an allocation runs a
    /// constructor, and `await` / `spawn` re-raise or refuse what somebody else
    /// chose, which no class names.
    fn raised_by_expression(&self, expr: &HirExpr) -> Option<ErrorMask> {
        match &expr.kind {
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) | HirExprKind::Spawn(_) => {
                Some(ErrorMask::unnamed())
            }
            HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_) => self.constructed(expr),
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::EnumCtor { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::Call(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::ShareOwned(_)
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => None,
        }
    }

    /// Walk a `try`, recording the verdict on it.
    ///
    /// The body runs inside its clauses; its handlers and its `finally` do not —
    /// a throw in a handler leaves past the clause that caught it, not back into
    /// it — so the frame is pushed, popped before the handlers, and the descent
    /// is by hand for exactly that order. What no clause covers is passed to the
    /// next `try` out, and when nothing is left the chain has no class to fall
    /// through on.
    fn visit_try_catch(&mut self, tc: &mut HirTryCatchStmt) {
        let covered = self.frame_ranks(&tc.catches);
        self.frames.push(CatchFrame {
            covered,
            inflow: ErrorMask::default(),
        });
        self.visit_block(&mut tc.try_block);
        if let Some(frame) = self.frames.pop() {
            let uncovered = frame.inflow.difference(&frame.covered);
            tc.set_rethrow(if uncovered.is_empty() {
                Rethrow::Never
            } else {
                Rethrow::Possible
            });
            self.raises(&uncovered);
        }
        for clause in tc.catches.iter_mut() {
            self.visit_block(&mut clause.body);
        }
        if let Some(finally_block) = &mut tc.finally_block {
            self.visit_block(finally_block);
        }
    }

    /// What a call through `target` can let out. A target this pass cannot read a
    /// body for (a vtable slot, a link-time import, an Axle function value) is
    /// the unnamed escape; an intrinsic and a bare C address raise nothing, the
    /// latter having no frame of its own to leave an Axle failure in.
    fn raised_by(&self, target: &HirCallTarget) -> ErrorMask {
        match target {
            HirCallTarget::Function(id) => self.escapes_of(*id),
            HirCallTarget::Method { class, method } => self
                .methods
                .get(&(*class, *method))
                .map_or_else(ErrorMask::unnamed, |id| self.escapes_of(*id)),
            HirCallTarget::Constructor(class) => self
                .ctors
                .get(class)
                .map_or_else(ErrorMask::unnamed, |id| self.escapes_of(*id)),
            HirCallTarget::TraitMethod { .. } | HirCallTarget::Import(_) => ErrorMask::unnamed(),
            HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => ErrorMask::default(),
            HirCallTarget::Indirect(callee) => match &callee.ty {
                HirType::Function(sig) if sig.abi.is_thin() => ErrorMask::default(),
                _ => ErrorMask::unnamed(),
            },
        }
    }
}

impl HirVisitMut for CallEffectPass<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let Some(raised) = self.raised_by_statement(&stmt.kind) {
            self.raises(&raised);
        }
        if let HirStmtKind::TryCatch(tc) = &mut stmt.kind {
            self.visit_try_catch(tc);
            return;
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let id = expr.id;
        if let Some(raised) = self.raised_by_expression(expr) {
            self.raises(&raised);
        }
        if let HirExprKind::Call(call) = &mut expr.kind {
            let tail = if self.tail_sites.contains(&id) {
                TailPosition::Tail
            } else {
                TailPosition::No
            };
            call.effect.set_tail_position(tail);
            let preserves = self.preserves_caller_locals(&call.target, &call.args);
            call.effect.set_preserves_caller_locals(preserves);
            let raised = self.raised_by(&call.target);
            self.raises(&raised);
        }
        walk_hir_expr_mut(self, expr);
    }
}

impl CallEffectPass<'_> {
    /// Whether the call cannot mutate caller-visible state codegen caches.
    ///
    /// A `Function` or resolved `Method` is alias-free when its mask lets nothing
    /// out and either its write summary is `Nothing` — it stores through no
    /// argument, so a pointer argument is harmless — or, for a `Function`, every
    /// argument is a by-value scalar, which carries no alias at all. An id the
    /// program holds no mask for answers the unnamed escape, so it refuses.
    /// Builtins lower to intrinsics and stdio FFI that leave the cached memory
    /// alone; vector builtins are pure unless the op stores. Trait methods,
    /// constructors, lambda and import targets are conservatively impure.
    ///
    /// Every cache this fact keeps alive is keyed on a frame-local handle, and
    /// the only channel for an alias to one is an argument, so a callee that
    /// merely writes a global cannot reach it.
    fn preserves_caller_locals(&self, target: &HirCallTarget, args: &[HirExpr]) -> bool {
        match target {
            HirCallTarget::Function(id) => {
                self.escapes_of(*id).is_empty()
                    && (self.writes_nothing.contains(id)
                        || args.iter().all(|a| a.ty.is_by_value_scalar()))
            }
            HirCallTarget::Method { class, method } => {
                match self.methods.get(&(*class, *method)) {
                    Some(id) => self.escapes_of(*id).is_empty() && self.writes_nothing.contains(id),
                    None => false,
                }
            }
            // The per-builtin effect comes from the SSOT table: a builtin that
            // writes caller memory must not be classed as preserving it.
            HirCallTarget::Builtin(id) => !builtins::builtin_writes_caller_memory(*id),
            HirCallTarget::VectorBuiltin { op, .. } => !op.has_side_effect(),
            HirCallTarget::TraitMethod { .. }
            | HirCallTarget::Constructor(_)
            | HirCallTarget::Import(_)
            | HirCallTarget::Indirect(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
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

    /// The tables with one callee, `FunctionId(1)`, whose mask is `escapes`.
    fn one_callee(escapes: ErrorMask) -> EmptyTables {
        let mut tables = EmptyTables::default();
        tables.callees.insert(FunctionId::new(1), escapes);
        tables
    }

    #[test]
    fn test_preserves_caller_locals_nonthrowing_fn_scalar_args_is_true() {
        // No pointer crosses the call boundary and the callee cannot
        // unwind → codegen may keep its load / heap-pointer caches.
        let tables = one_callee(ErrorMask::default());
        assert!(tables.pass().preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()]
        ));
    }

    #[test]
    fn test_preserves_caller_locals_throwing_fn_is_false() {
        let tables = one_callee(ErrorMask::unnamed());
        assert!(!tables.pass().preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()]
        ));
    }

    /// A callee the program holds no mask for answers the unnamed escape, so
    /// the call is not read as one that leaves the caches alone.
    #[test]
    fn test_preserves_caller_locals_unknown_fn_is_false() {
        let tables = EmptyTables::default();
        assert!(!tables.pass().preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()]
        ));
    }

    #[test]
    fn test_preserves_caller_locals_pointer_bearing_arg_is_false() {
        // A String arg can carry an alias to a caller local the callee
        // writes through — keeping the caches alive across the call
        // would read stale values.
        let tables = one_callee(ErrorMask::default());
        let arg = expr(HirType::String, HirExprKind::Local(LocalId::new(0)));
        assert!(!tables
            .pass()
            .preserves_caller_locals(&HirCallTarget::Function(FunctionId::new(1)), &[arg]));
    }

    #[test]
    fn test_preserves_caller_locals_method_target_is_false() {
        // Methods are conservatively impure even with no args — the
        // receiver itself is a pointer into caller-visible state.
        let tables = EmptyTables::default();
        assert!(!tables.pass().preserves_caller_locals(
            &HirCallTarget::Method {
                class: TypeId::new(1),
                method: MethodId::new(0),
            },
            &[],
        ));
    }

    /// A callee that stores through no argument leaves a pointer argument's
    /// aliases alone, so the caches survive although the argument is no scalar.
    #[test]
    fn test_preserves_caller_locals_writes_nothing_fn_pointer_arg_is_true() {
        let mut tables = one_callee(ErrorMask::default());
        tables.writes_nothing.insert(FunctionId::new(1));
        let arg = expr(HirType::String, HirExprKind::Local(LocalId::new(0)));
        assert!(tables
            .pass()
            .preserves_caller_locals(&HirCallTarget::Function(FunctionId::new(1)), &[arg]));
    }

    #[test]
    fn test_preserves_caller_locals_writes_nothing_but_throwing_fn_is_false() {
        let mut tables = one_callee(ErrorMask::unnamed());
        tables.writes_nothing.insert(FunctionId::new(1));
        let arg = expr(HirType::String, HirExprKind::Local(LocalId::new(0)));
        assert!(!tables
            .pass()
            .preserves_caller_locals(&HirCallTarget::Function(FunctionId::new(1)), &[arg]));
    }

    #[test]
    fn test_preserves_caller_locals_resolved_method_follows_its_summary() {
        let class = TypeId::new(1);
        let method = MethodId::new(0);
        let target = HirCallTarget::Method { class, method };
        let mut tables = one_callee(ErrorMask::default());
        tables.methods.insert((class, method), FunctionId::new(1));
        assert!(
            !tables.pass().preserves_caller_locals(&target, &[]),
            "a method that may write anything stays impure"
        );
        tables.writes_nothing.insert(FunctionId::new(1));
        assert!(tables.pass().preserves_caller_locals(&target, &[]));
    }

    /// The summary read through the front end: a callee that loops and writes
    /// only its own locals keeps the caches across a pointer argument, its
    /// twin that stores into the array does not.
    #[test]
    fn test_preserves_caller_locals_follows_the_stamped_write_summary() {
        let src = "fn lenOf(a : i32[]) : i32 {
    let mut n = 0;
    for (i of 0..a.length) { n = n + a[i]; }
    return n;
}
fn poke(mut a : i32[]) : i32 {
    a[0] = 1;
    return 0;
}
fn f(mut a : i32[]) : i32 { return lenOf(a) + poke(a); }
";
        let program = analyze_code(src).expect("the fixture compiles");
        let mut calls = PreservingCalls::default();
        walk_hir_block(&mut calls, &user_fn(&program, "f").body);
        let preserved = |callee: &str| {
            let id = user_fn(&program, callee).id;
            calls.by_callee.get(&id).copied()
        };
        assert_eq!(preserved("lenOf"), Some(true));
        assert_eq!(preserved("poke"), Some(false));
    }

    /// `preserves_caller_locals` of each direct call, keyed by callee.
    #[derive(Default)]
    struct PreservingCalls {
        by_callee: HashMap<FunctionId, bool>,
    }

    impl HirVisit for PreservingCalls {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(c) = &expr.kind {
                if let HirCallTarget::Function(id) = &c.target {
                    self.by_callee.insert(*id, c.effect.preserves_caller_locals);
                }
            }
            walk_hir_expr(self, expr);
        }
    }


    #[test]
    fn test_preserves_caller_locals_vector_store_is_false() {
        let tables = EmptyTables::default();
        assert!(!tables.pass().preserves_caller_locals(
            &HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 8),
                op: VectorOp::Store,
            },
            &[],
        ));
    }

    #[test]
    fn test_preserves_caller_locals_pure_vector_builtin_is_true() {
        let tables = EmptyTables::default();
        assert!(tables.pass().preserves_caller_locals(
            &HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 8),
                op: VectorOp::Splat,
            },
            &[],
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

    /// Every table the pass reads, empty — what the tail-stamp tests need, since
    /// a call with no resolvable callee classifies conservatively without
    /// reading any of it.
    #[derive(Default)]
    struct EmptyTables {
        tail_sites: HashSet<HirNodeId>,
        callees: HashMap<FunctionId, ErrorMask>,
        writes_nothing: HashSet<FunctionId>,
        methods: HashMap<(TypeId, MethodId), FunctionId>,
        ctors: HashMap<TypeId, FunctionId>,
        catch_ranks: HashMap<TypeId, ErrorMask>,
        handle_ctors: HashMap<TypeId, FunctionId>,
        errors: ErrorRanks,
    }

    impl EmptyTables {
        fn pass(&self) -> CallEffectPass<'_> {
            CallEffectPass {
                tail_sites: &self.tail_sites,
                callees: &self.callees,
                writes_nothing: &self.writes_nothing,
                methods: &self.methods,
                ctors: &self.ctors,
                catch_ranks: &self.catch_ranks,
                handle_ctors: &self.handle_ctors,
                errors: &self.errors,
                frames: Vec::new(),
            }
        }
    }

    #[test]
    fn test_call_effect_pass_stamps_tail_position_from_site_set() {
        let mut e = call_expr(7);
        let mut tables = EmptyTables::default();
        tables.tail_sites.insert(HirNodeId::new(7));
        tables.pass().visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::Tail);
    }

    #[test]
    fn test_call_effect_pass_leaves_non_site_call_as_no() {
        // A call whose id is not in the tail-site set must stay `No`
        // — a spurious `tail` qualifier on a non-tail call is UB-adjacent
        // (the frame may still be live).
        let mut e = call_expr(8);
        let mut tables = EmptyTables::default();
        tables.tail_sites.insert(HirNodeId::new(7));
        tables.pass().visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::No);
    }

    /// A rerun stamps from the fresh set: a call an earlier run marked `Tail`
    /// and the fresh set no longer holds — a rewrite moved it, or minted it a
    /// new id — is cleared rather than kept.
    #[test]
    fn test_call_effect_pass_clears_a_tail_the_fresh_set_dropped() {
        let mut e = call_expr(8);
        if let HirExprKind::Call(c) = &mut e.kind {
            c.effect.set_tail_position(TailPosition::Tail);
        }
        EmptyTables::default().pass().visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::No);
    }

    /// Every call that reaches codegen marked `Tail` is a site of the final
    /// set, so the qualifier never survives a rewrite that moved its call.
    #[test]
    fn test_every_tail_stamp_is_a_site_of_the_final_set() {
        let src = "fn leaf(n : i64) : i64 { return n + 1; }
fn middle(n : i64) : i64 {
    if (n > 3) {
        return leaf(n);
    }
    return leaf(n * 2);
}
fn top(n : i64) : i64 { return middle(n); }
";
        let program = analyze_code(src).expect("the fixture compiles");
        let mut stamped = TailStamps::default();
        for f in program.iter_user_functions() {
            walk_hir_block(&mut stamped, &f.body);
        }
        assert!(
            !stamped.tail.is_empty(),
            "the fixture holds tail calls, so the agreement is not vacuous"
        );
        for id in &stamped.tail {
            assert!(
                program.tail_call_sites.contains(id),
                "call {id:?} is stamped `Tail` but is no site of the final set"
            );
        }
    }

    /// The ids of the calls stamped `Tail`.
    #[derive(Default)]
    struct TailStamps {
        tail: Vec<HirNodeId>,
    }

    impl HirVisit for TailStamps {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Call(c) = &expr.kind {
                if c.effect.tail_position == TailPosition::Tail {
                    self.tail.push(expr.id);
                }
            }
            walk_hir_expr(self, expr);
        }
    }

    /// The `rethrow` verdict of every `try` in one function, outermost first.
    fn rethrow_verdicts(program: &HirProgram, function: &str) -> Vec<Rethrow> {
        struct Collect(Vec<Rethrow>);
        impl HirVisit for Collect {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if let HirStmtKind::TryCatch(tc) = &stmt.kind {
                    self.0.push(tc.rethrow);
                }
                walk_hir_stmt(self, stmt);
            }
        }
        let mut collect = Collect(Vec::new());
        walk_hir_block(&mut collect, &user_fn(program, function).body);
        collect.0
    }

    const CLASSES: &str =
        "exception Alpha : RuntimeException { constructor(m : string) { super(m); } }
exception Beta : RuntimeException { constructor(m : string) { super(m); } }
exception Child : Alpha { constructor(m : string) { super(m); } }
fn raise_alpha() : i32 ! Alpha { throw Alpha(\"a\"); }
fn raise_both() : i32 ! Alpha, Beta { throw Beta(\"b\"); }
fn raise_child() : i32 ! Child { throw Child(\"c\"); }
fn quiet() : i32 { return 1; }
";

    fn verdicts(body: &str) -> Vec<Rethrow> {
        let program = analyze_code(&format!("{CLASSES}{body}")).expect("the fixture compiles");
        rethrow_verdicts(&program, "f")
    }

    #[test]
    fn test_rethrow_a_try_whose_clause_covers_the_callee_is_never() {
        let found = verdicts(
            "fn f() : i32 { try { return raise_alpha(); } catch e : Alpha { return 0; } }",
        );
        assert_eq!(found, vec![Rethrow::Never]);
    }

    #[test]
    fn test_rethrow_a_class_no_clause_names_keeps_the_tail() {
        let found = verdicts(
            "fn f() : i32 ! Beta { try { return raise_both(); } catch e : Alpha { return 0; } }",
        );
        assert_eq!(found, vec![Rethrow::Possible]);
    }

    #[test]
    fn test_rethrow_an_ancestor_clause_covers_a_descendant() {
        let found = verdicts(
            "fn f() : i32 { try { return raise_child(); } catch e : Alpha { return 0; } }",
        );
        assert_eq!(found, vec![Rethrow::Never]);
    }

    #[test]
    fn test_rethrow_a_descendant_clause_does_not_cover_its_ancestor() {
        let found = verdicts(
            "fn f() : i32 ! Alpha { try { return raise_alpha(); } catch e : Child { return 0; } }",
        );
        assert_eq!(found, vec![Rethrow::Possible]);
    }

    #[test]
    fn test_rethrow_two_clauses_together_cover_what_each_alone_does_not() {
        let found = verdicts(
            "fn f() : i32 { try { return raise_both(); } catch a : Alpha { return 1; } catch b : Beta { return 2; } }",
        );
        assert_eq!(found, vec![Rethrow::Never]);
    }

    #[test]
    fn test_rethrow_a_try_that_raises_nothing_is_never() {
        let found =
            verdicts("fn f() : i32 { try { return quiet(); } catch e : Alpha { return 0; } }");
        assert_eq!(found, vec![Rethrow::Never]);
    }

    /// What the inner `try` does not cover is the outer one's to answer for, and
    /// the inner stays honest about having passed it on.
    #[test]
    fn test_rethrow_the_uncovered_part_of_an_inner_try_reaches_the_outer_one() {
        let found = verdicts(
            "fn f() : i32 { try { try { return raise_both(); } catch a : Alpha { return 1; } } catch b : Beta { return 2; } }",
        );
        assert_eq!(found, vec![Rethrow::Never, Rethrow::Possible]);
    }

    /// The outer `try` is not made `Possible` by what the inner one swallows.
    #[test]
    fn test_rethrow_what_the_inner_try_covers_never_reaches_the_outer_one() {
        let found = verdicts(
            "fn f() : i32 ! Beta { try { try { return raise_alpha(); } catch a : Alpha { return 1; } } catch b : Beta { return 2; } }",
        );
        assert_eq!(found, vec![Rethrow::Never, Rethrow::Never]);
    }

    /// A handler's own raise leaves past its clause, not back into it.
    #[test]
    fn test_rethrow_a_throw_in_a_handler_belongs_to_the_next_try_out() {
        let found = verdicts(
            "fn f() : i32 ! Beta { try { return raise_alpha(); } catch e : Alpha { throw Beta(\"x\"); } }",
        );
        assert_eq!(found, vec![Rethrow::Never]);
    }

    /// A `throw` of a catch binding is typed as the class the clause names, so
    /// the clause outside it covers it exactly as it covers a fresh `throw`.
    #[test]
    fn test_rethrow_a_rethrown_binding_is_covered_as_the_class_it_is_typed() {
        let found = verdicts(
            "fn f() : i32 ! Alpha { try { try { return raise_alpha(); } catch a : Alpha { throw a; } } catch b : Alpha { return 1; } }",
        );
        assert_eq!(found, vec![Rethrow::Never, Rethrow::Never]);
    }

    #[test]
    fn test_rethrow_a_construction_with_a_raising_constructor_counts() {
        let src = "exception Bad : RuntimeException { constructor(m : string) { super(m); } }
exception Other : RuntimeException { constructor(m : string) { super(m); } }
class Risky {
    pub v : i32;
    constructor(n : i32) ! Bad { if (n < 0) { throw Bad(\"n\"); } self.v = n; }
}
fn f() : i32 ! Bad {
    try { let r : Risky = new Risky(1); return r.v; } catch e : Other { return 0; }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(rethrow_verdicts(&program, "f"), vec![Rethrow::Possible]);
    }
    /// A native method raises through the runtime, not through a value, and its
    /// declared set is still the account of what it can let out.
    #[test]
    fn test_rethrow_a_native_method_is_covered_by_the_class_it_declares() {
        let src = "use std::net::Socket;
fn f(s : Socket) : i32 {
    try { s.connect(); return 0; } catch e : IOException { return 1; }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(rethrow_verdicts(&program, "f"), vec![Rethrow::Never]);
    }

    #[test]
    fn test_rethrow_a_native_method_declaring_another_class_keeps_the_tail() {
        let src = "use std::net::Socket;
exception Mine : RuntimeException { constructor(m : string) { super(m); } }
fn f(s : Socket) : i32 ! IOException {
    try { s.connect(); return 0; } catch e : Mine { return 1; }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(rethrow_verdicts(&program, "f"), vec![Rethrow::Possible]);
    }

    /// A subclass that declares no constructor runs its ancestor's, so a
    /// raising ancestor constructor counts at the allocation of the subclass.
    #[test]
    fn test_rethrow_a_subclass_runs_the_constructor_it_inherits() {
        let src = "exception Bad : RuntimeException { constructor(m : string) { super(m); } }
exception Other : RuntimeException { constructor(m : string) { super(m); } }
class Base {
    pub v : i32;
    constructor(n : i32) ! Bad { if (n < 0) { throw Bad(\"n\"); } self.v = n; }
}
class Derived : Base { }
fn f() : i32 ! Bad {
    try { let d : Derived = new Derived(1); return d.v; } catch e : Other { return 0; }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(rethrow_verdicts(&program, "f"), vec![Rethrow::Possible]);
    }

    /// The control: the same shape over a constructor that raises nothing.
    #[test]
    fn test_rethrow_a_subclass_over_a_quiet_constructor_raises_nothing() {
        let src = "exception Other : RuntimeException { constructor(m : string) { super(m); } }
class Base {
    pub v : i32;
    constructor(n : i32) { self.v = n; }
}
class Derived : Base { }
fn f() : i32 {
    try { let d : Derived = new Derived(1); return d.v; } catch e : Other { return 0; }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert_eq!(rethrow_verdicts(&program, "f"), vec![Rethrow::Never]);
    }
}
