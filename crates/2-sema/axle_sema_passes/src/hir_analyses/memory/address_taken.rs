//! Address-taken function analysis — which functions are referenced
//! **other than as the callee of a direct call**.
//!
//! Entry: a whole [`HirProgram`] (after `trait_dispatch_rows` has filled the
//! dispatch table and machine lowering has made its resume functions). Exit:
//! [`HirProgram::address_taken`] — the set of [`FunctionId`]s codegen
//! must keep on the C calling convention.
//!
//! # Why it exists
//!
//! Codegen stamps LLVM `fastcc` on an `Internal`, non-address-taken free
//! function, symmetrically on the definition and every direct call site
//! (`functions/declare.rs` + `expr/calls.rs`).
//!
//! A calling-convention mismatch between a declaration and any of its callers
//! is UB, so a function reached through an edge codegen emits with `ccc` must
//! be excluded. Five such edges exist:
//!
//! - a **`trait_dispatch_rows` slot** — `expr/trait_dispatch.rs` selects the
//!   concrete body by the receiver's `__type_id` and calls it with `ccc`;
//! - a **teardown by run-time class** — a release calls it like a destructor, or
//!   hands its address to the runtime, with no call written in the HIR;
//! - a **`spawn` thunk** — the synthesised `__axle_spawn_thunk_*` calls
//!   its target with `ccc` (`concurrency/launch/thunk.rs`);
//! - a **machine resume** — registered as a function pointer with
//!   `axle_coro_create` and driven by the runtime with `ccc`
//!   (`concurrency/frame/coro_create.rs`);
//! - a **function value** — a bare named-function value (`let f = foo;`)
//!   or a lambda hoisted to a top-level function, both reached at a call
//!   site through the uniform fat-pointer ABI with `ccc`. A `FnValue` /
//!   `Closure` node names the referenced `FunctionId`.
//!
//! Every function that can flow into a fat function pointer is created by
//! exactly one `FnValue` / `Closure` node, so these edges are the complete
//! set of indirect references.
//!
//! The analysis is an over-approximation by construction: anything it lists
//! stays `ccc` (correct, merely unoptimised), and it never omits a live edge,
//! so the decl↔call symmetry codegen relies on cannot break.

use std::collections::HashSet;

use axle_hir_core::ids::FunctionId;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Compute [`HirProgram::address_taken`] and store it on the program.
///
/// Idempotent: a second run over an unchanged HIR yields the same set.
pub(crate) fn run(program: &mut HirProgram) {
    let taken = collect(program);
    program.set_address_taken(taken);
}

/// The union of the five indirect-reference edges: dispatch-row slot, teardown by
/// run-time class, spawn thunk target, machine resume, function value or closure.
///
/// The dispatch rows are read from `trait_dispatch_rows`, never derived again.
fn collect(program: &HirProgram) -> HashSet<FunctionId> {
    let mut scanner = SpawnScanner {
        program,
        taken: HashSet::new(),
    };

    // Dispatch-row slots: every concrete body a trait dispatch can select.
    for fids in program.trait_dispatch_rows.values() {
        scanner.taken.extend(fids.iter().copied());
    }

    scanner.taken.extend(program.class_teardown_fns.values());

    // Machine resume functions: after machine lowering the body IS the
    // coroutine machine, invoked only through the runtime's
    // `axle_coro_create` function pointer, never a direct call.
    for f in &program.functions {
        if f.is_machine() {
            scanner.taken.insert(f.id);
        }
    }

    // Spawn thunk targets: the thunk calls its captured target directly
    // with the C convention.
    for f in &program.functions {
        walk_hir_block(&mut scanner, &f.body);
    }

    scanner.taken
}

/// One body walk collecting each `spawn`ed call/constructor target. Only
/// `visit_expr` is overridden — the default descent visits every
/// sub-expression, so a `spawn` nested anywhere in the body is seen.
struct SpawnScanner<'a> {
    program: &'a HirProgram,
    taken: HashSet<FunctionId>,
}

impl SpawnScanner<'_> {
    /// Record the function a `spawn <inner>` dispatches to.
    ///
    /// Sema's spawn checks (E0710–E0713) constrain `inner` to a direct call or
    /// a `new Class(args)` allocation, so a `Function` / `Method` call resolves
    /// through the canonical resolver and a constructor through the
    /// allocation's class type.
    fn collect_spawn_target(&mut self, inner: &HirExpr) {
        if let HirExprKind::Call(call) = &inner.kind {
            if let Some(fid) = self.program.resolve_call_fid(&call.target) {
                self.taken.insert(fid);
            }
            return;
        }
        // `spawn new Class(args)` lowers to a `HeapAlloc`. The constructor is
        // the one sema resolved and stamped on the node: a by-class lookup
        // names only the first of an overloaded set.
        if let Some(fid) = inner.allocation_ctor_fid() {
            self.taken.insert(fid);
        }
    }
}

impl HirVisit for SpawnScanner<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        use HirExprKind as K;
        match &expr.kind {
            HirExprKind::Prefetch(_) => {}
            K::Spawn(spawn) => self.collect_spawn_target(&spawn.call),
            // A function materialised as a first-class value flows into a
            // fat function pointer and is invoked indirectly with `ccc`, so
            // it must stay off `fastcc`. `FnValue` names a bare/named
            // function; `Closure` names the hoisted lambda body.
            K::FnValue(fid) => {
                self.taken.insert(*fid);
            }
            K::Closure(c) => {
                self.taken.insert(c.fid);
            }
            // Every other expression takes no function's address. Enumerated with
            // NO wildcard: a miss here is UB — a `fastcc` decl reached by a `ccc`
            // indirect call — so a new function-reference-materialising variant must
            // break this build and force a conscious decision.
            K::IntLiteral(_)
            | K::LayoutQuery(_)
            | K::FloatLiteral(_)
            | K::BoolLiteral(_)
            | K::CharLiteral(_)
            | K::StringLiteral(_)
            | K::NullLiteral
            | K::Local(_)
            | K::Param(_)
            | K::Global(_)
            | K::SelfExpr
            | K::ScopedPath { .. }
            | K::Field(_)
            | K::SafeField(_)
            | K::Index(_)
            | K::Deref(_)
            | K::ArrayLen(_)
            | K::TupleAccess { .. }
            | K::Unary(_)
            | K::ArithBinary(_)
            | K::CmpBinary(_)
            | K::BitBinary(_)
            | K::LogicBinary(_)
            | K::RangeBinary(_)
            | K::Cast(_)
            | K::TypeCheck(_)
            | K::EnumCtor { .. }
            | K::Call(_)
            | K::StackAlloc(_)
            | K::ArenaAlloc(_)
            | K::HeapAlloc(_)
            | K::SharedAlloc(_)
            | K::NewArray(_)
            | K::StructInit(_)
            | K::ArrayInit(_)
            | K::HeapArrayInit { .. }
            | K::ArrayConcat { .. }
            | K::ArrayRepeat { .. }
            | K::TupleInit(_)
            | K::StringConcat { .. }
            | K::Block(_)
            | K::Ternary(_)
            | K::Match(_)
            | K::MatchType(_)
            | K::NullCoalesce(_)
            | K::Assign(_)
            | K::Compound(_)
            | K::IncDec(_)
            | K::AddrOf(_)
            | K::RefcountInc { .. }
            | K::RefcountDec { .. }
            | K::ShareOwned(_)
            | K::TryUnwrapShared(_)
            | K::Downgrade(_)
            | K::UpgradeWeak(_)
            | K::WeakDec(_)
            | K::Await(_)
            | K::HandleIsDone(_)
            | K::HandleIsAlive(_)
            | K::AwaitTimeout(_)
            | K::CoroCreate(_)
            | K::JoinCreate(_)
            | K::EnvCapture(_)
            | K::Error => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::MachineForm;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirSpawn};
    use axle_hir::program::{HirFunction, HirProgram};
    use axle_hir::stmt::{HirBlock, HirIfStmt, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn leaf_fn(id: u32, name: &str) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: name.into(),
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        }
    }

    #[test]
    fn test_address_taken_plain_leaf_is_not_taken() {
        // A free function never referenced indirectly stays off the set.
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "helper"));
        run(&mut p);
        assert!(!p.address_taken.contains(&FunctionId::new(0)));
    }

    #[test]
    fn test_address_taken_dispatch_row_method_is_taken() {
        // A concrete body sitting in a trait_dispatch_rows slot is address-taken.
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "Impl::speak"));
        p.trait_dispatch_rows
            .insert((TypeId::new(1), TypeId::new(2)), vec![FunctionId::new(0)]);
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
    }

    #[test]
    fn test_address_taken_resume_function_is_taken() {
        // A machine resume function is driven only through the runtime.
        let mut p = HirProgram::new();
        let mut f = leaf_fn(0, "fetch");
        f.set_machine(MachineForm::Resume {
            frame: TypeId::new(3),
        });
        p.push_function(f);
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
    }

    #[test]
    fn test_address_taken_spawn_target_is_taken() {
        // `spawn worker()` captures `worker` into the thunk.
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "worker"));

        let call = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        );
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call))),
        );
        let caller_body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(spawn), sp())],
            sp(),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body: caller_body,
            span: sp(),
            ..Default::default()
        });

        run(&mut p);
        assert!(
            p.address_taken.contains(&FunctionId::new(0)),
            "the spawn target must be address-taken"
        );
        // The caller that merely issues the spawn is not itself taken.
        assert!(!p.address_taken.contains(&FunctionId::new(1)));
    }

    #[test]
    fn test_address_taken_fn_value_target_is_taken() {
        // `let f = helper;` materialises `helper` as a fat function value,
        // invoked indirectly with `ccc` — it must be address-taken so it
        // never gets `fastcc` on its direct-call decl.
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "helper"));
        let fn_value = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::FnValue(FunctionId::new(0)),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(fn_value), sp())],
            sp(),
        );
        p.push_function(HirFunction {
            id: FunctionId::new(1),
            name: "main".into(),
            body,
            span: sp(),
            ..Default::default()
        });
        run(&mut p);
        assert!(
            p.address_taken.contains(&FunctionId::new(0)),
            "a function used as a value must be address-taken"
        );
    }

    fn call_expr(target: HirCallTarget, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target,
                args,
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    fn expr_stmt(kind: HirExprKind) -> HirStmt {
        HirStmt::new(
            HirStmtKind::Expression(HirExpr::new(HirNodeId::new(0), sp(), HirType::Unit, kind)),
            sp(),
        )
    }

    fn caller(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            name: "main".into(),
            body: HirBlock::new(stmts, sp()),
            span: sp(),
            ..Default::default()
        }
    }

    /// A direct call names its callee without taking its address: the callee stays
    /// on the fast convention and the caller is never a target.
    #[test]
    fn test_address_taken_direct_callee_is_not_taken() {
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "helper"));
        let direct = expr_stmt(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: sp(),
            effect: Default::default(),
        }));
        p.push_function(caller(1, vec![direct]));
        run(&mut p);
        assert!(!p.address_taken.contains(&FunctionId::new(0)));
        assert!(!p.address_taken.contains(&FunctionId::new(1)));
    }

    /// A function value nested in a call's argument list is still a reference: the
    /// walk descends into arguments, not only into statement-level expressions.
    #[test]
    fn test_address_taken_fn_value_inside_a_call_argument_is_taken() {
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "callback"));
        p.push_function(leaf_fn(1, "consumer"));
        let fn_value = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::FnValue(FunctionId::new(0)),
        );
        let call = call_expr(HirCallTarget::Function(FunctionId::new(1)), vec![fn_value]);
        p.push_function(caller(2, vec![expr_stmt(call.kind)]));
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
    }

    /// A spawn under a branch is reached by the body walk.
    #[test]
    fn test_address_taken_spawn_nested_under_an_if_is_taken() {
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "worker"));
        let spawn = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            HirType::Future(Box::new(HirType::Unit)),
            HirExprKind::Spawn(HirSpawn::task(Box::new(call_expr(
                HirCallTarget::Function(FunctionId::new(0)),
                vec![],
            )))),
        );
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: HirExpr::new(
                    HirNodeId::new(2),
                    sp(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                ),
                then_block: HirBlock::new(vec![expr_stmt(spawn.kind)], sp()),
                else_arm: None,
            }),
            sp(),
        );
        p.push_function(caller(1, vec![branch]));
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
    }

    /// Every concrete body a trait dispatch row can select is a taken address, not
    /// only the first slot of the row.
    #[test]
    fn test_address_taken_every_dispatch_row_slot_is_taken() {
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "A::speak"));
        p.push_function(leaf_fn(1, "B::speak"));
        p.trait_dispatch_rows.insert(
            (TypeId::new(1), TypeId::new(2)),
            vec![FunctionId::new(0), FunctionId::new(1)],
        );
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
        assert!(p.address_taken.contains(&FunctionId::new(1)));
    }

    /// A function in no dispatch row, no spawn and no function value keeps the fast
    /// convention, even beside one that is taken.
    #[test]
    fn test_address_taken_untouched_sibling_of_a_dispatch_row_is_not_taken() {
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "A::speak"));
        p.push_function(leaf_fn(1, "unrelated"));
        p.trait_dispatch_rows
            .insert((TypeId::new(1), TypeId::new(2)), vec![FunctionId::new(0)]);
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
        assert!(!p.address_taken.contains(&FunctionId::new(1)));
    }

    /// A machine is driven by the runtime whether or not the frame has
    /// been stamped yet, so being a machine alone takes its address.
    #[test]
    fn test_address_taken_machine_without_a_frame_is_taken() {
        let mut p = HirProgram::new();
        let mut f = leaf_fn(0, "fetch");
        f.set_machine(MachineForm::Unlowered);
        p.push_function(f);
        run(&mut p);
        assert!(p.address_taken.contains(&FunctionId::new(0)));
    }

    /// The set is rebuilt from the program on each run: an entry left over from an
    /// earlier run, for a function that is now a plain leaf, is dropped.
    #[test]
    fn test_address_taken_stale_entry_is_dropped_on_rerun() {
        let mut p = HirProgram::new();
        p.push_function(leaf_fn(0, "helper"));
        p.address_taken.insert(FunctionId::new(0));
        run(&mut p);
        assert!(!p.address_taken.contains(&FunctionId::new(0)));
    }
}
