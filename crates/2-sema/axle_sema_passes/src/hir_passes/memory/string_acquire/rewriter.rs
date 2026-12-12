//! The walk that carries the acquisition decisions, and the facts they share.
//!
//! [`Rewriter`] visits one function and hands each site to the half that owns
//! it: `container` for a consuming mutator's arguments, `exception` for a
//! message's. What they share lives here: the clone wrapper, and the test for
//! "this buffer can be handed over as it is".

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir_core::ids::{BuiltinId, FunctionId, LocalId, ParamId};
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{CaptureSource, HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisit, HirVisitMut};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use crate::hir_passes::memory::exception_message::ExceptionMessages;

use super::owned_arrays::OwnedStringArrays;
use super::views::MessageViews;

/// Builds the `__string_clone` that detaches a buffer from its source.
pub(super) struct Copier<'a> {
    ids: &'a mut NodeIdAllocator,
    clone: BuiltinId,
}

impl<'a> Copier<'a> {
    pub(super) fn new(ids: &'a mut NodeIdAllocator, clone: BuiltinId) -> Self {
        Self { ids, clone }
    }

    /// Replace `arg` with `__string_clone(arg)`.
    ///
    /// The original subtree is moved into the wrapper rather than cloned, so no
    /// node id is duplicated. The throwaway that stands in its place for one
    /// statement is never observed: the next line overwrites `*arg`.
    ///
    /// The clone keeps `arg`'s type. A `string | null` view is pointer-shaped
    /// like the buffer it names, so retyping the copy `string` would claim a
    /// non-null value the read never proved and make the surrounding slot lift
    /// a value that is already in its shape.
    pub(super) fn wrap(&mut self, arg: &mut HirExpr) {
        let span = arg.span;
        let ty = arg.ty.clone();
        let placeholder = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(0));
        let inner = mem::replace(arg, placeholder);
        *arg = self.build_expr(
            span,
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(self.clone),
                args: vec![inner],
                callee_span: span,
                effect: Default::default(),
            }),
        );
    }
}

impl NodeBuilder for Copier<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

/// The facts of the whole program the walk reads.
pub(super) struct ProgramFacts<'a> {
    pub(super) ownership: &'a OwnershipFacts,
    pub(super) producers: &'a OwnedStringProducers,
    pub(super) messages: &'a ExceptionMessages,
}

/// One function being rewritten.
pub(super) struct Rewriter<'a> {
    pub(super) facts: &'a ProgramFacts<'a>,
    pub(super) copier: Copier<'a>,
    pub(super) views: MessageViews<'a>,
    /// The `string[]` bindings whose slots the frame releases.
    owned_arrays: OwnedStringArrays,
    /// `string` locals read once and never rewritten (function-wide).
    dying: HashSet<LocalId>,
    /// Of those, the ones declared **in the block being walked** from a producer
    /// initialiser — the only ones whose buffer may be handed over.
    handover: HashSet<LocalId>,
    pub(super) function: FunctionId,
    /// Its parameters, in order, so a `Param` read names a position.
    pub(super) params: Vec<ParamId>,
}

impl<'a> Rewriter<'a> {
    /// The rewriter of `f`, copying through `copier`.
    pub(super) fn of(f: &HirFunction, facts: &'a ProgramFacts<'a>, copier: Copier<'a>) -> Self {
        Self {
            facts,
            copier,
            views: MessageViews::of(f, facts.messages),
            owned_arrays: OwnedStringArrays::of(f),
            dying: dying_string_locals(f),
            handover: HashSet::new(),
            function: f.id,
            params: f.params.iter().map(|p| p.id).collect(),
        }
    }

    /// `true` when handing `arg`'s buffer straight to a consuming callee leaves
    /// no second owner behind.
    pub(super) fn hands_over_cleanly(&self, arg: &HirExpr) -> bool {
        match &arg.kind {
            // Immortal: `axle_string_free` no-ops on the static length tag, so
            // the holder "owning" it costs and frees nothing.
            HirExprKind::StringLiteral(_) => true,
            // A join always allocates its result; nothing else names it.
            HirExprKind::StringConcat { .. } => true,
            // A copy already made — which is also what keeps a second run of
            // the pass from copying the copy.
            HirExprKind::Call(call) if call.target.is_string_clone() => true,
            HirExprKind::Call(call) => self
                .facts
                .producers
                .call_returns_owned(&call.target, self.facts.ownership),
            // A name, but a dying one: declared in this same block from a
            // producer, read here and nowhere else, never rewritten. Nothing
            // else can still be holding the buffer.
            HirExprKind::Local(id) => self.handover.contains(id),
            _ => false,
        }
    }

    /// Record `stmt`'s declaration as eligible for a handover, when it binds a
    /// `string` from a producer and the binding is read exactly once and never
    /// rewritten.
    ///
    /// The initialiser is judged by [`Self::hands_over_cleanly`], so "a
    /// producer" means one thing in this pass. The recursion terminates because
    /// a `Local` initialiser can only name a binding already registered.
    fn register_producer_decl(&mut self, stmt: &HirStmt) {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return;
        };
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        let is_plain_string = matches!(decl.ty, HirType::String);
        if is_plain_string && self.dying.contains(&decl.local) && self.hands_over_cleanly(init) {
            self.handover.insert(decl.local);
        }
    }

    fn acquire_statement(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::SuperCall(call) = &mut stmt.kind {
            self.acquire_super_args(call);
        } else if let HirStmtKind::Return(Some(value)) = &mut stmt.kind {
            self.acquire_returned(value);
        }
    }

    /// The function's tail is its value, which a `return` would be.
    pub(super) fn acquire_body_tail(&mut self, body: &mut HirBlock) {
        if let Some(tail) = body.result.as_deref_mut() {
            self.acquire_returned(tail);
        }
    }

    /// A value the function hands its caller: a view leaves as a copy, and so
    /// does a `string` slot of an array the frame releases.
    fn acquire_returned(&mut self, value: &mut HirExpr) {
        self.acquire_leaving(value);
        let owned_arrays = &self.owned_arrays;
        let copier = &mut self.copier;
        value.for_each_value_leaf_mut(&mut |leaf| {
            if owned_arrays.reads_an_owned_array_string_slot(leaf) {
                copier.wrap(leaf);
            }
        });
    }
}

impl HirVisitMut for Rewriter<'_> {
    /// Walk `block`'s statements in order, registering each qualifying `string`
    /// declaration **after** it is passed, so only a later statement of the *same*
    /// block can hand its buffer over.
    ///
    /// A loop body is its own `HirBlock`, so the set is cleared on entry and
    /// restored on exit: a declaration outside a loop is never eligible inside
    /// it, because declaration and use in one block cannot be separated by a back
    /// edge. Read-once is a count of syntax, not of executions; without the
    /// block scope `m.put(k, v)` inside `while (…)` would consume `k` on a path
    /// that reaches it again, and `ownership::check` would reject a valid program
    /// with E0505.
    fn visit_block(&mut self, block: &mut HirBlock) {
        let outer = mem::take(&mut self.handover);
        for stmt in block.stmts.iter_mut() {
            walk_hir_stmt_mut(self, stmt);
            self.acquire_statement(stmt);
            self.register_producer_decl(stmt);
        }
        if let Some(result) = block.result.as_mut() {
            self.visit_expr(result);
        }
        self.handover = outer;
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Descend first: an inner call's arguments are rewritten before this
        // one's, so a nested `m.put(other.take(k), v)` is judged on the shape it
        // finally has rather than on the shape it started with.
        walk_hir_expr_mut(self, expr);
        if let HirExprKind::Call(call) = &mut expr.kind {
            self.acquire_call_args(call);
        } else if let HirExprKind::Assign(assign) = &mut expr.kind {
            self.acquire_assigned(assign);
        } else {
            self.acquire_constructor_args(expr);
        }
    }
}

/// The `string` locals of `f` that are **read exactly once** and never written
/// after their declaration — the two function-wide halves of "this read is the
/// last use of the binding".
///
/// Read once is counted, and a closure capture counts as a read: a captured
/// binding is read in the creating frame and can outlive it. It is a necessary
/// condition only; the sufficient one — that the read cannot re-execute against
/// a buffer already handed over — is the same-block test in
/// [`Rewriter::visit_block`].
fn dying_string_locals(f: &HirFunction) -> HashSet<LocalId> {
    struct Reads {
        count: HashMap<LocalId, usize>,
    }
    impl HirVisit for Reads {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = expr.kind {
                *self.count.entry(id).or_insert(0) += 1;
            }
            visitor::walk_hir_expr(self, expr);
        }
        fn visit_capture_source(&mut self, source: &CaptureSource) {
            if let CaptureSource::Local(id) = source {
                *self.count.entry(*id).or_insert(0) += 1;
            }
        }
    }
    let mut reads = Reads {
        count: HashMap::new(),
    };
    visitor::walk_hir_function(&mut reads, f);
    let written = f.body.local_writes();
    f.locals
        .iter()
        .filter(|l| matches!(l.ty, HirType::String))
        .map(|l| l.id)
        .filter(|id| reads.count.get(id).copied() == Some(1) && !written.contains(id))
        .collect()
}
