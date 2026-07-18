//! Direct-call graph + recursion detection for the inline decision.
//!
//! Entry: a whole [`HirProgram`]. Exit: the set of functions that lie on
//! a **direct-call cycle** (self-recursive, or mutually recursive through
//! concrete `call` edges).
//!
//! Why it exists: `alwaysinline` on a function that is part of a static
//! call cycle is a hard LLVM error ("alwaysinline function could not be
//! inlined"). [`super::inline_decision`] must therefore refuse `Always`
//! for any function in such a cycle. This module builds the graph out of
//! only the edges LLVM emits as concrete `call` instructions —
//! `Function`, resolved `Method`, `Constructor`, and a `new` allocation's
//! ctor edge — and returns the cycle members. Indirect targets
//! (`TraitMethod` = vtable, `Lambda` / `Import` = function pointer /
//! cross-module, builtins = intrinsics) are never `alwaysinline` call
//! sites, so they cannot trigger the error and are omitted (mirrors the
//! call-edge resolution in [`super::may_throw`]).

use axle_hir::naming::ctor_of;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirTypeDef};
use axle_sema_kernel::dataflow;
use std::collections::{HashMap, HashSet};

/// The functions that lie on a direct-call cycle. A function in this set
/// must never be stamped [`axle_hir::InlineHint::Always`].
///
/// This is the domain half: build the Axle call graph (walk each body,
/// resolve every concrete `call` target to a `FunctionId`, index it as an
/// adjacency edge). The cycle search itself is language-agnostic graph
/// mechanism, delegated to [`dataflow::nodes_on_cycle`] — codegen's
/// recursion guard is expressed as "which nodes lie on a cycle", not
/// re-rolled here.
pub(super) fn recursive_functions(program: &HirProgram) -> HashSet<FunctionId> {
    let ctor_lookup = build_ctor_lookup(program);

    // Node index ↔ FunctionId. Ids are minted densely by `push_function`,
    // but the map is explicit so a sparse table can never misalign the
    // adjacency lists (kernel edges are node indices `< functions.len()`).
    let index_of: HashMap<FunctionId, usize> = program
        .functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.id, i))
        .collect();

    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); program.functions.len()];
    for (i, f) in program.functions.iter().enumerate() {
        let mut scanner = EdgeScanner {
            program,
            ctor_lookup: &ctor_lookup,
            callees: HashSet::new(),
        };
        walk_hir_block(&mut scanner, &f.body);
        for callee in scanner.callees {
            if let Some(&j) = index_of.get(&callee) {
                adjacency[i].push(j);
            }
        }
    }

    dataflow::nodes_on_cycle(&adjacency)
        .into_iter()
        .map(|i| program.functions[i].id)
        .collect()
}

/// Class `TypeId` → its ctor `FunctionId`, in one pass over `functions`
/// (name index) then one over `types`. Mirrors `may_throw::compute` so a
/// `new Foo` / `Constructor(Foo)` edge is resolved in O(1).
fn build_ctor_lookup(program: &HirProgram) -> HashMap<axle_hir::TypeId, FunctionId> {
    let fn_by_name: HashMap<&str, FunctionId> = program
        .functions
        .iter()
        .map(|f| (f.name.as_str(), f.id))
        .collect();
    program
        .types
        .iter()
        .filter_map(|(class_id, def)| match def {
            HirTypeDef::Class { name, .. } | HirTypeDef::Exception { name, .. } => fn_by_name
                .get(ctor_of(name).as_str())
                .map(|ctor_fid| (*class_id, *ctor_fid)),
            HirTypeDef::Struct { .. }
            | HirTypeDef::Trait { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        })
        .collect()
}

/// One body walk collecting the concrete `call`-edge callee ids. Only
/// `visit_expr` is overridden — the default `visit_stmt` already descends
/// into statement expressions, so every call in the body is seen.
struct EdgeScanner<'a> {
    program: &'a HirProgram,
    ctor_lookup: &'a HashMap<axle_hir::TypeId, FunctionId>,
    callees: HashSet<FunctionId>,
}

impl<'a> HirVisit for EdgeScanner<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        // `new Foo(args)` lowers to an allocation expression, not a
        // `Constructor` call target, so the ctor edge is recovered from
        // the allocation's type (lock-step set in `allocation_ctor_type`).
        if let Some(ty) = expr.allocation_ctor_type() {
            if let Some(fid) = self.ctor_lookup.get(&ty) {
                self.callees.insert(*fid);
            }
        }
        if let HirExprKind::Call(call) = &expr.kind {
            match &call.target {
                HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
                    if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                        self.callees.insert(fid);
                    }
                }
                HirCallTarget::Constructor(tid) => {
                    if let Some(fid) = self.ctor_lookup.get(tid) {
                        self.callees.insert(*fid);
                    }
                }
                // Indirect / intrinsic targets: never an `alwaysinline`
                // call site, so they cannot trigger the recursion error.
                HirCallTarget::TraitMethod { .. }
                | HirCallTarget::Builtin(_)
                | HirCallTarget::VectorBuiltin { .. }
                | HirCallTarget::Indirect(_)
                | HirCallTarget::Import(_) => {}
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        HirBlock, HirCallExpr, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };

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
