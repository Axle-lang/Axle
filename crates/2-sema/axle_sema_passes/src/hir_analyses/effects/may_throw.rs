//! `may_throw` computation — stamps [`HirFunction::escapes`] after the
//! structural passes finish; [`HirFunction::may_throw()`] and
//! [`HirProgram::may_throw_for`] project it.
//!
//! ## The fact
//!
//! A function's mask is non-empty when it can let an exception out:
//!
//! - it is bodyless (`extern "C"`, native) or machine and declares a non-empty
//!   `throws` — a function with a body is classified by the body alone, since
//!   `fault_lower` can remove its last throw site;
//! - its body contains a `throw` no enclosing `catch` answers — the statement
//!   is read through the same `catch` frames the call half reads, so a `try`
//!   the body writes around its own raise leaves nothing behind;
//! - its body contains `await` / `.timeout(ms)` — a dynamically chosen
//!   exception re-raised on the awaiting thread — or a `spawn` / `Thread::run`,
//!   whose launch door raises when the platform refuses the stack or thread;
//! - a call to it re-raises a captured exception (`Thread.join` — see
//!   [`HirProgram::reraises_captured_exception`]);
//! - its body calls a target already in the set **at a site that does not catch
//!   what that callee declares**: a `try` handling the whole `!` set of the call
//!   it wraps leaves nothing for the caller to answer for.
//!
//! Computed again after `fault_lower`; the second run only shrinks the set.
//!
//! ## What reads it
//!
//! Codegen's post-call lowering skips the failure check for a clean callee, so
//! the common case — arithmetic helpers, accessors, pure utilities — pays
//! nothing. The same flag decides whether a callee's signature can carry the
//! failure at all (`read::function::fail_shape`), so an over-charge is paid
//! twice: a dead check at every site, and the wider ABI on a function that
//! cannot raise.
//!
//! ## Conservative edges
//!
//! An `extern "C"` function is classified by its **declared `throws`**: the
//! `.axle` declaration is the FFI contract, enforced by `axle_stdlib/build.rs`.
//!
//! Builtins, lambdas and imports taint (they never gate a poll, so the error is
//! a kept poll rather than a skipped one). A call through a value of the C ABI
//! does not: a bare code address has no thread-local to leave an exception in.
//!
//! A declared `throws` cannot answer for a **dynamic** raise — `Thread.join`
//! re-stashes whatever the body threw, a class its `!` set cannot name — so that
//! verb is seeded from
//! [`HirProgram::reraises_captured_exception`](axle_hir::program::HirProgram::reraises_captured_exception)
//! instead.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::ErrorMask;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

use axle_sema_facts::call::edge::CallEdge;
use axle_sema_facts::call::from_hir::{self, EdgeSemantics, TraitPolicy};
use axle_sema_facts::call::trait_rows::TraitRows;
use axle_sema_kernel::dataflow;

/// Stamp on every function the classes that can leave its body. Idempotent:
/// it recomputes the masks from scratch, so it may run again after
/// `fault_lower` has removed throw sites.
pub(crate) fn compute(program: &mut HirProgram) {
    // `program.trait_dispatch_rows` is filled later in the schedule, so the rows
    // come from the pure builder, box rows included: a boxed value's body is
    // reached by the same trait call. Expanding a vtable slot here is what stops
    // one trait call from marking its whole caller chain throwing.
    let rows = TraitRows::of(program);

    let sites = match from_hir::build(
        program,
        EdgeSemantics::EverySite,
        TraitPolicy::Expand(&rows),
    ) {
        Ok(sites) => sites,
        Err(_) => {
            // No edge is trustworthy. An empty mask would read as "nothing
            // escapes", so every function answers the unnamed escape instead.
            for f in program.functions.iter_mut() {
                f.set_escapes(ErrorMask::unnamed());
            }
            return;
        }
    };

    let mut seeds: Vec<(u32, ErrorMask)> = Vec::new();

    // Whether a function can raise something its `!` set does not name; a
    // `catch` around a call to it cannot have covered that, so its caller
    // answers for it even when the declaration is fully caught.
    let mut unattested: Vec<bool> = vec![false; program.functions.len()];
    for (node, f) in program.functions.iter().enumerate() {
        let mut local = LocalThrow::default();
        walk_hir_block(&mut local, &f.body);

        let unresolved_taints = sites
            .unresolved
            .get(node)
            .is_none_or(|edges| edges.iter().any(taints));
        let rearming = program.reraises_captured_exception.contains(&f.id);
        unattested[node] = local.is_unattested() || unresolved_taints || rearming;

        let mut seed = ErrorMask::default();
        let declared: &[HirType] = if declares_only_by_signature(f) {
            &f.throws
        } else {
            &[]
        };

        // The `throw`s the shared walk judged able to leave this body, then the
        // classes a bodyless signature declares — the two ways a raise is named.
        let escaping: &[Option<TypeId>] =
            sites.escaping_throws.get(node).map_or(&[], Vec::as_slice);
        for thrown in escaping
            .iter()
            .copied()
            .chain(declared.iter().map(|thrown| thrown.peel_class_id()))
        {
            match thrown.and_then(|class| program.errors.rank_of(class)) {
                Some(rank) => seed.insert(rank),

                // A class the program did not number, or a `throw` that names
                // none: unnamed keeps the handler able to answer it.
                None => seed.mark_unnamed(),
            }
        }
        if local.is_unnamed() || unattested[node] {
            seed.mark_unnamed();
        }
        if !seed.is_empty() {
            seeds.push((node as u32, seed));
        }
    }

    // Worklist propagation along the sites that let an exception **out** of a
    // body — `sites.tainting`, plus the covered sites of an `unattested`
    // callee. The graph's plain edges would carry a taint through a site whose
    // exception the surrounding `try` already handles. Node **positions**
    // throughout, never a `FunctionId` — they coincide only because ids are
    // minted densely, and mixing them carries a taint to the wrong row.
    let position_of: HashMap<FunctionId, u32> = sites
        .graph
        .nodes()
        .iter()
        .enumerate()
        .map(|(node, fid)| (*fid, node as u32))
        .collect();
    let mut tainters: Vec<Vec<u32>> = vec![Vec::new(); program.functions.len()];
    let mut note = |callee: FunctionId, caller: usize| {
        if let Some(&callee_node) = position_of.get(&callee) {
            tainters[callee_node as usize].push(caller as u32);
        }
    };
    for (caller, callees) in sites.tainting.iter().enumerate() {
        for callee in callees {
            note(*callee, caller);
        }
    }

    // A site whose `catch` covers the callee's whole `!` set is harmless only
    // while that set is the whole account of what the callee raises: a refused
    // `spawn`, a `Thread.join` re-stash or a site the resolver could not name
    // leaves the callee `unattested`, and its caller answers for it.
    for (caller, callees) in sites.covered.iter().enumerate() {
        for callee in callees {
            if position_of
                .get(callee)
                .is_some_and(|&node| unattested[node as usize])
            {
                note(*callee, caller);
            }
        }
    }
    let labels = dataflow::propagate_joined(
        program.functions.len(),
        ErrorMask::default(),
        seeds,
        |node| tainters.get(node as usize).cloned().unwrap_or_default(),
        |reaching, incoming| {
            let mut joined = reaching.clone();
            joined.union_assign(incoming);
            joined
        },
        dataflow::ExpansionCap::RECOMMENDED,
    );
    // An escape set says what *may* leave a function, so a join that did not
    // settle is answered by its over-approximation, never by a smaller set.
    let labels = labels.unwrap_or_else(dataflow::Unsettled::over_approximation);

    for (node, f) in program.functions.iter_mut().enumerate() {
        f.set_escapes(labels.get(node).cloned().unwrap_or_default());
    }
}

/// Whether the signature is the only account of what `f` raises.
fn declares_only_by_signature(f: &HirFunction) -> bool {
    f.is_native || f.is_machine()
}

/// The taints a body carries beyond its calls and its `throw`s: the verbs that
/// raise through a path no `!` clause names and no edge carries.
///
/// `await` / `.timeout(ms)` re-raise a dynamically chosen exception on the
/// awaiting thread, which the awaited fn's own `throws` names; `spawn` /
/// `Thread::run` raises the platform's refusal at the launch door, which
/// nothing names and codegen polls (`concurrency/launch/spawn.rs`).
///
/// Only the second is [`LocalThrow::Unattested`]: it is what a `catch` around a call
/// to this function cannot have covered, so the caller still answers for it.
///
/// A `throw` is deliberately not here: which of a body's throws can *leave* it
/// turns on the `catch` frames the statement sits inside, and that walk is
/// `from_hir::EdgeScan`'s — the one already maintaining them, and the one the
/// call half of this analysis reads. A second walk here would be a second
/// answer to "what does this `try` answer for".
///
/// The states are ordered by what they cost: a later one implies the earlier.
#[derive(Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LocalThrow {
    /// Nothing beyond the calls and `throw`s the shared walk already sees.
    #[default]
    Clean,
    /// A raise no class names: an `await` re-raises what somebody else chose.
    Unnamed,
    /// An unnamed raise a `catch` around a call to this function cannot have
    /// covered: a `spawn` refused at the launch door.
    Unattested,
}

impl LocalThrow {
    /// Take on `other` when it is the costlier state.
    fn escalate(&mut self, other: LocalThrow) {
        *self = (*self).max(other);
    }

    fn is_unnamed(self) -> bool {
        self >= LocalThrow::Unnamed
    }

    fn is_unattested(self) -> bool {
        self >= LocalThrow::Unattested
    }
}

impl HirVisit for LocalThrow {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // Every variant is named. A wildcard here would read a new raise form
        // as a clean body, which is the direction this analysis must not err in.
        match &expr.kind {
            HirExprKind::Await(_) | HirExprKind::AwaitTimeout(_) => {
                self.escalate(LocalThrow::Unnamed)
            }
            HirExprKind::Spawn(_) => self.escalate(LocalThrow::Unattested),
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
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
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
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// Whether a call along `edge` may leave an exception for its caller to check for.
pub(super) fn leaves_a_check(program: &HirProgram, edge: &CallEdge) -> bool {
    match edge {
        CallEdge::Body(callee) | CallEdge::Ctor(callee) => program.may_throw_for(*callee),
        CallEdge::Intrinsic => false,
        CallEdge::UnresolvedBody
        | CallEdge::UnresolvedCtor { .. }
        | CallEdge::TraitSlot { .. }
        | CallEdge::Opaque { .. } => taints(edge),
    }
}

/// Does an unresolved site taint its caller?
///
/// Yes for everything the resolver could not name: a body it cannot see may
/// throw, and reading silence as "clean" is what skips a live poll.
///
/// Two exemptions, each a fact the edge carries: a stdlib handle class'
/// synthesised `_new()` declaring no `throws` (it misses the ctor index by
/// construction, and charging it would put a dead poll in every `new
/// HashMap()`), and a call through a value of the C ABI — a bare code address
/// has no thread-local to leave a pending exception in, so an FFI table
/// accessor does not mark its whole caller chain throwing.
fn taints(edge: &CallEdge) -> bool {
    match edge {
        CallEdge::UnresolvedCtor {
            stdlib_handle: true,
            handle_ctor_throws: false,
            ..
        } => false,
        // The gate `lower_indirect_call` puts on its poll.
        CallEdge::Opaque { fn_abi } => !fn_abi.is_some_and(|abi| abi.is_thin()),
        CallEdge::Body(_)
        | CallEdge::Ctor(_)
        | CallEdge::UnresolvedBody
        | CallEdge::UnresolvedCtor { .. }
        | CallEdge::TraitSlot { .. }
        | CallEdge::Intrinsic => true,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ImportId, LocalId, TypeId};
    use axle_hir_core::naming::ctor_of;
    use axle_hir_core::ty::{FnAbi, FunctionSig, HirType};
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
    use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;
    use crate::tests::{analyze_code, user_fn};

    fn dummy_fn(name: &str, body: HirBlock, throws: Vec<HirType>) -> HirFunction {
        HirFunction {
            name: name.into(),
            body,
            throws,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// A bodyless function declaring a `throws` clause.
    fn native_throwing(name: &str) -> HirFunction {
        let mut f = dummy_fn(name, empty_block(), vec![HirType::User(TypeId::new(1))]);
        f.is_native = true;
        f
    }

    /// A body whose one statement is a `throw`.
    fn raising_block() -> HirBlock {
        let throw = HirStmt::new(
            HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
                value: HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Unit,
                    HirExprKind::IntLiteral(0),
                ),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            Span::dummy(),
        );
        HirBlock::new(vec![throw], Span::dummy())
    }

    fn empty_block() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    /// Every function whose mask lets something out.
    fn throwing(program: &HirProgram) -> HashSet<FunctionId> {
        program
            .functions
            .iter()
            .filter(|f| f.may_throw())
            .map(|f| f.id)
            .collect()
    }

    #[test]
    fn pure_function_is_not_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn("pure", empty_block(), vec![]));
        compute(&mut p);
        assert!(throwing(&p).is_empty());
    }

    /// A body that raises nothing is clean whatever its signature declares.
    #[test]
    fn test_may_throw_function_declaring_throws_without_a_raise_is_not_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn(
            "declares_only",
            empty_block(),
            vec![HirType::User(TypeId::new(1))],
        ));
        compute(&mut p);
        assert!(
            throwing(&p).is_empty(),
            "a body that cannot raise is not in the set whatever its signature says"
        );
    }

    /// Control: the same declaration on a body that raises stays in the set.
    #[test]
    fn test_may_throw_function_declaring_throws_with_a_throw_stays_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn(
            "raises",
            raising_block(),
            vec![HirType::User(TypeId::new(1))],
        ));
        compute(&mut p);
        assert_eq!(throwing(&p).len(), 1);
    }

    /// A machine is classified by its signature.
    #[test]
    fn test_may_throw_machine_declaring_throws_is_in_set() {
        let mut p = HirProgram::new();
        let mut f = dummy_fn("throwy", empty_block(), vec![HirType::User(TypeId::new(1))]);
        f.set_machine(MachineForm::Unlowered);
        p.push_function(f);
        compute(&mut p);
        assert_eq!(throwing(&p).len(), 1);
    }

    #[test]
    fn function_with_direct_throw_is_in_set() {
        let mut p = HirProgram::new();
        let throw_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Throw(axle_hir::stmt::HirThrowStmt {
                    value: throw_expr,
                    thrown_class: None,
                    value_owned: false,
                    withheld: Vec::new(),
                }),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("direct_throw", body, vec![]));
        compute(&mut p);
        assert_eq!(throwing(&p).len(), 1);
    }

    /// A `throw` the body's own `try` answers never leaves it, so the function
    /// asks nothing of its callers — and, since the mask also decides whether a
    /// signature carries the failure, is not made to carry one.
    ///
    /// Both halves of the analysis meet here: the call half already reads a
    /// body's `catch` frames, and a `throw` half reading the statement alone
    /// would charge the function, and every caller with it, for an exception it
    /// has already answered for.
    #[test]
    fn test_may_throw_throw_the_body_catches_itself_escapes_nothing() {
        let program = analyze_code(SWALLOWS).expect("the fixture compiles");
        let f = user_fn(&program, "swallows");
        assert!(
            f.escapes.is_empty(),
            "`swallows` answers its own `Boom`, so nothing leaves it: {:?}",
            f.escapes
        );
        assert!(!program.may_throw_for(f.id));
    }

    const SWALLOWS: &str = "\
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
fn swallows(x : i32) : i32 {
    try {
        if (x < 0) { throw Boom(\"x\"); }
        return x;
    } catch e : Boom {
        return -1;
    }
}
";

    /// Control for the test above: the same `throw` with no clause answering it
    /// keeps its class. Without this half, a `throw` seed that dropped every
    /// statement would pass the guard.
    #[test]
    fn test_may_throw_throw_no_clause_answers_stays_in_the_set() {
        let program = analyze_code(LETS_OUT).expect("the fixture compiles");
        let f = user_fn(&program, "lets_out");
        assert!(
            !f.escapes.is_empty(),
            "no clause answers this `throw`, so it leaves the body"
        );
        assert!(program.may_throw_for(f.id));
    }

    const LETS_OUT: &str = "\
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
fn lets_out() : i32 ! Boom {
    throw Boom(\"x\");
}
";

    /// The clause that answers the `throw` must be the one that *covers* it: a
    /// `try` around a different class leaves the statement seeding its own.
    #[test]
    fn test_may_throw_throw_under_a_clause_of_another_class_still_escapes() {
        let program = analyze_code(WRONG_CLAUSE).expect("the fixture compiles");
        let f = user_fn(&program, "mismatched");
        assert!(
            !f.escapes.is_empty(),
            "`catch e : Bag` answers nothing about the `Boom` it is thrown"
        );
    }

    const WRONG_CLAUSE: &str = "\
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
exception Bag extends RuntimeException {
    Bag(m : string) { super(m); }
}
fn mismatched() : i32 ! Boom {
    try {
        throw Boom(\"x\");
    } catch e : Bag {
        return 1;
    }
}
";

    #[test]
    fn function_calling_throwing_target_is_in_set() {
        let mut p = HirProgram::new();
        // f0 throws (declared on a bodyless contract)
        let f0_id = p.push_function(native_throwing("throwy"));
        // f1 calls f0
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(f0_id),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("caller", body, vec![]));

        compute(&mut p);
        assert_eq!(throwing(&p).len(), 2, "caller should also be in set");
    }

    /// The launch door raises with no call edge behind it, so a spawn-only body
    /// is tainted, and its caller with it (see `LocalThrow`).
    #[test]
    fn function_spawning_taints_the_spawner_and_its_caller() {
        let mut p = HirProgram::new();
        // The launched target is a plain, non-throwing fn: whatever taint the
        // test observes must come from the launch, not from what is launched.
        let target_id = p.push_function(dummy_fn("target", empty_block(), vec![]));
        let launched = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(target_id),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Spawn(HirSpawn::task(Box::new(launched))),
        );
        let spawner_body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(spawn), Span::dummy())],
            Span::dummy(),
        );
        let spawner_id = p.push_function(dummy_fn("spawner", spawner_body, vec![]));
        let caller_body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Unit,
                    HirExprKind::Call(HirCallExpr {
                        target: HirCallTarget::Function(spawner_id),
                        args: vec![],
                        callee_span: Span::dummy(),
                        effect: Default::default(),
                    }),
                )),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        let caller_id = p.push_function(dummy_fn("caller", caller_body, vec![]));

        compute(&mut p);
        assert!(
            throwing(&p).contains(&spawner_id),
            "the launch door raises on a platform refusal, so the spawner is tainted"
        );
        assert!(
            throwing(&p).contains(&caller_id),
            "the spawner's taint reaches its caller through the ordinary fixpoint"
        );
        assert!(
            !throwing(&p).contains(&target_id),
            "a non-throwing target is not tainted: the set must not have collapsed"
        );
    }

    #[test]
    fn native_function_with_empty_throws_is_not_in_set() {
        // An extern "C" fn's declared `throws` clause is its FFI contract.
        // Empty `throws` ⇒ trusted not to propagate an exception,
        // exactly like an Axle fn with empty `throws`.
        let mut p = HirProgram::new();
        let mut f = dummy_fn("ffi_pure", empty_block(), vec![]);
        f.is_native = true;
        p.push_function(f);
        compute(&mut p);
        assert!(throwing(&p).is_empty());
    }

    #[test]
    fn native_function_declaring_throws_is_in_set() {
        let mut p = HirProgram::new();
        let mut f = dummy_fn(
            "ffi_throwy",
            empty_block(),
            vec![HirType::User(TypeId::new(1))],
        );
        f.is_native = true;
        p.push_function(f);
        compute(&mut p);
        assert_eq!(throwing(&p).len(), 1);
    }

    /// An `Import` is an unresolved cross-module callee, so its caller is
    /// tainted conservatively — otherwise the poll is skipped and an exception
    /// crosses the import unhandled.
    #[test]
    fn function_calling_import_target_is_in_set() {
        let mut p = HirProgram::new();
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Import(ImportId::new(0)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("calls_import", body, vec![]));
        compute(&mut p);
        assert_eq!(
            throwing(&p).len(),
            1,
            "an import call taints its caller conservatively"
        );
    }

    /// A `Lambda` target has an opaque body this positional scan cannot
    /// inspect, so — like `Import` — the caller is tainted conservatively
    /// rather than assumed non-throwing.
    #[test]
    fn function_calling_lambda_target_is_in_set() {
        let mut p = HirProgram::new();
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    Span::dummy(),
                    HirType::Unit,
                    HirExprKind::Local(LocalId::new(0)),
                ))),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("calls_lambda", body, vec![]));
        compute(&mut p);
        assert_eq!(
            throwing(&p).len(),
            1,
            "a lambda call taints its caller conservatively"
        );
    }

    /// Register class `name` and its constructor (declaring `throws` iff
    /// `ctor_throws` is non-empty). Returns the class `TypeId` and the ctor's
    /// `FunctionId`, so a fixture can build a `new <name>()` or `super(...)`
    /// against it without guessing the id the push minted.
    fn push_class_with_ctor(
        p: &mut HirProgram,
        name: &str,
        ctor_throws: Vec<HirType>,
    ) -> (axle_hir_core::ids::TypeId, FunctionId) {
        let class_id = p.push_type(class_def(name));
        let body = if ctor_throws.is_empty() {
            empty_block()
        } else {
            raising_block()
        };
        let ctor_id = p.push_function(dummy_fn(&ctor_of(name), body, ctor_throws));
        (class_id, ctor_id)
    }

    fn class_def(name: &str) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    /// Register a stdlib **handle** class the way `stdlib_class::synthesize`
    /// does: the ctor is the native `_new` shim under its mangled symbol (never
    /// `ctor_of`, so the ctor index misses it), nominated as `handle_ctor` and
    /// declaring `throws` iff `new_throws` is non-empty.
    fn push_handle_class(
        p: &mut HirProgram,
        name: &str,
        new_throws: Vec<HirType>,
    ) -> axle_hir_core::ids::TypeId {
        let class_id = p.push_type(class_def(name));
        p.add_stdlib_handle_class(class_id);
        let symbol = format!("__axle_stdlib_io_{name}_new");
        let mut new_fn = dummy_fn(&symbol, empty_block(), new_throws);
        new_fn.is_native = true;
        let new_fid = p.push_function(new_fn);
        if let Some(facts) = p.types_def_mut(class_id).and_then(|d| d.class_facts_mut()) {
            facts.handle_ctor = Some(new_fid);
        }
        class_id
    }

    /// Build a function whose body is a single `new <class>()` heap
    /// allocation expression — the surface form for a constructor call.
    fn alloc_fn(name: &str, class: axle_hir_core::ids::TypeId) -> HirFunction {
        let alloc_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::User(class),
            HirExprKind::HeapAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: class,
                args: vec![],
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(alloc_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        dummy_fn(name, body, vec![])
    }

    /// A body allocating a class with a throwing ctor is tainted, though it has
    /// no `throw`, no `throws` and no `Call`: the `new Foo()` alloc is the edge.
    #[test]
    fn function_allocating_throwing_ctor_is_in_set() {
        let mut p = HirProgram::new();
        let (foo, _) = push_class_with_ctor(&mut p, "Foo", vec![HirType::User(TypeId::new(99))]);
        let make_id = p.push_function(alloc_fn("make", foo));
        compute(&mut p);
        assert!(
            throwing(&p).contains(&make_id),
            "allocating a throwing ctor must taint the caller"
        );
    }

    /// A function allocating a class whose ctor never throws stays out
    /// of the set — the alloc edge propagates the ctor's verdict, not a
    /// blanket taint, so no dead post-call poll is forced on callers.
    #[test]
    fn function_allocating_nonthrowing_ctor_is_not_in_set() {
        let mut p = HirProgram::new();
        let (foo, _) = push_class_with_ctor(&mut p, "Foo", vec![]);
        let make_id = p.push_function(alloc_fn("make", foo));
        compute(&mut p);
        assert!(
            !throwing(&p).contains(&make_id),
            "a non-throwing ctor must not taint the caller"
        );
    }

    /// The exemption holds only while the shim declares no `throws`: one that
    /// does taints its allocating caller like any other throwing constructor,
    /// or `new File(path)` skips its poll and the exception is swallowed.
    #[test]
    fn test_may_throw_handle_class_with_throwing_new_taints_the_allocator() {
        let mut p = HirProgram::new();
        let file = push_handle_class(&mut p, "File", vec![HirType::User(TypeId::new(99))]);
        let make_id = p.push_function(alloc_fn("make", file));
        compute(&mut p);
        assert!(
            throwing(&p).contains(&make_id),
            "a handle `_new` declaring throws must taint the caller"
        );
    }

    /// The exemption itself: a `_new` declaring nothing keeps its caller out of
    /// the set, so "taint every handle allocation" would put a dead poll on
    /// every `new HashMap()`.
    #[test]
    fn test_may_throw_handle_class_with_nonthrowing_new_leaves_the_allocator_out() {
        let mut p = HirProgram::new();
        let map = push_handle_class(&mut p, "HashMap", vec![]);
        let make_id = p.push_function(alloc_fn("make", map));
        compute(&mut p);
        assert!(
            !throwing(&p).contains(&make_id),
            "a throws-free handle `_new` must not taint the caller"
        );
    }

    /// A derived ctor whose body is a single `super(...)` resolved to
    /// `base_ctor` — a base ctor call is a statement, not a `Call` or an alloc.
    fn super_call_fn(name: &str, base_ctor: FunctionId) -> HirFunction {
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::SuperCall(axle_hir::stmt::HirSuperCall {
                    args: vec![],
                    base_ctor: Some(base_ctor),
                    ..Default::default()
                }),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        dummy_fn(name, body, vec![])
    }

    /// A derived ctor whose only throwing site is `super(...)` into a throwing
    /// base is tainted: it declares nothing, throws nothing directly and
    /// allocates nothing, so that statement is the only edge.
    #[test]
    fn test_may_throw_super_into_throwing_ctor_taints_the_derived_ctor() {
        let mut p = HirProgram::new();
        let (_, base_ctor) =
            push_class_with_ctor(&mut p, "Base", vec![HirType::User(TypeId::new(99))]);
        let derived_id = p.push_function(super_call_fn(&ctor_of("Derived"), base_ctor));
        compute(&mut p);
        assert!(
            throwing(&p).contains(&derived_id),
            "super-calling a throwing base ctor must taint the derived ctor"
        );
    }

    /// The same edge through the real front-end. A hand-built HIR proves the
    /// walk reads `base_ctor`; this proves sema lowers `super(x)` to a node that
    /// carries one.
    #[test]
    fn test_may_throw_super_into_opaquely_tainted_base_taints_the_derived_ctor() {
        let src = "class Base {
    n : i32;
    Base(x : i32) {
        var f = () => { };
        f();
        self.n = x;
    }
}
class Derived extends Base {
    m : i32;
    Derived(x : i32) {
        super(x);
        self.m = x;
    }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        let fid_of = |name: &str| {
            program
                .functions
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.id)
                .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
        };
        assert!(
            throwing(&program).contains(&fid_of("Base::__ctor")),
            "a lambda call is an opaque callee and taints the base ctor"
        );
        assert!(
            throwing(&program).contains(&fid_of("Derived::__ctor")),
            "the super edge is the only path that carries the taint to the derived ctor"
        );
    }

    /// The super edge propagates the base ctor's verdict, not a blanket
    /// taint: a derived constructor relaying to a non-throwing base stays
    /// out of the set, so no dead poll is forced on its allocation sites.
    #[test]
    fn test_may_throw_super_into_nonthrowing_ctor_leaves_the_derived_ctor_out() {
        let mut p = HirProgram::new();
        let (_, base_ctor) = push_class_with_ctor(&mut p, "Base", vec![]);
        let derived_id = p.push_function(super_call_fn(&ctor_of("Derived"), base_ctor));
        compute(&mut p);
        assert!(
            !throwing(&p).contains(&derived_id),
            "a non-throwing base ctor must not taint the derived ctor"
        );
    }

    /// `compute` is a recompute, not an accumulation — `hir_passes::loops::licm`
    /// calls it mid-pipeline. Both outputs are reassigned wholesale, so the edge
    /// is removed and the caller's taint goes with the callee's.
    #[test]
    fn test_compute_is_a_recompute_not_an_accumulation() {
        let mut p = HirProgram::new();
        // `caller` is tainted only through its edge to `throwy`.
        p.push_function(native_throwing("throwy"));
        let callee = p.functions[0].id;
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(callee),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
            Span::dummy(),
        );
        p.push_function(dummy_fn("caller", body, vec![]));
        let caller = p.functions[1].id;

        compute(&mut p);
        assert!(throwing(&p).contains(&caller), "the edge taints the caller");
        let once = throwing(&p);
        compute(&mut p);
        assert_eq!(throwing(&p), once, "a second run must change nothing");

        // Drop the edge, as `fault_lower` does when it retargets a bounded
        // accessor to a raw access, and the caller's taint must drop with it.
        p.functions[1].body = empty_block();
        compute(&mut p);
        assert!(
            !throwing(&p).contains(&caller),
            "a taint whose only source is gone does not survive a recompute"
        );
        assert!(
            throwing(&p).contains(&callee),
            "the callee still declares it throws"
        );
    }

    /// A `try` catching everything the callee declares leaves nothing for the
    /// caller to answer for — the shape every `try`-wrapping helper has, and the
    /// one a plain call-edge propagation would charge to the whole caller chain.
    #[test]
    fn test_call_caught_at_the_site_does_not_mark_the_caller() {
        let src = "\
exception Boom extends RuntimeException {
    Boom(m : string) {
        super(m);
    }
}
fn risky() : i32 ! Boom { throw Boom(\"x\"); }
fn swallows() : i32 {
    try {
        return risky();
    } catch e : Boom {
        return 0;
    }
}
fn caller() : i32 { return swallows(); }
";
        let program = analyze_code(src).expect("the fixture compiles");
        let fid_of = |name: &str| {
            program
                .functions
                .iter()
                .find(|f| f.name == name)
                .map(|f| f.id)
                .unwrap_or_else(|| panic!("the fixture declares `{name}`"))
        };
        assert!(
            throwing(&program).contains(&fid_of("risky")),
            "the raiser declares its throw and is in the set"
        );
        assert!(
            !throwing(&program).contains(&fid_of("swallows")),
            "a site whose whole `!` set is caught here emits no poll"
        );
        assert!(
            !throwing(&program).contains(&fid_of("caller")),
            "and nothing escapes to its caller either"
        );
    }

    /// Control for the test above: catching *part* of it lets the rest out.
    #[test]
    fn test_call_caught_only_in_part_marks_the_caller() {
        let src = "\
exception Boom extends RuntimeException {
    Boom(m : string) {
        super(m);
    }
}
exception Bang extends RuntimeException {
    Bang(m : string) {
        super(m);
    }
}
fn risky() : i32 ! Boom, Bang { throw Boom(\"x\"); }
fn partial() : i32 ! Bang {
    try {
        return risky();
    } catch e : Boom {
        return 0;
    }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            program
                .functions
                .iter()
                .find(|f| f.name == "partial")
                .is_some_and(|f| throwing(&program).contains(&f.id)),
            "an uncaught `Bang` is what the wrapper answers for"
        );
    }

    /// A body that is one indirect call through a value of `abi`.
    fn indirect_call_fn(name: &str, abi: FnAbi) -> HirFunction {
        let callee = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Function(FunctionSig {
                params: vec![],
                return_type: Box::new(HirType::I32),
                is_variadic: false,
                abi,
            }),
            HirExprKind::Local(LocalId::new(0)),
        );
        let call = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(callee)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        dummy_fn(
            name,
            HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
                Span::dummy(),
            ),
            vec![],
        )
    }

    /// A call through a value of the C ABI cannot raise an Axle exception: a bare
    /// code address has no frame and no thread-local to leave one in — the shape
    /// a Vulkan loader table has. The control is the same body over an **Axle**
    /// function value, which may hold a throwing closure.
    #[test]
    fn test_call_through_a_c_function_value_does_not_taint() {
        let mut p = HirProgram::new();
        let via_c = p.push_function(indirect_call_fn("via_c", FnAbi::C));
        let via_axle = p.push_function(indirect_call_fn("via_axle", FnAbi::Axle));
        compute(&mut p);
        assert!(
            !throwing(&p).contains(&via_c),
            "a C function pointer names no Axle body that could raise"
        );
        assert!(
            throwing(&p).contains(&via_axle),
            "an Axle function value may hold a closure that throws"
        );
    }

    /// The rank `error_numbering` gave the exception class `name`.
    fn rank_of_class(program: &HirProgram, name: &str) -> u32 {
        program
            .types
            .iter()
            .find_map(|(id, def)| match def {
                HirTypeDef::Exception { name: n, .. } if n == name => program.errors.rank_of(*id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("`{name}` is a numbered exception class"))
    }

    /// A `throw Boom(...)` seeds the mask with the rank `error_numbering` gave
    /// `Boom`: the escaping set names the class, not merely "it throws".
    #[test]
    fn test_escapes_of_a_body_that_throws_names_the_thrown_class_rank() {
        let src = "\
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
fn risky() : i32 ! Boom { throw Boom(\"x\"); }
";
        let program = analyze_code(src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(
            user_fn(&program, "risky").escapes.contains(boom),
            "the body throws `Boom`, so its rank is in the escaping set"
        );
    }

    /// A caller that leaves the callee's exception uncaught carries the callee's
    /// rank — a fixpoint over call sites, not a scan of the caller's own body.
    #[test]
    fn test_escapes_reaches_a_caller_that_leaves_the_call_uncaught() {
        let src = "\
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
fn risky() : i32 ! Boom { throw Boom(\"x\"); }
fn relay() : i32 ! Boom { return risky(); }
";
        let program = analyze_code(src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(
            user_fn(&program, "relay").escapes.contains(boom),
            "the uncaught `Boom` of the callee is in the caller's escaping set"
        );
    }

    /// A `try` covering the class empties the wrapper's mask, where the covered
    /// call was the body's only fallible site.
    #[test]
    fn test_escapes_of_a_caller_that_catches_the_class_at_the_site_is_empty() {
        let src = "\
exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
fn risky() : i32 ! Boom { throw Boom(\"x\"); }
fn swallows() : i32 {
    try {
        return risky();
    } catch e : Boom {
        return 0;
    }
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            user_fn(&program, "swallows").escapes.is_empty(),
            "a `catch` over the whole `!` set leaves nothing to escape"
        );
    }

    /// An `await` re-raises a class no declaration can name, so the mask carries
    /// the unnamed escape rather than the empty set that reads as "cannot raise".
    #[test]
    fn test_escapes_of_an_awaiting_body_carries_the_unnamed_escape() {
        let src = "\
fn work() : i32 { return 42; }
fn runner() : i32 {
    let f : Future<i32> = spawn work();
    return await f;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        let runner = user_fn(&program, "runner");
        assert!(
            runner.escapes.has_unnamed(),
            "the await re-raises a dynamically chosen class"
        );
        assert!(
            !runner.escapes.is_empty(),
            "the unnamed escape keeps the mask from reading as the empty `cannot raise` set"
        );
    }

    const TWO_CLASSES: &str = "exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
exception Child extends Boom {
    Child(m : string) { super(m); }
}
";

    /// A clause naming an ancestor answers a descendant `throw`.
    #[test]
    fn test_escapes_throw_of_a_descendant_under_an_ancestor_clause_is_empty() {
        let src = format!(
            "{TWO_CLASSES}fn f() : i32 {{ try {{ throw Child(\"c\"); }} catch e : Boom {{ return 1; }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        assert!(user_fn(&program, "f").escapes.is_empty());
    }

    /// A clause naming the descendant does not answer an ancestor `throw`.
    #[test]
    fn test_escapes_throw_of_an_ancestor_under_a_descendant_clause_escapes() {
        let src = format!(
            "{TWO_CLASSES}fn f() : i32 ! Boom {{ try {{ throw Boom(\"b\"); }} catch e : Child {{ return 1; }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(user_fn(&program, "f").escapes.contains(boom));
    }

    /// A `throw` inside a handler leaves past the clause that caught the first.
    #[test]
    fn test_escapes_throw_inside_a_catch_handler_is_not_covered_by_its_own_try() {
        let src = format!(
            "{TWO_CLASSES}fn f() : i32 ! Boom {{ try {{ return 1; }} catch e : Boom {{ throw Boom(\"again\"); }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(user_fn(&program, "f").escapes.contains(boom));
    }

    /// A `throw` inside a `finally` is outside the `try` body's clauses too.
    #[test]
    fn test_escapes_throw_inside_finally_is_not_covered_by_the_clauses() {
        let src = format!(
            "{TWO_CLASSES}fn f() : i32 ! Boom {{ try {{ return 1; }} catch e : Boom {{ return 2; }} finally {{ throw Boom(\"fin\"); }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(user_fn(&program, "f").escapes.contains(boom));
    }

    /// Two raisers of different classes: a caller carries exactly the union.
    #[test]
    fn test_escapes_of_a_caller_is_the_union_of_what_its_callees_leave() {
        let src = "exception A extends RuntimeException { A(m : string) { super(m); } }
exception B extends RuntimeException { B(m : string) { super(m); } }
fn ra() : i32 ! A { throw A(\"a\"); }
fn rb() : i32 ! B { throw B(\"b\"); }
fn both() : i32 ! A, B { return ra() + rb(); }
";
        let program = analyze_code(src).expect("the fixture compiles");
        let (a, b) = (rank_of_class(&program, "A"), rank_of_class(&program, "B"));
        let both = &user_fn(&program, "both").escapes;
        assert!(both.contains(a) && both.contains(b));
        assert_eq!(both.len(), 2);
    }

    /// A mask is a property of the function, not of the program: a pure
    /// function next to a raiser keeps an empty one.
    #[test]
    fn test_escapes_of_a_pure_function_stays_empty_beside_a_raiser() {
        let src = format!(
            "{TWO_CLASSES}fn r() : i32 ! Boom {{ throw Boom(\"b\"); }}
fn pure() : i32 {{ return 1; }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        assert!(user_fn(&program, "pure").escapes.is_empty());
        assert!(!program.may_throw_for(user_fn(&program, "pure").id));
    }

    /// A raiser and its relay are reported by both doors, a function that
    /// throws nothing by neither, so the id-keyed door cannot answer for
    /// another function.
    #[test]
    fn test_may_throw_doors_report_a_raiser_and_a_quiet_function_on_a_real_program() {
        let src = "exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
fn risky() : i32 ! Boom { throw Boom(\"x\"); }
fn swallows() : i32 {
    try {
        return risky();
    } catch e : Boom {
        return 0;
    }
}
fn relay() : i32 ! Boom { return risky(); }
fn pure() : i32 { return 1; }
fn work() : i32 { return 42; }
fn runner() : i32 {
    let f : Future<i32> = spawn work();
    return await f;
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        for (name, raises) in [
            ("risky", true),
            ("relay", true),
            ("pure", false),
            ("work", false),
        ] {
            let f = user_fn(&program, name);
            assert_eq!(f.may_throw(), raises, "`{name}`: the function's own mask");
            assert_eq!(
                program.may_throw_for(f.id),
                raises,
                "`{name}`: the id-keyed door"
            );
        }
    }

    /// A body with the given statements.
    fn block_of(stmts: Vec<HirStmt>) -> HirBlock {
        HirBlock::new(stmts, Span::dummy())
    }

    /// An expression statement that calls `target` with no arguments.
    fn call_stmt(target: FunctionId) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::Unit,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(target),
                    args: vec![],
                    callee_span: Span::dummy(),
                    effect: Default::default(),
                }),
            )),
            Span::dummy(),
        )
    }

    /// Two functions calling each other and raising nothing: a cycle carries a
    /// taint only from a seed, so neither joins the set.
    #[test]
    fn test_may_throw_mutual_recursion_without_a_raise_is_not_in_set() {
        let mut p = HirProgram::new();
        let even = p.push_function(dummy_fn("even", empty_block(), vec![]));
        let odd = p.push_function(dummy_fn("odd", block_of(vec![call_stmt(even)]), vec![]));
        p.functions[0].body = block_of(vec![call_stmt(odd)]);
        compute(&mut p);
        assert!(
            throwing(&p).is_empty(),
            "a cycle with no raise anywhere is clean"
        );
    }

    /// The raise sits in one member of a two-function cycle: the taint must
    /// travel the back-edge, so the other member joins the set too.
    #[test]
    fn test_may_throw_mutual_recursion_with_a_raise_in_one_member_taints_both() {
        let mut p = HirProgram::new();
        let raiser = p.push_function(dummy_fn("raiser", empty_block(), vec![]));
        let partner = p.push_function(dummy_fn(
            "partner",
            block_of(vec![call_stmt(raiser)]),
            vec![],
        ));
        let mut stmts = vec![call_stmt(partner)];
        stmts.extend(raising_block().stmts);
        p.functions[0].body = block_of(stmts);
        compute(&mut p);
        assert!(
            throwing(&p).contains(&raiser) && throwing(&p).contains(&partner),
            "the raiser's taint reaches its partner through the cycle"
        );
    }

    /// A function that only calls itself raises nothing; a self-edge is not a
    /// source of taint.
    #[test]
    fn test_may_throw_self_recursion_without_a_raise_is_not_in_set() {
        let mut p = HirProgram::new();
        let looping = p.push_function(dummy_fn("looping", empty_block(), vec![]));
        p.functions[0].body = block_of(vec![call_stmt(looping)]);
        compute(&mut p);
        assert!(!throwing(&p).contains(&looping));
    }

    /// A raise two calls below a function reaches it: the propagation is a
    /// fixpoint, not a single hop from the raiser.
    #[test]
    fn test_may_throw_taint_reaches_a_caller_two_levels_up() {
        let mut p = HirProgram::new();
        let leaf = p.push_function(dummy_fn("leaf", raising_block(), vec![]));
        let middle = p.push_function(dummy_fn("middle", block_of(vec![call_stmt(leaf)]), vec![]));
        let top = p.push_function(dummy_fn("top", block_of(vec![call_stmt(middle)]), vec![]));
        compute(&mut p);
        assert_eq!(throwing(&p).len(), 3, "leaf, middle and top all raise");
        assert!(throwing(&p).contains(&top));
    }

    /// `await` nested inside a call's argument still re-raises a class no
    /// declaration names. The walk must descend into the argument to see it.
    #[test]
    fn test_escapes_await_nested_in_a_call_argument_still_carries_the_unnamed_escape() {
        let src = "\
fn work() : i32 { return 42; }
fn add_one(x : i32) : i32 { return x + 1; }
fn runner() : i32 {
    let f : Future<i32> = spawn work();
    return add_one(await f);
}
";
        let program = analyze_code(src).expect("the fixture compiles");
        assert!(
            user_fn(&program, "runner").escapes.has_unnamed(),
            "the await inside the argument re-raises a dynamically chosen class"
        );
    }

    /// A `throw` whose class the program did not number, or names no class,
    /// cannot be answered by any `catch`: it must carry the unnamed escape.
    #[test]
    fn test_escapes_throw_of_an_unnumbered_class_carries_the_unnamed_escape() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn("unnamed", raising_block(), vec![]));
        compute(&mut p);
        assert!(
            p.functions[0].escapes.has_unnamed(),
            "a throw naming no numbered class escapes as unnamed"
        );
    }

    /// A function the runtime re-raises a captured exception from (`Thread.join`)
    /// is in the set even with no `throw` of its own, because the raise has no
    /// class the body names.
    #[test]
    fn test_may_throw_function_re_raising_a_captured_exception_is_in_set() {
        let mut p = HirProgram::new();
        let join = p.push_function(dummy_fn("join", empty_block(), vec![]));
        p.reraises_captured_exception.insert(join);
        compute(&mut p);
        assert!(
            throwing(&p).contains(&join),
            "a dynamic re-raise is an escape the body cannot name"
        );
    }

    /// A call made inside a `catch` handler runs outside the clauses of that
    /// `try`, so the exception it raises leaves the function.
    #[test]
    fn test_escapes_call_inside_a_catch_handler_is_not_covered_by_its_own_try() {
        let src = format!(
            "{TWO_CLASSES}fn risky() : i32 ! Boom {{ throw Boom(\"x\"); }}
fn handler_call() : i32 ! Boom {{ try {{ return 1; }} catch e : Boom {{ return risky(); }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(user_fn(&program, "handler_call").escapes.contains(boom));
    }

    /// A call raising `Boom`, caught only by a `catch` of its descendant
    /// `Child`: the clause does not answer the raise, so it escapes.
    #[test]
    fn test_escapes_call_caught_only_by_a_descendant_clause_escapes() {
        let src = format!(
            "{TWO_CLASSES}fn risky() : i32 ! Boom {{ throw Boom(\"b\"); }}
fn child_only() : i32 ! Boom {{ try {{ return risky(); }} catch e : Child {{ return 0; }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        let boom = rank_of_class(&program, "Boom");
        assert!(user_fn(&program, "child_only").escapes.contains(boom));
    }

    /// A call raising the descendant `Child`, caught by a `catch` of the
    /// ancestor `Boom`: the ancestor clause answers the descendant raise, so the
    /// caller is clean.
    #[test]
    fn test_may_throw_call_caught_by_an_ancestor_clause_leaves_the_caller_out() {
        let src = format!(
            "{TWO_CLASSES}fn risky_child() : i32 ! Child {{ throw Child(\"c\"); }}
fn parent_catch() : i32 {{ try {{ return risky_child(); }} catch e : Boom {{ return 0; }} }}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        let caller = user_fn(&program, "parent_catch");
        assert!(caller.escapes.is_empty());
        assert!(!program.may_throw_for(caller.id));
    }

    /// Two nested `try` statements: the inner clause misses `Boom`, the outer
    /// clause answers it. The outer frame must be consulted, so the caller is
    /// clean.
    #[test]
    fn test_escapes_call_answered_only_by_an_outer_try_leaves_the_caller_clean() {
        let src = format!(
            "{TWO_CLASSES}fn risky() : i32 ! Boom {{ throw Boom(\"b\"); }}
fn outer_catches() : i32 {{
    try {{
        try {{ return risky(); }} catch e : Child {{ return 0; }}
    }} catch e : Boom {{ return 1; }}
}}
"
        );
        let program = analyze_code(&src).expect("the fixture compiles");
        assert!(user_fn(&program, "outer_catches").escapes.is_empty());
    }
}
