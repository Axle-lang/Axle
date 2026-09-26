//! Give an owned rvalue argument a name, so a release can be filed against it.
//!
//! # The hole this fills
//!
//! Every provenance of sole ownership `drop_insertion` recognises — an `own`
//! parameter, a call that provably returns a fresh owned value, a confined
//! `new T()` — is recognised in **initialiser position**, against a
//! `VariableDecl`'s local. A value that never becomes a local is therefore
//! never released: `sum(make(), 3)` freed nothing it allocated, where the
//! hand-bound `let b = make(); sum(b, 3)` freed all of it, and the same held
//! for an owned object (`take(mk(k))`). Not a missing clause in an analysis —
//! a value outside the vocabulary the analysis is written in.
//!
//! So this pass does not decide anything about ownership. It gives the value a
//! name and lets the machinery that already works on names decide, exactly as
//! it does for the hand-bound form. Including the decision *not* to release:
//! an argument the callee takes with `own` is a move out of the temp, which
//! `drop_insertion` already withholds.
//!
//! # Where it hoists, and why only there
//!
//! Only when the call **is** the statement's whole expression — a bare
//! expression statement, a `let`'s initialiser, a `return`'s operand. There the
//! arguments are the first things the statement evaluates, so lifting them to
//! just before it is where they already ran.
//!
//! *In order* is the second half of that, and it does not come for free. This
//! pass lifts a **subset** — only the arguments that own something — and a
//! lifted one lands ahead of every predecessor left behind. `two(noisy(),
//! mk())` ran `mk()` first, which the source does not say and no diagnostic
//! reported. So an argument is lifted only while every argument before it is
//! [`is_inert`]: a read of storage or a constant, which nothing can observe on
//! either side of the value. The first predecessor that can act closes the door
//! for the rest of the list.
//!
//! Anywhere else it declines, and declining leaks — today's behaviour. A call
//! under a `? :` or behind `&&` is evaluated conditionally, and hoisting its
//! argument would run it unconditionally; a call nested in a larger expression
//! has operands that may precede it, and hoisting would reorder them against
//! side effects this pass has not proved absent. Both are a wrong program
//! against a leak, which is not a trade.
//!
//! # Pipeline role
//!
//! A row of the blocking-checks schedule, before `drop_insertion` — the pass
//! whose vocabulary this widens — and after `ownership`, whose move discipline
//! the hoisted binding is read under. Entry: an `HirProgram` whose calls carry
//! their arguments inline. Exit: the same program, with an owned rvalue in a
//! root-call argument position replaced by a read of a local declared
//! immediately before the statement.

use std::mem;

use axle_common::lang::Mutability;
use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    ArraySize, CastKind, HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType,
    HirVariableDecl, NodeIdAllocator,
};

use super::LocalMinter;

/// Bind every owned rvalue argument of a root-position call.
pub(crate) fn run(program: &mut HirProgram) {
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        let mut minter = LocalMinter::for_function(f);
        let mut binder = Binder {
            minter: &mut minter,
            ids: &mut ids,
        };
        binder.rewrite_block(&mut f.body);
        minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

struct Binder<'a> {
    minter: &'a mut LocalMinter,
    ids: &'a mut NodeIdAllocator,
}

impl Binder<'_> {
    /// Replace each owned rvalue argument of `call` with a read of a fresh
    /// local, returning the declarations to place ahead of the statement.
    fn bind_args(&mut self, call: &mut HirExpr) -> Vec<HirStmt> {
        let HirExprKind::Call(c) = &mut call.kind else {
            return Vec::new();
        };
        let mut decls = Vec::new();
        for arg in c.args.iter_mut() {
            if !needs_a_name(arg) {
                // Lifting a *subset* of the arguments is not lifting them "in
                // order": a hoisted one lands ahead of every predecessor left
                // behind. That is only unobservable while those predecessors
                // are inert, so the first one that can act closes the door on
                // the rest — and closing it leaks, which is the trade this
                // pass already takes everywhere it declines.
                if !is_inert(arg) {
                    break;
                }
                continue;
            }
            let span = arg.span;
            let ty = arg.ty.clone();
            let local = self
                .minter
                .fresh(|id| format!("own$arg${}", id.0), ty.clone(), span);
            let init = mem::replace(
                arg,
                HirExpr::new(
                    self.ids.fresh(),
                    span,
                    ty.clone(),
                    HirExprKind::Local(local),
                ),
            );
            decls.push(HirStmt::new(
                HirStmtKind::VariableDecl(HirVariableDecl {
                    local,
                    name: format!("own$arg${}", local.0),
                    ty,
                    init: Some(init),
                    mutability: Mutability::Mutable,
                }),
                span,
            ));
        }
        decls
    }

    /// The call a statement *is*, when it is one — the only position this pass
    /// hoists out of. See the module docs for why the nested positions decline.
    fn root_call(stmt: &mut HirStmt) -> Option<&mut HirExpr> {
        let e = match &mut stmt.kind {
            HirStmtKind::Expression(e) => e,
            HirStmtKind::Return(Some(e)) => e,
            HirStmtKind::VariableDecl(d) => d.init.as_mut()?,
            _ => return None,
        };
        matches!(e.kind, HirExprKind::Call(_)).then_some(e)
    }
}

impl HirStmtRewrite for Binder<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let Some(call) = Binder::root_call(&mut stmt) {
            let decls = self.bind_args(call);
            out.extend(decls);
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

/// Whether an argument left in place, and so evaluated *after* a later one that
/// was hoisted, cannot be observed to have moved.
///
/// A read of storage and a constant are the two shapes that qualify: neither
/// writes, allocates, calls or throws, so nothing can tell which side of the
/// hoisted value they ran on. Everything else is refused without looking
/// closer — a call is the obvious case, but an index can throw and a field can
/// hang off a call, and this pass has no business proving otherwise when the
/// cost of being wrong is a reordered program and the cost of being
/// conservative is the leak that was already there.
///
/// A hoisted argument becomes a `Local` read, so hoisting one keeps the prefix
/// inert and a run of owned arguments lifts whole.
fn is_inert(e: &HirExpr) -> bool {
    matches!(
        e.kind,
        HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::SelfExpr
    )
}

/// `true` for an argument that owns a single-owner allocation and has no name
/// to be released under.
///
/// Two halves, and both are necessary. The **type** must be one whose teardown
/// frees an allocation outright — the same shapes `drop_insertion` reclaims a
/// local for; a refcounted or borrowed value has its own discipline and a name
/// would not change it. And the expression must not already **be** a name: a
/// bare local or parameter is one, and a field or an index projection names
/// storage its container owns, which naming again would give a second releaser.
fn needs_a_name(arg: &HirExpr) -> bool {
    let owned = matches!(
        arg.ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        } | HirType::HeapOwned(_)
    );
    owned && !is_already_named(arg)
}

/// Whether the expression is a place the program already has a name for — or
/// a view of one: a `Shared<T>` handle seen as its payload is the handle's
/// object lent for one call, whose count the handle keeps; naming the view
/// would give that object a second owner.
fn is_already_named(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::Cast(c) => matches!(
            c.kind,
            CastKind::SharedPayload | CastKind::SharedArrayPayload
        ),
        kind => matches!(
            kind,
            HirExprKind::Local(_)
                | HirExprKind::Param(_)
                | HirExprKind::SelfExpr
                | HirExprKind::Field(_)
                | HirExprKind::SafeField(_)
                | HirExprKind::Index(_)
                | HirExprKind::Global(_)
        ),
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, FunctionId, HirCallExpr, HirCallTarget, HirFieldExpr, HirNodeId, LocalId,
        ParamId, TypeId,
    };

    use super::*;

    fn owned_ty() -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I64),
            size: ArraySize::Dynamic,
        }
    }

    fn node(kind: HirExprKind, ty: HirType) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), ty, kind)
    }

    fn a_call(args: Vec<HirExpr>, ty: HirType) -> HirExpr {
        node(
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args,
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
            ty,
        )
    }

    /// A call result in argument position owns an allocation and has no name.
    #[test]
    fn test_needs_a_name_accepts_an_owned_call_result() {
        assert!(needs_a_name(&a_call(Vec::new(), owned_ty())));
    }

    /// The half that keeps it from naming everything: a bare local already is
    /// a name, and a second one would give the storage a second releaser.
    #[test]
    fn test_needs_a_name_refuses_a_value_that_already_has_one() {
        for named in [
            HirExprKind::Local(LocalId::new(0)),
            HirExprKind::Param(ParamId::new(0)),
            HirExprKind::SelfExpr,
        ] {
            assert!(!needs_a_name(&node(named, owned_ty())));
        }
    }

    /// And the other half: an unowned type is not this pass's business, name
    /// or no name.
    #[test]
    fn test_needs_a_name_refuses_an_unowned_type() {
        assert!(!needs_a_name(&a_call(Vec::new(), HirType::I64)));
    }

    // ── the order rule ───────────────────────────────────────────────────

    /// A read of storage and a constant are the two shapes a hoisted value may
    /// pass: nothing can tell which side of it they ran on.
    #[test]
    fn test_is_inert_accepts_a_read_and_a_constant() {
        for kind in [
            HirExprKind::Local(LocalId::new(0)),
            HirExprKind::Param(ParamId::new(0)),
            HirExprKind::SelfExpr,
            HirExprKind::IntLiteral(3),
            HirExprKind::BoolLiteral(true),
            HirExprKind::NullLiteral,
        ] {
            assert!(is_inert(&node(kind, HirType::I64)));
        }
    }

    /// A call is the shape that made this rule necessary — and an index is
    /// refused with it, since a bounds failure is an effect with a position.
    #[test]
    fn test_is_inert_refuses_a_call_and_an_index() {
        assert!(!is_inert(&a_call(Vec::new(), HirType::I64)));
        let indexed = node(
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(node(HirExprKind::Local(LocalId::new(0)), owned_ty())),
                idx: Box::new(node(HirExprKind::IntLiteral(0), HirType::I64)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
            HirType::I64,
        );
        assert!(!is_inert(&indexed));
    }

    /// A field read names storage its container owns. Naming it again would
    /// file a release beside the container's teardown.
    #[test]
    fn test_needs_a_name_refuses_a_field_projection() {
        let field = node(
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(node(HirExprKind::SelfExpr, HirType::I64)),
                0,
                TypeId::new(1),
            )),
            owned_ty(),
        );
        assert!(!needs_a_name(&field));
    }
}
