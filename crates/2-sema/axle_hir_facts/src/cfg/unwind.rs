//! The one place that names which HIR expressions carry an unwind edge.
//!
//! A raising site has two exits. The normal one leaves through the statement
//! list, whose scope-exit cleanups sema already emitted. The unwind one bypasses
//! that list entirely, so the site carries its own replay list — on
//! [`axle_hir::CallEffect`] for a call, on [`axle_hir::UnwindEdge`] for an
//! allocation or an `await`.
//!
//! Four passes touch that list: `hir_passes::drop_insertion` writes it,
//! `hir_passes::async_lowering` redirects the `Local` reads inside it onto frame
//! fields, `hir_analyses::thread_locality` stamps the atomicity of the refcount
//! statements inside it, and `hir_passes::async_lowering::release_nulling` nulls
//! the frame field a release inside it frees. Each needs the same answer to
//! "which nodes carry one, and where", and a pass that answered with a shorter
//! list would leave a site's replay list holding dissolved locals, a mismatched
//! atomicity, or a released payload the frame teardown frees a second time. The
//! list lives here once, and the predicate and the carriers are the two
//! enumerations this module pairs in `set_node_unwind_cleanups`.

use axle_hir::ids::CleanupSetId;
use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirStmt, UnwindCleanups, UnwindEdge};

/// Whether `expr` is a raising site — one whose unwind edge must replay the
/// owned-local cleanups live around it.
///
/// A call raises because the callee may `throw`; an allocation raises because
/// the constructor it invokes is an ordinary call; an `await` raises because the
/// coroutine or thread it consumes may complete exceptionally, and a timed one
/// also because the deadline throws `TimeoutException`.
pub fn carries_unwind_edge(expr: &HirExpr) -> bool {
    matches!(
        expr.kind,
        HirExprKind::Call(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::Await(_)
            | HirExprKind::AwaitTimeout(_)
    )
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
/// on the way through. A lambda body is not walked — it is hoisted and raises
/// into its own frame, so [`HirExprKind::Lambda`] is a leaf of the walk.
///
/// Errs towards `true`. A raising site the subtree reaches only behind a
/// condition that is false still reports `true` — the safe direction, where a
/// caller that names its resource early pays a store and never a leak.
pub fn subtree_unwinds(expr: &HirExpr) -> bool {
    struct RaisingSite {
        found: bool,
    }
    impl HirVisit for RaisingSite {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if self.found {
                return;
            }
            if carries_unwind_edge(expr) {
                self.found = true;
                return;
            }
            walk_hir_expr(self, expr);
        }
    }
    let mut walk = RaisingSite { found: false };
    walk.visit_expr(expr);
    walk.found
}

/// Stamp `stmts` as the cleanups `expr`'s unwind edge replays, in the set `id`,
/// for every node shape [`carries_unwind_edge`] accepts. A node that carries no
/// edge is left untouched; an empty list stores nothing, so a site with no live
/// owned local stays in its unstamped state.
///
/// `id` is the caller's: `drop_insertion` interns one per distinct release list
/// so two sites replaying the same list branch to one arm, and a pass editing an
/// already-stamped site passes the set it carries rather than a new one — a
/// list loosened from its set would replay under an arm that does not match.
pub fn set_node_unwind_cleanups(expr: &mut HirExpr, stmts: &[HirStmt], id: CleanupSetId) {
    match &mut expr.kind {
        HirExprKind::Call(c) => {
            if stmts.is_empty() {
                return;
            }
            c.effect.site_mut().unwind_cleanups = UnwindCleanups {
                stmts: stmts.to_vec(),
                id,
            };
        }
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            a.unwind.set(stmts.to_vec(), id);
        }
        HirExprKind::ArenaAlloc(a) => a.unwind.set(stmts.to_vec(), id),
        HirExprKind::Await(a) => a.unwind.set(stmts.to_vec(), id),
        HirExprKind::AwaitTimeout(a) => a.unwind.set(stmts.to_vec(), id),
        _ => {}
    }
    // The predicate and the carrier are two enumerations of one set, and only
    // this pairing keeps them equal: a raising shape added to the predicate but
    // not here would key a snapshot the node cannot hold, so its unwind edge
    // would replay nothing while the walk believed it had stamped one.
    debug_assert!(
        stmts.is_empty() || !carries_unwind_edge(expr) || node_unwind_cleanups_mut(expr).is_some(),
        "a raising node the predicate accepts must accept the stamp"
    );
}

/// The cleanups `expr` already carries — `None` when it carries none, so a
/// reader never confuses a site with nothing to replay for a site whose replay
/// list is empty.
pub fn node_unwind_cleanups(expr: &HirExpr) -> Option<&[HirStmt]> {
    match &expr.kind {
        HirExprKind::Call(c) => {
            let site = c.effect.site.as_ref()?;
            if site.unwind_cleanups.stmts.is_empty() {
                return None;
            }
            Some(site.unwind_cleanups.stmts.as_slice())
        }
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            stamped_cleanups(&a.unwind)
        }
        HirExprKind::ArenaAlloc(a) => stamped_cleanups(&a.unwind),
        HirExprKind::Await(a) => stamped_cleanups(&a.unwind),
        HirExprKind::AwaitTimeout(a) => stamped_cleanups(&a.unwind),
        _ => None,
    }
}

/// The cleanups `expr` already carries, as the backing list a rewrite mutates
/// in place — `None` when it carries none, so a caller that splices statements
/// into the list never materialises one on a site that has nothing to replay.
///
/// A walker that must add a statement to the list (splice a null after a
/// release) or redirect a `Local` read onto a frame field needs the list as a
/// `Vec`, not a slice: only the owned list can grow.
pub fn node_unwind_cleanups_mut(expr: &mut HirExpr) -> Option<&mut Vec<HirStmt>> {
    match &mut expr.kind {
        HirExprKind::Call(c) => {
            let site = c.effect.site.as_mut()?;
            if site.unwind_cleanups.stmts.is_empty() {
                return None;
            }
            Some(&mut site.unwind_cleanups.stmts)
        }
        HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) | HirExprKind::SharedAlloc(a) => {
            stamped_cleanups_mut(&mut a.unwind)
        }
        HirExprKind::ArenaAlloc(a) => stamped_cleanups_mut(&mut a.unwind),
        HirExprKind::Await(a) => stamped_cleanups_mut(&mut a.unwind),
        HirExprKind::AwaitTimeout(a) => stamped_cleanups_mut(&mut a.unwind),
        _ => None,
    }
}

/// The stamped list of `edge`, or `None` when it is unstamped.
fn stamped_cleanups(edge: &UnwindEdge) -> Option<&[HirStmt]> {
    if edge.is_empty() {
        return None;
    }
    Some(edge.cleanups())
}

/// The stamped list of `edge`, or `None` when it is unstamped. Guards the
/// allocating [`UnwindEdge::cleanups_mut`] so probing an unstamped edge does not
/// turn it into a stamped-but-empty one.
fn stamped_cleanups_mut(edge: &mut UnwindEdge) -> Option<&mut Vec<HirStmt>> {
    if edge.is_empty() {
        return None;
    }
    Some(edge.cleanups_mut())
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        ArenaId, ArithOp, AwaitRuntime, CallEffect, FunctionId, HirAllocStrategy, HirAllocation,
        HirArenaAllocation, HirArithBinary, HirAwait, HirAwaitTimeout, HirBlock, HirCallExpr,
        HirCallTarget, HirNodeId, HirStmtKind, HirType, TypeId,
    };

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
        }
    }

    fn one_cleanup() -> Vec<HirStmt> {
        vec![HirStmt::new(HirStmtKind::Break, sp())]
    }

    fn future() -> Box<HirExpr> {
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
            })),
            expr(HirExprKind::Await(HirAwait {
                future: future(),
                runtime: AwaitRuntime::Coro,
                unwind: Default::default(),
            })),
            expr(HirExprKind::AwaitTimeout(HirAwaitTimeout {
                future: future(),
                millis: future(),
                unwind: Default::default(),
            })),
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
