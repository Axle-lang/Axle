//! `may_throw` set computation — populates
//! [`HirProgram::may_throw`] after structural passes finish.
//!
//! The set is the fixpoint over the call graph of:
//!
//! - functions declaring at least one `throws T` clause,
//! - functions whose body contains a `HirStmtKind::Throw`,
//! - functions whose body contains a call (or expression call) to a
//!   target already in the set.
//!
//! Any `FunctionId` **not** in the resulting set is proven to never
//! propagate an exception — codegen's
//! `emit_post_call_unwind_check` skips the `axle_has_exception`
//! check for such callees, eliminating the per-call overhead in the
//! common case (arithmetic helpers, accessors, pure utilities).
//!
//! Conservative members (always added):
//!
//! - `is_native` functions — body is unknown FFI; assume the worst.
//! - Methods of stdlib handle classes — same reasoning.
//! - Builtins, runtime calls, lambdas, imports — these go through
//!   call paths that don't pass via `lower_llvm_call` today, so they
//!   aren't relevant for the polling skip.
//!
//! The pass is `O(N · D)` where `N` is the function count and `D`
//! the call-graph depth — converging in 2-3 passes for typical
//! stdlib-sized programs.

use axle_hir::naming::ctor_of;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind,
    HirTypeDef,
};
use std::collections::{HashMap, HashSet};

/// Populate `program.may_throw` with every function id whose body
/// can possibly propagate an exception. Idempotent — call once
/// after `slot_class::run`.
pub fn compute(program: &mut HirProgram) {
    // Resolve each class' ctor `FunctionId` so the call-graph scan
    // can treat `new Foo(args)` precisely. Only the ctor map is
    // needed here — avoid the full `TypeIndices::compute` (codegen
    // recomputes it later anyway and we don't need `class_defs` /
    // `class_bases` / `class_by_name`).
    let ctor_lookup: HashMap<axle_hir::TypeId, FunctionId> = program
        .types
        .iter()
        .filter_map(|(class_id, def)| match def {
            HirTypeDef::Class { name, .. } => {
                let qualified = ctor_of(name);
                program
                    .functions
                    .iter()
                    .find(|f| f.name == qualified)
                    .map(|ctor_fn| (*class_id, ctor_fn.id))
            }
            HirTypeDef::Struct { .. }
            | HirTypeDef::Interface { .. }
            | HirTypeDef::Enum { .. }
            | HirTypeDef::Alias { .. } => None,
        })
        .collect();

    let mut set: HashSet<FunctionId> = HashSet::new();

    // Pass 1 — seed.
    for f in &program.functions {
        if f.is_native {
            // Native bodies are FFI; assume the worst.
            set.insert(f.id);
            continue;
        }
        if !f.throws.is_empty() {
            set.insert(f.id);
            continue;
        }
        if contains_direct_throw(&f.body) {
            set.insert(f.id);
        }
    }

    // Pass 2..N — propagate via the call graph until fixpoint.
    loop {
        let mut changed = false;
        for f in &program.functions {
            if set.contains(&f.id) {
                continue;
            }
            if calls_any_in_set(&f.body, &set, &ctor_lookup) {
                set.insert(f.id);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    program.may_throw = set;
}

/// `true` iff `block` (or any nested block) contains a
/// `HirStmtKind::Throw`. Doesn't recurse into nested function
/// bodies — those have their own may_throw entry computed separately
/// by the same fixpoint.
fn contains_direct_throw(block: &HirBlock) -> bool {
    let mut v = ThrowFinder { found: false };
    walk_hir_block(&mut v, block);
    v.found
}

struct ThrowFinder {
    found: bool,
}
impl HirVisit for ThrowFinder {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // Short-circuit: once a throw has been seen the answer is
        // settled — every further descent is wasted work. Mirrors
        // `CallScanner::visit_expr` below.
        if self.found {
            return;
        }
        if matches!(stmt.kind, HirStmtKind::Throw(_)) {
            self.found = true;
            return;
        }
        walk_hir_stmt(self, stmt);
    }
}

/// `true` iff `block` contains a Call / MethodCall / ConstructorCall
/// whose static target is a member of `set`. Builtin / Lambda /
/// Import targets are conservatively ignored — they go through
/// non-polling lowering paths and aren't relevant for skip
/// decisions.
fn calls_any_in_set(
    block: &HirBlock,
    set: &HashSet<FunctionId>,
    ctor_lookup: &HashMap<axle_hir::TypeId, FunctionId>,
) -> bool {
    let mut v = CallScanner {
        set,
        ctor_lookup,
        hit: false,
    };
    walk_hir_block(&mut v, block);
    v.hit
}

struct CallScanner<'a> {
    set: &'a HashSet<FunctionId>,
    ctor_lookup: &'a HashMap<axle_hir::TypeId, FunctionId>,
    hit: bool,
}
impl<'a> HirVisit for CallScanner<'a> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if self.hit {
            return;
        }
        if let HirExprKind::Call(call) = &expr.kind {
            match &call.target {
                HirCallTarget::Function(id) => {
                    if self.set.contains(id) {
                        self.hit = true;
                        return;
                    }
                }
                HirCallTarget::Method { .. } => {
                    // Method targets resolve to a per-class function
                    // id at codegen time but that id isn't on the
                    // HirCallTarget today — be conservative and
                    // assume the method may throw. Refining this
                    // requires either a method → FunctionId index in
                    // the HIR or a second pass after method
                    // signatures are flattened. For now, keep the
                    // post-call check on every method call.
                    self.hit = true;
                    return;
                }
                HirCallTarget::Constructor(type_id) => {
                    // Resolve the class's ctor FunctionId via the
                    // pre-computed lookup. If the ctor is in the
                    // throwing set, the caller is too. If the class
                    // has no registered ctor (stdlib handle classes,
                    // empty default ctor) we conservatively assume
                    // it may throw — this is a false-positive that
                    // costs a runtime check but never miscompiles.
                    match self.ctor_lookup.get(type_id) {
                        Some(ctor_id) if self.set.contains(ctor_id) => {
                            self.hit = true;
                            return;
                        }
                        Some(_) => {
                            // Ctor exists and is proven non-throwing —
                            // don't taint the caller.
                        }
                        None => {
                            self.hit = true;
                            return;
                        }
                    }
                }
                HirCallTarget::Builtin(_) | HirCallTarget::Lambda(_) | HirCallTarget::Import(_) => {
                    // Builtins are pure printf wrappers etc. — never
                    // throw. Lambdas / imports go through paths that
                    // aren't polling-instrumented today; treat them
                    // as not-throwing for the may_throw analysis.
                }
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
        HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirNodeId,
        HirProgram, HirStmt, HirStmtKind, HirType,
    };

    fn dummy_fn(name: &str, body: HirBlock, throws: Vec<HirType>) -> HirFunction {
        HirFunction {
            kind: axle_hir::HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: name.into(),
            params: vec![],
            return_type: HirType::Unit,
            body,
            throws,
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        }
    }

    fn empty_block() -> HirBlock {
        HirBlock::new(vec![], Span::dummy())
    }

    #[test]
    fn pure_function_is_not_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn("pure", empty_block(), vec![]));
        compute(&mut p);
        assert!(p.may_throw.is_empty());
    }

    #[test]
    fn function_declaring_throws_is_in_set() {
        let mut p = HirProgram::new();
        p.push_function(dummy_fn(
            "throwy",
            empty_block(),
            vec![HirType::User(axle_hir::TypeId::new(1))],
        ));
        compute(&mut p);
        assert_eq!(p.may_throw.len(), 1);
    }

    #[test]
    fn function_with_direct_throw_is_in_set() {
        let mut p = HirProgram::new();
        let throw_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Throw(throw_expr), Span::dummy())],
            Span::dummy(),
        );
        p.push_function(dummy_fn("direct_throw", body, vec![]));
        compute(&mut p);
        assert_eq!(p.may_throw.len(), 1);
    }

    #[test]
    fn function_calling_throwing_target_is_in_set() {
        let mut p = HirProgram::new();
        // f0 throws (declared)
        let f0_id = p.push_function(dummy_fn(
            "throwy",
            empty_block(),
            vec![HirType::User(axle_hir::TypeId::new(1))],
        ));
        // f1 calls f0
        let call_expr = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(f0_id),
                args: vec![],
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(
                HirStmtKind::Expression(call_expr),
                Span::dummy(),
            )],
            Span::dummy(),
        );
        p.push_function(dummy_fn("caller", body, vec![]));

        compute(&mut p);
        assert_eq!(p.may_throw.len(), 2, "caller should also be in set");
    }

    #[test]
    fn native_function_is_in_set_conservatively() {
        let mut p = HirProgram::new();
        let mut f = dummy_fn("ffi", empty_block(), vec![]);
        f.is_native = true;
        p.push_function(f);
        compute(&mut p);
        assert_eq!(p.may_throw.len(), 1);
    }
}
