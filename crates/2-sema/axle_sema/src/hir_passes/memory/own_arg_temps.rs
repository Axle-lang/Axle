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
//! `new Holder(share new G())` leaks that end. An owning allocation passed to a
//! constructor is the object's from that point, and naming it would release it
//! twice.
//!
//! # Where it may lift, and where it declines
//!
//! It hoists only when the call **is** the statement's whole expression (a bare
//! expression statement, a `let` initialiser, a `return` operand, a block's
//! value), and only the arguments that own something. A lifted argument lands
//! ahead of every predecessor left behind, so one is lifted only while every
//! argument before it is inert ([`is_inert`]): a storage read, a constant, or an
//! integer width change of one. The first predecessor that can act closes the
//! door for the rest.
//!
//! The receiver's handle and an indirect call's callee expression are evaluated
//! with the call and obey the same rule: a handle read out of an index or a call
//! pins the order. Anywhere else the pass declines and leaks, which is the safe
//! direction: reordering a conditional or an operand past an unproved side
//! effect would be a miscompile, while a leak is a missed optimisation.
//!
//! The receiver of a method on a `Shared<T>` is a payload cast over the handle
//! (`make().getVox(1)` reads `make() as Store`). The cast is a lent view and
//! names nothing; when the handle under it is an unbound rvalue it is the
//! handle that is named, so its count is given back at scope exit. A handle
//! that is already a name keeps its one owner. Only argument 0 of a method call
//! is looked through; a field read on an unbound call result (`make().n`) is not
//! an argument position and stays unnamed.
//!
//! The temp is given the argument's own type and span, so the release filed
//! against it has the same shape the analysis files for a `let`-bound value —
//! the point is naming, not changing what the teardown does.
//!
//! Entry: a row of the blocking-checks schedule, before `drop_insertion` (whose
//! vocabulary it widens) and after `ownership`.

use std::mem;

use axle_common::lang::Mutability;
use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    naming, ArraySize, CastKind, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirProgram,
    HirStmt, HirStmtKind, HirType, HirVariableDecl, LocalId, NodeIdAllocator,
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

/// What the pass does with one argument of a root call.
enum Lift {
    /// The argument owes a release and now has a name: the declaration to place
    /// ahead of the statement.
    Named(Box<HirStmt>),
    /// Nothing to name, and the argument is inert, so a later argument may still
    /// be lifted past it.
    Passed,
    /// Nothing to name, and the argument can act. A lifted argument lands ahead
    /// of every predecessor left behind, which is unobservable only while those
    /// predecessors are inert, so the door closes on the arguments after this
    /// one. Closing it leaks, the trade this pass takes where it declines.
    Closes,
}

struct Binder<'a> {
    minter: &'a mut LocalMinter,
    ids: &'a mut NodeIdAllocator,
}

impl Binder<'_> {
    /// The arguments of the root expression, with what owns them.
    ///
    /// A `new T(…)` hands its arguments the way a call does, and a strong
    /// `Shared` rvalue handed to a constructor is owed a release for the same
    /// reason one handed to a function is: the constructor stores it and raises
    /// its count, and nothing else names the caller's own end.
    fn root_args(expr: &mut HirExpr) -> Option<(&mut Vec<HirExpr>, ArgsOwner)> {
        match &mut expr.kind {
            HirExprKind::Call(c) => {
                let owner = match c.target {
                    HirCallTarget::Method { .. } | HirCallTarget::TraitMethod { .. } => {
                        ArgsOwner::Method
                    }
                    HirCallTarget::Function(_)
                    | HirCallTarget::Builtin(_)
                    | HirCallTarget::Constructor(_)
                    | HirCallTarget::VectorBuiltin { .. }
                    | HirCallTarget::Indirect(_)
                    | HirCallTarget::Import(_) => ArgsOwner::Call,
                };
                Some((&mut c.args, owner))
            }
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => Some((&mut a.args, ArgsOwner::Constructor)),
            _ => None,
        }
    }

    /// The argument-bearing expression a statement *is*, when it is one — the
    /// only position this pass hoists out of.
    fn root_with_args(stmt: &mut HirStmt) -> Option<&mut HirExpr> {
        let e = match &mut stmt.kind {
            HirStmtKind::Expression(e) => e,
            HirStmtKind::Return(Some(e)) => e,
            HirStmtKind::VariableDecl(d) => d.init.as_mut()?,
            _ => return None,
        };
        Self::root_args(e).is_some().then_some(e)
    }

    /// Whether `call` is an indirect call whose callee expression can act. It is
    /// evaluated with the call, after whatever is lifted ahead of it.
    fn has_acting_callee(call: &HirExpr) -> bool {
        match &call.kind {
            HirExprKind::Call(c) => c
                .target
                .indirect_callee()
                .is_some_and(|callee| !callee.is_binding_place()),
            _ => false,
        }
    }

    /// Replace each owned rvalue argument of `call` with a read of a fresh
    /// local, returning the declarations to place ahead of the statement.
    fn bind_args(&mut self, call: &mut HirExpr) -> Vec<HirStmt> {
        if Self::has_acting_callee(call) {
            return Vec::new();
        }
        let Some((args, owner)) = Self::root_args(call) else {
            return Vec::new();
        };
        let mut decls = Vec::new();
        for (index, arg) in args.iter_mut().enumerate() {
            match self.lift_argument(arg, owner, index) {
                Lift::Named(decl) => decls.push(*decl),
                Lift::Passed => {}
                Lift::Closes => break,
            }
        }
        decls
    }

    /// Decide `arg`, argument number `index` of a call owned by `owner`.
    fn lift_argument(&mut self, arg: &mut HirExpr, owner: ArgsOwner, index: usize) -> Lift {
        let is_receiver = owner == ArgsOwner::Method && index == 0;
        if let Some(handle) = Self::payload_handle(arg).filter(|_| is_receiver) {
            return self.lift_receiver_handle(handle);
        }
        if owner.owes_release_for(arg) {
            Lift::Named(Box::new(self.bind_to_temp(arg, naming::own_argument_temp)))
        } else if is_inert(arg) {
            Lift::Passed
        } else {
            Lift::Closes
        }
    }

    /// The handle under a payload cast, when `arg` is one.
    fn payload_handle(arg: &mut HirExpr) -> Option<&mut HirExpr> {
        match &mut arg.kind {
            HirExprKind::Cast(cast) if is_payload_cast(cast.kind) => Some(&mut cast.expr),
            _ => None,
        }
    }

    /// The receiver of a method on a `Shared<T>` is the handle seen as its
    /// payload. The payload is the lent view; the handle underneath is the value
    /// that owns a count, and an unbound call result there has no name to release
    /// it under. It is the first argument, so naming it overtakes nothing; a
    /// handle read that can throw (`slots[i].m(make())`) is still evaluated after
    /// what is lifted, so it closes the door.
    fn lift_receiver_handle(&mut self, handle: &mut HirExpr) -> Lift {
        if ArgsOwner::Call.owes_release_for(handle) {
            Lift::Named(Box::new(
                self.bind_to_temp(handle, naming::own_argument_temp),
            ))
        } else if handle.is_binding_place() {
            Lift::Passed
        } else {
            Lift::Closes
        }
    }

    /// Swap `expr` for a read of a fresh local named by `name_of`, and return the
    /// declaration that initialises the local with the original value.
    fn bind_to_temp(&mut self, expr: &mut HirExpr, name_of: fn(LocalId) -> String) -> HirStmt {
        let span = expr.span;
        let ty = expr.ty.clone();
        let local = self.minter.fresh(name_of, ty.clone(), span);
        let read = HirExpr::new(
            self.ids.fresh(),
            span,
            ty.clone(),
            HirExprKind::Local(local),
        );
        let init = mem::replace(expr, read);
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local,
                name: name_of(local),
                ty,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            span,
        )
    }

    /// A call in the block's **value position** is a root call too, and the
    /// statements its arguments need have nowhere to go: the tail is
    /// materialised into a binding, which gives the declarations a place and
    /// keeps the block's value the same expression. A `Unit` tail is declined
    /// (the leak this pass takes where it cannot place a name): it has no value
    /// to bind, and a `Unit` local is a slot nothing reads.
    fn materialise_tail(&mut self, block: &mut HirBlock) {
        let Some(tail) = block.result.as_deref_mut() else {
            return;
        };
        if Self::root_args(tail).is_none() || tail.ty == HirType::Unit {
            return;
        }
        let decls = self.bind_args(tail);
        if decls.is_empty() {
            return;
        }
        let value = self.bind_to_temp(tail, naming::own_tail_temp);
        block.stmts.extend(decls);
        block.stmts.push(value);
    }
}

impl HirStmtRewrite for Binder<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        self.materialise_tail(block);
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
/// inert and a run of owned arguments lifts whole. A payload projection adds
/// nothing to its operand: it is as inert as the handle it reads, so a method on
/// a `Shared` receiver that is a plain name does not close the door on its own
/// arguments, while one read out of an index or a call does.
fn is_inert(e: &HirExpr) -> bool {
    // The address of a name, or of a field down a chain of names, is computed
    // from storage nothing else writes while the arguments evaluate.
    if let HirExprKind::AddrOf(place) = &e.kind {
        return place.is_binding_place();
    }
    if let HirExprKind::Cast(c) = &e.kind {
        if is_payload_cast(c.kind) {
            return c.expr.is_binding_place();
        }
        // An integer width change of an operand that can neither trap nor act
        // (`0 as i64`, the literal a parameter of another width receives) does
        // no work a reordering could expose.
        return e.is_repeatable_operand();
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

/// What receives the arguments an expression carries, which decides whether an
/// owning rvalue handed there still owes its caller a release.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArgsOwner {
    /// A function or method. It may only borrow what it is handed, so an owning
    /// rvalue outlives the call and its temporary owes the release.
    Call,
    /// A method. Owns like [`Self::Call`], and additionally its first argument
    /// is the receiver: a `Shared<T>` handle seen as its payload, whose
    /// underlying handle is named when it is an unbound rvalue.
    Method,
    /// A `new T(…)`. A constructor stores what it is handed, so an owning
    /// allocation is the object's from that point and a temporary named for it
    /// would be released a second time — by the temp, then by the field's own
    /// teardown.
    Constructor,
}

impl ArgsOwner {
    /// `true` for an argument that owns a reference the caller owes a release
    /// for, and has no name to file it under.
    ///
    /// Two halves, and both are necessary. The **type** must be one whose count
    /// the caller holds: an owning allocation `drop_insertion` reclaims by naming
    /// it, and a strong `Shared`, whose discipline is exactly-*balanced* — a
    /// balance needs both ends named, and an rvalue handed straight to a
    /// **co-owning** callee is the case that proves it: the container inc's what
    /// it stores, so the caller's count is left with no owner, the count never
    /// returns to zero, and the element is never destructed. Naming the temp
    /// balances both — a borrowing callee leaves the temp's count to its scope
    /// exit, a co-owning one has already raised it.
    ///
    /// And the expression must not already have an owner: [`has_an_owner`] for
    /// the names and views, and a value **assigned somewhere** is owned by that
    /// destination — `depth(self.a = share new Node(1))` stores a count into a
    /// field, and naming the store's value again would file a second release for
    /// it.
    ///
    /// The **receiver** settles the rest. A function may borrow, so an owning
    /// rvalue outlives the call and its temporary owes the release; a constructor
    /// stores what it is handed, so an owning allocation is the object's from that
    /// point. Only the balanced discipline still owes the caller an end there,
    /// which is why the `Constructor` arm is `Shared`-only.
    fn owes_release_for(self, arg: &HirExpr) -> bool {
        let owned = matches!(
            arg.ty,
            HirType::Array {
                size: ArraySize::Dynamic,
                ..
            } | HirType::HeapOwned(_)
                | HirType::HeapShared(_)
        );
        if !owned || has_an_owner(arg) {
            return false;
        }
        self != ArgsOwner::Constructor || matches!(arg.ty, HirType::HeapShared(_))
    }
}

/// Whether a cast projects a `Shared<T>` handle to its payload.
fn is_payload_cast(kind: CastKind) -> bool {
    matches!(kind, CastKind::SharedPayload | CastKind::SharedArrayPayload)
}

/// Whether the expression's value already has an owner — a place the program
/// holds it under, or a view of one.
///
/// A name (a local, a parameter, a global), a projection naming storage its
/// container owns, a `Shared<T>` handle seen as its payload (the handle's object
/// lent for one call, whose count the handle keeps), and a **store** — an
/// `Assign`'s value belongs to its lvalue, and that store is what files the
/// acquisition. Naming any of them again would file a second release for one
/// value. The address of such a place (`&a`, a struct lent to a by-address
/// parameter) is a view of it, owned by whoever owns the place; the address of an
/// unowned value (`&make()`) is not.
fn has_an_owner(e: &HirExpr) -> bool {
    match &e.kind {
        HirExprKind::Cast(c) => is_payload_cast(c.kind),
        HirExprKind::AddrOf(place) => has_an_owner(place),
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
    fn test_owes_release_accepts_an_owned_call_result() {
        assert!(ArgsOwner::Call.owes_release_for(&a_call(Vec::new(), owned_ty())));

        // A constructor takes possession of an owning allocation, so naming the
        // temporary would file a second release for it. A strong `Shared` is the
        // exception: the count the constructor raised is the caller's to give
        // back, which is what makes a `new T(share new U())` balanced.
        let shared_ty = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        assert!(ArgsOwner::Constructor.owes_release_for(&a_call(Vec::new(), shared_ty)));
        assert!(!ArgsOwner::Constructor.owes_release_for(&a_call(Vec::new(), owned_ty())));
    }

    /// The half that keeps it from naming everything: a bare local already is
    /// a name, and a second one would give the storage a second releaser.
    #[test]
    fn test_owes_release_refuses_a_value_that_already_has_one() {
        for named in [
            HirExprKind::Local(LocalId::new(0)),
            HirExprKind::Param(ParamId::new(0)),
            HirExprKind::SelfExpr,
        ] {
            assert!(!ArgsOwner::Call.owes_release_for(&node(named, owned_ty())));
        }
    }

    /// The address of a held place is a view, not a second owner: a struct lent
    /// to a by-address parameter is `&a`, and naming the pointer would file a
    /// release for storage the frame already tears down. The address of a call
    /// result owns nothing and is still named.
    #[test]
    fn test_owes_release_refuses_the_address_of_a_held_place_only() {
        let pointer = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let lent = |inner: HirExpr| node(HirExprKind::AddrOf(Box::new(inner)), pointer.clone());
        let held = lent(node(HirExprKind::Local(LocalId::new(0)), HirType::I64));
        assert!(!ArgsOwner::Call.owes_release_for(&held));
        assert!(is_inert(&held), "the address of a name moves past nothing");
        let temporary = lent(a_call(Vec::new(), HirType::I64));
        assert!(ArgsOwner::Call.owes_release_for(&temporary));
        assert!(!is_inert(&temporary));
    }

    /// And the other half: an unowned type is not this pass's business, name
    /// or no name.
    #[test]
    fn test_owes_release_refuses_an_unowned_type() {
        assert!(!ArgsOwner::Call.owes_release_for(&a_call(Vec::new(), HirType::I64)));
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
    fn test_owes_release_refuses_a_field_projection() {
        let field = node(
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(node(HirExprKind::SelfExpr, HirType::I64)),
                0,
                TypeId::new(1),
            )),
            owned_ty(),
        );
        assert!(!ArgsOwner::Call.owes_release_for(&field));
    }

    // ── the receiver position ────────────────────────────────────────────

    fn shared_ty() -> HirType {
        HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))))
    }

    /// `handle as Store`: the payload view a method on a `Shared<Store>` takes.
    fn payload_of(handle: HirExpr) -> HirExpr {
        node(
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(handle),
                to: HirType::User(TypeId::new(1)),
                kind: CastKind::SharedPayload,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
            HirType::User(TypeId::new(1)),
        )
    }

    fn a_method_call(target: HirCallTarget, receiver: HirExpr) -> HirExpr {
        node(
            HirExprKind::Call(HirCallExpr {
                target,
                args: vec![receiver, node(HirExprKind::IntLiteral(1), HirType::I32)],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
            HirType::I32,
        )
    }

    fn method_target() -> HirCallTarget {
        HirCallTarget::Method {
            class: TypeId::new(1),
            method: axle_hir::MethodId::new(0),
        }
    }

    fn bind(call: &mut HirExpr) -> Vec<HirStmt> {
        let mut minter = LocalMinter::from_seed(10);
        let mut ids = NodeIdAllocator::new(100);
        Binder {
            minter: &mut minter,
            ids: &mut ids,
        }
        .bind_args(call)
    }

    /// `make().getVox(1)`: the handle under the receiver's payload cast is an
    /// unbound call result, so it is named and the cast now projects the name.
    #[test]
    fn test_bind_args_names_the_handle_under_a_method_receiver() {
        let make = a_call(Vec::new(), shared_ty());
        let mut call = a_method_call(method_target(), payload_of(make));
        let decls = bind(&mut call);
        assert_eq!(decls.len(), 1);
        let HirExprKind::Call(c) = &call.kind else {
            panic!("the root stays a call");
        };
        let HirExprKind::Cast(cast) = &c.args[0].kind else {
            panic!("the receiver stays a payload cast");
        };
        assert!(matches!(cast.expr.kind, HirExprKind::Local(_)));
    }

    fn indexed_handle() -> HirExpr {
        node(
            HirExprKind::Index(axle_hir::HirIndexExpr {
                receiver: Box::new(node(HirExprKind::Local(LocalId::new(0)), owned_ty())),
                idx: Box::new(node(HirExprKind::Local(LocalId::new(1)), HirType::I64)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
            shared_ty(),
        )
    }

    /// `slots[i].m(make())`: the receiver read can throw, so lifting `make()`
    /// ahead of it would run the allocation first.
    #[test]
    fn test_bind_args_declines_past_a_receiver_that_can_throw() {
        let mut call = a_method_call(method_target(), payload_of(indexed_handle()));
        call = match call.kind {
            HirExprKind::Call(mut c) => {
                c.args[1] = a_call(Vec::new(), shared_ty());
                node(HirExprKind::Call(c), HirType::I32)
            }
            other => node(other, HirType::I32),
        };
        assert!(bind(&mut call).is_empty());
    }

    fn cast_to_i64(kind: CastKind, operand: HirExpr) -> HirExpr {
        node(
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(operand),
                to: HirType::I64,
                kind,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
            HirType::I64,
        )
    }

    /// A literal handed to a parameter of another width arrives as `0 as i64`.
    /// The widening does no work, so it must not close the door on the owned
    /// argument that follows it: that argument's temporary would otherwise
    /// never be released.
    #[test]
    fn test_is_inert_accepts_an_integer_width_change_of_a_constant() {
        let literal = node(HirExprKind::IntLiteral(0), HirType::I32);
        assert!(is_inert(&cast_to_i64(CastKind::IntWidening, literal)));
        let named = node(HirExprKind::Local(LocalId::new(0)), HirType::I32);
        assert!(is_inert(&cast_to_i64(CastKind::IntTruncation, named)));
    }

    /// A cast stays inert only while it can neither trap nor act: a checked
    /// narrowing aborts on an operand that does not fit, and a cast over a call
    /// carries the call's effect.
    #[test]
    fn test_is_inert_refuses_a_cast_that_can_trap_or_act() {
        let literal = node(HirExprKind::IntLiteral(0), HirType::I64);
        assert!(!is_inert(&cast_to_i64(
            CastKind::CheckedIntNarrowing,
            literal
        )));
        let call = a_call(Vec::new(), HirType::I32);
        assert!(!is_inert(&cast_to_i64(CastKind::IntWidening, call)));
    }

    /// A payload view is exactly as inert as the handle under it.
    #[test]
    fn test_is_inert_follows_the_payload_cast_operand() {
        let named = payload_of(node(HirExprKind::Local(LocalId::new(0)), shared_ty()));
        assert!(is_inert(&named));
        assert!(!is_inert(&payload_of(indexed_handle())));
        assert!(!is_inert(&payload_of(a_call(Vec::new(), shared_ty()))));
    }

    /// An indirect call whose callee expression is a call pins the order.
    #[test]
    fn test_bind_args_declines_when_the_indirect_callee_can_act() {
        let callee = a_call(Vec::new(), HirType::I64);
        let mut call = a_method_call(
            HirCallTarget::Indirect(Box::new(callee)),
            a_call(Vec::new(), owned_ty()),
        );
        assert!(bind(&mut call).is_empty());
    }

    /// A receiver whose handle is already a local keeps its one owner.
    #[test]
    fn test_bind_args_leaves_a_named_receiver_handle_alone() {
        let named = node(HirExprKind::Local(LocalId::new(0)), shared_ty());
        let mut call = a_method_call(method_target(), payload_of(named));
        assert!(bind(&mut call).is_empty());
    }

    /// Only a method's first argument is a receiver; the same cast handed to a
    /// plain function is a lent view whose handle someone else holds.
    #[test]
    fn test_bind_args_does_not_look_under_a_function_argument_cast() {
        let make = a_call(Vec::new(), shared_ty());
        let mut call = a_method_call(
            HirCallTarget::Function(FunctionId::new(0)),
            payload_of(make),
        );
        assert!(bind(&mut call).is_empty());
    }
}
