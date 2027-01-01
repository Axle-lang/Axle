//! The one place that names which HIR expressions carry an unwind edge.
//!
//! A raising site has two exits. The normal one leaves through the statement
//! list, whose scope-exit cleanups sema already emitted. The unwind one bypasses
//! that list entirely, so the site carries its own replay list — on
//! [`axle_hir::expr::CallEffect`] for a call, on [`axle_hir::expr::UnwindEdge`] for an
//! allocation or an `await`. `super(…)` is a statement: its edge is on
//! [`axle_hir::stmt::HirSuperCall`], read by [`HirStmt::unwind_cleanups`].
//!
//! Four passes touch that list: `hir_passes::drop_insertion` writes it,
//! `hir_passes::machine_lowering` redirects the `Local` reads inside it onto frame
//! fields, `hir_analyses::thread_locality` stamps the atomicity of the refcount
//! statements inside it, and `hir_passes::machine_lowering::frame::release_nulling` nulls
//! the frame field a release inside it frees. Each needs the same answer to
//! "which nodes carry one, and where", and a pass that answered with a shorter
//! list would leave a site's replay list holding dissolved locals, a mismatched
//! atomicity, or a released payload the frame teardown frees a second time. The
//! list lives here once: `carrier` and `carrier_mut` name, exhaustively,
//! where each node kind keeps its list, and the predicate and the accessors
//! all read them.

use axle_hir_core::ids::{CleanupSetId, FunctionId};

use axle_hir::expr::{CallEffect, HirExpr, HirExprKind, UnwindEdge};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::query::Probe;
use axle_hir::stmt::HirStmt;

use crate::ownership::retention::OwnershipFacts;

/// Whether `expr` is a raising site — one whose unwind edge must replay the
/// owned-local cleanups live around it.
///
/// A call raises because the callee may `throw`; an allocation raises because
/// the constructor it invokes is an ordinary call; an `await` raises because the
/// coroutine or thread it consumes may complete exceptionally, and a timed one
/// also because the deadline throws `TimeoutException`; a `spawn` raises because
/// the platform may refuse it the stack, fault handler or thread it needs.
pub fn carries_unwind_edge(expr: &HirExpr) -> bool {
    !matches!(carrier(&expr.kind), Carrier::Quiet)
}

/// Whether a handler around `expr` can be entered from it, asked by a check that
/// runs before `hir_analyses::may_throw` has concluded.
///
/// [`carries_unwind_edge`] names the node kinds that can raise; a call and an
/// allocation — on every storage tier alike, an allocation raising through its
/// constructor, which is an ordinary call — are then narrowed by what the callee
/// declares. Every other raising node (`await`, `spawn`, a timed wait) keeps its
/// edge, because a task may complete exceptionally whatever its target declares.
///
/// Which way it errs: towards the edge. A callee the resolver cannot name (a
/// vtable slot, a function value, a builtin) and an allocation whose constructor
/// was not resolved keep it, and [`callee_may_raise`] answers `true` for every
/// function whose declared set is not the whole truth.
pub fn raises_into_a_handler(program: &HirProgram, facts: &OwnershipFacts, expr: &HirExpr) -> bool {
    raises_through(facts, expr, |callee| {
        program.try_function(callee).is_none_or(callee_may_raise)
    })
}

/// [`raises_into_a_handler`] for a pass that rewrites the functions of the program and
/// holds them out of it: `may_raise` answers for each callee ([`callee_may_raise`]).
pub fn raises_through(
    facts: &OwnershipFacts,
    expr: &HirExpr,
    may_raise: impl Fn(FunctionId) -> bool,
) -> bool {
    if !carries_unwind_edge(expr) {
        return false;
    }
    let callee = if let HirExprKind::Call(call) = &expr.kind {
        facts.resolve(&call.target)
    } else if expr.allocation_ctor_type().is_some() {
        expr.allocation_ctor_fid()
    } else {
        return true;
    };
    callee.is_none_or(may_raise)
}

/// Whether a call to `callee` can raise, judged from what the program declares.
///
/// A checked program attests every `throw`, so an empty `!` set means the body
/// cannot raise. The declared set is not the whole truth for a native shim, a
/// machine frame or a body carried across from another build — the stdlib's
/// lenient `!` sets live there — so those answer `true`.
pub fn callee_may_raise(callee: &HirFunction) -> bool {
    !callee.throws.is_empty() || callee.is_native || callee.is_machine() || callee.carried_body
}

/// Whether evaluating `expr` can leave the frame before it yields its value —
/// [`carries_unwind_edge`] holding at any depth in the subtree, not only at its
/// root.
///
/// The two questions differ. [`carries_unwind_edge`] answers whether `expr` *is*
/// a raising node, which decides if it has a replay list to fill. This one
/// answers whether a value the subtree produces may never arrive, which is what
/// a consumer that acquired a resource **before** evaluating it must know: on
/// the edge a nested raise takes, the resource has no owner, so it needs a name
/// the cleanup ledger can reach rather than a value that materialises only once
/// the whole subtree completes. `[1, xs[0] + boom(), 3]` is the shape — a
/// top-level reading calls that middle element quiet.
///
/// A `throw` written inside `expr` needs no spelling of its own: the exception
/// it raises is constructed at the throw site, so the walk meets a raising node
/// on the way through. A lambda is a function of its own by then,
/// named by a value that raises nothing.
///
/// Errs towards `true`. A raising site the subtree reaches only behind a
/// condition that is false still reports `true` — the safe direction, where a
/// caller that names its resource early pays a store and never a leak.
pub fn subtree_unwinds(expr: &HirExpr) -> bool {
    expr.any_expr(|node| Probe::found_when(carries_unwind_edge(node)))
}

/// Stamp `stmts` as the cleanups `expr`'s unwind edge replays, for every node
/// shape [`carries_unwind_edge`] accepts. A node that carries no edge is left
/// untouched; an empty list stores nothing, so a site with no live owned local
/// stays in its unstamped state.
pub fn set_node_unwind_cleanups(expr: &mut HirExpr, stmts: &[HirStmt], id: CleanupSetId) {
    match carrier_mut(&mut expr.kind) {
        CarrierMut::Call(effect) => {
            if !stmts.is_empty() {
                // Only the replayed statements and their set are replaced: the
                // withheld list is a separate fact a later restamp must keep.
                let cleanups = &mut effect.site_mut().unwind_cleanups;
                cleanups.stmts = stmts.to_vec();
                cleanups.id = id;
            }
        }
        CarrierMut::Edge(edge) => edge.set(stmts.to_vec(), id),
        CarrierMut::Quiet => {}
    }
    // The two views enumerate one set; a shape only the shared one named would
    // take the stamp nowhere and replay nothing.
    debug_assert!(
        stmts.is_empty() || !carries_unwind_edge(expr) || node_unwind_cleanups(expr).is_some(),
        "a raising node the predicate accepts must accept the stamp"
    );
}

/// The cleanups `expr` already carries — `None` when it carries none, so a
/// reader never confuses a site with nothing to replay for a site whose replay
/// list is empty.
pub fn node_unwind_cleanups(expr: &HirExpr) -> Option<&[HirStmt]> {
    match carrier(&expr.kind) {
        Carrier::Call(effect) => {
            let site = effect.site.as_ref()?;
            // The withheld list is part of the replay, so a site carrying only
            // one is stamped: the edge carrier answers the same question, and
            // the two must not disagree about whether a site carries a list.
            if site.unwind_cleanups.is_empty() {
                return None;
            }
            Some(site.unwind_cleanups.stmts.as_slice())
        }
        Carrier::Edge(edge) => stamped_cleanups(edge),
        Carrier::Quiet => None,
    }
}

/// Whether an edit of a replay list keeps the set identity the list was
/// stamped with.
#[derive(Clone, Copy)]
enum SetIdentity {
    /// The edit is applied to every site of the set.
    Keep,
    /// The edit is this site's alone.
    Drop,
}

/// The cleanups `expr` already carries, as the backing list a rewrite mutates
/// in place — `None` when it carries none, so a caller that splices statements
/// into the list never materialises one on a site that has nothing to replay.
///
/// For an edit **this site alone** receives: the list's set identity is
/// dropped, so the site is no longer one its former twins share an arm with.
/// An edit applied to every site of a set goes through
/// [`node_unwind_cleanups_mut_keeping_set`].
///
/// A walker that must add a statement to the list (splice a null after a
/// release) or redirect a `Local` read onto a frame field needs the list as a
/// `Vec`, not a slice: only the owned list can grow.
pub fn node_unwind_cleanups_mut(expr: &mut HirExpr) -> Option<&mut Vec<HirStmt>> {
    stamped_list_mut(expr, SetIdentity::Drop)
}

/// [`node_unwind_cleanups_mut`] for an edit the caller applies to **every site
/// of a set** — a function of the statement, or of the binding it names, and
/// never of where the site sits. The identity is kept and the caller answers for
/// it; see [`UnwindEdge::cleanups_mut_keeping_set`].
pub fn node_unwind_cleanups_mut_keeping_set(expr: &mut HirExpr) -> Option<&mut Vec<HirStmt>> {
    stamped_list_mut(expr, SetIdentity::Keep)
}

fn stamped_list_mut(expr: &mut HirExpr, identity: SetIdentity) -> Option<&mut Vec<HirStmt>> {
    match carrier_mut(&mut expr.kind) {
        CarrierMut::Call(effect) => {
            let site = effect.site.as_mut()?;
            // Same question as the edge carrier below: a site carrying only a
            // withheld list is stamped, and its statement list is still editable.
            if site.unwind_cleanups.is_empty() {
                return None;
            }
            if matches!(identity, SetIdentity::Drop) {
                site.unwind_cleanups.id = CleanupSetId::UNSHAREABLE;
            }
            Some(&mut site.unwind_cleanups.stmts)
        }
        CarrierMut::Edge(edge) => {
            if edge.is_empty() {
                return None;
            }
            Some(match identity {
                SetIdentity::Keep => edge.cleanups_mut_keeping_set(),
                SetIdentity::Drop => edge.cleanups_mut(),
            })
        }
        CarrierMut::Quiet => None,
    }
}

/// Where one node kind keeps its replay list.
enum Carrier<'a> {
    /// A call: the list rides the call's effect site.
    Call(&'a CallEffect),
    /// An allocation, an `await` or a `spawn`: the list is the node's edge.
    Edge(&'a UnwindEdge),
    /// The node raises nothing, so it has no list to keep.
    Quiet,
}

/// [`Carrier`], for a pass that edits the list.
enum CarrierMut<'a> {
    Call(&'a mut CallEffect),
    Edge(&'a mut UnwindEdge),
    Quiet,
}

/// Where `kind` keeps its replay list. Exhaustive, so a kind added to the HIR
/// is classified here before anything compiles — a raising kind read as
/// [`Carrier::Quiet`] would replay nothing on its unwind edge.
fn carrier(kind: &HirExprKind) -> Carrier<'_> {
    match kind {
        HirExprKind::Call(c) => Carrier::Call(&c.effect),
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            Carrier::Edge(&a.unwind)
        }
        HirExprKind::ArenaAlloc(a) => Carrier::Edge(&a.unwind),
        HirExprKind::Await(a) => Carrier::Edge(&a.unwind),
        HirExprKind::AwaitTimeout(a) => Carrier::Edge(&a.unwind),
        HirExprKind::Spawn(s) => Carrier::Edge(&s.unwind),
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
        | HirExprKind::Error => Carrier::Quiet,
    }
}

/// [`carrier`], mutably. The same enumeration, kept beside it so the two are
/// read together; `set_node_unwind_cleanups` asserts they agree.
fn carrier_mut(kind: &mut HirExprKind) -> CarrierMut<'_> {
    match kind {
        HirExprKind::Call(c) => CarrierMut::Call(&mut c.effect),
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            CarrierMut::Edge(&mut a.unwind)
        }
        HirExprKind::ArenaAlloc(a) => CarrierMut::Edge(&mut a.unwind),
        HirExprKind::Await(a) => CarrierMut::Edge(&mut a.unwind),
        HirExprKind::AwaitTimeout(a) => CarrierMut::Edge(&mut a.unwind),
        HirExprKind::Spawn(s) => CarrierMut::Edge(&mut s.unwind),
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
        | HirExprKind::Error => CarrierMut::Quiet,
    }
}

/// The stamped list of `edge`, or `None` when it is unstamped.
fn stamped_cleanups(edge: &UnwindEdge) -> Option<&[HirStmt]> {
    if edge.is_empty() {
        return None;
    }
    Some(edge.cleanups())
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, TypeId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{
        CallEffect, HirAllocation, HirArenaAllocation, HirArithBinary, HirAwait, HirAwaitTimeout,
        HirCallExpr, HirCallTarget, HirSpawn,
    };
    use axle_hir::stmt::{HirBlock, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), sp(), HirType::I32, kind)
    }

    fn alloc() -> HirAllocation {
        HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ty: TypeId::new(1),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
            ctor_fid: None,
        }
    }

    fn one_cleanup() -> Vec<HirStmt> {
        vec![HirStmt::new(HirStmtKind::Break, sp())]
    }

    /// The expression a payload carries in an operand position — the future an
    /// `await` consumes, the call a `spawn` launches.
    fn operand() -> Box<HirExpr> {
        Box::new(expr(HirExprKind::NullLiteral))
    }

    /// Every raising node shape, in the spelling each payload gives it.
    fn every_raising_node() -> Vec<HirExpr> {
        vec![
            expr(HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: CallEffect::default(),
            })),
            expr(HirExprKind::HeapAlloc(alloc())),
            expr(HirExprKind::StackAlloc(alloc())),
            expr(HirExprKind::SharedAlloc(alloc())),
            expr(HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: TypeId::new(1),
                args: Vec::new(),
                arena: ArenaId::new(0),
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: None,
                ctor_fid: None,
                ctor: Default::default(),
            })),
            expr(HirExprKind::Await(HirAwait {
                future: operand(),
                unwind: Default::default(),
            })),
            expr(HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: operand(),
                deadline: operand(),
                unwind: Default::default(),
            })),
            expr(HirExprKind::Spawn(HirSpawn::task(operand()))),
        ]
    }

    /// The predicate and the carrier must name the same set: a node the
    /// predicate accepts but the setter cannot reach would take the stamp
    /// nowhere, and a reader consulting the node would replay nothing on that
    /// unwind edge — the frame's owned locals leak.
    #[test]
    fn test_every_carrying_node_accepts_a_stamp() {
        for mut node in every_raising_node() {
            assert!(carries_unwind_edge(&node), "predicate: {:?}", node.kind);
            set_node_unwind_cleanups(&mut node, &one_cleanup(), CleanupSetId::UNSHAREABLE);
            assert_eq!(
                node_unwind_cleanups_mut(&mut node).map(|c| c.len()),
                Some(1),
                "carrier: {:?}",
                node.kind
            );
        }
    }

    /// The immutable and the mutable accessor must name the same list on the
    /// same node: a reader that probes with one and a writer that edits with the
    /// other cannot disagree about whether a site carries a replay list.
    #[test]
    fn test_immutable_and_mutable_accessors_agree() {
        for mut node in every_raising_node() {
            assert!(node_unwind_cleanups(&node).is_none());
            set_node_unwind_cleanups(&mut node, &one_cleanup(), CleanupSetId::UNSHAREABLE);
            let shared = node_unwind_cleanups(&node).map(|c| c.len());
            let owned = node_unwind_cleanups_mut(&mut node).map(|c| c.len());
            assert_eq!(shared, owned);
            assert_eq!(shared, Some(1));
        }
    }

    fn stamped_set(node: &HirExpr) -> CleanupSetId {
        match carrier(&node.kind) {
            Carrier::Call(effect) => effect.unwind_replay().set,
            Carrier::Edge(edge) => edge.replay().set,
            Carrier::Quiet => CleanupSetId::UNSHAREABLE,
        }
    }

    #[test]
    fn test_site_alone_edit_drops_the_set_identity_on_every_carrier() {
        for mut node in every_raising_node() {
            set_node_unwind_cleanups(&mut node, &one_cleanup(), CleanupSetId::shared(1));
            assert_eq!(
                stamped_set(&node),
                CleanupSetId::shared(1),
                "{:?}",
                node.kind
            );
            node_unwind_cleanups_mut(&mut node);
            assert!(!stamped_set(&node).is_shared(), "{:?}", node.kind);
        }
    }

    #[test]
    fn test_every_site_edit_keeps_the_set_identity_on_every_carrier() {
        for mut node in every_raising_node() {
            set_node_unwind_cleanups(&mut node, &one_cleanup(), CleanupSetId::shared(1));
            node_unwind_cleanups_mut_keeping_set(&mut node);
            assert_eq!(
                stamped_set(&node),
                CleanupSetId::shared(1),
                "{:?}",
                node.kind
            );
        }
    }

    /// A node that raises nothing carries nothing: the predicate rejects it and
    /// the setter is a no-op, so no spurious replay list is minted.
    #[test]
    fn test_non_raising_node_carries_no_edge() {
        let mut lit = expr(HirExprKind::IntLiteral(1));
        assert!(!carries_unwind_edge(&lit));
        set_node_unwind_cleanups(&mut lit, &one_cleanup(), CleanupSetId::UNSHAREABLE);
        assert!(node_unwind_cleanups_mut(&mut lit).is_none());
    }

    /// A raising site nested under an operator is reached by the deep walk.
    /// This is the shape a literal element takes (`xs[0] + boom()`), and a
    /// top-level reading of the element answers `false` for it.
    #[test]
    fn test_subtree_unwinds_reaches_a_nested_raising_site() {
        let nested = expr(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(expr(HirExprKind::IntLiteral(1))),
            rhs: Box::new(expr(HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: sp(),
                effect: CallEffect::default(),
            }))),
            unified_ty: HirType::I32,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }));
        assert!(!carries_unwind_edge(&nested));
        assert!(subtree_unwinds(&nested));
    }

    /// The walk descends through a block, which is where a `catch` expression
    /// handler holds a rethrow: the raising site is in the statement list, not
    /// in the block's result.
    #[test]
    fn test_subtree_unwinds_reaches_a_raising_site_in_block_statements() {
        let inner = expr(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: Vec::new(),
            callee_span: sp(),
            effect: CallEffect::default(),
        }));
        let wrapped = expr(HirExprKind::Block(Box::new(HirBlock::with_result(
            vec![HirStmt::new(HirStmtKind::Expression(inner), sp())],
            expr(HirExprKind::IntLiteral(2)),
            sp(),
        ))));
        assert!(!carries_unwind_edge(&wrapped));
        assert!(subtree_unwinds(&wrapped));
    }

    /// A subtree that raises nowhere reports `false`, so the plain literal
    /// keeps the shape whose constant run folds to one block copy.
    #[test]
    fn test_subtree_unwinds_rejects_a_subtree_with_no_raising_site() {
        let quiet = expr(HirExprKind::ArithBinary(HirArithBinary {
            op: ArithOp::Add,
            lhs: Box::new(expr(HirExprKind::IntLiteral(1))),
            rhs: Box::new(expr(HirExprKind::IntLiteral(2))),
            unified_ty: HirType::I32,
            signedness: Default::default(),
            div: None,
            exactness: Default::default(),
        }));
        assert!(!subtree_unwinds(&quiet));
        assert!(!subtree_unwinds(&expr(HirExprKind::IntLiteral(3))));
    }

    /// An unstamped edge reads back as absent rather than as a stamped empty
    /// list — probing must not allocate a summary the site never earned.
    #[test]
    fn test_unstamped_node_reads_back_absent() {
        for mut node in every_raising_node() {
            assert!(
                node_unwind_cleanups_mut(&mut node).is_none(),
                "unstamped: {:?}",
                node.kind
            );
            set_node_unwind_cleanups(&mut node, &[], CleanupSetId::UNSHAREABLE);
            assert!(
                node_unwind_cleanups_mut(&mut node).is_none(),
                "an empty stamp is the unstamped state: {:?}",
                node.kind
            );
        }
    }
}

#[cfg(test)]
mod raise_tests {
    use axle_hir_core::verdict::MachineForm;

    use super::*;
    use crate::test_support::analyze_code;

    fn function_of(hir: &HirProgram, name: &str) -> HirFunction {
        hir.functions
            .iter()
            .find(|f| f.name == name)
            .expect("function present")
            .clone()
    }

    #[test]
    fn test_callee_may_raise_follows_the_declared_set() {
        let hir = analyze_code(
            "exception Boom extends RuntimeException {\n    Boom(m : string) { super(m); }\n}\nfn fail() : void ! Boom {\n    throw Boom(\"x\");\n}\nfn calm() : i32 {\n    return 1;\n}\nfn main() : i32 {\n    calm();\n    return 0;\n}\n",
        )
        .expect("compiles");
        assert!(callee_may_raise(&function_of(&hir, "fail")));
        assert!(!callee_may_raise(&function_of(&hir, "calm")));
    }

    #[test]
    fn test_callee_may_raise_keeps_every_function_whose_declaration_is_not_the_truth() {
        let hir = analyze_code("fn main() : i32 {\n    return 0;\n}\n").expect("compiles");
        let mut native = function_of(&hir, "main");
        native.is_native = true;
        assert!(callee_may_raise(&native));
        let mut suspended = function_of(&hir, "main");
        suspended.set_machine(MachineForm::Unlowered);
        assert!(callee_may_raise(&suspended));
        let mut carried = function_of(&hir, "main");
        carried.carried_body = true;
        assert!(callee_may_raise(&carried));
    }
}

#[cfg(test)]
mod raises_through_tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{BuiltinId, FunctionId, HirNodeId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{
        CallEffect, HirAllocation, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn,
    };
    use axle_hir::program::HirProgram;

    use super::{raises_into_a_handler, raises_through};
    use crate::ownership::retention::OwnershipFacts;

    fn expr(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::new(0, 1), HirType::I32, kind)
    }

    fn call_to(target: HirCallTarget) -> HirExpr {
        expr(HirExprKind::Call(HirCallExpr {
            target,
            args: Vec::new(),
            callee_span: Span::new(0, 1),
            effect: CallEffect::default(),
        }))
    }

    fn facts() -> OwnershipFacts {
        OwnershipFacts::build(&HirProgram::new())
    }

    #[test]
    fn test_raises_through_a_node_that_carries_no_edge_never_raises() {
        let number = expr(HirExprKind::IntLiteral(0));
        assert!(!raises_through(&facts(), &number, |_| true));
    }

    #[test]
    fn test_raises_through_a_call_asks_about_the_function_it_names() {
        let call = call_to(HirCallTarget::Function(FunctionId::new(3)));
        let raises_for_three = |callee: FunctionId| callee == FunctionId::new(3);
        assert!(raises_through(&facts(), &call, raises_for_three));
        assert!(!raises_through(&facts(), &call, |_| false));
    }

    #[test]
    fn test_raises_through_an_unresolved_call_keeps_the_edge_whatever_the_answer() {
        let indirect = call_to(HirCallTarget::Indirect(Box::new(expr(
            HirExprKind::NullLiteral,
        ))));
        let builtin = call_to(HirCallTarget::Builtin(BuiltinId::new(0)));
        for call in [indirect, builtin] {
            assert!(raises_through(&facts(), &call, |_| false));
        }
    }

    #[test]
    fn test_raises_through_a_spawn_raises_without_asking_the_callee() {
        let spawn = expr(HirExprKind::Spawn(HirSpawn::task(Box::new(expr(
            HirExprKind::NullLiteral,
        )))));
        assert!(raises_through(&facts(), &spawn, |_| false));
    }

    #[test]
    fn test_raises_through_an_allocation_without_a_resolved_constructor_keeps_the_edge() {
        let allocation = HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ty: axle_hir_core::ids::TypeId::new(1),
            args: Vec::new(),
            strategy: Default::default(),
            unwind: Default::default(),
            ctor_fid: None,
        };
        let heap = expr(HirExprKind::HeapAlloc(allocation));
        assert!(raises_through(&facts(), &heap, |_| false));
    }

    #[test]
    fn test_raises_into_a_handler_an_absent_callee_is_taken_to_raise() {
        let call = call_to(HirCallTarget::Function(FunctionId::new(0)));
        let program = HirProgram::new();
        let facts = OwnershipFacts::build(&program);
        assert!(raises_into_a_handler(&program, &facts, &call));
    }
}
