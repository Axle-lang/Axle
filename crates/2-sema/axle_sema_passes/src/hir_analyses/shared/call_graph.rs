//! Direct-call graph + recursion detection, for every pass that asks for
//! `alwaysinline`: the inline decision, and the CPU-level copies that demand a
//! fold into a loop.
//!
//! Entry: a whole [`HirProgram`]. Exit: the set of functions that lie on
//! a **direct-call cycle** (self-recursive, or mutually recursive through
//! concrete `call` edges).
//!
//! Why it exists: `alwaysinline` on a function that is part of a static
//! call cycle is a hard LLVM error ("alwaysinline function could not be
//! inlined"). [`crate::hir_analyses::inline_decision`] must therefore refuse `Always`
//! for any function in such a cycle. This module builds the graph out of
//! only the edges LLVM emits as concrete `call` instructions —
//! `Function`, resolved `Method`, `Constructor`, and a `new` allocation's
//! ctor edge — and returns the cycle members. Indirect targets
//! (`TraitMethod` = vtable, `Lambda` / `Import` = function pointer /
//! cross-module, builtins = intrinsics) are never `alwaysinline` call
//! sites, so they cannot trigger the error and are omitted (mirrors the
//! call-edge resolution in [`crate::hir_analyses::may_throw`]).

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::program::HirProgram;

use axle_sema_facts::call::from_hir;
use axle_sema_kernel::dataflow;

/// The functions that lie on a direct-call cycle. A function in this set
/// must never be stamped [`axle_hir_core::verdict::InlineHint::Always`].
///
/// This is the domain half: build the Axle call graph (walk each body,
/// resolve every concrete `call` target to a `FunctionId`, index it as an
/// adjacency edge). The cycle search itself is language-agnostic graph
/// mechanism, delegated to [`dataflow::nodes_on_cycle`] — codegen's
/// recursion guard is expressed as "which nodes lie on a cycle", not
/// re-rolled here.
pub(crate) fn recursive_functions(program: &HirProgram) -> HashSet<FunctionId> {
    // The graph is the kernel's: it mints every node, validates every id that
    // enters an edge, and refuses a bad one without modifying itself. What is
    // written here is only the translation R-09 keeps on the Axle side.
    //
    // A refused edge would be a call the cycle search never sees, which reads
    // exactly like a function that is not recursive — so the build result is
    // propagated rather than defaulted. `None` means "could not answer", and
    // the caller keeps whatever it does for an unanswered question.
    let sites = match from_hir::build(
        program,
        from_hir::EdgeSemantics::EverySite,
        from_hir::TraitPolicy::Opaque,
    ) {
        Ok(sites) => sites,
        Err(_) => {
            // An empty set says "nothing is recursive", and this set gates
            // `alwaysinline`: `inline_decision` would stamp `Always` on a
            // function that is part of a static call cycle, which is a hard
            // LLVM error rather than a missed optimisation.
            //
            // Every function is reported recursive instead. That forfeits
            // inlining program-wide, which is the direction a lost graph must
            // fail in.
            return program.functions.iter().map(|f| f.id).collect();
        }
    };

    // `succ()` and `nodes()` are the kernel's own accessors: no wrapper sits
    // between this pass and the graph it reasons about.
    dataflow::nodes_on_cycle(&sites.graph.succ())
        .into_iter()
        .filter_map(|i| sites.graph.nodes().get(i).copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    /// Build a free function whose body is `return <call to `callee`>;`
    /// (or a bare `return 0;` when `callee` is `None`).
    fn func(id: u32, callee: Option<u32>) -> HirFunction {
        let ret = match callee {
            Some(c) => HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                HirExprKind::Call(HirCallExpr {
                    target: HirCallTarget::Function(FunctionId::new(c)),
                    args: vec![],
                    callee_span: Span::dummy(),
                    effect: Default::default(),
                }),
            ),
            None => HirExpr::new(
                HirNodeId::new(0),
                Span::dummy(),
                HirType::I64,
                HirExprKind::IntLiteral(0),
            ),
        };
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Return(Some(ret)), Span::dummy())],
            Span::dummy(),
        );
        HirFunction {
            id: FunctionId::new(id),
            body,
            return_type: HirType::I64,
            ..Default::default()
        }
    }

    fn program_of(funcs: Vec<HirFunction>) -> HirProgram {
        let mut p = HirProgram::default();
        p.functions = funcs;
        p
    }

    #[test]
    fn test_recursive_functions_direct_self_call_is_flagged() {
        // f0 calls itself.
        let p = program_of(vec![func(0, Some(0))]);
        let rec = recursive_functions(&p);
        assert!(rec.contains(&FunctionId::new(0)));
    }

    #[test]
    fn test_recursive_functions_mutual_cycle_is_flagged() {
        // f0 → f1 → f0.
        let p = program_of(vec![func(0, Some(1)), func(1, Some(0))]);
        let rec = recursive_functions(&p);
        assert!(rec.contains(&FunctionId::new(0)));
        assert!(rec.contains(&FunctionId::new(1)));
    }

    #[test]
    fn test_recursive_functions_acyclic_chain_is_empty() {
        // f0 → f1 → f2 (leaf). None is on a cycle.
        let p = program_of(vec![func(0, Some(1)), func(1, Some(2)), func(2, None)]);
        let rec = recursive_functions(&p);
        assert!(rec.is_empty(), "an acyclic chain flags no function");
    }
}
