//! Give a name to an operand whose life nothing else holds: an owned rvalue or a text, so
//! a release can be filed against it, and a counted handle the call may release.
//!
//! It is the one pass that moves an operand ahead of its statement, so it alone answers
//! for the order operands are evaluated in.
//!
//! `drop_insertion` recognises sole ownership only in initialiser position, so a
//! value that never becomes a local is never released. This pass decides nothing
//! about ownership: it names the argument and lets the analysis that works on
//! names decide. The lift and decline rules are the pass's design page.
//!
//! Entry: a row of the blocking-checks schedule, before `drop_insertion` (whose
//! vocabulary it widens) and after `ownership`.

mod emptied_slot;
mod filled_in_place;
mod given_by_an_arm;
mod held_handles;
mod held_objects;
mod held_views;
mod holds;
mod in_place;
mod made_texts;
mod opened_block;
mod operand;
mod operands;
mod owned_value;
mod super_args;
mod unnamed;
mod waits_for_a_raise;

use std::collections::HashSet;
use std::mem;

use axle_common::lang::Mutability;
use axle_hir_core::ids::{FunctionId, LocalId};
use axle_hir_core::naming;

use axle_hir::expr::{HirExpr, HirExprKind, StorageOrigin};
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_block_rewrite, walk_stmt_rewrite, HirStmtRewrite};

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::place::addr_taken::{self, AddressTaken};

use self::held_views::ViewingBody;
use self::made_texts::MadeTexts;
use super::arg_owner::ArgsOwner;
use super::caller_reach::{CallerReach, FieldWriters, ViewLife};
use crate::hir_passes::LocalMinter;

/// Name, in every body of `program`, the values whose release or whose life needs a
/// name.
///
/// The functions leave the program for the walk: it writes one while it asks the
/// program about types. What a callee does was read from its stamps beforehand.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    let writers = FieldWriters::of(program, &facts);
    let reach = CallerReach::of(&writers, program);
    let mut life = ViewLife::of(&writers, program, &facts);
    let viewing: Vec<ViewingBody> = program
        .functions
        .iter()
        .map(|function| ViewingBody::of(function, &mut life))
        .collect();

    let mut ids = program.take_node_id_allocator();
    let quiet = waits_for_a_raise::quiet_functions(program);
    let mut functions = mem::take(&mut program.functions);
    let known = ProgramFacts {
        facts: &facts,
        reach: &reach,
        quiet: &quiet,
        types: program,
    };
    for (function, viewing) in functions.iter_mut().zip(viewing) {
        if function.holds_a_body() {
            Binder::rewrite_function(function, viewing, known, &mut ids);
        }
    }
    program.functions = functions;
    program.restore_node_id_allocator(ids);
}

/// What the walk of every body asks about the rest of the program.
#[derive(Clone, Copy)]
struct ProgramFacts<'a> {
    facts: &'a OwnershipFacts,
    /// Which calls may release an object the caller only reads.
    reach: &'a CallerReach<'a>,
    /// The functions a call to which never raises.
    quiet: &'a HashSet<FunctionId>,
    /// The type declarations, read to tell a struct of plain data from one that owns
    /// a resource. Its functions are out while the walk runs.
    types: &'a HirProgram,
}

/// The walk over one body.
struct Binder<'a> {
    known: ProgramFacts<'a>,
    ids: &'a mut NodeIdAllocator,
    minter: LocalMinter,
    /// What the function does with the names it gives to views.
    viewing: ViewingBody,
    /// Whether the texts the function makes still need a name.
    texts: MadeTexts,
    /// The bindings of the function whose value a call can change through a
    /// pointer: a lifted call may run before a read of one of them that the
    /// source evaluated first.
    address_taken: AddressTaken,
    /// The names declared at null where the body begins, for a handle whose view goes
    /// to a name declared earlier.
    waiting_at_entry: Vec<HirStmt>,
}

impl<'a> Binder<'a> {
    fn rewrite_function(
        function: &mut HirFunction,
        viewing: ViewingBody,
        known: ProgramFacts<'a>,
        ids: &'a mut NodeIdAllocator,
    ) {
        let mut binder = Binder {
            known,
            ids,
            minter: LocalMinter::for_function(function),
            viewing,
            texts: MadeTexts::of(function),
            address_taken: addr_taken::collect(&function.body),
            waiting_at_entry: Vec::new(),
        };

        binder.rewrite_block(&mut function.body);
        function
            .body
            .stmts
            .splice(0..0, binder.waiting_at_entry.drain(..));
        binder.note_unnamed(function.id, &function.body);
        binder.minter.commit_to(function);
    }
}

impl Binder<'_> {
    /// Whether `arg`, handed to `owner`, owns something nobody else names: the
    /// type test of [`ArgsOwner::owes_release_for`], minus a call result that
    /// may name one of its own arguments
    /// ([`OwnershipFacts::result_names_an_argument`]) — its storage has an owner
    /// already. A callee no stamp narrowed answers that it may: a temporary left
    /// unnamed leaks at worst, a view named twice is released twice.
    fn owes_release(&self, owner: ArgsOwner, arg: &HirExpr) -> bool {
        let owed = owner.owes_release_for(arg) || self.owes_a_value(owner, arg);
        owed && !self.known.facts.result_names_an_argument(arg) && !self.lends_plain_data(arg)
    }

    /// Whether `arg` lends a value that owns nothing by its address: a struct
    /// of plain data handed to a by-address parameter (`m.mul(r).mul(s)`).
    /// Naming it releases nothing and only copies the value into a slot.
    fn lends_plain_data(&self, arg: &HirExpr) -> bool {
        matches!(
            &arg.kind,
            HirExprKind::AddrOf(place) if self.known.types.is_inert_value_ty(&place.ty)
        )
    }

    /// Whether `call` takes argument `index`, `arg`, for its own. A counted
    /// handle is never given: the callee raises a count of its own beside the
    /// caller's.
    fn callee_takes(&self, call: &HirExpr, index: usize, arg: &HirExpr) -> bool {
        let HirExprKind::Call(c) = &call.kind else {
            return false;
        };
        !arg.ty.is_strong_refcounted() && self.known.facts.consumes_arg(&c.target, index)
    }

    /// The arguments of the root expression, with what owns them.
    ///
    /// A `new T(…)` hands its arguments the way a call does, and a strong
    /// `Shared` rvalue handed to a constructor is owed a release for the same
    /// reason one handed to a function is: the constructor stores it and raises
    /// its count, and nothing else names the caller's own end.
    fn root_args(expr: &mut HirExpr) -> Option<(&mut Vec<HirExpr>, ArgsOwner)> {
        match &mut expr.kind {
            HirExprKind::Call(c) => Some((&mut c.args, ArgsOwner::of_target(&c.target))),
            HirExprKind::StackAlloc(a)
            | HirExprKind::HeapAlloc(a)
            | HirExprKind::SharedAlloc(a) => Some((&mut a.args, ArgsOwner::Constructor)),
            _ => None,
        }
    }

    /// [`Self::root_args`] of an expression the caller only reads.
    fn args_of(expr: &HirExpr) -> Option<(&[HirExpr], ArgsOwner)> {
        match &expr.kind {
            HirExprKind::Call(c) => Some((&c.args, ArgsOwner::of_target(&c.target))),
            _ => expr
                .allocation_args()
                .map(|args| (args, ArgsOwner::Constructor)),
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

    /// Who receives each argument of `call`, in order. A constructor that only reads an
    /// argument is a call for that argument: the object does not take it over.
    fn receivers_of_arguments(&self, call: &HirExpr) -> Vec<ArgsOwner> {
        match Self::args_of(call) {
            None => Vec::new(),
            Some((args, receiver @ (ArgsOwner::Call | ArgsOwner::Method))) => {
                vec![receiver; args.len()]
            }
            Some((args, ArgsOwner::Constructor)) => {
                self.receivers_in_constructor(call.allocation_ctor_fid(), args)
            }
        }
    }

    /// Who receives each of `args`, handed to `constructor`, in order.
    fn receivers_in_constructor(
        &self,
        constructor: Option<FunctionId>,
        args: &[HirExpr],
    ) -> Vec<ArgsOwner> {
        self.known
            .facts
            .constructor_args(constructor, args)
            .iter()
            .map(|argument| match argument.retains() {
                true => ArgsOwner::Constructor,
                false => ArgsOwner::Call,
            })
            .collect()
    }

    /// The handle under a payload cast, when `arg` is one.
    fn payload_handle(arg: &mut HirExpr) -> Option<&mut HirExpr> {
        match &mut arg.kind {
            HirExprKind::Cast(cast) if cast.kind.is_shared_payload() => Some(&mut cast.expr),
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
    ///
    /// `spawn work();` owes the same for its handle: the task runs on whoever
    /// holds it, and only a cancel filed against a name tells the runtime to
    /// release what the task returns. `Thread::create(work, x);` holds `x` until
    /// its handle is given up. The name gets a block of its own, so the handle is
    /// given up at once and not when the function ends.
    fn name_discarded_result(&mut self, stmt: &mut HirStmt) -> Option<HirStmt> {
        let HirStmtKind::Expression(value) = &mut stmt.kind else {
            return None;
        };
        if Self::mints_a_handle(value) {
            let named = self.bind_to_temp(value, naming::own_discarded_temp);
            let span = named.span;
            let scope = HirBlock::new(vec![named], span);
            return Some(HirStmt::new(HirStmtKind::Block(scope), span));
        }
        self.owes_a_discarded_result(value)
            .then(|| self.bind_to_temp(value, naming::own_discarded_temp))
    }

    /// Whether `value` launches a task or a thread and hands its handle back.
    fn mints_a_handle(value: &HirExpr) -> bool {
        matches!(
            value.storage_origin(),
            StorageOrigin::Launch | StorageOrigin::ThreadHandle
        )
    }

    /// Whether `value` is the result of a call or of an `await`, and owns
    /// something.
    fn owes_a_discarded_result(&self, value: &HirExpr) -> bool {
        let is_result = matches!(
            value.storage_origin(),
            StorageOrigin::Call(_) | StorageOrigin::Awaited
        );
        is_result && self.owes_release(ArgsOwner::Call, value)
    }

    /// What `stmts` become, each rewritten in turn.
    fn rewrite_each(&mut self, stmts: Vec<HirStmt>) -> Vec<HirStmt> {
        let mut rewritten = Vec::new();
        for stmt in stmts {
            self.rewrite_stmt(stmt, &mut rewritten);
        }
        rewritten
    }

    /// The value a block yields runs after its statements, so what it owes is
    /// named at their end. The release side computes the value ahead of the
    /// releases when it reads what they free.
    fn lift_tail(&mut self, block: &mut HirBlock) {
        let Some(mut tail) = block.result.take() else {
            return;
        };
        let names = self.lift_operand(&mut tail);
        if names.is_empty() {
            block.result = Some(tail);
            return;
        }
        block.stmts.extend(names);
        block.end_with(*tail);
    }
}

impl HirStmtRewrite for Binder<'_> {
    fn rewrite_block(&mut self, block: &mut HirBlock) {
        walk_block_rewrite(self, block);
        self.lift_tail(block);
    }

    fn rewrite_stmt(&mut self, mut stmt: HirStmt, out: &mut Vec<HirStmt>) {
        if let Some(filling) = self.filling_of_the_receiver(&mut stmt) {
            out.extend(self.rewrite_each(filling));
            return;
        }
        if let Some(operand) = stmt.once_evaluated_operand_mut() {
            let decls = self.lift_operand(operand);
            out.extend(decls);
        }
        if let HirStmtKind::Throw(throw) = &mut stmt.kind {
            out.extend(self.lift_operand(&mut throw.value));
        }
        if let HirStmtKind::SuperCall(call) = &mut stmt.kind {
            out.extend(self.bind_super_args(call));
        }
        out.extend(self.hold_viewed(&mut stmt));
        if let Some(index) = self.name_index_of_an_emptied_slot(&mut stmt) {
            self.rewrite_stmt(index, out);
        }
        // A name declared ahead of the loop would be made once.
        if let Some(condition) = stmt.condition_of_each_turn_mut() {
            self.name_inside(condition);
        }
        if let Some(named) = self.name_discarded_result(&mut stmt) {
            stmt = named;
        }
        walk_stmt_rewrite(self, stmt, out);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, ParamId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirFieldExpr, HirLValue};
    use axle_hir::visitor::{walk_hir_stmt, HirVisit};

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

    /// The environment holds the handle, so naming a read of it would lower a
    /// count nothing raised.
    #[test]
    fn test_owes_release_refuses_a_captured_handle() {
        let captured = node(
            HirExprKind::EnvCapture(FieldIndex::new(0)),
            HirType::HeapShared(Box::new(HirType::User(TypeId::new(1)))),
        );
        assert!(!ArgsOwner::Call.owes_release_for(&captured));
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
        assert!(
            held.is_inert_operand(),
            "the address of a name moves past nothing"
        );
        let element_of = |base: HirExpr| {
            let element = HirExprKind::TupleAccess {
                base: Box::new(base),
                index: FieldIndex::new(0),
            };
            lent(node(element, HirType::I64))
        };
        let tuple = node(HirExprKind::Local(LocalId::new(0)), HirType::I64);
        assert!(
            !ArgsOwner::Call.owes_release_for(&element_of(tuple)),
            "an element is owned by whoever owns its tuple"
        );
        let temporary = lent(a_call(Vec::new(), HirType::I64));
        assert!(ArgsOwner::Call.owes_release_for(&temporary));
        assert!(!temporary.is_inert_operand());
    }

    /// And the other half: an unowned type is not this pass's business, name
    /// or no name.
    #[test]
    fn test_owes_release_refuses_an_unowned_type() {
        assert!(!ArgsOwner::Call.owes_release_for(&a_call(Vec::new(), HirType::I64)));
    }

    // ── the order rule ───────────────────────────────────────────────────

    /// `h as Holder`, the non-null view of a nullable binding, is the
    /// binding's: naming it would file a second release beside `h`'s own.
    #[test]
    fn test_owes_release_refuses_a_cast_of_a_name() {
        let object = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))));
        let nullable = HirType::Nullable(Box::new(object.clone()));
        let named = node(HirExprKind::Local(LocalId::new(0)), nullable);
        let unwrapped = node(
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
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
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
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
                FieldIndex::new(0),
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
            HirExprKind::Cast(axle_hir::expr::HirCastExpr {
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
            method: axle_hir_core::ids::MethodId::new(0),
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
        let mut ids = NodeIdAllocator::new(100);
        let program = HirProgram::new();
        let facts = OwnershipFacts::build(&program);
        let writers = FieldWriters::of(&program, &facts);
        let reach = CallerReach::of(&writers, &program);
        let known = ProgramFacts {
            facts: &facts,
            reach: &reach,
            quiet: &HashSet::new(),
            types: &program,
        };
        let mut binder = Binder {
            known,
            ids: &mut ids,
            minter: LocalMinter::from_seed(10),
            viewing: ViewingBody::default(),
            texts: MadeTexts::Unnamed,
            address_taken: address_taken.clone(),
            waiting_at_entry: Vec::new(),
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
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver),
                FieldIndex::new(0),
                TypeId::new(1),
            )),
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
            HirExprKind::Assign(axle_hir::expr::HirAssignExpr {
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
            index: FieldIndex::new(0),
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

    /// The names made in the block that stands for the value of `store`.
    fn named_inside(store: &HirExpr) -> usize {
        let value = match &store.kind {
            HirExprKind::Assign(a) => &a.value,
            HirExprKind::Compound(c) => &c.value,
            other => panic!("not a store: {other:?}"),
        };
        match &value.kind {
            HirExprKind::Block(block) => {
                assert!(block.result.is_some(), "the block yields the value");
                block.stmts.len()
            }
            _ => 0,
        }
    }

    /// `other().n = make().size`: computing the place calls `other`, which a
    /// lifted `make()` would run before, so the name is made inside the value.
    #[test]
    fn test_lift_operand_names_inside_the_value_stored_into_a_field_of_a_call() {
        let place = field_place(a_call(Vec::new(), object_ty()));
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = assign_to(place, read);
        assert!(lift(&mut store).is_empty());
        assert_eq!(named_inside(&store), 1);
    }

    /// `other().n = make(make())`: the object the block yields goes to the field,
    /// and the one it was made from is named inside.
    #[test]
    fn test_lift_operand_names_inside_an_owning_value_stored_into_a_field_of_a_call() {
        let place = field_place(a_call(Vec::new(), object_ty()));
        let value = a_call(vec![a_call(Vec::new(), object_ty())], object_ty());
        let mut store = assign_to(place, value);
        assert!(lift(&mut store).is_empty());
        assert_eq!(named_inside(&store), 1);
    }

    /// `other().n = 1`: a value that owes nothing gets no block.
    #[test]
    fn test_lift_operand_makes_no_block_for_a_value_that_owes_nothing() {
        let place = field_place(a_call(Vec::new(), object_ty()));
        let mut store = assign_to(place, node(HirExprKind::IntLiteral(1), HirType::I32));
        assert!(lift(&mut store).is_empty());
        assert_eq!(named_inside(&store), 0);
    }

    fn compound_into(target: HirLValue, value: HirExpr) -> HirExpr {
        node(
            HirExprKind::Compound(axle_hir::expr::HirCompoundExpr {
                exactness: Default::default(),
                op: axle_hir_core::ops::CompoundOp::Arith(axle_hir_core::ops::ArithOp::Add),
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
    /// could write `n` through the pointer before the store reads it, so the name
    /// is made inside the value.
    #[test]
    fn test_lift_operand_names_inside_a_compound_store_into_an_address_taken_name() {
        let read = field_of(a_call(Vec::new(), object_ty()));
        let mut store = compound_into(HirLValue::Local(LocalId::new(0)), read);
        let taken = AddressTaken {
            locals: std::collections::HashSet::from([LocalId::new(0)]),
            params: std::collections::HashSet::new(),
        };
        assert!(lift_with(&mut store, &taken).is_empty());
        assert_eq!(named_inside(&store), 1);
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

    /// A launch nobody keeps is named wherever it stands as a statement, so its
    /// cancel has a local to be filed against; one the program named is not
    /// named twice, and an awaited one leaves no handle behind.
    #[test]
    fn test_pipeline_a_discarded_launch_is_named_once() {
        const LAUNCHED: &str = "
class Node { pub n : i32; Node(n : i32) { self.n = n; } }
fn object(n : i32) : Node { sleep(1); return new Node(n); }
fn nothing() : void { sleep(1); }
fn plain(n : i32) : i32 { return n; }
";
        let cases = [
            ("spawn object(1);", 1),
            ("spawn nothing();", 1),
            ("spawn plain(1);", 1),
            ("spawn object(1); spawn object(2);", 2),
            ("let kept = spawn object(1);", 0),
            ("let n = await spawn plain(1);", 0),
            ("await spawn nothing();", 0),
        ];
        for (body, expected) in cases {
            let source = format!("{LAUNCHED}fn lost() : void {{ {body} }}\nfn main() : i32 {{ lost(); return 0; }}\n");
            let program = crate::tests::analyze_code(&source).expect("the fixture analyses");
            let named = crate::tests::user_fn(&program, "lost")
                .locals
                .iter()
                .filter(|local| local.name.starts_with(naming::OWN_TEMP_PREFIX))
                .count();
            assert_eq!(named, expected, "{body}");
        }
    }

    /// How many times `function` gives a library handle back.
    fn handles_given_back(program: &HirProgram, function: &str) -> usize {
        #[derive(Default)]
        struct GivenBack {
            count: usize,
        }
        impl HirVisit for GivenBack {
            fn visit_stmt(&mut self, stmt: &HirStmt) {
                if matches!(stmt.kind, HirStmtKind::CloseStdlibHandle { .. }) {
                    self.count += 1;
                }
                walk_hir_stmt(self, stmt);
            }
        }
        let mut given_back = GivenBack::default();
        given_back.visit_block(&crate::tests::user_fn(program, function).body);
        given_back.count
    }

    /// A thread nobody names holds its arguments until its handle is given up, so
    /// it is named and given back once, wherever the statement stands. One the
    /// program named is given back under that name.
    #[test]
    fn test_pipeline_a_discarded_thread_is_named_and_given_back_once() {
        const THREADS: &str = "use std::concurrent::Thread;
class Node { pub n : i32; Node(n : i32) { self.n = n; } }
fn work(node : Shared<Node>) : void { if (node.n < 0) { println(\"negative\"); } }
fn count(n : i32) : i32 { return n; }
";
        const NODE: &str = "let node = share new Node(k);";
        let cases = [
            ("Thread::create(work, node);", 1, 1),
            ("Thread::run(work, node);", 1, 1),
            ("Thread::create(count, 3);", 1, 1),
            (
                "Thread::create(work, node); Thread::create(work, node);",
                2,
                2,
            ),
            ("if (k > 2) { Thread::create(work, node); }", 1, 1),
            ("for (i of 0..k) { Thread::create(work, node); }", 1, 1),
            ("let t = Thread::create(work, node);", 0, 1),
            ("let t = Thread::run(work, node);", 0, 1),
        ];
        for (body, named, given_back) in cases {
            let source = format!("{THREADS}fn lost(k : i32) : void {{ {NODE} {body} }}\nfn main() : i32 {{ lost(1); return 0; }}\n");
            let program = crate::tests::analyze_code(&source).expect("the fixture analyses");
            let temporaries = crate::tests::user_fn(&program, "lost")
                .locals
                .iter()
                .filter(|local| local.name.starts_with(naming::OWN_TEMP_PREFIX))
                .count();
            assert_eq!(temporaries, named, "names: {body}");
            assert_eq!(
                handles_given_back(&program, "lost"),
                given_back,
                "given back: {body}"
            );
        }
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

    fn indexed(element: HirType) -> HirExpr {
        node(
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                receiver: Box::new(node(HirExprKind::Local(LocalId::new(0)), owned_ty())),
                idx: Box::new(node(HirExprKind::Local(LocalId::new(1)), HirType::I64)),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
            element,
        )
    }

    /// `slots[i].m(make())`, for slots of type `element`.
    fn a_made_argument_after_a_slot_of(element: HirType) -> HirExpr {
        let mut call = a_method_call(method_target(), indexed(element));
        if let HirExprKind::Call(method) = &mut call.kind {
            method.args[1] = a_call(Vec::new(), shared_ty());
        }
        call
    }

    /// The receiver read can throw, so lifting `make()` ahead of it would run the
    /// allocation first. Only its name goes ahead.
    #[test]
    fn test_bind_args_fills_in_place_past_a_receiver_that_can_throw() {
        let mut call = a_made_argument_after_a_slot_of(HirType::I64.or_null());
        assert_waits_at_null(&bind(&mut call));
    }

    /// `make()` may release the object of the slot: the slot is read into a name first,
    /// and the object is made after it, as written.
    #[test]
    fn test_bind_args_reads_a_slot_into_a_name_before_a_call_that_may_release_it() {
        let mut call = a_made_argument_after_a_slot_of(object_ty());
        let decls = bind(&mut call);
        let starts: Vec<&HirExprKind> = decls
            .iter()
            .filter_map(|decl| match &decl.kind {
                HirStmtKind::VariableDecl(decl) => decl.init.as_ref(),
                _ => None,
            })
            .map(|init| &init.kind)
            .collect();
        assert!(
            matches!(starts[..], [HirExprKind::Index(_), HirExprKind::Call(_)]),
            "{starts:?}"
        );
    }

    /// The one declaration made names a value that is made later.
    fn assert_waits_at_null(decls: &[HirStmt]) {
        let [decl] = decls else {
            panic!("one declaration, found {decls:?}");
        };
        let HirStmtKind::VariableDecl(decl) = &decl.kind else {
            panic!("a declaration, found {decl:?}");
        };
        let start = decl.init.as_ref().map(|init| &init.kind);
        assert!(matches!(start, Some(HirExprKind::NullLiteral)), "{start:?}");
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
    /// pins the walk and what follows is made where it stands.
    #[test]
    fn test_bind_args_fills_in_place_past_an_address_taken_object() {
        let mut taken = AddressTaken::default();
        taken.locals.insert(LocalId::new(0));
        let mut call = scalar_then_owned_call(owned_ty());
        assert_waits_at_null(&bind_with(&mut call, &taken));

        let mut untaken = scalar_then_owned_call(owned_ty());
        let lifted = bind(&mut untaken);
        assert_eq!(lifted.len(), 1);
        let HirStmtKind::VariableDecl(decl) = &lifted[0].kind else {
            panic!("a declaration, found {:?}", lifted[0]);
        };
        assert!(decl
            .init
            .as_ref()
            .is_some_and(|init| matches!(init.kind, HirExprKind::Call(_))));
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

    /// `read(*make())`: the handle a plain function is lent the object of has no
    /// other name to be released under.
    #[test]
    fn test_bind_args_names_the_handle_under_a_function_argument() {
        let make = a_call(Vec::new(), shared_ty());
        let mut call = a_method_call(
            HirCallTarget::Function(FunctionId::new(0)),
            payload_of(make),
        );
        assert_eq!(bind(&mut call).len(), 1);
    }

    // ── constructor arguments, read from the front end ──────────────────

    const TAG: &str = "class Tag {
    pub v : i32;
    Tag(v : i32) { self.v = v; }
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
            .filter(|local| local.name.starts_with(naming::OWN_ARGUMENT_TEMP_PREFIX))
            .count()
    }

    /// A constructor that only reads its argument lends it, exactly as a
    /// function does: the temporary is the caller's to release.
    #[test]
    fn test_bind_args_names_a_temporary_a_constructor_only_reads() {
        let source = "class Holder {
    pub n : i32;
    Holder(t : Tag) { self.n = t.v; }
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
    Holder(t : Tag) { self.n = t.v; }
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
    Keeper(own t : Tag) { self.t = t; }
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
    Taker(own t : Tag) { self.n = t.v; }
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
    Mid(t : Tag) { self.n = t.v; }
}
class Outer {
    pub n : i32;
    Outer(m : Mid) { self.n = m.n; }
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
    Cell() { self.t = new Tag(1); }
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

    /// `source` names one temporary, and none of them ahead of a statement: the
    /// value may not run, or runs more than once.
    fn assert_named_in_place(source: &str) {
        assert_eq!(named_with_helpers(source, "scenario"), 1);
        let hoisted = temporaries_in_order(source, "scenario");
        assert!(hoisted.is_empty(), "{hoisted:?}");
    }

    /// The right side of `&&` runs only when the left is true: hoisting its `new`
    /// would run it unconditionally.
    #[test]
    fn test_bind_args_names_in_place_the_right_side_of_a_short_circuit() {
        assert_named_in_place(
            "fn scenario(armed : bool) : i32 {
    if (armed && peek(new Tag(1)) == 1) { return 1; }
    return 0;
}",
        );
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
    fn test_bind_args_names_in_place_an_arm_of_a_conditional_value() {
        assert_named_in_place(
            "fn scenario(armed : bool) : i32 {
    let n : i32 = armed ? peek(new Tag(1)) : 0;
    return n;
}",
        );
    }

    /// An arm of a `match` runs on one path only.
    #[test]
    fn test_bind_args_names_in_place_an_arm_of_a_match() {
        assert_named_in_place(
            "fn scenario(k : i32) : i32 {
    let n : i32 = match k { 0 => peek(new Tag(1)), _ => 0, };
    return n;
}",
        );
    }

    /// The scrutinee of a `match` always runs, so it is lifted.
    #[test]
    fn test_bind_args_lifts_the_scrutinee_of_a_match() {
        let source = "fn scenario() : i32 {
    let n : i32 = match peek(new Tag(1)) { 0 => 4, _ => 0, };
    return n;
}";
        assert_eq!(temporaries_in_order(source, "scenario").len(), 1);
    }

    /// The right side of `??` runs only when the left is null.
    #[test]
    fn test_bind_args_names_in_place_the_fallback_of_a_coalesce() {
        assert_named_in_place(
            "fn scenario(n : i32 | null) : i32 {
    let m : i32 = n ?? peek(new Tag(1));
    return m;
}",
        );
    }

    /// The receiver of an index runs first, and a name is inert: what the index
    /// owes moves past it.
    #[test]
    fn test_bind_args_lifts_what_an_index_owes_past_a_named_receiver() {
        let names = temporaries_in_order(
            "fn scenario(row : i32[]) : i32 {
    let n : i32 = row[peek(new Tag(1))];
    return n;
}",
            "scenario",
        );
        assert_eq!(names.len(), 1, "{names:?}");
    }

    /// Fresh storage read through `read`, at the top of a statement.
    fn names_for_a_read_of(read: &str) -> usize {
        let source = format!(
            "fn spell(n : i32) : i32 {{ var k = 0; while (k < n) {{ k += 1; }} return k; }}
fn row(n : i32) : i32[] {{ return new i32[spell(n) as i64]; }}
fn rows(n : i32) : i32[][] {{ return new i32[][spell(n) as i64]; }}
fn counted(n : i32) : Shared<Tag> {{ return share new Tag(spell(n)); }}
fn scenario(given : i32[]) : i32 {{ let n = {read}; return n as i32; }}"
        );
        named_with_helpers(&source, "scenario")
    }

    #[test]
    fn test_bind_args_names_a_result_read_through_an_index_or_its_length() {
        let reads = [
            "row(4)[1]",
            "row(4).length",
            "rows(2)[1][0]",
            "counted(3).v",
        ];
        for read in reads {
            assert_eq!(names_for_a_read_of(read), 1, "{read}");
        }
    }

    #[test]
    fn test_bind_args_names_both_the_result_indexed_and_what_its_index_owes() {
        assert_eq!(names_for_a_read_of("row(4)[peek(new Tag(1))]"), 2);
    }

    #[test]
    fn test_bind_args_leaves_a_named_array_read_alone() {
        for read in ["given[1]", "given.length"] {
            assert_eq!(names_for_a_read_of(read), 0, "{read}");
        }
    }

    /// A loop condition runs every iteration; a declaration ahead of the loop
    /// would run once.
    #[test]
    fn test_bind_args_names_in_place_a_loop_condition() {
        assert_named_in_place(
            "fn scenario() : i32 {
    var i : i32 = 0;
    while (peek(new Tag(1)) > i) { i = i + 1; }
    return i;
}",
        );
    }
}
