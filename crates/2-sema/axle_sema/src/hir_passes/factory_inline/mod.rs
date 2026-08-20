//! Factory inlining at the binding site — a pre-check transform that turns an
//! allocation the escape analysis cannot see into one it already handles.
//!
//! ## Why it exists
//!
//! `escape_promote` is intra-procedural. It promotes `let a = new Node(i)` to
//! the stack the moment it proves the object does not escape, and it never
//! sees `let a = make(i)` — the allocation lives in `make`, where it *does*
//! escape (it is returned), so it stays a heap allocation with a `malloc` and
//! a `free` per iteration.
//!
//! Measured on twenty million iterations of `let a = make(i)` against the same
//! loop written inline: **362 ms against 3 ms at `-O1`, 370 ms against 5 ms at
//! `-O0`**. LLVM closes the gap at `-O2` by inlining `make` itself and then
//! removing the pair — which is exactly why the gap is invisible unless it is
//! measured at the levels people build at.
//!
//! Splicing the factory's allocation into the binding rewrites
//! `let a = make(i)` into `let a = new Node(i)` — the intra-procedural shape
//! `escape_promote` already solves. No new promotion analysis, no IPO clone.
//!
//! ## Placement
//!
//! Pre-check, **before** `ctor_inline` (so a spliced `new C(...)` is a site
//! `ctor_inline` can then open in turn) and therefore before `escape_promote`.
//! It must not sit in the post-check half where `inline_trivial` lives: an
//! allocation exposed after the escape pass is invisible to it.
//!
//! ## Why a pre-check inline is admissible here
//!
//! The rule the split rests on is that inlining must follow the safety walkers,
//! because a substituted body can surface consume / borrow patterns the `Call`
//! never exposed — and then `ownership::check` reports on shapes the user did
//! not write. `ctor_inline` is pre-check anyway, and its licence is that it
//! invents **no new ownership edge**: `new C(...)` already means the container
//! owns its children.
//!
//! This pass claims the same licence, and the gate is what makes the claim
//! true. `let a = make(i)` where `make` returns `HeapOwned<Node>` already says
//! the caller becomes the sole owner of a fresh object; the splice makes the
//! allocation site visible without changing who owns what.
//!
//! **The condition that licence actually rests on is the refusal of an `own`
//! parameter.** A callee that consumes an argument moves the consumption into
//! the caller's scope when its body is spliced, and `ownership::check` would
//! then see a move the user never wrote — a diagnostic that appears or
//! disappears with the optimisation level. Every other gate condition below is
//! there to keep the pass small; that one is there to keep it sound.
//!
//! ## Tight gate
//!
//! Only a `let x = f(pure args);` site whose callee `f`:
//!
//! - has a body that is exactly `return <heap allocation>` — **no `let`**, so
//!   there is no `LocalId` to renumber into the caller's frame (whose `locals`
//!   carries holes, making any `max + 1` scheme alias a live induction);
//! - returns that allocation by value as `HeapOwned<T>`, never a borrow;
//! - takes no `own` parameter (above);
//! - allocates with pure arguments, so a parameter read twice duplicates an
//!   expression that is safe to duplicate — the same predicate `ctor_inline`
//!   and `inline_trivial` gate on;
//! - is not native, not `async`, and not a `carried_body` stdlib generic
//!   (whose drop statements were placed against the un-spliced shape at stdlib
//!   build time).
//!
//! A body of that shape cannot call anything: `is_pure_arith_leaf` excludes
//! `Call`, so the allocation's arguments hold none, and the body holds nothing
//! else. The pass is therefore **structurally non-recursive** — there is no
//! call graph to walk and no cycle to refuse, for the same reason
//! `inline_trivial` needs neither.
//!
//! The un-inlined `f` stays in the program: a call in any other position still
//! reaches it.

use std::collections::HashMap;

use axle_common::lang::OwnershipKind;
use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::Reason;
use axle_hir::{
    splice_expr, FunctionId, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt,
    HirStmtKind, HirType, NodeIdAllocator, PositionalArgs,
};

/// Splice every eligible factory call bound by a `let` into the allocation it
/// would have returned.
pub(super) fn run(program: &mut HirProgram) {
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
fn returned_allocation(f: &HirFunction) -> Option<&HirExpr> {
    if f.is_native || f.is_async || f.carried_body {
        return None;
    }
    // An `own` parameter is the one refusal the admissibility argument rests
    // on — see the module doc. Filed against the *function*, since that is
    // what the reader would have to change, and `axle_why fn:<name>` matches
    // on either anchor.
    if f.params.iter().any(|p| p.ownership == OwnershipKind::Owned) {
        let fid = f.id;
        record(move || {
            Decision {
            pass: "factory_inline",
            function: Some(fid),
            node: None,
            subject: Subject::Inline,
            outcome: Outcome::Declined(Blocker::ParameterOwnsItsArgument),
            detail: "splicing the body would move the consumption into the                      caller's scope, where the user never wrote it"
                .into(),
        }
        });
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
    // The value must be owned by the caller after the call. A borrow would
    // mean the caller does *not* become the owner, and splicing the allocation
    // into its frame would invent exactly the ownership edge this pass claims
    // not to invent.
    if !matches!(expr.ty, HirType::HeapOwned(_)) {
        return None;
    }
    let HirExprKind::HeapAlloc(alloc) = &expr.kind else {
        return None;
    };
    if !alloc.args.iter().all(HirExpr::is_pure_arith_leaf) {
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
/// One hook, filed where the verdict lands rather than at each early return:
/// a reader asking `axle_why` why their factory call is still a call gets the
/// premise that was missing, and a site this pass never had an opinion about
/// (a call to something that is not a function, or not a factory at all) files
/// nothing — reporting the absence of an opportunity as a refusal would bury
/// the refusals someone asked for.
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
    let node = expr.id;
    let Some(factory) = factories.get(&fid) else {
        // The callee is a function this pass looked at and did not admit —
        // a real refusal, and the one a reader is most likely asking about.
        record(move || Decision {
            pass: "factory_inline",
            function: None,
            node: Some(node),
            subject: Subject::Inline,
            outcome: Outcome::Declined(Blocker::CalleeIsNotAFactory),
            detail: format!("callee #{} is not a single returned allocation", fid.0),
        });
        return false;
    };
    if call.args.len() < factory.arity {
        record(move || Decision {
            pass: "factory_inline",
            function: None,
            node: Some(node),
            subject: Subject::Inline,
            outcome: Outcome::Declined(Blocker::CalleeIsNotAFactory),
            detail: "the call supplies fewer arguments than the callee takes".into(),
        });
        return false;
    }
    // The caller's arguments are duplicated once per parameter read, so they
    // must be safe to duplicate — and safe to drop, for a parameter the
    // allocation never reads.
    if !call.args.iter().all(HirExpr::is_pure_arith_leaf) {
        record(move || {
            Decision {
            pass: "factory_inline",
            function: None,
            node: Some(node),
            subject: Subject::Inline,
            outcome: Outcome::Declined(Blocker::ArgumentNotDuplicable),
            detail: "an argument is not a pure leaf, so substituting it into                      every parameter read would evaluate it more than once"
                .into(),
        }
        });
        return false;
    }
    record(move || {
        Decision {
        pass: "factory_inline",
        function: None,
        node: Some(node),
        subject: Subject::Inline,
        outcome: Outcome::Applied(Reason::NonRetainingAndCallerDominated),
        detail: "the returned allocation now belongs to the caller's frame,                  where the escape pass decides its tier"
            .into(),
    }
    });
    let spliced = splice_expr(&factory.alloc, &mut PositionalArgs::new(&call.args), ids);
    // `splice_expr` minted a fresh id for the root; adopt it rather than
    // leaving the call's own id on an allocation node.
    expr.id = spliced.id;
    expr.kind = spliced.kind;
    true
}
