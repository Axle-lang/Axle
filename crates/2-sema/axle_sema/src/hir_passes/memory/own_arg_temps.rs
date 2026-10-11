//! Give an owned rvalue argument a name, so a release can be filed against it.
//!
//! Every provenance of sole ownership `drop_insertion` recognises is recognised in
//! initialiser position, against a `VariableDecl`'s local; a value that never
//! becomes a local is never released (`sum(make(), 3)` freed nothing it allocated,
//! where `let b = make(); sum(b, 3)` freed all of it). So this pass decides nothing
//! about ownership — it names the argument and lets the analysis that works on
//! names decide, including withholding a release for an argument the callee takes
//! with `own` (a move out of the temp).
//!
//! A `new T(…)` argument is that same position for a strong `Shared`, and only
//! for one: a constructor stores what it is handed, so the field co-owns the
//! count it raises while the caller's own end has no name —
//! `new Holder(new shared G())` leaks that end. An owning allocation passed to a
//! constructor is the object's from that point, and naming it would release it
//! twice.
//!
//! # Where it may lift, and where it declines
//!
//! It hoists only when the call **is** the statement's whole expression (a bare
//! expression statement, a `let` initialiser, a `return` operand), and only the
//! arguments that own something. A lifted argument lands ahead of every
//! predecessor left behind, so one is lifted only while every argument before it is
//! [`is_inert`] — a storage read or a constant; the first predecessor that can act
//! closes the door for the rest. Anywhere else it declines and leaks, which is the
//! safe direction: reordering a conditional or an operand past an unproved side
//! effect would be a miscompile, while a leak is a missed optimisation.
//!
//! Entry: a row of the blocking-checks schedule, before `drop_insertion` (whose
//! vocabulary it widens) and after `ownership`.
//!
//! The temp is given the argument's own type and span, so the release filed against
//! it has the same shape the analysis files for a `let`-bound value — the point is
//! naming, not changing what the teardown does.

use std::mem;

use axle_common::lang::Mutability;
use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    ArraySize, CastKind, HirBlock, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind, HirType,
    HirVariableDecl, NodeIdAllocator,
};

use crate::hir_passes::LocalMinter;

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
    /// The arguments of the root expression, with what owns them. A `new T(…)`
    /// hands its arguments the way a call does, and a strong `Shared` rvalue
    /// handed to a constructor is owed a release for the same reason one handed
    /// to a function is: the constructor stores it and raises its count, and
    /// nothing else names the caller's own end.
    fn root_args(expr: &mut HirExpr) -> Option<(&mut Vec<HirExpr>, ArgsOwner)> {
        match &mut expr.kind {
            HirExprKind::Call(c) => Some((&mut c.args, ArgsOwner::Call)),
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => Some((&mut a.args, ArgsOwner::Constructor)),
            _ => None,
        }
    }

    /// Replace each owned rvalue argument of `call` with a read of a fresh
    /// local, returning the declarations to place ahead of the statement.
    fn bind_args(&mut self, call: &mut HirExpr) -> Vec<HirStmt> {
        let Some((args, owner)) = Self::root_args(call) else {
            return Vec::new();
        };
        let mut decls = Vec::new();
        for arg in args.iter_mut() {
            if !needs_a_name(arg, owner) {
                // Lifting a *subset* of the arguments is not lifting them "in
                // order": a hoisted one lands ahead of every predecessor left
                // behind, unobservable only while those predecessors are inert.
                // The first one that can act closes the door on the rest —
                // closing it leaks, the trade this pass takes where it declines.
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

    /// The argument-bearing expression a statement *is*, when it is one — the
    /// only position this pass hoists out of. See the module docs for why the
    /// nested positions decline.
    fn root_with_args(stmt: &mut HirStmt) -> Option<&mut HirExpr> {
        let e = match &mut stmt.kind {
            HirStmtKind::Expression(e) => e,
            HirStmtKind::Return(Some(e)) => e,
            HirStmtKind::VariableDecl(d) => d.init.as_mut()?,
            _ => return None,
        };
        Self::root_args(e).is_some().then_some(e)
    }
}

impl HirStmtRewrite for Binder<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        // A call in the block's **value position** is a root call too, and the
        // statements its arguments need have nowhere to go — so the tail is
        // materialised into a binding, which both gives the decls a place and
        // keeps the block's value the same expression. A `Unit` tail is declined
        // (the leak this pass takes where it cannot place a name): it has no
        // value to bind, and a `Unit` local is a slot nothing reads.
        if let Some(boxed) = block.result.as_mut() {
            let result: &mut HirExpr = boxed.as_mut();
            if Binder::root_args(result).is_some() && result.ty != HirType::Unit {
                let decls = self.bind_args(result);
                if !decls.is_empty() {
                    let span = result.span;
                    let ty = result.ty.clone();
                    let local =
                        self.minter
                            .fresh(|id| format!("own$tail${}", id.0), ty.clone(), span);
                    let value = mem::replace(
                        result,
                        HirExpr::new(
                            self.ids.fresh(),
                            span,
                            ty.clone(),
                            HirExprKind::Local(local),
                        ),
                    );
                    block.stmts.extend(decls);
                    block.stmts.push(HirStmt::new(
                        HirStmtKind::VariableDecl(HirVariableDecl {
                            local,
                            name: format!("own$tail${}", local.0),
                            ty,
                            init: Some(value),
                            mutability: Mutability::Mutable,
                        }),
                        span,
                    ));
                }
            }
        }
        walk_block_rewrite(self, block);
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let Some(call) = Binder::root_with_args(&mut stmt) {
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
    // A payload projection reads the handle and yields the object. It writes,
    // allocates, calls and throws nothing — which is what the exclusion list
    // below is made of, and the reason a method on a `Shared` receiver (whose
    // receiver is such a cast) must not close the door on its own arguments.
    if let HirExprKind::Cast(c) = &e.kind {
        return matches!(
            c.kind,
            CastKind::SharedPayload | CastKind::SharedArrayPayload
        );
    }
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

/// `true` for an argument that owns a reference the caller owes a release for,
/// and has no name to file it under.
///
/// Two halves, and both are necessary. The **type** must be one whose count the
/// caller holds: an owning allocation `drop_insertion` reclaims by naming it,
/// and a strong `Shared`, whose discipline is exactly-*balanced* — a balance
/// needs both ends named, and an rvalue handed straight to a **co-owning**
/// callee is the case that proves it: the container inc's what it stores, so the
/// caller's count is left with no owner, the count never returns to zero, and
/// the element is never destructed. Naming the temp balances both — a borrowing
/// callee leaves the temp's count to its scope exit, a co-owning one has already
/// raised it.
///
/// And the expression must not already have an owner: [`is_already_named`] for
/// the names and views, and a value **assigned somewhere** is owned by that
/// destination — `depth(self.a = new shared Node(1))` stores a count into a
/// field, and naming the store's value again would file a second release for it.
///
/// The **receiver** settles the rest. A function may borrow, so an owning rvalue
/// outlives the call and its temporary owes the release; a constructor stores
/// what it is handed, so an owning allocation is the object's from that point.
/// Only the balanced discipline still owes the caller an end there, which is why
/// the `Constructor` arm is `Shared`-only — [`ArgsOwner`] carries the argument.
fn needs_a_name(arg: &HirExpr, owner: ArgsOwner) -> bool {
    let owned = matches!(
        arg.ty,
        HirType::Array {
            size: ArraySize::Dynamic,
            ..
        } | HirType::HeapOwned(_)
            | HirType::HeapShared(_)
    );
    if !owned || is_already_named(arg) {
        return false;
    }
    owner == ArgsOwner::Call || matches!(arg.ty, HirType::HeapShared(_))
}

/// What receives the arguments an expression carries, which decides whether an
/// owning rvalue handed there still owes its caller a release.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgsOwner {
    /// A function or method. It may only borrow what it is handed, so an owning
    /// rvalue outlives the call and its temporary owes the release.
    Call,
    /// A `new T(…)`. A constructor stores what it is handed, so an owning
    /// allocation is the object's from that point and a temporary named for it
    /// would be released a second time — by the temp, then by the field's own
    /// teardown.
    Constructor,
}

/// Whether the expression's value already has an owner — a place the program
/// holds it under, or a view of one.
///
/// A name (a local, a parameter, a global), a projection naming storage its
/// container owns, a `Shared<T>` handle seen as its payload (the handle's object
/// lent for one call, whose count the handle keeps), and a **store** — an
/// `Assign`'s value belongs to its lvalue, and that store is what files the
/// acquisition. Naming any of them again would file a second release for one
/// value.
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
                | HirExprKind::Assign(_)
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
        assert!(needs_a_name(
            &a_call(Vec::new(), owned_ty()),
            ArgsOwner::Call
        ));

        // A constructor takes possession of an owning allocation, so naming the
        // temporary would file a second release for it. A strong `Shared` is the
        // exception: the count the constructor raised is the caller's to give
        // back, which is what makes a `new T(new shared U())` balanced.
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        assert!(needs_a_name(
            &a_call(Vec::new(), shared_ty),
            ArgsOwner::Constructor
        ));
        assert!(!needs_a_name(
            &a_call(Vec::new(), owned_ty()),
            ArgsOwner::Constructor
        ));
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
            assert!(!needs_a_name(&node(named, owned_ty()), ArgsOwner::Call));
        }
    }

    /// And the other half: an unowned type is not this pass's business, name
    /// or no name.
    #[test]
    fn test_needs_a_name_refuses_an_unowned_type() {
        assert!(!needs_a_name(
            &a_call(Vec::new(), HirType::I64),
            ArgsOwner::Call
        ));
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
        assert!(!needs_a_name(&field, ArgsOwner::Call));
    }
}
