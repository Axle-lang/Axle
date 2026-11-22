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
//! A `new T(…)` argument is that same position, and what the constructor does
//! with it decides the rest. One it only reads is lent, like a function's:
//! `new Holder(new Tag(5))` over a constructor that copies `t.v` leaves the
//! `Tag` with the caller, who releases it. One it parks in a field outlives the
//! call and is the object's from then on, so naming an owning allocation there
//! would release it twice; a strong `Shared` is the exception, since the field
//! co-owns the count it raises and the caller's own end has no name —
//! `new Holder(share new G())` leaks that end.
//!
//! # Where it may lift, and where it declines
//!
//! It lifts the owed arguments of every call in the **evaluated-in-order part**
//! of a statement's expression: a bare expression statement, a `let`
//! initialiser, a `return` operand, an `if` condition, and, below those, the
//! operands of arithmetic, comparison and bitwise operations, a unary, a cast,
//! the receiver of a field read, the value of a store into a place reached
//! without acting, the arguments of a call, and the condition or left side of
//! `?:`, `&&` and `||`. A block's value is a root position too, but only a call standing alone
//! there is lifted. The declarations land ahead of the statement, in the order
//! the expression evaluated them (the walk is in `operands.rs`).
//!
//! A lifted argument lands ahead of every operand left behind, so it is lifted
//! only while each operand before it is inert ([`is_inert`]: a storage read, a
//! constant, or an integer width change of one), or is a plain scalar that is
//! itself moved into a temp to keep its place — `peek(new A()) + peek(new B())`
//! becomes `let a = new A(); let first = peek(a); let b = new B();` and the
//! expression `first + peek(b)`. An acting operand that is not a plain scalar
//! (an object, a handle) cannot be copied into a temp without a second owner,
//! so it closes the walk: what follows it leaks. A read of a binding whose
//! address is taken somewhere in the function is an acting operand too, since a
//! lifted call can write it through the pointer.
//!
//! The receiver's handle and an indirect call's callee expression are evaluated
//! with the call and obey the same rule: a handle read out of an index or a call
//! pins the order.
//!
//! Declined, and so leaked, which is the safe direction (a reorder past an
//! unproved side effect is a miscompile, a leak a missed optimisation):
//!
//! - the right side of `&&` and `||` and both arms of `?:`, which run only on
//!   some paths: hoisting a `new` out of them would run it on a path that must
//!   not;
//! - a `while`, `do … while` or `for` condition, which runs every iteration where
//!   a declaration ahead of the loop runs once;
//! - the value stored through a pointer, or into a field or an element whose
//!   place is computed by something that acts (a call, an index that is not a
//!   name or a constant, a name whose address is taken); an index, a `match`
//!   and every shape whose operand order the walk does not model. A value
//!   stored into a name, or into a field or an element of one, is walked, and so
//!   is the value of a compound store into a name whose address is not taken.
//!
//! The receiver of a method on a `Shared<T>` is a payload cast over the handle
//! (`make().getVox(1)` reads `make() as Store`). The cast is a lent view and
//! names nothing; when the handle under it is an unbound rvalue it is the
//! handle that is named, so its count is given back at scope exit. A handle
//! that is already a name keeps its one owner. Only argument 0 of a method call
//! is looked through.
//!
//! The receiver of a field read is that same position: `make().n` evaluates
//! `make()` first and nothing names it, so the call result is named
//! (`let t = make(); t.n`) and released at the scope exit, the field read
//! staying a view into it. A `Shared` receiver is a payload view over the
//! handle, and the handle is what is named.
//!
//! A call result that is a view of one of the call's own arguments
//! (`peek(cell.view())` over an accessor returning a field) has an owner already
//! and is not named; a strong `Shared` result is the exception, since a getter
//! hands back a count of its own.
//!
//! The temp is given the argument's own type and span, so the release filed
//! against it has the same shape the analysis files for a `let`-bound value —
//! the point is naming, not changing what the teardown does.
//!
//! A call statement whose value it discards is the same position with nothing
//! around it (`make();`), and its result is named too.
//!
//! Entry: a row of the blocking-checks schedule, before `drop_insertion` (whose
//! vocabulary it widens) and after `ownership`.

mod operands;

use std::mem;

use axle_common::lang::Mutability;
use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};
use axle_hir::{
    naming, HirBlock, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirStmtKind,
    HirType, HirVariableDecl, LocalId, NodeIdAllocator,
};

use axle_hir_facts::ownership::retention::OwnershipFacts;
use axle_hir_facts::place::addr_taken::{self, AddressTaken};

use super::arg_owner::{is_payload_cast, ArgsOwner, CtorArgument};
use crate::hir_passes::LocalMinter;

/// Bind every owned rvalue argument of a root-position call.
///
/// Each body is lifted out of its function for the walk, so the rewrite holds
/// no `&mut` into the program while it mints locals and node ids. A callee's
/// answer comes from its stamps, read once into the facts before the walk.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    let mut ids = program.take_node_id_allocator();
    let bodies: Vec<usize> = program
        .functions
        .iter()
        .enumerate()
        .filter(|(_, f)| f.holds_a_body())
        .map(|(index, _)| index)
        .collect();
    for index in bodies {
        let Some(f) = program.functions.get_mut(index) else {
            continue;
        };
        let mut minter = LocalMinter::for_function(f);
        let mut body = mem::take(&mut f.body);
        let address_taken = addr_taken::collect(&body);
        let mut binder = Binder {
            minter: &mut minter,
            ids: &mut ids,
            facts: &facts,
            address_taken: &address_taken,
            program,
        };
        binder.rewrite_block(&mut body);
        if let Some(f) = program.functions.get_mut(index) {
            f.body = body;
            minter.commit_to(f);
        }
    }
    program.restore_node_id_allocator(ids);
}

struct Binder<'a> {
    minter: &'a mut LocalMinter,
    ids: &'a mut NodeIdAllocator,
    facts: &'a OwnershipFacts,
    /// The bindings of the function whose value a call can change through a
    /// pointer: a lifted call may run before a read of one of them that the
    /// source evaluated first.
    address_taken: &'a AddressTaken,
    /// The type declarations, read to tell a struct of plain data from one
    /// that owns a resource.
    program: &'a HirProgram,
}

impl Binder<'_> {
    /// Whether `arg`, handed to `owner`, owns something nobody else names: the
    /// type test of [`ArgsOwner::owes_release_for`], minus a call result that
    /// may name one of its own arguments
    /// ([`OwnershipFacts::result_names_an_argument`]) — its storage has an owner
    /// already. A callee no stamp narrowed answers that it may: a temporary left
    /// unnamed leaks at worst, a view named twice is released twice.
    fn owes_release(&self, owner: ArgsOwner, arg: &HirExpr) -> bool {
        let owed = owner.owes_release_for(arg) || self.owes_a_struct_value(owner, arg);
        owed && !self.facts.result_names_an_argument(arg) && !self.lends_plain_data(arg)
    }

    /// Whether `arg` is a call result of a struct type whose fields own
    /// storage, handed where nothing keeps it: its release is the struct's
    /// destructor, filed against a name, and an unbound one has none. A
    /// constructor keeps what it is handed, so a struct value passed to one is
    /// the object's.
    fn owes_a_struct_value(&self, owner: ArgsOwner, arg: &HirExpr) -> bool {
        let is_call = matches!(arg.kind, HirExprKind::Call(_));
        let owning_struct = matches!(arg.ty, HirType::User(id) if self.program.is_struct_type(id))
            && !self.program.is_inert_value_ty(&arg.ty);
        owner != ArgsOwner::Constructor && is_call && owning_struct
    }

    /// Whether `arg` lends a value that owns nothing by its address: a struct
    /// of plain data handed to a by-address parameter (`m.mul(r).mul(s)`).
    /// Naming it releases nothing and only copies the value into a slot.
    fn lends_plain_data(&self, arg: &HirExpr) -> bool {
        matches!(
            &arg.kind,
            HirExprKind::AddrOf(place) if self.program.is_inert_value_ty(&place.ty)
        )
    }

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

    /// What a declaration is initialised with.
    fn initialiser_of(decl: &mut HirStmt) -> Option<&mut HirExpr> {
        if let HirStmtKind::VariableDecl(d) = &mut decl.kind {
            d.init.as_mut()
        } else {
            None
        }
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

    /// What the constructor `allocation` runs does with each argument, in
    /// order; empty for anything that is not a `new T(…)`.
    fn constructor_arguments(&self, allocation: &HirExpr) -> Vec<CtorArgument> {
        self.facts
            .allocation_ctor_args(allocation)
            .into_iter()
            .map(|argument| match argument.retains() {
                true => CtorArgument::Kept,
                false => CtorArgument::Lent,
            })
            .collect()
    }

    /// The handle under a payload cast, when `arg` is one.
    fn payload_handle(arg: &mut HirExpr) -> Option<&mut HirExpr> {
        match &mut arg.kind {
            HirExprKind::Cast(cast) if is_payload_cast(cast.kind) => Some(&mut cast.expr),
            _ => None,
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

    /// The declaration that names an owned value a statement computes and
    /// throws away, standing in for the statement.
    ///
    /// `make();` for a `make` handing back a `Shared<T>` or an object is the
    /// argument position with nothing around it: the value is owed a release
    /// and has no name to file it under, so every such call leaked what it
    /// returned. Bound to a local, it is released at the scope exit, when
    /// `drop_insertion` proves the caller owns it.
    fn name_discarded_result(&mut self, stmt: &mut HirStmt) -> Option<HirStmt> {
        let HirStmtKind::Expression(value) = &mut stmt.kind else {
            return None;
        };
        let is_call = matches!(value.kind, HirExprKind::Call(_));
        if !is_call || !self.owes_release(ArgsOwner::Call, value) {
            return None;
        }
        Some(self.bind_to_temp(value, naming::own_discarded_temp))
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
        if let Some(operand) = stmt.once_evaluated_operand_mut() {
            let decls = self.lift_operand(operand);
            out.extend(decls);
        }
        if let Some(named) = self.name_discarded_result(&mut stmt) {
            stmt = named;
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
/// A read of a binding whose address is taken is not inert either: the lifted
/// call can write it through the pointer (`Residue::of` decides, with the
/// function's address-taken set).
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArraySize, CastKind, FunctionId, HirCallExpr, HirCallTarget, HirFieldExpr,
        HirLValue, HirNodeId, LocalId, ParamId, TypeId,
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

    /// `list.get(i)` hands back a count even though the slot may be empty, so a
    /// `Shared<T> | null` call result owes its release exactly as a plain
    /// handle does; a `null` literal holds nothing and owes none.
    #[test]
    fn test_owes_release_accepts_a_nullable_shared_call_result_and_refuses_null() {
        let handle = HirType::HeapShared(Box::new(HirType::User(TypeId::new(1))));
        let nullable = HirType::Nullable(Box::new(handle));
        assert!(ArgsOwner::Call.owes_release_for(&a_call(Vec::new(), nullable.clone())));
        assert!(!ArgsOwner::Call.owes_release_for(&node(HirExprKind::NullLiteral, nullable)));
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

    /// `h as Holder`, the non-null view of a nullable binding, is the
    /// binding's: naming it would file a second release beside `h`'s own.
    #[test]
    fn test_owes_release_refuses_a_cast_of_a_name() {
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let nullable = HirType::Nullable(Box::new(object.clone()));
        let named = node(HirExprKind::Local(LocalId::new(0)), nullable);
        let unwrapped = node(
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(named),
                to: object.clone(),
                kind: CastKind::NullableUnwrap,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
            object,
        );
        assert!(!ArgsOwner::Call.owes_release_for(&unwrapped));
    }

    /// The same cast over an unbound call result still owes the release: the
    /// cast retypes a value nothing names.
    #[test]
    fn test_owes_release_accepts_a_cast_of_a_call_result() {
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let nullable = HirType::Nullable(Box::new(object.clone()));
        let widened = node(
            HirExprKind::Cast(axle_hir::HirCastExpr {
                expr: Box::new(a_call(Vec::new(), object)),
                to: nullable.clone(),
                kind: CastKind::NullableWrap,
                narrowing_fit: Default::default(),
                signedness: Default::default(),
            }),
            nullable,
        );
        assert!(ArgsOwner::Call.owes_release_for(&widened));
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
        bind_with(call, &AddressTaken::default())
    }

    fn bind_with(call: &mut HirExpr, address_taken: &AddressTaken) -> Vec<HirStmt> {
        with_binder(address_taken, |binder| binder.bind_args(call))
    }

    /// Runs `walk` on a binder over an empty program, the fixture every direct
    /// test of the two walks shares.
    fn with_binder(
        address_taken: &AddressTaken,
        walk: impl FnOnce(&mut Binder<'_>) -> Vec<HirStmt>,
    ) -> Vec<HirStmt> {
        let mut minter = LocalMinter::from_seed(10);
        let mut ids = NodeIdAllocator::new(100);
        let program = HirProgram::new();
        let facts = OwnershipFacts::build(&program);
        let mut binder = Binder {
            minter: &mut minter,
            ids: &mut ids,
            facts: &facts,
            address_taken,
            program: &program,
        };
        walk(&mut binder)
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

    fn lift(expr: &mut HirExpr) -> Vec<HirStmt> {
        lift_with(expr, &AddressTaken::default())
    }

    fn lift_with(expr: &mut HirExpr, address_taken: &AddressTaken) -> Vec<HirStmt> {
        with_binder(address_taken, |binder| binder.lift_operand(expr))
    }

    /// `receiver.field#0`, an `i64` read.
    fn field_of(receiver: HirExpr) -> HirExpr {
        node(
            HirExprKind::Field(HirFieldExpr::new(Box::new(receiver), 0, TypeId::new(1))),
            HirType::I64,
        )
    }

    fn the_receiver(field: &HirExpr) -> &HirExpr {
        let HirExprKind::Field(f) = &field.kind else {
            panic!("the read stays a field read");
        };
        &f.receiver
    }

    /// `make().n`: the call result owns an object nothing names, so it is
    /// named and the read projects the name.
    #[test]
    fn test_lift_operand_names_a_call_result_a_field_is_read_from() {
        let mut read = field_of(a_call(Vec::new(), object_ty()));
        assert_eq!(lift(&mut read).len(), 1);
        assert!(matches!(the_receiver(&read).kind, HirExprKind::Local(_)));
    }

    /// `graph().surface` over a `Shared<Graph>` result: the payload view
    /// stays, and the handle under it is what is named.
    #[test]
    fn test_lift_operand_names_the_handle_under_a_shared_field_receiver() {
        let mut read = field_of(payload_of(a_call(Vec::new(), shared_ty())));
        assert_eq!(lift(&mut read).len(), 1);
        let HirExprKind::Cast(cast) = &the_receiver(&read).kind else {
            panic!("the receiver stays a payload cast");
        };
        assert!(matches!(cast.expr.kind, HirExprKind::Local(_)));
    }

    fn assign_to(target: HirLValue, value: HirExpr) -> HirExpr {
        node(
            HirExprKind::Assign(axle_hir::HirAssignExpr {
                target,
                value: Box::new(value),
            }),
            HirType::Unit,
        )
    }

    fn object_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    /// `n = make().size`: a name is no place to compute, so the value is the
    /// statement's first evaluation and its call result is named.
    #[test]
    fn test_lift_operand_names_a_receiver_in_the_value_stored_into_a_name() {
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = assign_to(HirLValue::Local(LocalId::new(0)), read);
        assert_eq!(lift(&mut store).len(), 1);
    }

    /// `receiver.field#0` as a place.
    fn field_place(receiver: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(receiver),
            index: 0,
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    /// `h.n = make().size`: the place reads `h` and nothing else, so the
    /// value's call result is named ahead of the store.
    #[test]
    fn test_lift_operand_names_a_receiver_in_the_value_stored_into_a_field_of_a_name() {
        let place = field_place(node(HirExprKind::Local(LocalId::new(1)), object_ty()));
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = assign_to(place, read);
        assert_eq!(lift(&mut store).len(), 1);
    }

    /// `other().n = make().size`: computing the place calls `other`, which a
    /// lifted `make()` would run before.
    #[test]
    fn test_lift_operand_declines_the_value_stored_into_a_field_of_a_call() {
        let place = field_place(a_call(Vec::new(), object_ty()));
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = assign_to(place, read);
        assert!(lift(&mut store).is_empty());
    }

    fn compound_into(target: HirLValue, value: HirExpr) -> HirExpr {
        node(
            HirExprKind::Compound(axle_hir::HirCompoundExpr {
                op: axle_hir::CompoundOp::Arith(axle_hir::ArithOp::Add),
                target,
                value: Box::new(value),
            }),
            HirType::Unit,
        )
    }

    /// `n += make().size`: `n` is read first, and nothing the call does can
    /// write it, so the call result is named ahead of the statement.
    #[test]
    fn test_lift_operand_names_a_receiver_in_a_compound_store_into_a_name() {
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = compound_into(HirLValue::Local(LocalId::new(0)), read);
        assert_eq!(lift(&mut store).len(), 1);
    }

    /// The same store over a name whose address is taken: the lifted call
    /// could write `n` through the pointer before the store reads it.
    #[test]
    fn test_lift_operand_declines_a_compound_store_into_an_address_taken_name() {
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = compound_into(HirLValue::Local(LocalId::new(0)), read);
        let taken = AddressTaken {
            locals: std::collections::HashSet::from([LocalId::new(0)]),
            params: std::collections::HashSet::new(),
        };
        assert!(lift_with(&mut store, &taken).is_empty());
    }

    /// The temporaries `own_arg_temps` declared at the top of `function`.
    fn own_temps(program: &HirProgram, function: &str) -> usize {
        crate::tests::user_fn(program, function)
            .body
            .stmts
            .iter()
            .filter_map(HirStmt::as_variable_decl)
            .filter(|decl| decl.name.starts_with(naming::OWN_TEMP_PREFIX))
            .count()
    }

    /// `m.add(r).add(r)` over a struct of plain data: the inner result is
    /// lent by address and owns nothing, so naming it would only copy it.
    #[test]
    fn test_pipeline_plain_struct_chain_names_no_temporary() {
        let program = crate::tests::analyze_code(
            "struct V {
    pub x : i32;
    pub fn add(self, b : V) : V { return V { x: self.x + b.x }; }
}
fn chain() : i32 {
    let m : V = V { x: 1 };
    let r : V = V { x: 2 };
    let n : V = m.add(r).add(r);
    return n.x;
}
fn main() : i32 { return chain() - 5; }
",
        )
        .expect("the fixture analyses");
        assert_eq!(own_temps(&program, "chain"), 0);
    }

    /// `makeSB(3).n` over a struct that holds a buffer: the call result owns
    /// it, and only a name can release it.
    #[test]
    fn test_pipeline_owning_struct_call_result_read_through_a_field_is_named() {
        let program = crate::tests::analyze_code(
            "struct SB {
    pub xs : i64[];
    pub n : i64;
}
@inline(never)
fn makeSB(n : i64) : SB { return SB { xs: new i64[n], n: n }; }
fn read() : i64 {
    let n : i64 = makeSB(3).n;
    return n;
}
fn main() : i32 { return (read() - 3) as i32; }
",
        )
        .expect("the fixture analyses");
        assert_eq!(own_temps(&program, "read"), 1);
    }

    /// The same chain over a struct that holds a buffer: the inner result owns
    /// it, and only a name can release it.
    #[test]
    fn test_pipeline_owning_struct_chain_names_the_inner_result() {
        let program = crate::tests::analyze_code(
            "struct B {
    pub xs : i32[];
    pub fn grow(self, n : i32) : B { return B { xs: new i32[(n + 1) as i64] }; }
}
fn chain() : i32 {
    let b : B = B { xs: new i32[1] };
    let c : B = b.grow(1).grow(2);
    return c.xs.length as i32;
}
fn main() : i32 { return chain() - 3; }
",
        )
        .expect("the fixture analyses");
        assert_eq!(own_temps(&program, "chain"), 1);
    }

    /// A field of a name already has an owner: naming it again would file a
    /// second release for one object.
    #[test]
    fn test_lift_operand_leaves_a_field_of_a_name() {
        let mut read = field_of(node(HirExprKind::Local(LocalId::new(0)), object_ty()));
        assert!(lift(&mut read).is_empty());
        assert!(matches!(the_receiver(&read).kind, HirExprKind::Local(_)));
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

    /// `f(n, make())` where a call can write `n` through its address: the read
    /// of `n` is copied into a temporary ahead of the lifted argument, so it
    /// still sees the value the source read first.
    #[test]
    fn test_bind_args_spills_an_address_taken_scalar_ahead_of_a_lifted_argument() {
        let mut taken = AddressTaken::default();
        taken.locals.insert(LocalId::new(0));
        let mut call = scalar_then_owned_call(HirType::I32);
        let decls = bind_with(&mut call, &taken);
        assert_eq!(decls.len(), 2);
        let HirStmtKind::VariableDecl(spill) = &decls[0].kind else {
            panic!("the first declaration is the spill");
        };
        let read = spill.init.as_ref().and_then(HirExpr::reads_local);
        assert_eq!(read, Some(LocalId::new(0)));
    }

    /// The control: the same shape with nothing taking the address lifts the
    /// argument with no spill.
    #[test]
    fn test_bind_args_lifts_past_a_scalar_nothing_can_write() {
        let mut call = scalar_then_owned_call(HirType::I32);
        assert_eq!(bind(&mut call).len(), 1);
    }

    /// An address-taken operand that is not a scalar cannot be copied, so it
    /// pins the walk and what follows is declined.
    #[test]
    fn test_bind_args_declines_past_an_address_taken_object() {
        let mut taken = AddressTaken::default();
        taken.locals.insert(LocalId::new(0));
        let mut call = scalar_then_owned_call(owned_ty());
        assert!(bind_with(&mut call, &taken).is_empty());
        let mut untaken = scalar_then_owned_call(owned_ty());
        assert_eq!(bind(&mut untaken).len(), 1);
    }

    /// `f(&n, make())`: the address of a name reads no value, so it stays inert
    /// although it is what puts `n` in the address-taken set.
    #[test]
    fn test_bind_args_lifts_past_the_address_of_a_name() {
        let mut taken = AddressTaken::default();
        taken.locals.insert(LocalId::new(0));
        let name = node(HirExprKind::Local(LocalId::new(0)), HirType::I64);
        let pointer = node(HirExprKind::AddrOf(Box::new(name)), HirType::I64);
        let mut call = a_call(vec![pointer, a_call(Vec::new(), owned_ty())], HirType::I32);
        assert_eq!(bind_with(&mut call, &taken).len(), 1);
    }

    /// `f(<local 0 of type first>, make())`.
    fn scalar_then_owned_call(first: HirType) -> HirExpr {
        a_call(
            vec![
                node(HirExprKind::Local(LocalId::new(0)), first),
                a_call(Vec::new(), owned_ty()),
            ],
            HirType::I32,
        )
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

    // ── constructor arguments, read from the front end ──────────────────

    /// The prefix of every local this pass mints for an owned argument.
    const TEMP_PREFIX: &str = "own$arg$";

    const TAG: &str = "class Tag {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    drop() {}
}
fn make(v : i32) : Tag { return new Tag(v); }
";

    /// How many arguments `function` of `source` had named, after the whole
    /// schedule ran: the pass reads what each constructor does with its
    /// parameters, which only a program resolved end to end can answer.
    fn named_arguments(source: &str, function: &str) -> usize {
        let program = crate::tests::analyze_code_uninlined(&format!("{TAG}{source}"));
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        f.locals
            .iter()
            .filter(|local| local.name.starts_with(TEMP_PREFIX))
            .count()
    }

    /// A constructor that only reads its argument lends it, exactly as a
    /// function does: the temporary is the caller's to release.
    #[test]
    fn test_bind_args_names_a_temporary_a_constructor_only_reads() {
        let source = "class Holder {
    pub n : i32;
    constructor(t : Tag) { self.n = t.v; }
}
fn scenario() : void { let h : Holder = new Holder(new Tag(5)); }
";
        assert_eq!(named_arguments(source, "scenario"), 1);
    }

    /// The same for a call result: it owns an allocation nobody names.
    #[test]
    fn test_bind_args_names_a_call_result_a_constructor_only_reads() {
        let source = "class Holder {
    pub n : i32;
    constructor(t : Tag) { self.n = t.v; }
}
fn scenario() : void { let h : Holder = new Holder(make(5)); }
";
        assert_eq!(named_arguments(source, "scenario"), 1);
    }

    /// A constructor that parks its `own` argument in a field owns it from then
    /// on: naming the temporary would release it a second time.
    #[test]
    fn test_bind_args_leaves_a_temporary_a_constructor_parks() {
        let source = "class Keeper {
    pub t : Tag;
    constructor(own t : Tag) { self.t = t; }
}
fn scenario() : void { let k : Keeper = new Keeper(new Tag(5)); }
";
        assert_eq!(named_arguments(source, "scenario"), 0);
    }

    /// A parameter declared `own` is taken, whatever the body does with it.
    #[test]
    fn test_bind_args_leaves_a_temporary_an_own_constructor_parameter_takes() {
        let source = "class Taker {
    pub n : i32;
    constructor(own t : Tag) { self.n = t.v; }
}
fn scenario() : void { let k : Taker = new Taker(new Tag(5)); }
";
        assert_eq!(named_arguments(source, "scenario"), 0);
    }

    /// What a lent argument is itself built from is argument position too: the
    /// inner temporary has no other name.
    #[test]
    fn test_bind_args_names_the_temporaries_of_nested_constructors() {
        let source = "class Mid {
    pub n : i32;
    constructor(t : Tag) { self.n = t.v; }
}
class Outer {
    pub n : i32;
    constructor(m : Mid) { self.n = m.n; }
}
fn scenario() : void { let o : Outer = new Outer(new Mid(new Tag(5))); }
";
        assert_eq!(named_arguments(source, "scenario"), 2);
    }

    /// The control: a function borrowing its argument was already named.
    #[test]
    fn test_bind_args_names_a_temporary_a_function_only_reads() {
        let source = "fn peek(t : Tag) : i32 { return t.v; }
fn scenario() : void { let n : i32 = peek(new Tag(5)); }
";
        assert_eq!(named_arguments(source, "scenario"), 1);
    }

    const CELL: &str = "fn peek(t : Tag) : i32 { return t.v; }
class Cell {
    t : Tag;
    constructor() { self.t = new Tag(1); }
    pub fn view(self) : Tag { return self.t; }
    pub fn fresh(self) : Tag { return new Tag(2); }
}
";

    /// An accessor handing back a field is a view of the receiver: the cell
    /// owns the tag, so the call result owes nobody a release.
    #[test]
    fn test_bind_args_leaves_a_call_result_that_is_a_view_of_its_receiver() {
        let source = format!("{CELL}fn scenario(c : Cell) : i32 {{ return peek(c.view()); }}");
        assert_eq!(named_arguments(&source, "scenario"), 0);
    }

    /// The control: a method building a fresh object hands the caller an
    /// allocation nothing else names.
    #[test]
    fn test_bind_args_names_a_call_result_that_is_a_fresh_object() {
        let source = format!("{CELL}fn scenario(c : Cell) : i32 {{ return peek(c.fresh()); }}");
        assert_eq!(named_arguments(&source, "scenario"), 1);
    }

    // ── operands in the middle of an expression ──────────────────────────

    const PEEK: &str = "fn peek(t : Tag) : i32 { return t.v; }
fn scale(n : i32) : i32 { return n * 2; }
";

    fn named_with_helpers(source: &str, function: &str) -> usize {
        named_arguments(&format!("{PEEK}{source}"), function)
    }

    /// The names of the compiler temporaries `function` declares at its top
    /// level, in statement order — the order the lifted values are evaluated in.
    fn temporaries_in_order(source: &str, function: &str) -> Vec<String> {
        let program = crate::tests::analyze_code_uninlined(&format!("{TAG}{PEEK}{source}"));
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .expect("the fixture declares the function");
        f.body
            .stmts
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                HirStmtKind::VariableDecl(decl) => Some(decl.name.clone()),
                _ => None,
            })
            .filter(|name| name.starts_with(naming::OWN_TEMP_PREFIX))
            .collect()
    }

    /// `peek(new Tag(1)) + peek(new Tag(2))`: the first operand acts, so it is
    /// evaluated into its own local before the second `new` runs. The declarations
    /// come out in the order the expression evaluated them.
    #[test]
    fn test_bind_args_lifts_binary_operands_in_evaluation_order() {
        let source = "fn scenario() : i32 {
    let sum : i32 = peek(new Tag(1)) + peek(new Tag(2));
    return sum;
}";
        let names = temporaries_in_order(source, "scenario");
        let kinds: Vec<&str> = names
            .iter()
            .map(
                |name| match name.starts_with(naming::OWN_OPERAND_TEMP_PREFIX) {
                    true => "operand",
                    false => "argument",
                },
            )
            .collect();
        assert_eq!(kinds, ["argument", "operand", "argument"], "{names:?}");
    }

    /// An `if` condition is evaluated once, ahead of the branch.
    #[test]
    fn test_bind_args_lifts_a_temporary_in_an_if_condition() {
        let source = "fn scenario() : i32 {
    if (peek(new Tag(1)) != 1) { return 1; }
    return 0;
}";
        assert_eq!(named_with_helpers(source, "scenario"), 1);
    }

    /// An argument of a call that is itself an argument is lifted too.
    #[test]
    fn test_bind_args_lifts_a_temporary_in_a_nested_call_argument() {
        let source = "fn scenario() : i32 {
    let doubled : i32 = scale(peek(new Tag(5)));
    return doubled;
}";
        assert_eq!(named_with_helpers(source, "scenario"), 1);
    }

    /// The right side of `&&` runs only when the left is true: hoisting its `new`
    /// would run it unconditionally.
    #[test]
    fn test_bind_args_leaves_the_right_side_of_a_short_circuit() {
        let source = "fn scenario(armed : bool) : i32 {
    if (armed && peek(new Tag(1)) == 1) { return 1; }
    return 0;
}";
        assert_eq!(named_with_helpers(source, "scenario"), 0);
    }

    /// The left side of `&&` always runs, so it is lifted.
    #[test]
    fn test_bind_args_lifts_the_left_side_of_a_short_circuit() {
        let source = "fn scenario(armed : bool) : i32 {
    if (peek(new Tag(1)) == 1 && armed) { return 1; }
    return 0;
}";
        assert_eq!(named_with_helpers(source, "scenario"), 1);
    }

    /// An arm of `?:` runs on one path only.
    #[test]
    fn test_bind_args_leaves_an_arm_of_a_conditional_value() {
        let source = "fn scenario(armed : bool) : i32 {
    let n : i32 = armed ? peek(new Tag(1)) : 0;
    return n;
}";
        assert_eq!(named_with_helpers(source, "scenario"), 0);
    }

    /// A loop condition runs every iteration; a declaration ahead of the loop
    /// would run once.
    #[test]
    fn test_bind_args_leaves_a_loop_condition() {
        let source = "fn scenario() : i32 {
    let mut i : i32 = 0;
    while (peek(new Tag(1)) > i) { i = i + 1; }
    return i;
}";
        assert_eq!(named_with_helpers(source, "scenario"), 0);
    }
}
