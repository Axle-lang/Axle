//! Container element acquisition, decided at the **call site**.
//!
//! A container mutator whose parameter is stamped `ContainerMove::Consumes`
//! takes the payload it is handed and frees the displaced one per slot
//! (`hir_builder::stdlib_class::instantiate::element_reclaim`). That is sound
//! only if the payload has no other owner — the question the *callee* cannot
//! answer, because it cannot see whether the caller's source was aliased. Two
//! attempts to answer it inside the callee — storing the key on the duplicate
//! path, and a `__release` builtin — each closed a 17.3 MB-per-500 000-overwrite
//! leak and each produced a use-after-free, because `pool[0]` is an array slot
//! rather than a binding and the pointer is still there after the call.
//!
//! This pass answers it where the answer lives. At every such call site whose
//! argument is a `string`:
//!
//! | argument | acquisition |
//! |---|---|
//! | a call proven to transfer an owned `string` result | **none** — the buffer is handed over |
//! | a concatenation | **none** — a fresh buffer nobody else names |
//! | a string literal | **none** — immortal; its free is a documented no-op |
//! | anything else — a name, a place read, an unresolvable call | `__string_clone` |
//!
//! So `m.put(I64::toString(i), v)` allocates **once** (the producer's own
//! buffer, handed straight over) where a callee-side copy allocated twice, and
//! `m.put(pool[i], v)` gets exactly one copy — the one that makes the container
//! the sole owner of what it stores.
//!
//! # Which way conservative runs
//!
//! Towards the **copy**. Cloning a source that was already dying costs one
//! allocation; *not* cloning a source that survives lets the container free a
//! buffer someone else still holds, which is a use-after-free. So only a
//! positively recognised producer is handed over bare, and every other shape —
//! including every shape a later HIR variant adds — gets the clone.
//!
//! # Why it runs before `materialize_temps`
//!
//! That pass hoists nested string temporaries into named bindings. After the
//! hoist a producer and a surviving name look alike (both a `Local`), and the
//! distinction this pass rests on is gone. The clone it inserts is itself such a
//! temporary, so the hoist then binds it and the `Consumes` stamp keeps that
//! binding out of the caller's own release set — the payload is the container's.

use crate::hir_shared::ownership_facts::OwnershipFacts;
use crate::hir_shared::string_facts;
use axle_common::abi::fn_name;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisit, HirVisitMut};
use axle_hir::{
    BuiltinId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram,
    HirStmt, HirStmtKind, HirType, LocalId, NodeBuilder, NodeIdAllocator,
};
use std::collections::{HashMap, HashSet};

/// Wrap every surviving-source `string` argument of a consuming container
/// mutator in a `__string_clone`, leaving a fresh producer's buffer to be handed
/// over as-is.
pub(crate) fn run(program: &mut HirProgram) {
    // No builtin, no rewrite. Which way that runs: every argument then reaches
    // the callee bare, so a surviving source would be freed by the container —
    // the pass is load-bearing, not an optimisation, and its absence must be
    // impossible rather than silent. The `BUILTINS` table is append-only and
    // compile-checked, so `None` here is unreachable; the early return exists so
    // this file needs no panic (CONV-023).
    let Some(clone) = axle_hir::builtins::id_for(fn_name::STRING_CLONE) else {
        return;
    };
    let facts = OwnershipFacts::build(program);
    let producers = owned_string_producers(program);
    let mut ids = program.take_node_id_allocator();
    for f in program.functions.iter_mut() {
        if f.is_native {
            continue;
        }
        let dying = dying_string_locals(f);
        let mut rw = Rewriter {
            ids: &mut ids,
            facts: &facts,
            producers: &producers,
            clone,
            dying,
            handover: HashSet::new(),
        };
        rw.visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

/// Function ids whose *result* is a fresh owned `string` buffer: proven by
/// `returns_owned_string`, or a native shim whose declared return is a `string`
/// (the `from_rust`-shaped malloc every such shim hands back).
fn owned_string_producers(program: &HirProgram) -> HashSet<u32> {
    program
        .functions
        .iter()
        .filter(|f| {
            f.returns_owned_string || (f.is_native && matches!(f.return_type, HirType::String))
        })
        .map(|f| f.id.0)
        .collect()
}

/// The `string` locals of `f` that are **read exactly once** and never written
/// after their declaration — the two function-wide halves of "this read is the
/// last use of the binding".
///
/// Read once is counted, not merely detected, and a closure capture counts as a
/// read: `axle_hir::collect_local_reads` reports one through
/// `visit_capture_source`, because a captured binding is read in the creating
/// frame and can outlive it. Counting by hand and forgetting that hook is how
/// this fact turns into a use-after-free.
///
/// It is deliberately *not* a liveness analysis. What it gives the caller is a
/// necessary condition; the sufficient one — that the read cannot re-execute
/// against a buffer already handed over — is the same-block test in
/// [`Rewriter::visit_block`], and neither is useful without the other.
fn dying_string_locals(f: &HirFunction) -> HashSet<LocalId> {
    struct Counter(HashMap<LocalId, usize>);
    impl HirVisit for Counter {
        fn visit_expr(&mut self, expr: &HirExpr) {
            if let HirExprKind::Local(id) = expr.kind {
                *self.0.entry(id).or_insert(0) += 1;
            }
            axle_hir::visitor::walk_hir_expr(self, expr);
        }
        fn visit_capture_source(&mut self, source: &axle_hir::CaptureSource) {
            if let axle_hir::CaptureSource::Local(id) = source {
                *self.0.entry(*id).or_insert(0) += 1;
            }
        }
    }
    let mut c = Counter(HashMap::new());
    axle_hir::visitor::walk_hir_function(&mut c, f);
    let written = axle_hir::collect_local_writes(&f.body);
    f.locals
        .iter()
        .filter(|l| matches!(l.ty, HirType::String))
        .map(|l| l.id)
        .filter(|id| c.0.get(id).copied().unwrap_or(0) == 1 && !written.contains(id))
        .collect()
}

struct Rewriter<'a> {
    ids: &'a mut NodeIdAllocator,
    facts: &'a OwnershipFacts,
    producers: &'a HashSet<u32>,
    clone: BuiltinId,
    /// `string` locals read once and never rewritten (function-wide).
    dying: HashSet<LocalId>,
    /// Of those, the ones declared **in the block being walked** from a producer
    /// initialiser — the only ones whose buffer may be handed over.
    handover: HashSet<LocalId>,
}

impl NodeBuilder for Rewriter<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl Rewriter<'_> {
    /// `true` when handing `arg`'s buffer straight to a consuming callee leaves
    /// no second owner behind.
    fn hands_over_cleanly(&self, arg: &HirExpr) -> bool {
        match &arg.kind {
            // Immortal: `axle_string_free` no-ops on the static length tag, so
            // the container "owning" it costs and frees nothing.
            HirExprKind::StringLiteral(_) => true,
            // A join always allocates its result; nothing else names it.
            HirExprKind::StringConcat { .. } => true,
            HirExprKind::Call(call) => string_facts::call_returns_owned_string(
                &call.target,
                self.producers,
                self.producers,
                self.facts,
            ),
            // A name, but a dying one: declared in this same block from a
            // producer, read here and nowhere else, never rewritten. The buffer
            // has no second owner for the same reason an anonymous temporary has
            // none — nothing else can still be holding it.
            HirExprKind::Local(id) => self.handover.contains(id),
            _ => false,
        }
    }

    /// Record `stmt`'s declaration as eligible for a handover, when it binds a
    /// `string` from a producer and the binding is read exactly once and never
    /// rewritten.
    ///
    /// The initialiser is judged by the same [`Self::hands_over_cleanly`] the
    /// argument position uses, so "a producer" means one thing in this file. The
    /// recursion terminates because a `Local` initialiser can only name a binding
    /// already registered, never itself.
    fn register_producer_decl(&mut self, stmt: &HirStmt) {
        let HirStmtKind::VariableDecl(decl) = &stmt.kind else {
            return;
        };
        let Some(init) = decl.init.as_ref() else {
            return;
        };
        if matches!(decl.ty, HirType::String)
            && self.dying.contains(&decl.local)
            && self.hands_over_cleanly(init)
        {
            self.handover.insert(decl.local);
        }
    }

    /// Replace `arg` with `__string_clone(arg)`.
    ///
    /// The original subtree is moved into the wrapper rather than cloned, so no
    /// node id is duplicated and no `refresh_subtree_ids` walk is needed. The
    /// throwaway that stands in its place for one statement is never observed:
    /// the very next line overwrites `*arg`.
    fn wrap_in_clone(&mut self, arg: &mut HirExpr) {
        let span = arg.span;
        let placeholder = self.build_expr(span, HirType::I64, HirExprKind::IntLiteral(0));
        let inner = std::mem::replace(arg, placeholder);
        *arg = self.build_expr(
            span,
            HirType::String,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(self.clone),
                args: vec![inner],
                callee_span: span,
                effect: Default::default(),
            }),
        );
    }
}

impl HirVisitMut for Rewriter<'_> {
    /// Walk `block`'s statements in order, registering each qualifying `string`
    /// declaration **after** it is passed, so only a later statement of the *same*
    /// block can hand its buffer over.
    ///
    /// # Why the block, and not just "read once"
    ///
    /// Read-once is a count of syntax, not of executions. In
    ///
    /// ```text
    /// let k = fresh();
    /// while (…) { m.put(k, v); }
    /// ```
    ///
    /// the read is written once and runs N times, so the binding would be consumed
    /// on a path that reaches it again. A loop body is its own `HirBlock`, so the
    /// set is cleared on entry and restored on exit and a declaration outside a
    /// loop is never eligible inside it: declaration and use in the same block
    /// cannot be separated by a back edge.
    ///
    /// **Which failure this prevents, precisely.** Not a use-after-free —
    /// `ownership::check` runs after this pass and raises E0505 on a consume the
    /// loop carries, so the shape cannot reach codegen. What it prevents is a
    /// *valid program rejected*: the diagnostic would fire on source the user was
    /// entitled to write. Verified by relaxing the block scope, which turns the
    /// guard sample into an E0505 rather than into a crash.
    fn visit_block(&mut self, block: &mut HirBlock) {
        let outer = std::mem::take(&mut self.handover);
        for stmt in block.stmts.iter_mut() {
            walk_hir_stmt_mut(self, stmt);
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
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };
        let target = call.target.clone();
        for (i, arg) in call.args.iter_mut().enumerate() {
            if !matches!(arg.ty, HirType::String) {
                continue;
            }
            if !self.facts.moves_into_container(&target, i) {
                continue;
            }
            if self.hands_over_cleanly(arg) {
                continue;
            }
            self.wrap_in_clone(arg);
        }
    }
}
