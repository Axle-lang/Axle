//! The single source for "which parameters does this body let escape" — one
//! read-only walk marking every parameter whose pointer reaches a position
//! that is not a pure load-through / comparison.
//!
//! Two passes reason about parameter capture and must agree exactly, or a
//! wrong verdict frees a block another owner still references (a
//! use-after-free with no diagnostic):
//!
//! - `axle_sema_passes::hir_passes::memory::param_rc_convention` runs in
//!   the **check** phase and reads this set to keep a `Shared<T>` parameter on
//!   the `Consumes` floor whenever its reference escapes.
//! - `axle_sema_passes::hir_analyses::abi::param_ref_attrs` runs in the
//!   later **analyses** phase and reads the same set to withhold
//!   `readonly` / `writeonly` / `nocapture` from any captured pointer.
//!
//! The two run in different phases, so they cannot share a stamped HIR field;
//! the shared unit is therefore this walker. It is the sound
//! over-approximation of "escapes": the only parameter use that leaves the
//! pointer provably clean is a load *through* it (a field / element / deref /
//! tuple read, an arithmetic / comparison operand) — *every other* syntactic
//! occurrence of the bare parameter (a call argument, a store, a `return`, a
//! `throw`, an aggregate element, a copy into a local, `&p`, a `spawn`, a
//! closure capture, an `own ↔ Shared` transition) marks it captured. A bare
//! parameter reaching the generic descent is captured by the backstop arm, so
//! an unmodelled leak defaults to *captured* — never to a false clean bit.
//!
//! ## A call whose receiver is not written down
//!
//! `super(args)` is a call, and the receiver it passes is `self`. But
//! [`HirSuperCall`](axle_hir::stmt::HirSuperCall) carries the *arguments only* —
//! codegen synthesises the `self` pointer at the call site — so there is no
//! occurrence of the parameter for an occurrence-classifying walk to see. A
//! constructor whose whole body is `super(x);` therefore read as one that never
//! touches `self`, and `param_ref_attrs` stamped `readonly` on the pointer the
//! base constructor writes `self.tag` through. LLVM then answered a later
//! `f.tag` with the zero-initialiser: `-O0` and `-O1` printed 7, `-O2` printed
//! 0, for the same program.
//!
//! The statement arm captures the receiver directly, because the fact is
//! *"the pointer reaches a callee"* and not *"a `SelfExpr` node appears in an
//! argument list"*. The `Call` expression arm is the same rule where the
//! argument list happens to spell it.
//!
//! ## Address-of is an escape of the *place*, not a read of it
//!
//! `&p`, `&p.f` and `&p[i]` all mint a pointer carrying `p`'s provenance and
//! hand it out; nothing at that node bounds what the receiver does with it.
//! [`AddrOf`](axle_hir::expr::HirExprKind::AddrOf) therefore roots through the whole
//! projection chain ([`place_root`]) and captures the parameter it lands on —
//! the same verdict [`ExprWrite::AddrOf`](axle_hir::expr::ExprWrite::AddrOf) already
//! states for the write-tracking analyses. Absorbing the receiver as a
//! load-through instead is the shape that let `core::bytes::putStr` —
//! `copyFromString((&buffer[offset]) as ptr, …)`, whose write happens in the
//! *callee* — keep a `readonly` on the `memcpy` destination it feeds, and
//! `readonly ∩ writeonly` is `memory(none)`: permission to delete the copy.
//!
//! The one consumer that may read `&p.f` / `&p[i]` as a read of the place is
//! `drop_insertion` ([`InteriorAddress::FollowedByTheLedger`]): it names the
//! parameter through an entry binding, and the pointer is then followed by
//! that binding's release exactly as for a local's element address. `&p`
//! stays an escape under every policy.
//!
//! Entry: a lowered function body plus its receiver id (`self`, when the
//! function is a method / constructor). Exit: the parameters whose
//! pointer escapes the frame.

mod walk;

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::ParamId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::KeptAt;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirSuperCall};
use axle_hir::visitor::HirVisit;

use self::walk::ParamCaptureWalk;

/// Whether handing a parameter to a call as a [`PassedArgument`] is a
/// **read-through** rather than a capture.
///
/// The walk's default answer is *no*: a call argument captures, because the
/// callee might keep it. That default is what the `nocapture` attribute and
/// the `Shared<T>` refcount elision are built on, and it is deliberately
/// untouched — [`captured_params`] passes a policy that always answers "no",
/// so both keep their exact previous behaviour.
///
/// A consumer that can *prove* a particular callee does not keep the
/// argument passes its own policy through [`captured_params_with`]. The proof
/// is the consumer's to make and to justify, because it is the consumer that
/// pays for a wrong one.
pub type ArgIsReadThrough<'a> = &'a dyn Fn(PassedArgument<'_>) -> bool;

/// One argument a call receives, as the read-through question sees it.
#[derive(Clone, Copy)]
pub struct PassedArgument<'a> {
    /// What the call runs.
    pub target: &'a HirCallTarget,
    /// The argument's position among the call's arguments.
    pub slot: usize,
    /// The type of the value the call produces: a result that can name the
    /// argument hands the caller a second copy of it.
    pub call_value: &'a HirType,
}

/// What a consumer can prove about the positions the default walk refuses to
/// let go of.
///
/// Each defaults to the strict answer, and each is a *proof obligation on the
/// consumer*: the walk is the sound over-approximation every clean bit rests
/// on, so relaxing a position is only correct when the consumer has a structure
/// that makes the relaxed case safe by construction.
#[derive(Clone, Copy)]
pub struct CapturePolicy<'a> {
    /// Whether handing a parameter to a call as a [`PassedArgument`] is a
    /// read-through. Defaults to "no": the callee might keep it.
    pub arg_is_read_through: ArgIsReadThrough<'a>,
    /// How `&p.f` — an address inside what parameter `p` points at — handed
    /// to a call [`Self::arg_is_read_through`] clears is counted. Defaults to
    /// [`LentPlaceAddress::CountsAsTaken`], which is what `nocapture` is built
    /// on. (`drop_insertion` reads every such address as its place, through
    /// [`Self::interior_address`].)
    ///
    /// A consumer that answers [`LentPlaceAddress::IsRead`] owns the proof that
    /// its read-through verdict holds for any pointer into the parameter, not
    /// only for the parameter. The receiver walk's does: the callee's parameter
    /// is that pointer either way, and its verdict asks whether the call's value
    /// can carry an object address. `&p`, the address of the parameter's own
    /// slot, is not covered.
    pub lent_place_address: LentPlaceAddress,
    /// Whether `let b = p` — a declaration whose initialiser is the bare
    /// parameter — is an **alias** rather than an escape.
    ///
    /// Defaults to `false`, which is what `nocapture` and the `Shared<T>`
    /// refcount convention need: a second name is a second holder there.
    /// `drop_insertion` sets it, and its proof is the release ledger — a name
    /// reaching another name's storage is `alias`d onto that backing, and a
    /// backing carries at most one release. A re-bind there cannot *become* a
    /// second releaser, so counting it as an escape does not protect anything;
    /// it only hides the parameter from the one producer that could have filed
    /// the release at all.
    pub decl_rebind_is_alias: bool,
    /// Whether `super(…)` hands the receiver to a base constructor that keeps no
    /// copy of it. Defaults to "no": the base constructor might keep it, and
    /// `nocapture` / `readonly` are built on that answer.
    ///
    /// A consumer that answers "yes" owns the proof about the base constructor
    /// the node names — a resolved `base_ctor` whose own receiver is proven
    /// uncaptured, never a node with no resolved target.
    pub super_call_is_read_through: SuperCallIsReadThrough<'a>,
    /// What a `match` over the bare parameter does to it: reading the tag and
    /// copying payload slots out leaves the parameter's pointer where it was.
    /// Defaults to handing it on, the over-approximation `nocapture` rests on.
    ///
    /// A consumer that answers `ReadsTheTag` owns the proof about the binders: one that
    /// hands its payload on would be a second holder, so the consumer must hold a
    /// check that refuses it (E0502 does, for a parameter the pass does not take
    /// over).
    pub match_over_param: MatchOverParam,
    /// What `&p.f` / `&p[i]` — an address inside what parameter `p` points at,
    /// in any position — does to `p`. Defaults to handing it on, which is what
    /// `nocapture`, `readonly` and the `Shared<T>` refcount convention rest on:
    /// nothing at the node bounds what the receiver of the pointer does.
    ///
    /// A consumer that answers [`InteriorAddress::FollowedByTheLedger`] owns
    /// the proof that the pointer is followed after the walk. `drop_insertion`
    /// does: a parameter this walk leaves clean is named through an entry
    /// binding, and every name the pointer reaches is an alias of that binding,
    /// so an exit that hands the pointer out keeps the storage and one that
    /// does not releases it after the last read. `&p`, the address of the
    /// parameter's own slot, is not covered.
    pub interior_address: InteriorAddress,
}

/// What [`CapturePolicy::interior_address`] makes of `&p.f` / `&p[i]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteriorAddress {
    /// The pointer may be kept anywhere: the parameter is captured.
    HandsItOn,
    /// The pointer is a read of the place; the consumer follows where it goes.
    FollowedByTheLedger,
}

/// How [`CapturePolicy::lent_place_address`] treats `&p.f` handed to a call
/// the policy reads through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LentPlaceAddress {
    /// The address counts as taken: the parameter is captured.
    CountsAsTaken,
    /// The address is lent as the parameter itself would be.
    IsRead,
}

/// What a `match` over a bare parameter does to it, for [`CapturePolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchOverParam {
    /// The match may hand the parameter on.
    HandsItOn,
    /// The match reads the tag. True of an owning-enum parameter only: the
    /// arms' payload binders copy slots out of the inline value, and a binder
    /// that handed one on is refused by the ownership check.
    ReadsTheTag,
}

/// The verdict a [`CapturePolicy`] holds on a `super(…)` statement's implicit
/// receiver argument.
pub type SuperCallIsReadThrough<'a> = &'a dyn Fn(&HirSuperCall) -> bool;

impl Default for CapturePolicy<'_> {
    fn default() -> Self {
        Self {
            arg_is_read_through: &|_| false,
            lent_place_address: LentPlaceAddress::CountsAsTaken,
            decl_rebind_is_alias: false,
            super_call_is_read_through: &|_| false,
            match_over_param: MatchOverParam::HandsItOn,
            interior_address: InteriorAddress::HandsItOn,
        }
    }
}

/// The parameter a **place** expression is rooted at, peeling the projection
/// chain (`p.a.b[i]` roots to `p`) and the identity-preserving casts.
///
/// `None` when the place is rooted at a local, a global or a call result —
/// none of which is a parameter, so no parameter fact follows from it.
///
/// One copy, read by both the capture walk (an address taken of this place
/// escapes the parameter) and by
/// `axle_sema_passes::hir_analyses::param_ref_attrs` (a store through
/// this place writes the parameter). The two questions differ, but "which
/// parameter is this place ultimately addressing" is the same question, and a
/// second copy is a drift channel: a projection form peeled by one and not the
/// other silently splits the verdicts.
pub fn place_root(e: &HirExpr, self_id: Option<ParamId>) -> Option<ParamId> {
    match &e.kind {
        HirExprKind::Param(id) => Some(*id),
        HirExprKind::SelfExpr => self_id,
        HirExprKind::Field(f) | HirExprKind::SafeField(f) => place_root(&f.receiver, self_id),
        HirExprKind::Index(i) => place_root(&i.receiver, self_id),
        HirExprKind::Deref(inner) => place_root(inner, self_id),
        HirExprKind::TupleAccess { base, .. } => place_root(base, self_id),
        HirExprKind::Cast(c) => place_root(&c.expr, self_id),
        _ => None,
    }
}

/// The route by which a parameter's reference left a body — the *how* of a
/// capture, recorded beside the verdict and never consulted to reach it.
///
/// Read by the decision journal, so a refusal can name the position that kept a
/// parameter from being lent. `Other` is the honest answer for a leak the walk
/// reaches through its backstop arm in a position it does not classify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureChannel {
    /// Handed back as the function's result, by `return` or by the body's tail.
    Returned,
    /// Carried out by a `throw`.
    Thrown,
    /// Stored into a place, or into a value being built (a field, an element, an
    /// aggregate, a constructed object).
    StoredAway,
    /// Passed as an argument the callee may keep, or as the receiver of a
    /// `super(…)` call.
    PassedToCall,
    /// Moved into a `spawn`ed task.
    Spawned,
    /// Captured by a closure.
    ClosureCapture,
    /// Its address, or the address of a part of it, was taken.
    AddressTaken,
    /// Copied into a new local (`let b = p`).
    BoundToLocal,
    /// Any other position that is not a load-through.
    Other,
}

impl CaptureChannel {
    /// Where an input that left through this channel is kept, in the
    /// ownership kernel's vocabulary.
    ///
    /// A value stored away is [`KeptAt::Field`], the one keep for every store
    /// that outlives the call; a channel the walk does not classify is kept somewhere it does not
    /// model, which is still a keep.
    pub fn kept_at(self) -> KeptAt {
        match self {
            CaptureChannel::Returned => KeptAt::Returned,
            CaptureChannel::Thrown => KeptAt::Thrown,
            CaptureChannel::StoredAway => KeptAt::Field,
            CaptureChannel::PassedToCall => KeptAt::Callee,
            CaptureChannel::Spawned => KeptAt::Launch,
            CaptureChannel::ClosureCapture => KeptAt::Closure,
            CaptureChannel::AddressTaken | CaptureChannel::BoundToLocal | CaptureChannel::Other => {
                KeptAt::Unmodelled
            }
        }
    }

    /// The phrase a report uses for the channel.
    pub fn describe(self) -> &'static str {
        match self {
            CaptureChannel::Returned => "returned",
            CaptureChannel::Thrown => "thrown",
            CaptureChannel::StoredAway => "stored into a field, element or new object",
            CaptureChannel::PassedToCall => {
                "passed on to a call the pass cannot prove non-retaining"
            }
            CaptureChannel::Spawned => "moved into a spawned task",
            CaptureChannel::ClosureCapture => "captured by a closure",
            CaptureChannel::AddressTaken => "its address is taken",
            CaptureChannel::BoundToLocal => "copied into a local",
            CaptureChannel::Other => "used in a position that is not a plain read",
        }
    }
}

/// Collect every parameter whose pointer *escapes*
/// `body` — reaches any position that is not a pure load-through / comparison.
///
/// `self_id` is the receiver parameter id when the enclosing function is a
/// method / constructor, so a bare `SelfExpr` roots like a `Param`.
pub fn captured_params(body: &HirBlock, self_id: Option<ParamId>) -> HashSet<ParamId> {
    captured_params_policy(body, self_id, CapturePolicy::default())
}

/// [`captured_params`] with a caller-supplied verdict on call arguments — the
/// one position where a consumer holding a retention proof can say more than
/// "assume the callee keeps it".
///
/// Everything else is unchanged, including the backstop: a bare parameter
/// reaching the generic descent is still captured, so a policy that clears a
/// call argument narrows exactly that argument and nothing else.
pub fn captured_params_with(
    body: &HirBlock,
    self_id: Option<ParamId>,
    arg_is_read_through: ArgIsReadThrough<'_>,
) -> HashSet<ParamId> {
    captured_params_policy(
        body,
        self_id,
        CapturePolicy {
            arg_is_read_through,
            ..CapturePolicy::default()
        },
    )
}

/// [`captured_params`] under a full [`CapturePolicy`] — the one entry point the
/// other two are spellings of, so every relaxation is visible in one place.
pub fn captured_params_policy(
    body: &HirBlock,
    self_id: Option<ParamId>,
    policy: CapturePolicy<'_>,
) -> HashSet<ParamId> {
    walk_body(body, self_id, policy).captured
}

/// For every parameter [`captured_params`] reports, the channel it first left
/// through. The same walk as [`captured_params`], so the keys are exactly that
/// set.
pub fn capture_channels(
    body: &HirBlock,
    self_id: Option<ParamId>,
) -> HashMap<ParamId, CaptureChannel> {
    walk_body(body, self_id, CapturePolicy::default()).channels
}

/// [`capture_channels`] under a full [`CapturePolicy`]: the channel each
/// parameter [`captured_params_policy`] reports first left through.
pub fn capture_channels_policy(
    body: &HirBlock,
    self_id: Option<ParamId>,
    policy: CapturePolicy<'_>,
) -> HashMap<ParamId, CaptureChannel> {
    walk_body(body, self_id, policy).channels
}

/// Run the capture walk over `body`. The tail is visited as the return position
/// it is, which only the recorded channel reads.
fn walk_body<'a>(
    body: &HirBlock,
    self_id: Option<ParamId>,
    policy: CapturePolicy<'a>,
) -> ParamCaptureWalk<'a> {
    let mut walk = ParamCaptureWalk {
        captured: HashSet::new(),
        self_id,
        policy,
        channels: HashMap::new(),
        position: CaptureChannel::Other,
    };
    for stmt in &body.stmts {
        walk.visit_stmt(stmt);
    }
    if let Some(tail) = &body.result {
        walk.position = CaptureChannel::Returned;
        walk.visit_expr(tail);
    }
    walk
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId, TypeId};
    use axle_hir_core::ops::CastKind;
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{
        HirAssignExpr, HirCallExpr, HirCallTarget, HirFieldExpr, HirIndexExpr, HirLValue,
    };
    use axle_hir::stmt::{HirStmt, HirStmtKind, HirSuperCall};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn ptr_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(TypeId::new(1))))
    }

    fn ex(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ptr_ty(), kind)
    }

    fn param(id: u32) -> HirExpr {
        ex(HirExprKind::Param(ParamId::new(id)))
    }

    fn field(recv: HirExpr) -> HirExpr {
        ex(HirExprKind::Field(HirFieldExpr {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            load_attrs: Default::default(),
            bytes: AccessBytes::default(),
            receiver_storage: Default::default(),
        }))
    }

    fn field_lv(recv: HirExpr) -> HirLValue {
        HirLValue::Field {
            receiver: Box::new(recv),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: AccessBytes::default(),
        }
    }

    fn expr_stmt(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn ret(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Return(Some(e)), sp())
    }

    fn captured(stmts: Vec<HirStmt>, self_id: Option<ParamId>) -> HashSet<ParamId> {
        captured_params(&HirBlock::new(stmts, sp()), self_id)
    }

    /// [`captured`] under the `drop_insertion` policy: a declaration whose
    /// initialiser is the bare parameter is an alias, not an escape.
    fn rebind_alias(stmts: Vec<HirStmt>, self_id: Option<ParamId>) -> HashSet<ParamId> {
        captured_params_policy(
            &HirBlock::new(stmts, sp()),
            self_id,
            CapturePolicy {
                decl_rebind_is_alias: true,
                ..CapturePolicy::default()
            },
        )
    }

    fn self_expr() -> HirExpr {
        ex(HirExprKind::SelfExpr)
    }

    fn cast(inner: HirExpr) -> HirExpr {
        ex(HirExprKind::Cast(axle_hir::expr::HirCastExpr {
            expr: Box::new(inner),
            to: ptr_ty(),
            kind: CastKind::Reinterpret,
            narrowing_fit: Default::default(),
            signedness: Default::default(),
        }))
    }

    /// `let l{id} = init;`
    fn decl(id: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(axle_hir::stmt::HirVariableDecl {
                local: LocalId::new(id),
                name: format!("l{id}"),
                ty: ptr_ty(),
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )
    }

    /// Returning a bare parameter hands its pointer to the caller → captured.
    #[test]
    fn test_captured_params_return_marks_captured() {
        assert!(captured(vec![ret(param(0))], None).contains(&ParamId::new(0)));
    }

    /// Storing a parameter into a field co-owns its pointer → captured; the
    /// write base is a read receiver, not itself captured.
    #[test]
    fn test_captured_params_field_store_value_marks_captured() {
        // `p1.f = p0` — p0's pointer is stored (captured), p1 is a write base.
        let store = ex(HirExprKind::Assign(HirAssignExpr {
            target: field_lv(param(1)),
            value: Box::new(param(0)),
        }));
        let cap = captured(vec![expr_stmt(store)], None);
        assert!(
            cap.contains(&ParamId::new(0)),
            "the stored parameter is captured"
        );
        assert!(
            !cap.contains(&ParamId::new(1)),
            "the write base is not captured"
        );
    }

    /// A read of a parameter's pointee (`p.f`) is a load-through, never a
    /// capture.
    #[test]
    fn test_captured_params_field_read_is_clean() {
        assert!(!captured(vec![expr_stmt(field(param(0)))], None).contains(&ParamId::new(0)));
    }

    /// A call argument may be retained by the callee → captured.
    #[test]
    fn test_captured_params_call_argument_marks_captured() {
        let call = ex(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![param(0)],
            callee_span: sp(),
            effect: Default::default(),
        }));
        assert!(captured(vec![expr_stmt(call)], None).contains(&ParamId::new(0)));
    }

    /// A bare `SelfExpr` roots to the receiver id and is captured when it
    /// escapes.
    #[test]
    fn test_captured_params_self_return_marks_receiver() {
        let self_ret = ret(ex(HirExprKind::SelfExpr));
        assert!(captured(vec![self_ret], Some(ParamId::new(7))).contains(&ParamId::new(7)));
    }

    fn index(recv: HirExpr, idx: HirExpr) -> HirExpr {
        ex(HirExprKind::Index(HirIndexExpr {
            receiver: Box::new(recv),
            idx: Box::new(idx),
            idx_signedness: Default::default(),
            check: Default::default(),
            len_source: Default::default(),
            bytes: AccessBytes::default(),
        }))
    }

    fn addr_of(place: HirExpr) -> HirExpr {
        ex(HirExprKind::AddrOf(Box::new(place)))
    }

    fn call_with(args: Vec<HirExpr>) -> HirExpr {
        ex(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args,
            callee_span: sp(),
            effect: Default::default(),
        }))
    }

    /// `f(&p[i])` hands out an interior pointer into `p`: the callee may write
    /// through it, so `p` is captured. Absorbing the `Index` receiver as a
    /// load-through instead is what let a `memcpy` destination keep a
    /// `readonly` attribute.
    #[test]
    fn test_captured_params_interior_address_argument_marks_captured() {
        let arg = addr_of(index(param(0), param(1)));
        assert!(
            captured(vec![expr_stmt(call_with(vec![arg]))], None).contains(&ParamId::new(0)),
            "the parameter whose interior address escapes is captured"
        );
    }

    /// The same for a field projection — `&p.f` is not a read of `p.f`.
    #[test]
    fn test_captured_params_interior_address_of_field_marks_captured() {
        let arg = addr_of(field(param(0)));
        assert!(captured(vec![expr_stmt(call_with(vec![arg]))], None).contains(&ParamId::new(0)));
    }

    /// The address-of arm still descends: a parameter used as the *index* of
    /// the addressed element leaks through its own position.
    #[test]
    fn test_captured_params_interior_address_still_descends_into_index() {
        // `f(&p0[p1], p1)` — p1 reaches a call-argument position on its own.
        let arg = addr_of(index(param(0), param(1)));
        let cap = captured(vec![expr_stmt(call_with(vec![arg, param(1)]))], None);
        assert!(cap.contains(&ParamId::new(0)));
        assert!(cap.contains(&ParamId::new(1)));
    }

    /// Under the default policy `let b = p` is a capture: a second holder is
    /// exactly what `nocapture` and the refcount convention must assume.
    #[test]
    fn test_captured_params_decl_rebind_captures_by_default() {
        assert!(captured(vec![decl(0, param(0))], None).contains(&ParamId::new(0)));
    }

    /// Under `decl_rebind_is_alias` it is not — the consumer's ledger collapses
    /// the second name onto the same backing, so it cannot become a second
    /// releaser.
    #[test]
    fn test_captured_params_decl_rebind_is_an_alias_under_the_policy() {
        assert!(!rebind_alias(vec![decl(0, param(0))], None).contains(&ParamId::new(0)));
    }

    /// The relaxation peels the identity-preserving casts, exactly as
    /// `place_root` and `peel_to_backed` do — `let b = p as T` is the same
    /// re-bind spelled differently.
    #[test]
    fn test_captured_params_decl_rebind_peels_a_cast() {
        assert!(!rebind_alias(vec![decl(0, cast(param(0)))], None).contains(&ParamId::new(0)));
    }

    /// `self` is a parameter, so `let b = self` is the same re-bind.
    #[test]
    fn test_captured_params_decl_rebind_covers_the_receiver() {
        assert!(
            !rebind_alias(vec![decl(0, self_expr())], Some(ParamId::new(4)))
                .contains(&ParamId::new(4))
        );
    }

    /// The relaxation is the *bare* parameter only. `let b = p.f` reads through
    /// it (never a capture either way), and `let b = f(p)` hands it to a callee
    /// — which the relaxed policy must still see.
    #[test]
    fn test_captured_params_decl_of_a_call_over_a_param_still_captures() {
        let cap = rebind_alias(vec![decl(0, call_with(vec![param(0)]))], None);
        assert!(
            cap.contains(&ParamId::new(0)),
            "an initialiser that hands the parameter to a callee is not a re-bind"
        );
    }

    /// And a give-away anywhere else in the body is still seen: relaxing the
    /// declaration must not stop the walk.
    #[test]
    fn test_captured_params_rebind_then_giveaway_is_still_captured() {
        let body = vec![decl(0, param(0)), expr_stmt(call_with(vec![param(0)]))];
        assert!(
            rebind_alias(body, None).contains(&ParamId::new(0)),
            "the re-bind is absorbed, the call after it is not"
        );
    }

    /// A declaration whose initialiser is not a parameter at all is untouched
    /// by the policy — including one that leaks a *different* parameter.
    #[test]
    fn test_captured_params_rebind_policy_leaves_an_unrelated_leak_alone() {
        let cap = rebind_alias(vec![decl(0, addr_of(param(1)))], None);
        assert!(
            cap.contains(&ParamId::new(1)),
            "`var b = &p1` still takes p1's address"
        );
    }

    /// A plain read of the element (`p[i]`, no address taken) stays clean —
    /// the fix must not turn every indexed read into a capture.
    #[test]
    fn test_captured_params_element_read_without_address_is_clean() {
        assert!(
            !captured(vec![expr_stmt(index(param(0), param(1)))], None).contains(&ParamId::new(0))
        );
    }

    /// `super(args)` captures the receiver even though no `SelfExpr` appears
    /// anywhere in the statement — the pointer is handed to the base
    /// constructor, and the argument list is only where that is *written*.
    #[test]
    fn test_captured_params_super_call_marks_the_receiver_captured() {
        let stmt = HirStmt::new(
            HirStmtKind::SuperCall(HirSuperCall {
                args: vec![],
                base_ctor: Some(FunctionId::new(1)),
                ..Default::default()
            }),
            sp(),
        );
        assert!(
            captured(vec![stmt], Some(ParamId::new(7))).contains(&ParamId::new(7)),
            "the base constructor writes through the receiver it was never handed in the HIR"
        );
    }

    /// A consumer that has proved the base constructor keeps nothing clears the
    /// receiver; the default policy of every other consumer still captures it.
    #[test]
    fn test_captured_params_super_call_is_read_through_under_a_proving_policy() {
        let stmt = HirStmt::new(
            HirStmtKind::SuperCall(HirSuperCall {
                args: vec![],
                base_ctor: Some(FunctionId::new(1)),
                ..Default::default()
            }),
            sp(),
        );
        let body = HirBlock::new(vec![stmt], sp());
        let proving = CapturePolicy {
            super_call_is_read_through: &|call| call.base_ctor.is_some(),
            ..CapturePolicy::default()
        };
        assert!(
            !captured_params_policy(&body, Some(ParamId::new(7)), proving)
                .contains(&ParamId::new(7))
        );
        assert!(captured_params(&body, Some(ParamId::new(7))).contains(&ParamId::new(7)));
    }

    /// And it captures the receiver only — an unrelated parameter that never
    /// appears is untouched, so the arm cannot be passing by marking everything.
    #[test]
    fn test_captured_params_super_call_leaves_an_unrelated_param_clean() {
        let stmt = HirStmt::new(
            HirStmtKind::SuperCall(HirSuperCall {
                args: vec![],
                base_ctor: None,
                ..Default::default()
            }),
            sp(),
        );
        let cap = captured(vec![stmt], Some(ParamId::new(7)));
        assert!(
            !cap.contains(&ParamId::new(0)),
            "no argument named parameter 0"
        );
    }

    /// The arguments are still walked: a parameter passed to `super(...)`
    /// reaches a call-argument position of its own.
    #[test]
    fn test_captured_params_super_call_descends_into_its_arguments() {
        let stmt = HirStmt::new(
            HirStmtKind::SuperCall(HirSuperCall {
                args: vec![param(3)],
                base_ctor: Some(FunctionId::new(1)),
                ..Default::default()
            }),
            sp(),
        );
        assert!(captured(vec![stmt], Some(ParamId::new(7))).contains(&ParamId::new(3)));
    }

    /// A launch's arguments are kept for the task's whole run: a policy that
    /// proves the callee non-retaining must not clear them.
    #[test]
    fn test_captured_params_launch_argument_is_captured_under_a_read_through_policy() {
        let launch = ex(HirExprKind::Spawn(axle_hir::expr::HirSpawn::launch(
            Box::new(call_with(vec![param(0)])),
            axle_hir_core::verdict::SpawnRuntime::OsThread,
        )));
        let body = HirBlock::new(vec![expr_stmt(launch)], sp());
        let cap = captured_params_with(&body, None, &|_| true);
        assert!(
            cap.contains(&ParamId::new(0)),
            "the task reads the parameter after return"
        );
    }

    /// The same policy still clears a plain call argument, so the launch arm is
    /// what captures and not a policy that stopped relaxing.
    #[test]
    fn test_captured_params_read_through_policy_still_clears_a_plain_call() {
        let body = HirBlock::new(vec![expr_stmt(call_with(vec![param(0)]))], sp());
        let cap = captured_params_with(&body, None, &|_| true);
        assert!(!cap.contains(&ParamId::new(0)));
    }

    /// [`captured`] under a policy that reads every call through, with
    /// `lent_place_address` as given.
    fn lent(stmts: Vec<HirStmt>, lent_place_address: LentPlaceAddress) -> HashSet<ParamId> {
        captured_params_policy(
            &HirBlock::new(stmts, sp()),
            None,
            CapturePolicy {
                arg_is_read_through: &|_| true,
                lent_place_address,
                ..CapturePolicy::default()
            },
        )
    }

    /// An address inside the parameter, handed to a call the policy reads
    /// through, is lent as the parameter would be when the policy says so.
    #[test]
    fn test_captured_params_lent_place_address_read_under_the_policy() {
        let arg = addr_of(field(param(0)));
        let captured = lent(
            vec![expr_stmt(call_with(vec![arg]))],
            LentPlaceAddress::IsRead,
        );
        assert!(!captured.contains(&ParamId::new(0)));
    }

    /// Without the policy the same address is taken, which is what `nocapture`
    /// reads.
    #[test]
    fn test_captured_params_lent_place_address_is_taken_by_default() {
        let arg = addr_of(field(param(0)));
        let captured = lent(
            vec![expr_stmt(call_with(vec![arg]))],
            LentPlaceAddress::CountsAsTaken,
        );
        assert!(captured.contains(&ParamId::new(0)));
    }

    /// `&p` is the address of the parameter's own slot, not of a place inside
    /// what it points at: the policy does not clear it.
    #[test]
    fn test_captured_params_lent_slot_address_is_still_taken() {
        let arg = addr_of(param(0));
        assert!(lent(
            vec![expr_stmt(call_with(vec![arg]))],
            LentPlaceAddress::IsRead
        )
        .contains(&ParamId::new(0)));
    }

    /// [`captured`] under `InteriorAddress::FollowedByTheLedger`, every other
    /// position strict.
    fn followed(stmts: Vec<HirStmt>, result: Option<HirExpr>) -> HashSet<ParamId> {
        let mut block = HirBlock::new(stmts, sp());
        block.result = result.map(Box::new);
        captured_params_policy(
            &block,
            None,
            CapturePolicy {
                interior_address: InteriorAddress::FollowedByTheLedger,
                ..CapturePolicy::default()
            },
        )
    }

    /// `let l0 = &p0[p1] as ptr;` and `f(&p0.f)`: under the policy the element
    /// and field addresses are reads of their places, bound or passed alike.
    #[test]
    fn test_captured_params_interior_address_is_read_when_the_ledger_follows_it() {
        let bound = decl(0, cast(addr_of(index(param(0), param(1)))));
        let passed = expr_stmt(call_with(vec![addr_of(field(param(0)))]));
        let returned = addr_of(index(param(0), param(1)));
        let captured = followed(vec![bound, passed], Some(returned));
        assert!(captured.is_empty(), "nothing is captured: {captured:?}");
    }

    /// `&p0` is the parameter's own slot, not a place inside what it points at:
    /// the policy leaves it taken.
    #[test]
    fn test_captured_params_slot_address_is_taken_when_the_ledger_follows_interiors() {
        let captured = followed(vec![decl(0, cast(addr_of(param(0))))], None);
        assert!(captured.contains(&ParamId::new(0)));
    }

    /// The place is still walked: a parameter the index hands to a call leaks
    /// through that call, and the addressed parameter stays clean.
    #[test]
    fn test_captured_params_interior_address_followed_still_walks_its_operands() {
        let arg = addr_of(index(param(0), param(1)));
        let captured = followed(vec![expr_stmt(call_with(vec![arg, param(1)]))], None);
        assert_eq!(captured, HashSet::from([ParamId::new(1)]));
    }

    fn channels(stmts: Vec<HirStmt>, result: Option<HirExpr>) -> HashMap<ParamId, CaptureChannel> {
        let mut block = HirBlock::new(stmts, sp());
        block.result = result.map(Box::new);
        capture_channels(&block, None)
    }

    #[test]
    fn test_capture_channels_return_names_the_return() {
        assert_eq!(
            channels(vec![ret(param(0))], None).get(&ParamId::new(0)),
            Some(&CaptureChannel::Returned)
        );
    }

    #[test]
    fn test_capture_channels_tail_result_names_the_return() {
        assert_eq!(
            channels(Vec::new(), Some(param(0))).get(&ParamId::new(0)),
            Some(&CaptureChannel::Returned)
        );
    }

    #[test]
    fn test_capture_channels_field_store_names_the_store() {
        let store = ex(HirExprKind::Assign(HirAssignExpr {
            target: field_lv(param(1)),
            value: Box::new(param(0)),
        }));
        assert_eq!(
            channels(vec![expr_stmt(store)], None).get(&ParamId::new(0)),
            Some(&CaptureChannel::StoredAway)
        );
    }

    #[test]
    fn test_capture_channels_call_argument_names_the_call() {
        let call = ex(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![param(0)],
            callee_span: sp(),
            effect: Default::default(),
        }));
        assert_eq!(
            channels(vec![expr_stmt(call)], None).get(&ParamId::new(0)),
            Some(&CaptureChannel::PassedToCall)
        );
    }

    #[test]
    fn test_capture_channels_interior_address_names_the_address() {
        assert_eq!(
            channels(vec![expr_stmt(addr_of(index(param(0), param(1))))], None)
                .get(&ParamId::new(0)),
            Some(&CaptureChannel::AddressTaken)
        );
    }

    #[test]
    fn test_capture_channels_decl_rebind_names_the_local() {
        assert_eq!(
            channels(vec![decl(0, param(0))], None).get(&ParamId::new(0)),
            Some(&CaptureChannel::BoundToLocal)
        );
    }

    /// The channels are bookkeeping beside the verdict: the parameters they name
    /// are exactly the ones `captured_params` reports.
    #[test]
    fn test_capture_channels_keys_are_the_captured_set() {
        let body = vec![
            ret(param(0)),
            expr_stmt(field(param(1))),
            expr_stmt(call_with(vec![param(2)])),
        ];
        let from_channels: HashSet<ParamId> =
            channels(body.clone(), None).keys().copied().collect();
        assert_eq!(from_channels, captured(body, None));
        assert_eq!(
            from_channels,
            HashSet::from([ParamId::new(0), ParamId::new(2)])
        );
    }
}
