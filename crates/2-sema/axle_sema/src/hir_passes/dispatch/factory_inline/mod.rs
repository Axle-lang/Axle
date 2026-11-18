//! Factory inlining at the binding site — a pre-check transform that turns an
//! allocation the escape analysis cannot see into one it already handles.
//!
//! `escape_promote` is intra-procedural and cannot look through `let a = make(i)` —
//! inside `make` the allocation *is* returned, an escape there, so it stays
//! `HeapAlloc`: a `malloc` and a `free` per call.
//!
//! Entry: the pre-check HIR. Exit: [`run`] rewrites each eligible `let x =
//! f(pure args)` into the allocation `f` returns, so the spliced `new C(...)`
//! is a site `ctor_inline` then opens and `escape_promote` promotes.
//!
//! What the caller gets is then its **own** verdict, not the factory's:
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
//! ([`HirExpr::is_pure_arith_leaf`], the predicate `ctor_inline` and
//! `inline_trivial` both gate on). The call's own arguments must be pure for
//! the same duplication reason, and it must supply at least the callee's arity.
//!
//! A body of that shape **cannot call anything** — `is_pure_arith_leaf`
//! excludes `Call` — so the pass is structurally non-recursive: no cycle to
//! refuse, no bottom-up order to compute.
//!
//! The splice itself is [`axle_hir::splice_expr`] over the shared
//! [`PositionalArgs`], in `axle_hir` rather than the kernel because it names
//! [`HirExpr`].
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
/// in the program.
///
/// Past that point the function *is* a returned allocation, so each remaining
/// refusal names a premise a reader can supply, and each is filed against the
/// function: that is what they would have to change, and `axle_why fn:<name>`
/// matches on either anchor.
fn returned_allocation(f: &HirFunction) -> Option<&HirExpr> {
    if !f.may_be_spliced_into_call_site() {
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

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::visitor::{walk_hir_expr, HirVisit};
    use axle_hir::{
        HirAllocation, HirBlock, HirCallExpr, HirNodeId, HirParameter, HirVariableDecl, LocalId,
        ParamId, TypeId,
    };

    use super::*;

    /// The class every factory fixture allocates.
    const NODE_CLASS: &str =
        "class Node { pub(file) v : i32; constructor(v : i32) { self.v = v; } }";

    /// A body with a `let` is not a pure leaf, so a call to it is never a pure
    /// argument of a factory call.
    const OPAQUE_COMPUTE: &str = "fn compute(x : i32) : i32 { let y : i32 = x + 1; return y; }";

    /// The initialiser of the first `let` in `function`'s body.
    fn first_let_init<'p>(program: &'p HirProgram, function: &str) -> &'p HirExpr {
        crate::tests::user_fn(program, function)
            .body
            .stmts
            .iter()
            .find_map(|s| match &s.kind {
                HirStmtKind::VariableDecl(d) => d.init.as_ref(),
                _ => None,
            })
            .expect("the function binds a value with let")
    }

    /// The name of every function a call in `function`'s body reaches.
    fn call_names_in(program: &HirProgram, function: &str) -> Vec<String> {
        struct Calls<'p> {
            program: &'p HirProgram,
            names: Vec<String>,
        }
        impl HirVisit for Calls<'_> {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Call(call) = &e.kind {
                    if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                        self.names.push(self.program.function(fid).name.clone());
                    }
                }
                walk_hir_expr(self, e);
            }
        }
        let mut calls = Calls {
            program,
            names: Vec::new(),
        };
        calls.visit_block(&crate::tests::user_fn(program, function).body);
        calls.names
    }

    /// The positive twin of the declines below: a factory returning `new Node(i)`
    /// bound by `let` is replaced by the allocation itself.
    #[test]
    fn test_pipeline_factory_call_is_spliced_into_its_let_binding() {
        let source = format!(
            "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let init = first_let_init(&program, "main");
        assert!(
            matches!(
                init.kind,
                HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
            ),
            "the binding allocates where the call stood"
        );
    }

    /// `@inline(never)` is the author's veto on opening the body at a call
    /// site, so a factory carrying it keeps its call.
    #[test]
    fn test_pipeline_factory_declared_inline_never_is_not_spliced() {
        let source = format!(
            "{NODE_CLASS}
@inline(never)
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert!(
            matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
            "a factory refused inlining keeps its call"
        );
    }

    /// The caller's argument becomes the allocation's own argument, so the
    /// spliced object is the one the call would have built.
    #[test]
    fn test_pipeline_factory_argument_reaches_the_spliced_allocation() {
        let source = format!(
            "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(7); return n.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let arg = match &first_let_init(&program, "main").kind {
            HirExprKind::HeapAlloc(a) | HirExprKind::StackAlloc(a) => a.args.first(),
            _ => None,
        }
        .expect("the binding is an allocation with one argument");
        assert_eq!(
            arg.as_int_literal(),
            Some(7),
            "the caller's argument is substituted for the factory's parameter"
        );
    }

    /// A call among the caller's arguments would run once per parameter read
    /// after the splice, so the call stays a call.
    #[test]
    fn test_pipeline_factory_call_with_a_call_argument_is_not_spliced() {
        let source = format!(
            "{NODE_CLASS}
{OPAQUE_COMPUTE}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let n : Node = make(compute(3)); return n.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert!(
            matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
            "the binding keeps the factory call"
        );
        assert!(
            call_names_in(&program, "main").iter().any(|c| c == "make"),
            "the factory is still called"
        );
    }

    /// A factory with a `let` ahead of its `return` is more than one statement,
    /// so it is not the single returned allocation the splice reads.
    #[test]
    fn test_pipeline_factory_with_a_let_in_its_body_is_not_spliced() {
        let source = format!(
            "{NODE_CLASS}
fn make(i : i32) : Node {{ let k : i32 = i; return new Node(k); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert!(
            matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
            "a factory with a let in its body keeps its call"
        );
    }

    /// The allocation the factory returns reads a call, which the splice would
    /// duplicate into the caller: the factory is not a factory.
    #[test]
    fn test_pipeline_factory_whose_allocation_reads_a_call_is_not_spliced() {
        let source = format!(
            "{NODE_CLASS}
{OPAQUE_COMPUTE}
fn make(i : i32) : Node {{ return new Node(compute(i)); }}
fn main() : i32 {{ let n : Node = make(3); return n.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert!(
            matches!(first_let_init(&program, "main").kind, HirExprKind::Call(_)),
            "an allocation over a call argument is not spliced"
        );
    }

    /// A factory call that is not the initialiser of a `let` is never spliced:
    /// the splice only rewrites a binding, so the call remains.
    #[test]
    fn test_pipeline_factory_call_outside_a_let_stays_a_call() {
        let source = format!(
            "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ return make(4).v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        assert!(
            call_names_in(&program, "main").iter().any(|c| c == "make"),
            "a factory call outside a let binding is not spliced"
        );
    }

    /// `fn make(p : Node) : Node { return new Node(); }`, with the parameter's
    /// convention the one thing that varies.
    fn factory_taking_a_node(ownership: OwnershipKind) -> HirFunction {
        let node = TypeId::new(0);
        let alloc = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::heap_owned_class(node),
            HirExprKind::HeapAlloc(HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: node,
                args: Vec::new(),
                strategy: Default::default(),
                unwind: Default::default(),
            }),
        );
        HirFunction {
            name: "make".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: HirType::heap_owned_class(node),
                ownership,
                span: Span::dummy(),
                ..Default::default()
            }],
            return_type: HirType::heap_owned_class(node),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(alloc)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// An `own` parameter moves its argument into the callee; splicing would
    /// put that move in the caller's scope, so the factory is refused.
    #[test]
    fn test_factory_with_an_own_parameter_is_refused() {
        let factory = factory_taking_a_node(OwnershipKind::Owned);
        assert!(
            returned_allocation(&factory).is_none(),
            "an own parameter moves in the caller's scope"
        );
    }

    /// The borrowed twin of the refusal above: the same factory is accepted,
    /// so the refusal turns on the convention and nothing else.
    #[test]
    fn test_factory_with_a_borrowed_parameter_is_accepted() {
        let factory = factory_taking_a_node(OwnershipKind::Borrowed);
        assert!(
            returned_allocation(&factory).is_some(),
            "a borrowed parameter moves nothing"
        );
    }

    /// A factory's allocation is owned by the caller only when its type says
    /// so; a factory whose return is typed otherwise is not spliced.
    #[test]
    fn test_factory_returning_a_non_owned_allocation_is_refused() {
        let mut factory = factory_taking_a_node(OwnershipKind::Borrowed);
        if let HirStmtKind::Return(Some(alloc)) = &mut factory.body.stmts[0].kind {
            alloc.ty = HirType::I32;
        }
        assert!(
            returned_allocation(&factory).is_none(),
            "an allocation the caller does not own is not a factory"
        );
    }

    /// A call supplying fewer arguments than the factory takes would leave the
    /// factory's parameter unsubstituted in the caller, so the binding keeps
    /// its call.
    #[test]
    fn test_run_factory_call_with_too_few_arguments_is_not_spliced() {
        let node = TypeId::new(0);
        let mut program = HirProgram::new();
        let mut factory = factory_taking_a_node(OwnershipKind::Borrowed);
        factory.id = FunctionId::new(0);
        program.functions.push(factory);
        let call = HirExpr::new(
            HirNodeId::new(5),
            Span::dummy(),
            HirType::heap_owned_class(node),
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        );
        let bind = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "n".into(),
                ty: HirType::heap_owned_class(node),
                init: Some(call),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        program.functions.push(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: HirBlock::new(vec![bind], Span::dummy()),
            ..Default::default()
        });
        run(&mut program);
        let HirStmtKind::VariableDecl(decl) = &program.functions[1].body.stmts[0].kind else {
            panic!("main keeps its binding");
        };
        let init = decl
            .init
            .as_ref()
            .expect("the binding keeps its initialiser");
        assert!(
            matches!(init.kind, HirExprKind::Call(_)),
            "an under-supplied factory call is not spliced"
        );
    }

    /// Each `let` bound to a factory call is spliced, not only the first one a
    /// body holds.
    #[test]
    fn test_pipeline_two_factory_bindings_in_one_body_are_both_spliced() {
        let source = format!(
            "{NODE_CLASS}
fn make(i : i32) : Node {{ return new Node(i); }}
fn main() : i32 {{ let a : Node = make(1); let b : Node = make(2); return a.v + b.v; }}"
        );
        let program = crate::tests::analyze_code(&source).expect("the fixture compiles");
        let inits: Vec<&HirExpr> = crate::tests::user_fn(&program, "main")
            .body
            .stmts
            .iter()
            .filter_map(|s| match &s.kind {
                HirStmtKind::VariableDecl(d) => d.init.as_ref(),
                _ => None,
            })
            .collect();
        assert_eq!(inits.len(), 2, "both bindings are kept");
        assert!(
            inits.iter().all(|e| matches!(
                e.kind,
                HirExprKind::HeapAlloc(_) | HirExprKind::StackAlloc(_) | HirExprKind::ArenaAlloc(_)
            )),
            "every binding is spliced into its allocation"
        );
    }
}
