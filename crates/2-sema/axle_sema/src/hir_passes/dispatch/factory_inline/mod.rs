//! Factory inlining at the binding site — a pre-check transform that turns an
//! allocation the escape analysis cannot see into one it already handles.
//!
//! `escape_promote` is intra-procedural and cannot look through `let a = make(i)` —
//! inside `make` the allocation *is* returned, an escape there, so it stays
//! `HeapAlloc`: a `malloc` and a `free` per call.
//!
//! Entry: the pre-check HIR. Exit: `run` rewrites each eligible
//! `let x = f(pure args)` into the allocation `f` returns, so the spliced
//! `new C(...)` is a site `ctor_inline` then opens and `escape_promote`
//! promotes. What the caller gets is then its **own** verdict, not the factory's:
//! a scope-local binding promotes to the stack, and one whose value is stored
//! into a buffer that outlives it stays on the heap.
//!
//! The un-inlined `f` stays in the program: a call in any other position still
//! reaches it.
//!
//! # Why a pre-check inline is admissible
//!
//! Inlining must **follow** the safety walkers, because a substituted body can
//! surface consume / borrow patterns the `Call` never exposed — and then
//! `ownership::check` reports on shapes the user did not write. This pass claims
//! the same licence `ctor_inline` does: it invents **no new ownership edge**, since
//! `let a = make(i)` where `make` returns `HeapOwned<Node>` already makes the caller
//! the sole owner of a fresh object; the splice only makes the site visible.
//!
//! The condition that licence rests on is the refusal of an `own` parameter. A
//! callee that consumes an argument moves the consumption into the caller's scope
//! when its body is spliced, and `ownership::check` would then see a move the user
//! never wrote — a diagnostic that appears or disappears with the optimisation
//! level. Every other gate is there to keep the pass small; that one keeps it sound.
//!
//! # The gate
//!
//! Only a `let x = f(pure args);` site whose callee `f` has a body that is
//! exactly `return <heap allocation>` — no `let`, so there is no `LocalId` to
//! renumber into the caller's frame — returns it by value as `HeapOwned<T>`,
//! takes no `own` parameter, and allocates with pure arguments
//! (`HirExpr::is_pure_arith_leaf`, the predicate `ctor_inline` and
//! `inline_trivial` both gate on). The call's own arguments must be pure for
//! the same duplication reason, and it must supply at least the callee's arity.
//!
//! A body of that shape **cannot call anything** — `is_pure_arith_leaf` excludes
//! `Call` — so the pass is structurally non-recursive: no cycle to refuse, no
//! bottom-up order to compute. The splice itself is `axle_hir::splice_expr` over
//! the shared `PositionalArgs`, in `axle_hir` rather than the kernel because it names `HirExpr`.
//!
//! Placement: pre-check, before `ctor_inline` and therefore before
//! `escape_promote`; an allocation exposed after the escape pass has run is
//! invisible to it. Disabled on the LSP path: hover on the call would find a
//! `new T(...)` the user never wrote at that position.

use std::collections::HashMap;

use axle_common::lang::OwnershipKind;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::{
    splice_expr, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt,
    HirStmtKind, HirType, NodeIdAllocator, PositionalArgs, Reason,
};

/// Splice every eligible factory call bound by a `let` into the allocation it
/// would have returned.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let factories = factory_table(program);
    if factories.is_empty() {
        return;
    }
    let mut ids = program.take_node_id_allocator();
    for f in &mut program.functions {
        // A factory is not spliced into itself. The gate makes that impossible
        // anyway (its body is one allocation), but stating it here means the
        // walk does not depend on that argument holding.
        if factories.contains_key(&f.id) {
            continue;
        }
        Splicer {
            factories: &factories,
            ids: &mut ids,
        }
        .visit_block(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}

/// The allocation a factory returns, keyed by the factory's id.
struct FactoryBody {
    /// Parameter count. A call supplying fewer arguments is refused, so every
    /// `Param` the allocation references is covered by the substitution — the
    /// same precondition `inline_trivial` states for its own bodies.
    arity: usize,
    /// The `return`ed allocation expression, cloned per splice.
    alloc: HirExpr,
}

/// Every function whose body is a single returned heap allocation.
fn factory_table(program: &HirProgram) -> HashMap<FunctionId, FactoryBody> {
    program
        .functions
        .iter()
        .filter_map(|f| {
            returned_allocation(f).map(|alloc| {
                (
                    f.id,
                    FactoryBody {
                        arity: f.params.len(),
                        alloc: alloc.clone(),
                    },
                )
            })
        })
        .collect()
}

/// The allocation `f` returns, when `f` is a factory this pass may splice.
///
/// **The shape is checked first, and in silence.** A function that is not
/// remotely a factory — anything whose body is not a single returned
/// allocation — is not a refused opportunity, and filing a verdict for each
/// would bury the refusals someone actually asked about under every function
/// in the program. Past that point the function *is* a returned allocation,
/// so each remaining refusal names a premise a reader can supply, and each is
/// filed against the function: that is what they would have to change, and
/// `axle_why fn:<name>` matches on either anchor.
fn returned_allocation(f: &HirFunction) -> Option<&HirExpr> {
    if !f.is_rewritable_body() {
        return None;
    }
    // Exactly `return <expr>`, and nothing else: no `let` to renumber, no
    // statement whose effect would move into the caller's scope.
    if f.body.stmts.len() != 1 || f.body.result.is_some() {
        return None;
    }
    let HirStmtKind::Return(Some(expr)) = &f.body.stmts[0].kind else {
        return None;
    };
    let HirExprKind::HeapAlloc(alloc) = &expr.kind else {
        return None;
    };

    let fid = f.id;
    let decline = |blocker: Blocker, detail: &'static str| {
        record(move || Decision {
            pass: "factory_inline",
            function: Some(fid),
            node: None,
            subject: Subject::Inline,
            outcome: Outcome::Declined(blocker),
            detail: detail.into(),
        });
    };

    // The value must be owned by the caller after the call. A borrow would
    // mean the caller does *not* become the owner, and splicing the allocation
    // into its frame would invent exactly the ownership edge this pass claims
    // not to invent.
    if !matches!(expr.ty, HirType::HeapOwned(_)) {
        decline(
            Blocker::CalleeIsNotAFactory,
            "the returned allocation is not owned by the caller",
        );
        return None;
    }
    // The refusal the admissibility argument rests on — see the module doc.
    if f.params.iter().any(|p| p.ownership == OwnershipKind::Owned) {
        decline(
            Blocker::ParameterOwnsItsArgument,
            "an `own` parameter moves its argument, and the move would land in the caller's scope",
        );
        return None;
    }
    if !alloc.args.iter().all(HirExpr::is_pure_arith_leaf) {
        decline(
            Blocker::ArgumentNotDuplicable,
            "the allocation reads an argument that is not a pure leaf",
        );
        return None;
    }
    Some(expr)
}

/// Rewrites `let x = f(args);` in place wherever `f` is a factory.
struct Splicer<'a> {
    factories: &'a HashMap<FunctionId, FactoryBody>,
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for Splicer<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &mut stmt.kind {
            if let Some(init) = decl.init.as_mut() {
                if splice_call(init, self.factories, self.ids) {
                    // The initialiser is now an allocation, not a call. Nothing
                    // below it is a factory call this pass would rewrite (a
                    // spliced allocation's arguments are pure by the gate), so
                    // the descent has nothing left to do here.
                    return;
                }
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

/// If `expr` is a call to an eligible factory with enough pure arguments,
/// replace it with the allocation that factory returns.
///
/// Only a site whose callee **is** a factory files anything. A `let` bound
/// from any other call is not an opportunity this pass refused; it is one it
/// never had, and the difference is what keeps the journal answerable.
fn splice_call(
    expr: &mut HirExpr,
    factories: &HashMap<FunctionId, FactoryBody>,
    ids: &mut NodeIdAllocator,
) -> bool {
    let HirExprKind::Call(call) = &expr.kind else {
        return false;
    };
    let HirCallTarget::Function(fid) = call.target else {
        return false;
    };
    let Some(factory) = factories.get(&fid) else {
        return false;
    };
    let node = expr.id;
    let file = |outcome: Outcome, detail: &'static str| {
        record(move || Decision {
            pass: "factory_inline",
            function: None,
            node: Some(node),
            subject: Subject::Inline,
            outcome,
            detail: detail.into(),
        });
    };
    if call.args.len() < factory.arity {
        file(
            Outcome::Declined(Blocker::CalleeIsNotAFactory),
            "the call supplies fewer arguments than the callee takes",
        );
        return false;
    }
    // The caller's arguments are duplicated once per parameter read, so they
    // must be safe to duplicate — and safe to drop, for a parameter the
    // allocation never reads.
    if !call.args.iter().all(HirExpr::is_pure_arith_leaf) {
        file(
            Outcome::Declined(Blocker::ArgumentNotDuplicable),
            "an argument is not a pure leaf, so a parameter read twice would evaluate it twice",
        );
        return false;
    }
    file(
        Outcome::Applied(Reason::NonRetainingAndCallerDominated),
        "the allocation is now the caller's, where the escape pass decides its tier",
    );
    let spliced = splice_expr(&factory.alloc, &mut PositionalArgs::new(&call.args), ids);
    // `splice_expr` minted a fresh id for the root; adopt it rather than
    // leaving the call's own id on an allocation node.
    expr.id = spliced.id;
    expr.kind = spliced.kind;
    true
}
