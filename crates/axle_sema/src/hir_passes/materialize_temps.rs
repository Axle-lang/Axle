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
//! leaves an unfreed local, never a double-free. Only `Call` argument
//! chains (eagerly evaluated) are descended; short-circuit / conditional
//! operands are left untouched so evaluation order is preserved.

use crate::hir_passes::LocalMinter;
use axle_common::Mutability;
use axle_hir::visitor::{walk_hir_stmt_mut, HirVisitMut};
use axle_hir::NodeBuilder;
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLocal, HirProgram, HirStmt, HirStmtKind, HirType, LocalId,
    NodeIdAllocator,
};

/// Hoist every nested owned-`string` producer into a named temp so the
/// FFI-string ownership analysis can free it at scope exit.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    // Lambdas carry no own `locals` table, so there is nowhere to register
    // a hoisted temp — only top-level functions are rewritten.
    for f in program.functions.iter_mut() {
        if f.is_native {
            continue;
        }
        let mut rw = Rewriter::new(&mut ids, &f.locals);
        rw.visit_block(&mut f.body);
        rw.minter.append_to(&mut f.locals);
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
    fn new(ids: &'a mut NodeIdAllocator, locals: &[HirLocal]) -> Self {
        Self {
            ids,
            minter: LocalMinter::seeded(locals),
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

    /// Descend the **eager** spine of `expr` (call arguments, string-concat
    /// parts, await/cast/assignment wrappers), hoisting every nested owned
    /// `string` value into a temp. `expr` itself is the statement's value
    /// and is left in place.
    fn descend(&mut self, expr: &mut HirExpr, hoisted: &mut Vec<HirStmt>) {
        match &mut expr.kind {
            HirExprKind::Call(c) => {
                for arg in c.args.iter_mut() {
                    self.hoist(arg, hoisted);
                }
            }
            // Concat parts are all eagerly evaluated (no short-circuit), so a
            // nested owned-string part — an inner `+` intermediate or a
            // coercion `*ToString` call — is hoisted into its own temp. The
            // outer concat stays in place (it is the statement value, flagged
            // by `ffi_string_ownership`); only the parts move out, so each
            // intermediate buffer gets a named local freed at scope exit
            // instead of leaking.
            HirExprKind::StringConcat { parts } => {
                for part in parts.iter_mut() {
                    self.hoist(part, hoisted);
                }
            }
            HirExprKind::Await(a) => self.descend(&mut a.future, hoisted),
            HirExprKind::AwaitTimeout(a) => self.descend(&mut a.future, hoisted),
            HirExprKind::Cast(c) => self.descend(&mut c.expr, hoisted),
            HirExprKind::Assign(a) => self.descend(&mut a.value, hoisted),
            // Every other shape is left untouched on purpose: a
            // short-circuit / conditional operand must not have its calls
            // hoisted (that would change evaluation order), and the
            // remaining leaves carry no eagerly-evaluated nested call. A
            // string temporary reached only through one of these stays a
            // temporary — a memory-safe leak, never a misorder.
            _ => {}
        }
    }

    /// Hoist `expr` if it is a nested owned-`string` producer — a `Call`
    /// (its result buffer) or a `StringConcat` (a `+` intermediate): first
    /// descend into its own children (bottom-up, so inner temps bind first),
    /// then replace it with a read of a fresh `let __strtmpN = <expr>;`.
    /// `ffi_string_ownership` decides which of these temps actually own a
    /// buffer and get freed, so hoisting a non-owning call is harmless (it
    /// stays an unfreed temp, never double-freed).
    fn hoist(&mut self, expr: &mut HirExpr, hoisted: &mut Vec<HirStmt>) {
        self.descend(expr, hoisted);
        let hoistable = matches!(
            expr.kind,
            HirExprKind::Call(_) | HirExprKind::StringConcat { .. }
        );
        if !matches!(expr.ty, HirType::String) || !hoistable {
            return;
        }
        let span = expr.span;
        let local = self.fresh_local(span);
        let placeholder = self.build_expr(span, HirType::String, HirExprKind::Local(local));
        let init = std::mem::replace(expr, placeholder);
        hoisted.push(HirStmt::new(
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

    fn fresh_local(&mut self, span: axle_diagnostics::Span) -> LocalId {
        self.minter.fresh(
            |id| axle_hir::naming::string_temp_name(id.0),
            HirType::String,
            span,
        )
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
        CallEffect, FunctionId, HirCallExpr, HirCallTarget, HirFunction, HirNodeId, HirVariableDecl,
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
