//! Splicing a callee's body into a caller — the mechanism, once.
//!
//! Every inliner does the same three things: clone the callee's body, rewrite
//! its leaves so each one addresses something at the call site, and re-stamp
//! the result with fresh node ids. Only the middle step differs between them,
//! and only in *which leaf maps to what*:
//!
//! - the trivial inliner maps `Param(i)` to the call's `args[i]`;
//! - the constructor inliner maps `self` to the container local and
//!   `Param(k)` to the allocation's `args[k-1]`;
//! - the factory inliner maps `self` to the receiver argument and renames the
//!   body's own locals into the caller's frame.
//!
//! That difference is a [`SpliceMap`]. The rest — the descent, the refusal to
//! walk into a subtree that now belongs to the caller, the id discipline — is
//! this module.
//!
//! # The two rules a caller does not have to remember
//!
//! **A substituted subtree is not descended into.** The expression that
//! replaces a leaf came from the *caller*; its `Param` nodes name the
//! caller's parameters, not the callee's, and a second pass over it would
//! rewrite them against the wrong frame. Returning [`LeafAction::Substituted`]
//! is what says "this subtree is finished", and the walk honours it.
//!
//! **Ids are re-stamped after substitution, over the whole result.** Both the
//! body's own nodes and the grafted argument subtrees carry ids that belong to
//! another tree; leaving either in place breaks the program-wide uniqueness
//! that codegen's per-node caches and the identity-keyed analyses rest on. The
//! refresh therefore runs last and covers everything, which is also why a
//! spliced subtree lands unstamped in every id-keyed table — the conservative
//! direction, since an absent entry costs an optimisation and never a bound.
//!
//! # What is *not* here
//!
//! Deciding **whether** to splice: the callee's eligibility, the arguments'
//! purity, recursion, a growth budget. Those are the caller's, and they are
//! what makes one inliner differ from another in more than its map.

use axle_hir_core::ids::LocalId;

use super::id_refresh::{refresh_stmt_ids, refresh_subtree_ids};
use crate::expr::{HirExpr, HirExprKind};
use crate::program::NodeIdAllocator;
use crate::stmt::HirStmt;
use crate::visitor::{walk_hir_expr_mut, HirVisitMut};

/// What a [`SpliceMap`] did to a leaf, and therefore whether the walk
/// continues into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafAction {
    /// The node was replaced by an expression from the call site. **Do not
    /// descend**: the replacement's own leaves belong to the caller's frame,
    /// and mapping them again would resolve them against the callee's.
    Substituted,
    /// The node was left alone, or rewritten in place without grafting
    /// anything from the call site. Keep walking its children.
    Descend,
}

/// The one thing an inliner has to supply: what a leaf of the callee's body
/// becomes at the call site.
///
/// Implementations see every expression node, not only the ones they care
/// about, and answer [`LeafAction::Descend`] for the rest. The trait is
/// `&mut self` so a map may carry state (a count of what it rewrote, a
/// diagnostic it wants to raise), though neither of the current two does.
pub trait SpliceMap {
    /// Rewrite `e` if it is a leaf this map replaces, and say whether the
    /// walk should continue into it.
    fn map_leaf(&mut self, e: &mut HirExpr) -> LeafAction;
}

/// A callee local the splice renames to a local of the caller's frame.
#[derive(Debug, Clone, Copy)]
pub struct LocalRename {
    /// The local as the callee's body names it.
    pub from: LocalId,
    /// The local the caller's frame holds in its place.
    pub to: LocalId,
}

/// The map every positional inliner wants: parameter `i` reads the call's
/// `args[i]`.
///
/// A `Param` with no matching argument is **left as it is** rather than
/// reading a neighbour — the callers gate on arity before splicing, so the
/// case does not arise, and leaving the leaf put is what makes a gate bug show
/// up as an unresolved parameter rather than as a silently wrong read.
///
/// Two optional halves serve a body that is spliced with its own frame:
/// [`Self::with_receiver_at`] reads `self` from the argument at the receiver's
/// position, and [`Self::with_renamed_locals`] points the body's own locals at
/// fresh ones of the caller. A renamed local is rewritten in place and the walk
/// continues, since it grafts nothing from the call site.
pub struct PositionalArgs<'a> {
    args: &'a [HirExpr],
    receiver_at: Option<usize>,
    renamed: &'a [LocalRename],
}

impl<'a> PositionalArgs<'a> {
    /// Map parameters onto `args` by position.
    pub fn new(args: &'a [HirExpr]) -> Self {
        Self {
            args,
            receiver_at: None,
            renamed: &[],
        }
    }

    /// Read `self` from the argument at `position`.
    pub fn with_receiver_at(self, position: usize) -> Self {
        Self {
            receiver_at: Some(position),
            ..self
        }
    }

    /// Rewrite each local named by `renamed` to the one it maps to.
    pub fn with_renamed_locals(self, renamed: &'a [LocalRename]) -> Self {
        Self { renamed, ..self }
    }
}

impl SpliceMap for PositionalArgs<'_> {
    fn map_leaf(&mut self, e: &mut HirExpr) -> LeafAction {
        if let HirExprKind::Param(id) = e.kind {
            if let Some(arg) = self.args.get(id.0 as usize) {
                *e = arg.clone();
                return LeafAction::Substituted;
            }
        }
        if matches!(e.kind, HirExprKind::SelfExpr) {
            if let Some(arg) = self.receiver_at.and_then(|at| self.args.get(at)) {
                *e = arg.clone();
                return LeafAction::Substituted;
            }
        }
        if let HirExprKind::Local(id) = e.kind {
            if let Some(rename) = self.renamed.iter().find(|rename| rename.from == id) {
                e.kind = HirExprKind::Local(rename.to);
            }
        }
        LeafAction::Descend
    }
}

/// The walker both entry points ride. It overrides only `visit_expr`, so the
/// exhaustive default descent covers every statement, block and lvalue shape —
/// a new `HirExprKind` cannot slip past it.
struct Splice<'a, M: SpliceMap> {
    map: &'a mut M,
}

impl<M: SpliceMap> HirVisitMut for Splice<'_, M> {
    fn visit_expr(&mut self, e: &mut HirExpr) {
        match self.map.map_leaf(e) {
            LeafAction::Substituted => (),
            LeafAction::Descend => walk_hir_expr_mut(self, e),
        }
    }
}

/// Splice a callee body that is a single **expression** — the shape a
/// value-returning inline takes, where the call node is replaced by the
/// expression the callee would have produced.
///
/// The returned expression owns a fresh node-id range; the caller adopts its
/// `id` rather than minting another for the same node.
pub fn splice_expr(body: &HirExpr, map: &mut impl SpliceMap, ids: &mut NodeIdAllocator) -> HirExpr {
    let mut out = body.clone();
    Splice { map }.visit_expr(&mut out);
    refresh_subtree_ids(&mut out, ids);
    out
}

/// Splice a callee body that is a list of **statements** — the shape an
/// effect-performing inline takes, where the statements are spliced in around
/// the call site rather than replacing a value.
///
/// Each statement is mapped and refreshed independently, so the result is
/// ready to be inserted verbatim into the caller's block.
pub fn splice_stmts(
    body: &[HirStmt],
    map: &mut impl SpliceMap,
    ids: &mut NodeIdAllocator,
) -> Vec<HirStmt> {
    body.iter()
        .map(|stmt| {
            let mut cloned = stmt.clone();
            Splice { map }.visit_stmt(&mut cloned);
            refresh_stmt_ids(&mut cloned, ids);
            cloned
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::ops::ArithOp;
    use axle_hir_core::ty::{HirType, ScalarSignedness};

    use super::*;
    use crate::expr::{HirArithBinary, HirExprKind};
    use crate::program::HirProgram;

    fn lit(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn param(idx: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Param(ParamId::new(idx)),
        )
    }

    fn add(lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                div: Default::default(),
                signedness: ScalarSignedness::default(),
                op: ArithOp::Add,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I32,
                exactness: Default::default(),
            }),
        )
    }

    fn allocator(watermark: u32) -> (HirProgram, NodeIdAllocator) {
        let mut program = HirProgram::new();
        program.set_node_id_watermark(watermark);
        let ids = program.take_node_id_allocator();
        (program, ids)
    }

    #[test]
    fn test_splice_expr_substitutes_a_parameter_and_refreshes_every_id() {
        let (mut program, mut ids) = allocator(100);
        let out = splice_expr(
            &add(param(0), lit(7)),
            &mut PositionalArgs::new(&[lit(99)]),
            &mut ids,
        );
        program.restore_node_id_allocator(ids);

        let HirExprKind::ArithBinary(ab) = &out.kind else {
            panic!("expected the arithmetic root to survive the splice");
        };
        assert!(
            matches!(ab.lhs.kind, HirExprKind::IntLiteral(99)),
            "the parameter reads its argument"
        );
        assert!(
            matches!(ab.rhs.kind, HirExprKind::IntLiteral(7)),
            "the body's own literal is untouched"
        );
        // Three nodes — the root and its two operands — each re-stamped once,
        // the grafted argument included.
        assert_eq!(program.node_id_watermark(), 103);
    }

    /// The rule the whole module exists to enforce: a substituted subtree is
    /// the caller's, so its own leaves are never mapped a second time.
    ///
    /// Without it, splicing `f(g_param)` — where the argument is itself a
    /// `Param` of the *caller* — would rewrite that argument against the
    /// callee's parameter list and read whichever of the callee's arguments
    /// happened to sit at the same index.
    #[test]
    fn test_a_substituted_argument_is_not_mapped_again() {
        let (_program, mut ids) = allocator(200);
        // The caller passes its own `Param(1)` as the callee's `Param(0)`.
        let args = [param(1)];
        let out = splice_expr(&param(0), &mut PositionalArgs::new(&args), &mut ids);
        let HirExprKind::Param(p) = out.kind else {
            panic!("expected the caller's parameter to survive as itself");
        };
        assert_eq!(
            p,
            ParamId::new(1),
            "the caller's Param(1) must stay Param(1) — descending into it \
             would have mapped it through the callee's argument list and \
             produced Param(0)'s argument instead"
        );
    }

    /// An unmapped leaf is left exactly as it was, and a body referencing a
    /// parameter the call did not supply is not rewritten into something else.
    #[test]
    fn test_an_unsupplied_parameter_is_left_untouched() {
        let (_program, mut ids) = allocator(300);
        let out = splice_expr(&param(4), &mut PositionalArgs::new(&[lit(1)]), &mut ids);
        assert!(
            matches!(out.kind, HirExprKind::Param(p) if p == ParamId::new(4)),
            "no argument at index 4 — the leaf stays put rather than \
             silently reading a neighbour"
        );
    }

    fn self_read() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::SelfExpr,
        )
    }

    fn local_read(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    #[test]
    fn test_splice_expr_reads_self_from_the_receiver_argument() {
        let (_program, mut ids) = allocator(400);
        let args = [lit(5), lit(6)];
        let mut frame = PositionalArgs::new(&args).with_receiver_at(0);
        let out = splice_expr(&add(self_read(), param(1)), &mut frame, &mut ids);
        let HirExprKind::ArithBinary(ab) = &out.kind else {
            panic!("expected the arithmetic root to survive the splice");
        };
        assert!(matches!(ab.lhs.kind, HirExprKind::IntLiteral(5)));
        assert!(matches!(ab.rhs.kind, HirExprKind::IntLiteral(6)));
    }

    /// Without a receiver position `self` is a leaf the map does not know, so a
    /// static body is never handed an argument it did not ask for.
    #[test]
    fn test_splice_expr_leaves_self_alone_without_a_receiver_position() {
        let (_program, mut ids) = allocator(500);
        let args = [lit(5)];
        let out = splice_expr(&self_read(), &mut PositionalArgs::new(&args), &mut ids);
        assert!(matches!(out.kind, HirExprKind::SelfExpr));
    }

    /// A body local is renamed, and a local inside a substituted argument is the
    /// caller's own and keeps its id even when it equals a renamed one.
    #[test]
    fn test_splice_expr_renames_a_body_local_but_not_one_inside_an_argument() {
        let (_program, mut ids) = allocator(600);
        let args = [local_read(3)];
        let renamed = [LocalRename {
            from: LocalId::new(3),
            to: LocalId::new(9),
        }];
        let mut frame = PositionalArgs::new(&args).with_renamed_locals(&renamed);
        let out = splice_expr(&add(param(0), local_read(3)), &mut frame, &mut ids);
        let HirExprKind::ArithBinary(ab) = &out.kind else {
            panic!("expected the arithmetic root to survive the splice");
        };
        assert!(matches!(ab.lhs.kind, HirExprKind::Local(id) if id == LocalId::new(3)));
        assert!(matches!(ab.rhs.kind, HirExprKind::Local(id) if id == LocalId::new(9)));
    }
}
