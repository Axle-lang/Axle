//! Materialise owned-string temporaries into named bindings.
//!
//! A `string`-typed `Call` that appears **nested** inside another
//! expression — `writeAsync(i64ToString(x) + "\n")`, `f(g())` — produces a
//! fresh owned buffer that is never bound to a local, so the FFI-string
//! ownership analysis (which only flags `let`-bound owned strings) has
//! nothing to free and the temporary leaks once consumed.
//!
//! This pass hoists each such nested `string` call into a synthetic
//! `let __strtmpN = <call>;` statement immediately before the statement
//! that used it, replacing the use with a read of the temp. The existing
//! pipeline then treats it like any owned-string local: inlining exposes
//! the underlying `from_rust` shim, `ffi_string_ownership` flags it, and
//! codegen frees it at scope exit.
//!
//! Safe by construction: the pass never *decides* ownership — it only
//! introduces bindings. The downstream analysis frees a temp only when it
//! proves it owns a fresh buffer (a literal de-tags itself, a borrowed /
//! pass-through string is never flagged), so over-materialising at worst
//! leaves an unfreed local, never a double-free.
//!
//! # Which operands are descended
//!
//! Every **eagerly evaluated** one, enumerated by `axle_hir::visitor`'s
//! `walk_hir_expr_mut` rather than by a list of operator shapes kept here. The
//! only hand-written classification is [`defers_evaluation`], which names the
//! forms whose operands are *not* certain to run: a short-circuit `&&`, a `??`
//! right-hand side, a ternary / match arm, a lambda or async body. Hoisting out
//! of one of those would run a call the program may skip.
//!
//! That polarity is the point. A whitelist of eager shapes silently excludes
//! every form nobody thought of — an owned `string` reached through `acc +
//! I64::toString(j).length` was never descended, so it was never bound, so
//! nothing freed it — one buffer per iteration, growing without bound and
//! invisible in the program's output. A blocklist over an exhaustive
//! match fails the other way: a new `HirExprKind` breaks this file until someone
//! states whether it defers.
//!
//! # Evaluation order
//!
//! Hoisting moves a producer *earlier*: in `g() + toString(x)` the `toString`
//! call ends up before `g()`. Both operands run exactly once either way, so the
//! reorder is observable only between two side-effecting operands of one
//! statement — the same exposure the pass has always had on call arguments
//! (`h(g(), toString(x))`), applied to more shapes rather than a new one.

use axle_common::Mutability;
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};
use axle_hir::NodeBuilder;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType, NodeIdAllocator,
};

use crate::hir_passes::LocalMinter;

/// Hoist every nested owned-`string` producer into a named temp so the
/// FFI-string ownership analysis can free it at scope exit.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    // Lambdas carry no own `locals` table, so there is nowhere to register
    // a hoisted temp — only top-level functions are rewritten.
    for f in program.functions.iter_mut() {
        // A `carried_body` arrives with the stdlib build's drop-insertion
        // statements already in it, and `drop_insertion` skips it for that
        // reason. This is a mutating transform under the same contract: a temp
        // minted here gets flagged by `ffi_string_ownership` and freed by
        // codegen *on top of* the cleanup the carried body already performs —
        // a double free (`checks_throws`, whose `requireNonEmpty` throw path
        // aborted in the allocator).
        if f.is_native || f.carried_body {
            continue;
        }
        let mut rw = Rewriter::new(&mut ids, super::mint_seed(f));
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
    /// `if let` chains (not a `match`) keep this off the manual-stmt-walk
    /// gates — descent into nested blocks rides `walk_hir_stmt_mut`.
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
            hoisted: std::mem::take(hoisted),
        };
        inner.descend_operands(expr);
        *hoisted = inner.hoisted;
    }
}

/// `true` when at least one operand of `kind` may not run — a short-circuit
/// operand, a conditional arm, or a body evaluated later (or elsewhere).
///
/// Exhaustive on purpose (CONV-003's reasoning): a new `HirExprKind` must break
/// this file until someone states which side it falls on, because the failure of
/// omission is silent both ways — a deferred form wrongly descended runs a call
/// the program skips, and an eager form wrongly excluded leaks a buffer nothing
/// binds.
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
        | HirExprKind::Lambda(_)
        | HirExprKind::Closure(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_) => true,
        // Everything else evaluates all of its operands, exactly once, before
        // the enclosing statement completes: the operator families (`ArithBinary`
        // — the one this file used to miss —, `CmpBinary`, `BitBinary`,
        // `RangeBinary`, `Unary`), the addressing chain (`Field`, `SafeField`
        // whose receiver runs before the null guard, `Index`, `ArrayLen`,
        // `TupleAccess`, `Deref`, `AddrOf`), calls and aggregate construction,
        // the allocation and refcount forms sema synthesises, the casts, and the
        // leaves, which have no operand at all.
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
        | HirExprKind::MallocArray(_)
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
        | HirExprKind::TaskIsAlive(_)
        | HirExprKind::FutureIsDone(_) => false,
    }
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
            return;
        }
        match &mut expr.kind {
            HirExprKind::Assign(a) => return self.descend_operands(&mut a.value),
            HirExprKind::Compound(c) => return self.descend_operands(&mut c.value),
            _ => {}
        }
        walk_hir_expr_mut(self, expr);
    }

    /// Replace `expr` with a read of a fresh `let __strtmpN = <expr>;` when it
    /// is an owned-`string` producer — a `Call` (its result buffer) or a
    /// `StringConcat` (a `+` intermediate).
    ///
    /// `ffi_string_ownership` decides which of these temps actually own a buffer
    /// and get freed, so hoisting a non-owning call is harmless: it stays an
    /// unfreed temp, never double-freed.
    fn hoist(&mut self, expr: &mut HirExpr) {
        let hoistable = matches!(
            expr.kind,
            HirExprKind::Call(_) | HirExprKind::StringConcat { .. }
        );
        if !matches!(expr.ty, HirType::String) || !hoistable {
            return;
        }
        let span = expr.span;
        let local = self.minter.fresh(
            |id| axle_hir::naming::string_temp_name(id.0),
            HirType::String,
            span,
        );
        let placeholder = self.build_expr(span, HirType::String, HirExprKind::Local(local));
        let init = std::mem::replace(expr, placeholder);
        self.hoisted.push(HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::HirVariableDecl {
                local,
                name: axle_hir::naming::string_temp_name(local.0),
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
    /// the canonical `walk_hir_stmt_mut`, so this pass never re-rolls the
    /// `axle_hir::visitor` descent skeleton.
    fn visit_block(&mut self, block: &mut HirBlock) {
        let mut out = Vec::with_capacity(block.stmts.len());
        for mut stmt in std::mem::take(&mut block.stmts) {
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
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        CallEffect, FunctionId, HirCallExpr, HirCallTarget, HirFunction, HirNodeId,
        HirVariableDecl, LocalId,
    };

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
        assert_eq!(vd.name, axle_hir::naming::string_temp_name(vd.local.0));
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
}
