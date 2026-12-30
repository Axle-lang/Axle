//! Materialise owned-string temporaries into named bindings.
//!
//! A nested `string`-typed producer (`s.write(i64ToString(x) + "\n")`, `f(g())`,
//! `(await t).length`) hands over a fresh owned buffer that is never bound to a
//! local, so the FFI-string ownership analysis — which flags only `let`-bound
//! owned strings — has nothing to free. Each such value is hoisted into a
//! synthetic `let __strtmpN = <producer>;` before its statement, and the existing pipeline then treats it like any
//! owned-string local.
//!
//! It never *decides* ownership, only introduces bindings, and the downstream
//! analysis frees a temp only where it proves a fresh buffer (a literal de-tags
//! itself, a borrowed / pass-through string is never flagged), so
//! over-materialising leaves an unfreed local, never a double-free.
//!
//! An operand that may not run keeps its temps: they are named in a block that stands
//! for the operand, and end with it.
//!
//! ```text
//! c ? size(made()) : 0    ──►   c ? { let t = made(); size(t) } : 0
//! ```
//!
//! The descent is the exhaustive [`walk_hir_expr_mut`]; the one hand-written
//! rule is [`defers_evaluation`], a blocklist naming the forms whose operands
//! may not run (short-circuit `&&`, `??` rhs, a ternary / match arm, a lambda /
//! machine) — so a new [`HirExprKind`] breaks this file until someone states
//! whether it defers, where a whitelist of eager shapes would silently skip
//! every form nobody thought of and leak a buffer each iteration.
//!
//! The hoist sits immediately before the statement that held the call, so
//! evaluation order is preserved and the temp is in scope for its single use. Each
//! call is hoisted once; a second hoist of the same call would be a second buffer.
//!
//! Hoisting moves a producer earlier, observable only between two side-effecting
//! operands of one statement — the exposure call arguments always had.

use std::mem;

use axle_common::Mutability;
use axle_hir_core::naming;
use axle_hir_core::ty::HirType;

use axle_hir::build::NodeBuilder;
use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use crate::hir_passes::LocalMinter;

/// Hoist every nested owned-`string` producer into a named temp so the
/// FFI-string ownership analysis can free it at scope exit.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    // Lambdas carry no own `locals` table, so there is nowhere to register
    // a hoisted temp — only top-level functions are rewritten.
    for f in program.functions.iter_mut() {
        // A `carried_body` already holds the stdlib build's drop-insertion
        // statements, so `drop_insertion` skips it. A temp minted here would be
        // freed by codegen on top of that cleanup — a double free.
        if f.is_native || f.carried_body {
            continue;
        }
        let mut rw = Rewriter::new(&mut ids, crate::hir_passes::mint_seed(f));
        rw.visit_block(&mut f.body);
        rw.minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

struct Rewriter<'a> {
    ids: &'a mut NodeIdAllocator,
    /// Per-function string-temp minter (checked bump + detached buffer).
    minter: LocalMinter,
}

impl NodeBuilder for Rewriter<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl<'a> Rewriter<'a> {
    fn new(ids: &'a mut NodeIdAllocator, mint_seed: u32) -> Self {
        Self {
            ids,
            minter: LocalMinter::from_seed(mint_seed),
        }
    }

    /// The eagerly-evaluated root expression of `stmt`, if any — the only
    /// place a nested temp can be hoisted to just before `stmt`. Loop
    /// conditions are deliberately excluded: they re-evaluate each
    /// iteration, so a once-computed temp before the loop would be stale.
    ///
    /// `if let` chains (not a `match`) keep this off the manual-stmt-walk
    /// gates — descent into nested blocks rides [`walk_hir_stmt_mut`].
    fn hoist_stmt_roots(&mut self, stmt: &mut HirStmt, hoisted: &mut Vec<HirStmt>) {
        if let HirStmtKind::VariableDecl(d) = &mut stmt.kind {
            if let Some(init) = d.init.as_mut() {
                self.descend(init, hoisted);
            }
        }
        if let HirStmtKind::Expression(e) = &mut stmt.kind {
            self.descend(e, hoisted);
        }
        if let HirStmtKind::Return(Some(e)) = &mut stmt.kind {
            self.descend(e, hoisted);
        }
        if let HirStmtKind::Throw(t) = &mut stmt.kind {
            self.descend(&mut t.value, hoisted);
        }
        if let HirStmtKind::If(i) = &mut stmt.kind {
            self.descend(&mut i.condition, hoisted);
        }
    }

    /// Descend the eagerly-evaluated operands of `expr`, hoisting every nested
    /// owned `string` value into a temp. `expr` itself is the statement's value
    /// and is left in place — it is either already a binding's initialiser or
    /// the statement's own result, both of which the ownership analysis reaches
    /// without a temp.
    fn descend(&mut self, expr: &mut HirExpr, hoisted: &mut Vec<HirStmt>) {
        let mut inner = Hoister {
            ids: self.ids,
            minter: &mut self.minter,
            hoisted: mem::take(hoisted),
        };
        inner.descend_operands(expr);
        *hoisted = inner.hoisted;
    }
}

/// `true` when at least one operand of `kind` may not run — a short-circuit
/// operand, a conditional arm, or a body evaluated later (or elsewhere).
///
/// Exhaustive on purpose (CONV-003's reasoning): a new [`HirExprKind`] must
/// break this file until someone states which side it falls on, because the
/// failure of omission is silent both ways — a deferred form wrongly descended
/// runs a call the program skips, and an eager form wrongly excluded leaks a
/// buffer nothing binds.
fn defers_evaluation(kind: &HirExprKind) -> bool {
    match kind {
        // Runs on every path the statement runs on — nothing here is
        // conditional, so a temporary inside it is evaluated exactly once.
        HirExprKind::Prefetch(_) => false,
        // Short-circuit and conditional: the right-hand side / the arms run only
        // on some paths. Blocking the *whole* node rather than just those
        // operands costs precision (a left-hand producer stays a temporary) and
        // keeps the rule one line instead of a per-variant operand split.
        HirExprKind::LogicBinary(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_) => true,
        // A body evaluated later, elsewhere, or not at all: its statements are
        // not this statement's. Nested blocks are still reached — `visit_block`
        // rides `walk_hir_stmt_mut` — so a producer inside one is hoisted within
        // *its* block, where a scope-exit free is what frees it.
        HirExprKind::Block(_)
        | HirExprKind::Closure(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_) => true,
        // Everything else evaluates all its operands, exactly once, before the
        // statement completes: operators, the addressing chain, calls, aggregate
        // construction, the synthesised allocation / refcount forms, casts and
        // leaves.
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::Error
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::Unary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Call(_)
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::StructInit(_)
        | HirExprKind::TupleInit(_)
        | HirExprKind::ArrayInit(_)
        | HirExprKind::HeapArrayInit { .. }
        | HirExprKind::ArrayRepeat { .. }
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::NewArray(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Await(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_) => false,
    }
}

/// Whether `expr` may hand a fresh `string` buffer to whoever reads it: the
/// result of a call, the result a task leaves to its `await`, a `+` chain,
/// already one flat node by now, or a choice of which an arm is one of them.
fn may_hand_over_a_string(expr: &HirExpr) -> bool {
    let is_made = |value: &HirExpr| {
        matches!(
            value.kind,
            HirExprKind::Call(_)
                | HirExprKind::StringConcat { .. }
                | HirExprKind::Await(_)
                | HirExprKind::AwaitTimeout(_)
        )
    };
    matches!(expr.ty, HirType::String) && expr.value_leaves().into_iter().any(is_made)
}

/// Descends an expression's eager operands, hoisting each nested owned-`string`
/// producer. Separate from [`Rewriter`] so the statement-level duties
/// (`visit_block`) and the expression descent do not share one `visit_expr`.
struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
    minter: &'a mut LocalMinter,
    hoisted: Vec<HirStmt>,
}

impl NodeBuilder for Hoister<'_> {
    fn node_ids(&mut self) -> &mut NodeIdAllocator {
        self.ids
    }
}

impl HirVisitMut for Hoister<'_> {
    /// Bottom-up: descend `expr`'s own eager operands first so an inner temp
    /// binds before the one that reads it, then hoist `expr` itself if it is a
    /// nested owned-`string` producer.
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // An assignment occupies no value slot of its own to hoist into, and its
        // right-hand side occupies a **root** one — see `descend_operands`.
        let stays_in_place = matches!(expr.kind, HirExprKind::Assign(_) | HirExprKind::Compound(_));
        self.descend_operands(expr);
        if !stays_in_place {
            self.hoist(expr);
        }
    }
}

impl Hoister<'_> {
    /// Walk `expr`'s eagerly-evaluated operands, hoisting each nested owned
    /// `string` producer among them. `expr` itself is left in place: this is the
    /// treatment a **root** value gets.
    ///
    /// An assignment's right-hand side is such a root. It lands in a place of its
    /// own, exactly like a `let` initialiser, so binding it to a temp would name
    /// the same buffer twice — and it erases the shape the element-ownership
    /// analysis matches on: rewritten to `let t = I64::toString(i); arr[i] = t;`,
    /// `arr` stopped reading as an array filled by a producer and its slots lost
    /// their per-slot release (`owned_string_elems_ir`).
    fn descend_operands(&mut self, expr: &mut HirExpr) {
        if defers_evaluation(&expr.kind) {
            return self.descend_deferred(expr);
        }
        match &mut expr.kind {
            HirExprKind::Assign(a) => return self.descend_operands(&mut a.value),
            HirExprKind::Compound(c) => return self.descend_operands(&mut c.value),
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }

    /// Hoist out of the operand of `expr` that always runs, and name the temps of the
    /// others where they run.
    ///
    /// The scrutinee of a `match` is left whole: a pattern may bind it, and an arm hand
    /// that name out.
    // The kinds left are bodies of their own, whose blocks `visit_block` rewrites.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn descend_deferred(&mut self, expr: &mut HirExpr) {
        match &mut expr.kind {
            HirExprKind::Ternary(choice) => {
                self.descend_operands(&mut choice.cond);
                self.name_in_place(&mut choice.then_expr);
                self.name_in_place(&mut choice.else_expr);
            }
            HirExprKind::Match(choice) => {
                for arm in &mut choice.arms {
                    self.name_in_place(&mut arm.body);
                }
            }
            HirExprKind::NullCoalesce(choice) => {
                self.descend_operands(&mut choice.lhs);
                self.name_in_place(&mut choice.rhs);
            }
            HirExprKind::LogicBinary(test) => {
                self.descend_operands(&mut test.lhs);
                self.name_in_place(&mut test.rhs);
            }
            _ => {}
        }
    }

    /// Name the temps of `operand` in a block that stands for it, when it has any.
    fn name_in_place(&mut self, operand: &mut HirExpr) {
        let ahead = mem::take(&mut self.hoisted);
        self.descend_operands(operand);
        let temps = mem::replace(&mut self.hoisted, ahead);
        if temps.is_empty() {
            return;
        }
        let (span, ty) = (operand.span, operand.ty.clone());
        let placeholder = self.build_expr(span, ty.clone(), HirExprKind::NullLiteral);
        let value = mem::replace(operand, placeholder);
        let block = HirBlock::with_result(temps, value, span);
        *operand = self.build_expr(span, ty, HirExprKind::Block(Box::new(block)));
    }

    /// Replace `expr` with a read of a fresh `let __strtmpN = <expr>;` when it
    /// is an owned-`string` producer ([`may_hand_over_a_string`]).
    ///
    /// `ffi_string_ownership` decides which of these temps actually own a buffer
    /// and get freed, so hoisting a non-owning call is harmless: it stays an
    /// unfreed temp, never double-freed.
    fn hoist(&mut self, expr: &mut HirExpr) {
        if !may_hand_over_a_string(expr) {
            return;
        }
        let span = expr.span;
        let local = self
            .minter
            .fresh(naming::string_temp_name, HirType::String, span);
        let placeholder = self.build_expr(span, HirType::String, HirExprKind::Local(local));
        let init = mem::replace(expr, placeholder);
        self.hoisted.push(HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local,
                name: naming::string_temp_name(local),
                ty: HirType::String,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
        ));
    }
}

impl HirVisitMut for Rewriter<'_> {
    /// Rebuild each block so a statement's hoisted temps land just before
    /// it. Descent into nested blocks (`if` / loop / `try` bodies) rides
    /// the canonical [`walk_hir_stmt_mut`], so this pass never re-rolls the
    /// `axle_hir::visitor` descent skeleton.
    fn visit_block(&mut self, block: &mut HirBlock) {
        let mut out = Vec::with_capacity(block.stmts.len());
        for mut stmt in mem::take(&mut block.stmts) {
            let mut hoisted = Vec::new();
            self.hoist_stmt_roots(&mut stmt, &mut hoisted);
            // Recurse into nested blocks / `else if` chains through the
            // central walker (re-walking the already-hoisted root exprs is
            // a no-op — they are bare `Local` reads now).
            walk_hir_stmt_mut(self, &mut stmt);
            out.append(&mut hoisted);
            out.push(stmt);
        }
        if let Some(result) = block.result.as_mut() {
            let mut tail = Vec::new();
            self.descend(result, &mut tail);
            out.append(&mut tail);
        }
        block.stmts = out;
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ops::LogicOp;

    use axle_hir::expr::{
        CallEffect, HirAssignExpr, HirCallExpr, HirCallTarget, HirConditional, HirLValue,
        HirLogicBinary,
    };
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirIfStmt, HirLoopMeta, HirVariableDecl, HirWhileStmt};

    use super::*;

    fn call(id: u32, ty: HirType, args: Vec<HirExpr>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            ty,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args,
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn program_with_body(stmts: Vec<HirStmt>) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(stmts, Span::dummy()),
            ..Default::default()
        });
        p
    }

    #[test]
    fn test_run_nested_string_call_hoisted_to_temp() {
        // g(h()) with h() : string  →  let __strtmpN = h(); g(__strtmpN);
        let inner = call(1, HirType::String, Vec::new());
        let outer = call(2, HirType::Unit, vec![inner]);
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(outer),
            Span::dummy(),
        )]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(
            f.body.stmts.len(),
            2,
            "one hoisted temp decl + the original call, got {:#?}",
            f.body.stmts
        );
        let HirStmtKind::VariableDecl(vd) = &f.body.stmts[0].kind else {
            panic!("expected the hoisted temp decl first");
        };
        assert_eq!(vd.ty, HirType::String);
        assert_eq!(vd.name, naming::string_temp_name(vd.local));
        assert!(
            matches!(
                vd.init.as_ref().map(|e| &e.kind),
                Some(HirExprKind::Call(_))
            ),
            "the temp's initialiser is the hoisted inner call"
        );
        let HirStmtKind::Expression(e) = &f.body.stmts[1].kind else {
            panic!("expected the outer call second");
        };
        let HirExprKind::Call(c) = &e.kind else {
            panic!("expected the outer call expression");
        };
        assert!(
            matches!(&c.args[0].kind, HirExprKind::Local(l) if *l == vd.local),
            "the nested call is replaced by a read of the temp"
        );
        assert_eq!(c.args[0].ty, HirType::String);
        // The minted temp is registered on the function's locals table so
        // `ffi_string_ownership` can flag and free it.
        assert_eq!(f.locals.len(), 1);
        assert_eq!(f.locals[0].id, vd.local);
        assert_eq!(f.locals[0].ty, HirType::String);
    }

    #[test]
    fn test_run_let_bound_string_call_left_in_place() {
        // let s = h(); — the root call IS the binding. Hoisting it would
        // create a second let of the same buffer, and once
        // `ffi_string_ownership` flags both, codegen would free it twice.
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "s".into(),
                ty: HirType::String,
                init: Some(call(1, HirType::String, Vec::new())),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let mut p = program_with_body(vec![decl]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 1, "no hoist for a let-bound root call");
        let HirStmtKind::VariableDecl(vd) = &f.body.stmts[0].kind else {
            panic!("expected the original let");
        };
        assert_eq!(vd.name, "s");
        assert!(
            matches!(
                vd.init.as_ref().map(|e| &e.kind),
                Some(HirExprKind::Call(_))
            ),
            "the initialiser stays the direct call"
        );
        assert!(f.locals.is_empty(), "no temp minted");
    }

    /// Only one arm of `c ? h() : k()` runs: the choice is named as a whole, and each
    /// call stays in the arm it belongs to.
    #[test]
    fn test_run_a_choice_of_two_string_calls_is_named_whole() {
        let cond = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::BoolLiteral(true),
        );
        let ternary = HirExpr::new(
            HirNodeId::new(11),
            Span::dummy(),
            HirType::String,
            HirExprKind::Ternary(HirConditional {
                cond: Box::new(cond),
                then_expr: Box::new(call(1, HirType::String, Vec::new())),
                else_expr: Box::new(call(2, HirType::String, Vec::new())),
            }),
        );
        let outer = call(3, HirType::Unit, vec![ternary]);
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(outer),
            Span::dummy(),
        )]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.locals.len(), 1, "one name for the value of the choice");
        let HirStmtKind::VariableDecl(named) = &f.body.stmts[0].kind else {
            panic!("the choice is named ahead of the call that reads it");
        };
        let Some(HirExprKind::Ternary(choice)) = named.init.as_ref().map(|init| &init.kind) else {
            panic!("the name holds the whole choice");
        };
        assert!(matches!(choice.then_expr.kind, HirExprKind::Call(_)));
        assert!(matches!(choice.else_expr.kind, HirExprKind::Call(_)));
    }

    /// `if (true && g(h()))`: the right operand runs only when the left one holds, so
    /// the string `h` makes is named in a block that stands for that operand.
    #[test]
    fn test_run_string_call_behind_a_short_circuit_is_named_there() {
        let guarded = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::LogicBinary(HirLogicBinary {
                op: LogicOp::And,
                lhs: Box::new(HirExpr::new(
                    HirNodeId::new(11),
                    Span::dummy(),
                    HirType::Bool,
                    HirExprKind::BoolLiteral(true),
                )),
                rhs: Box::new(call(
                    12,
                    HirType::Bool,
                    vec![call(13, HirType::String, Vec::new())],
                )),
            }),
        );
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition: guarded,
                then_block: HirBlock::new(Vec::new(), Span::dummy()),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let mut p = program_with_body(vec![branch]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 1, "no call is hoisted above the if");
        let HirStmtKind::If(branch) = &f.body.stmts[0].kind else {
            panic!("the statement stays an if");
        };
        let HirExprKind::LogicBinary(test) = &branch.condition.kind else {
            panic!("the condition stays a test");
        };
        assert!(matches!(test.rhs.kind, HirExprKind::Block(_)));
    }

    /// A loop condition re-evaluates every iteration, so a temp hoisted above
    /// the loop would hold the first iteration's buffer for all of them.
    #[test]
    fn test_run_string_call_in_a_while_condition_is_not_hoisted() {
        let condition = call(2, HirType::Bool, vec![call(1, HirType::String, Vec::new())]);
        let looping = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition,
                body: HirBlock::new(Vec::new(), Span::dummy()),
                bounds_prechecks: Vec::new(),
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let mut p = program_with_body(vec![looping]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 1, "no call is hoisted above the loop");
        assert!(f.locals.is_empty(), "no temp is minted for the condition");
    }

    /// `x = h()` stores the call's buffer into the slot it names. The value is
    /// the statement's own store, so binding it to a temp would name one buffer
    /// twice.
    #[test]
    fn test_run_assignment_right_hand_string_call_stays_in_place() {
        let store = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::String,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Local(LocalId::new(0)),
                value: Box::new(call(1, HirType::String, Vec::new())),
            }),
        );
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(store),
            Span::dummy(),
        )]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 1, "the store is not split by a temp");
        let HirStmtKind::Expression(e) = &f.body.stmts[0].kind else {
            panic!("expected the store statement");
        };
        let HirExprKind::Assign(a) = &e.kind else {
            panic!("expected the assignment");
        };
        assert!(
            matches!(a.value.kind, HirExprKind::Call(_)),
            "the stored value is still the call"
        );
    }

    /// A second run finds the nested call already bound to a temp, and the temp
    /// is a read: a read is not a producer, so nothing is hoisted again.
    #[test]
    fn test_run_second_time_adds_no_temp_to_an_already_hoisted_call() {
        let outer = call(2, HirType::Unit, vec![call(1, HirType::String, Vec::new())]);
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(outer),
            Span::dummy(),
        )]);
        run(&mut p);
        let stmts_after_first = p.functions[0].body.stmts.len();
        let locals_after_first = p.functions[0].locals.len();
        run(&mut p);
        assert_eq!(p.functions[0].body.stmts.len(), stmts_after_first);
        assert_eq!(p.functions[0].locals.len(), locals_after_first);
    }

    /// The statement `return h();` yields the call's value to its caller, so the
    /// call is the statement's own value, not an operand to bind.
    #[test]
    fn test_run_returned_string_call_stays_the_statement_value() {
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Return(Some(call(1, HirType::String, Vec::new()))),
            Span::dummy(),
        )]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 1, "the return keeps its own call");
        assert!(
            f.locals.is_empty(),
            "no temp is minted for the returned call"
        );
    }

    /// The positive twin of the case above: `return g(h());` binds the nested
    /// call before the return, where it is evaluated once.
    #[test]
    fn test_run_nested_string_call_in_a_return_is_hoisted_before_it() {
        let outer = call(
            2,
            HirType::String,
            vec![call(1, HirType::String, Vec::new())],
        );
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Return(Some(outer)),
            Span::dummy(),
        )]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 2, "one temp, then the return");
        assert!(
            matches!(f.body.stmts[0].kind, HirStmtKind::VariableDecl(_)),
            "the temp is declared first"
        );
    }

    /// The initialiser of a `let` is a root, but the call nested in its argument
    /// is not: the nested call is bound to a temp just before the `let`.
    #[test]
    fn test_run_nested_string_call_in_a_let_initialiser_is_hoisted() {
        let outer = call(
            2,
            HirType::String,
            vec![call(1, HirType::String, Vec::new())],
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "s".into(),
                ty: HirType::String,
                init: Some(outer),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let mut p = program_with_body(vec![decl]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 2, "one temp, then the let");
        let HirStmtKind::VariableDecl(temp) = &f.body.stmts[0].kind else {
            panic!("expected the temp first");
        };
        assert_eq!(temp.init.as_ref().map(|e| e.id), Some(HirNodeId::new(1)));
    }

    /// Two nested calls are bound in the order they are evaluated, so the first
    /// argument's call runs first in the temps as well.
    #[test]
    fn test_run_two_nested_string_calls_are_hoisted_in_argument_order() {
        let outer = call(
            3,
            HirType::Unit,
            vec![
                call(1, HirType::String, Vec::new()),
                call(2, HirType::String, Vec::new()),
            ],
        );
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(outer),
            Span::dummy(),
        )]);
        run(&mut p);
        let f = &p.functions[0];
        assert_eq!(f.body.stmts.len(), 3, "two temps, then the statement");
        let first_id = match &f.body.stmts[0].kind {
            HirStmtKind::VariableDecl(d) => d.init.as_ref().map(|e| e.id),
            _ => None,
        };
        assert_eq!(
            first_id,
            Some(HirNodeId::new(1)),
            "the first argument comes first"
        );
    }

    /// The condition is evaluated once, before the `if`, so a call nested in it
    /// is bound to a temp just ahead of the branch.
    #[test]
    fn test_run_nested_string_call_in_an_if_condition_is_hoisted_before_it() {
        let condition = call(2, HirType::Bool, vec![call(1, HirType::String, Vec::new())]);
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition,
                then_block: HirBlock::new(Vec::new(), Span::dummy()),
                else_arm: None,
            }),
            Span::dummy(),
        );
        let mut p = program_with_body(vec![branch]);
        run(&mut p);
        assert_eq!(p.functions[0].body.stmts.len(), 2, "one temp, then the if");
    }

    /// A function whose body the stdlib build already carries has its own
    /// cleanup statements, so a temp minted here would be freed twice.
    #[test]
    fn test_run_carried_body_is_not_rewritten() {
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(call(
                2,
                HirType::Unit,
                vec![call(1, HirType::String, Vec::new())],
            )),
            Span::dummy(),
        )]);
        p.functions[0].carried_body = true;
        run(&mut p);
        assert_eq!(p.functions[0].body.stmts.len(), 1, "no temp is hoisted");
        assert!(p.functions[0].locals.is_empty(), "no temp is minted");
    }

    /// A native function has no body the analysis reads, so nothing is hoisted
    /// into it.
    #[test]
    fn test_run_native_function_is_not_rewritten() {
        let mut p = program_with_body(vec![HirStmt::new(
            HirStmtKind::Expression(call(
                2,
                HirType::Unit,
                vec![call(1, HirType::String, Vec::new())],
            )),
            Span::dummy(),
        )]);
        p.functions[0].is_native = true;
        run(&mut p);
        assert_eq!(p.functions[0].body.stmts.len(), 1, "no temp is hoisted");
    }

    /// The names a `string` result carries through the whole pipeline, and how
    /// many of them the frame frees.
    mod through_the_pipeline {
        use axle_hir_core::naming;

        use axle_hir::program::HirFunction;

        use crate::tests::{analyze_code, user_fn};

        const PRELUDE: &str = "fn part(n : i32) : string { sleep(1); return n.toString(); }\n";

        /// `probe`, a function of `n : i32` whose body is `body`.
        fn probe(body: &str) -> HirFunction {
            let source = format!(
                "{PRELUDE}fn probe(n : i32) : i32 {{ {body} }}\n\
                 fn main() : i32 {{ return await spawn probe(1); }}"
            );
            let hir = analyze_code(&source).expect("the fixture compiles");
            user_fn(&hir, "probe").clone()
        }

        fn temporaries(f: &HirFunction) -> Vec<bool> {
            f.locals
                .iter()
                .filter(|local| local.name == naming::string_temp_name(local.id))
                .map(|local| local.owns_ffi_string)
                .collect()
        }

        #[test]
        fn test_materialize_temps_an_awaited_string_is_named_and_freed() {
            for body in [
                "return (await spawn part(n)).length;",
                "return n + (await spawn part(n)).length;",
                "if ((await spawn part(n)).length > 3) { return 1; } return 0;",
                "let f : Future<string> = spawn part(n); return (await f).length;",
            ] {
                assert_eq!(temporaries(&probe(body)), [true], "{body}");
            }
        }

        #[test]
        fn test_materialize_temps_a_timed_wait_is_named_and_freed() {
            let timed = "try { return (await (spawn part(n)).timeout(500)).length; }
                catch e : TimeoutException { return 0; }";
            assert_eq!(temporaries(&probe(timed)), [true]);
        }

        #[test]
        fn test_materialize_temps_two_awaited_strings_have_a_name_each() {
            let both = "return (await spawn part(n)).length + (await spawn part(n + 1)).length;";
            assert_eq!(temporaries(&probe(both)), [true, true]);
        }

        /// The binding is the name: a second one would free the buffer twice.
        #[test]
        fn test_materialize_temps_an_awaited_string_already_bound_gains_no_name() {
            let bound = "let t : string = await spawn part(n); return t.length;";
            assert!(temporaries(&probe(bound)).is_empty());
        }

        /// The arm not taken must not wait: its string is named where it is awaited.
        #[test]
        fn test_materialize_temps_an_await_in_a_ternary_arm_is_named_there() {
            let chosen = "return n > 0 ? (await spawn part(n)).length : 0;";
            assert_eq!(temporaries(&probe(chosen)), [true]);
        }

        /// A task's result that is no string has nothing to free.
        #[test]
        fn test_materialize_temps_an_awaited_number_gains_no_name() {
            let number =
                "return n + await spawn twice(n); } fn twice(n : i32) : i32 { return n * 2;";
            assert!(temporaries(&probe(number)).is_empty());
        }
    }
}
