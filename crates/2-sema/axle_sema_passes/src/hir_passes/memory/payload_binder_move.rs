//! Stamp the `match` enum-payload binders whose value leaves their arm.
//!
//! A payload binder is a projection of the scrutinee's inline union: codegen
//! copies the union field into the binder's own alloca, and the scrutinee's
//! tag-keyed `DropEnumPayload` still releases that field at scope exit. Handing
//! the binder to a new owner therefore makes one allocation with two
//! releasers. The fix is a **partial move of the scrutinee**: the binder takes
//! the field, the union slot is cleared, and the binder owes the scope-exit
//! release for the arm it is live in.
//!
//! This pass states the half only sema can decide: which binders leave their
//! arm. It stamps [`HirLocal::binder_owns_payload`], read by three consumers —
//! the ownership check (a stamped binder is not a second release),
//! `drop_insertion` (the binder is filed as the arm's release), and codegen's
//! match lowering (the union slot is cleared when the arm body starts).
//!
//! ## What counts as leaving
//!
//! The positions the ownership flow charges as a transfer — an argument to a
//! callee that consumes it, a `new Class(…)` argument the constructor keeps, a
//! store into a place that outlives the binding, `drop x`, `return x` /
//! `throw x`, `spawn` hand-over, the `Shared` transitions — plus an
//! enum-payload operand, which takes sole possession exactly as a consuming
//! parameter does. Every other use is a read, and a read leaves the scrutinee
//! the payload. A control-flow value in one of those positions carries the arm
//! bodies that reach it, so `return match s { … => g, … }` is the same transfer
//! as `return g` written inside the arm.
//!
//! ## What the model covers
//!
//! Only a payload binder of a top-level `EnumVariant` pattern whose scrutinee
//! this body releases. Two scrutinees qualify:
//!
//! - a local this body declares with an `EnumCtor`: the `DropEnumPayload` is
//!   filed against it, so clearing its union slot is sound and the binder
//!   replaces exactly that release;
//! - a parameter its callers surrender ([`SurrenderedScrutinees`]): the stamp
//!   is what tells `drop_insertion` to take the enum over, so the payload of an
//!   arm that yields nothing is released here and not by nobody.
//!
//! Every other binder shape — a root binding, a struct sub-pattern, a scrutinee
//! that is a field or a call result — keeps the ownership check's refusal
//! (E0502).
//!
//! Entry: the HIR after lowering, with the type table finished. Exit: every
//! covered binder that leaves its arm carries the stamp; the HIR is otherwise
//! untouched.

use std::collections::{HashMap, HashSet};

use axle_common::OwnershipKind;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::verdict::HirFunctionKind;

use axle_hir::expr::{ControlFlowRef, HirExpr, HirExprKind, HirMatch, PlaceRef};
use axle_hir::pattern::HirPattern;
use axle_hir::program::{HirFunction, HirLocal, HirProgram};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::param::keep::Keep;
use axle_sema_facts::ownership::retention::OwnershipFacts;

/// Stamp every covered payload binder that leaves its arm.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnershipFacts::build(program);
    for f in program.iter_user_functions_mut() {
        // The two bodies `drop_insertion` declines: a destructor body is
        // invoked on a borrow, and a carried generic body already carries the
        // releases it was substituted with.
        if matches!(f.kind, HirFunctionKind::Destructor { .. }) || f.carried_body {
            continue;
        }
        stamp_function(f, &facts);
    }
}

fn stamp_function(f: &mut HirFunction, facts: &OwnershipFacts) {
    let enum_scrutinees = EnumCtorLocals::collect(&f.body);
    let surrendered = SurrenderedScrutinees::of(f, facts);
    if enum_scrutinees.is_empty() && surrendered.is_empty() {
        return;
    }
    let leaving = LeavingLocals::collect(facts, &f.body);
    if leaving.is_empty() {
        return;
    }
    // A binder of a scalar payload owns nothing to hand on, whatever position
    // it is read in: the same payload taxonomy `drop_enum` and the ownership
    // check key on, so the three cannot disagree about which binders own.
    let payloads: HashSet<LocalId> = f
        .locals
        .iter()
        .filter(|local| local.ty.enum_payload_owns_resource())
        .map(|local| local.id)
        .collect();
    let mut scanner = BinderScanner {
        enum_scrutinees: &enum_scrutinees,
        surrendered: &surrendered,
        leaving: &leaving,
        payloads: &payloads,
        stamped: HashSet::new(),
        moved_scrutinees: HashSet::new(),
    };
    scanner.visit_block(&f.body);
    stamp_locals(&mut f.locals, &scanner.stamped, &scanner.moved_scrutinees);
}

/// Write the stamps through their one doors (CONV-040).
fn stamp_locals(
    locals: &mut [HirLocal],
    stamped: &HashSet<LocalId>,
    moved_scrutinees: &HashSet<LocalId>,
) {
    for local in locals {
        if stamped.contains(&local.id) {
            local.set_binder_owns_payload(true);
        }
        if moved_scrutinees.contains(&local.id) {
            local.set_payload_moved_out(true);
        }
    }
}

/// The locals this body declares with an `EnumCtor` initialiser — the
/// scrutinees whose `DropEnumPayload` this body files.
///
/// Syntactic and therefore conservative: a local bound from a call proven
/// fresh is refused rather than modelled, because the release this pass takes
/// over must be one the same body is proven to run.
struct EnumCtorLocals {
    locals: HashSet<LocalId>,
}

impl EnumCtorLocals {
    fn collect(body: &HirBlock) -> Self {
        let mut v = Self {
            locals: HashSet::new(),
        };
        v.visit_block(body);
        v
    }

    /// Nothing to stamp: the body builds no enum it also releases.
    fn is_empty(&self) -> bool {
        self.locals.is_empty()
    }

    /// `true` when this body declares `local` with an `EnumCtor` initialiser.
    fn contains(&self, local: LocalId) -> bool {
        self.locals.contains(&local)
    }
}

impl HirVisit for EnumCtorLocals {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if decl
                .init
                .as_ref()
                .is_some_and(|init| matches!(init.kind, HirExprKind::EnumCtor { .. }))
            {
                self.locals.insert(decl.local);
            }
        }
        walk_hir_stmt(self, stmt);
    }
}

/// The parameters this body matches on once its callers have surrendered them.
///
/// An arm that yields its own payload binder makes every caller give the enum
/// up: the body's rung for the parameter reads `Sole`, and the caller releases
/// neither the enum nor, on the arm that yields nothing, its payload. The body
/// can take the enum over only when the `match` is the one reading of the
/// parameter, since a second reading would meet the slot the binder cleared.
///
/// Conservative towards a leak: a parameter left out keeps the behaviour of a
/// borrow, where nobody releases the unyielded payload.
struct SurrenderedScrutinees {
    params: HashSet<ParamId>,
}

impl SurrenderedScrutinees {
    fn of(f: &HirFunction, facts: &OwnershipFacts) -> Self {
        let reads = ParamReads::collect(&f.body);
        let written = f.body.binding_writes().params;
        let params = f
            .params
            .iter()
            .enumerate()
            .filter(|(_, param)| param.ownership == OwnershipKind::Borrowed)
            .filter(|(_, param)| !written.contains(&param.id))
            .filter(|(index, _)| facts.body_keep_of_param(f.id, *index) == Keep::Sole)
            .filter(|(_, param)| reads.only_as_one_scrutinee(param.id))
            .map(|(_, param)| param.id)
            .collect();
        Self { params }
    }

    fn is_empty(&self) -> bool {
        self.params.is_empty()
    }

    fn contains(&self, param: ParamId) -> bool {
        self.params.contains(&param)
    }
}

/// How often a body reads each parameter, and how often as the bare scrutinee
/// of a `match`.
#[derive(Default)]
struct ParamReads {
    total: HashMap<ParamId, usize>,
    scrutinised: HashMap<ParamId, usize>,
}

impl ParamReads {
    fn collect(body: &HirBlock) -> Self {
        let mut reads = Self::default();
        reads.visit_block(body);
        reads
    }

    /// `true` when the one reading of `param` is the scrutinee of one `match`.
    fn only_as_one_scrutinee(&self, param: ParamId) -> bool {
        let count = |reads: &HashMap<ParamId, usize>| reads.get(&param).copied().unwrap_or(0);
        count(&self.total) == 1 && count(&self.scrutinised) == 1
    }
}

impl HirVisit for ParamReads {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Param(param) = &expr.kind {
            *self.total.entry(*param).or_default() += 1;
        }
        if let HirExprKind::Match(m) = &expr.kind {
            if let HirExprKind::Param(param) = &m.scrutinee.kind {
                *self.scrutinised.entry(*param).or_default() += 1;
            }
        }
        walk_hir_expr(self, expr);
    }
}

/// Every local this body hands to a new owner: the positions the ownership
/// flow charges as a transfer, plus an enum-payload operand.
struct LeavingLocals<'a> {
    facts: &'a OwnershipFacts,
    locals: HashSet<LocalId>,
}

impl<'a> LeavingLocals<'a> {
    fn collect(facts: &'a OwnershipFacts, body: &HirBlock) -> Self {
        let mut v = Self {
            facts,
            locals: HashSet::new(),
        };
        v.visit_block(body);
        v
    }

    /// Nothing leaves: no binder can take a payload the body does not release.
    fn is_empty(&self) -> bool {
        self.locals.is_empty()
    }

    /// `true` when this body hands `local` to a new owner.
    fn contains(&self, local: LocalId) -> bool {
        self.locals.contains(&local)
    }

    /// Note `value` as leaving when it names a binding outright. A projection
    /// (`g.field`) is not the binder: a pattern binding's declared type is the
    /// payload itself, and the payload's own teardown owns what it reaches.
    ///
    /// A control-flow value carries the arm bodies that reach the leaving
    /// position, so every branch is followed: `return match s { … => g, … }`
    /// hands `g` out exactly as `return g` does, and answering only the bare
    /// form leaves that payload owned by both the caller and the local enum.
    ///
    /// A block's value is its tail, the one position `for_each_branch` leaves
    /// to the block level; it is followed here because the tail is exactly what
    /// leaves.
    fn note(&mut self, value: &HirExpr) {
        let value = value.peel_transparent();
        if let HirExprKind::Local(id) = &value.kind {
            self.locals.insert(*id);
        }
        let Some(branches) = value.as_control_flow() else {
            return;
        };
        match branches {
            ControlFlowRef::Block(block) => {
                if let Some(result) = &block.result {
                    self.note(result);
                }
            }
            other => other.for_each_branch(|branch| self.note(branch)),
        }
    }
}

impl HirVisit for LeavingLocals<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::Return(Some(value)) => self.note(value),
            HirStmtKind::Throw(thrown) => self.note(&thrown.value),
            HirStmtKind::SuperCall(call) => {
                for arg in self.facts.constructor_args(call.base_ctor, &call.args) {
                    if arg.consumes() {
                        self.note(arg.value);
                    }
                }
            }
            HirStmtKind::Free(target) => {
                if let Some(PlaceRef::Local(id)) = target.as_place() {
                    self.locals.insert(*id);
                }
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Call(call) => {
                for (index, arg) in call.args.iter().enumerate() {
                    if self.facts.consumes_arg(&call.target, index) {
                        self.note(arg);
                    }
                }
            }
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => {
                for arg in self.facts.allocation_ctor_args(expr) {
                    if arg.consumes() {
                        self.note(arg.value);
                    }
                }
            }
            HirExprKind::Spawn(spawn) => {
                for (index, arg) in spawn.launch_args().iter().enumerate() {
                    if spawn.arg_handover(index).frame_gives_up() {
                        self.note(arg);
                    }
                }
            }
            // The enum value owns the operand, and its own `DropEnumPayload`
            // releases it — the same transfer a consuming parameter performs.
            // A `Shared` payload is co-owned, not moved: the constructor raises
            // an inc and the source keeps its release.
            HirExprKind::EnumCtor { payload, .. } => {
                for arg in payload {
                    if !arg.ty.is_strong_refcounted() {
                        self.note(arg);
                    }
                }
            }
            HirExprKind::ShareOwned(inner) => self.note(inner),
            HirExprKind::TryUnwrapShared(unwrap) => self.note(&unwrap.inner),
            HirExprKind::Assign(assign)
                if assign.target.is_memory_place()
                    && self.facts.store_consumes(&assign.value.ty) =>
            {
                self.note(&assign.value);
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

/// The pattern binders a covered `match` hands to a leaving position, and the
/// scrutinees those moves leave partially dead.
struct BinderScanner<'a, 'b> {
    enum_scrutinees: &'a EnumCtorLocals,
    surrendered: &'a SurrenderedScrutinees,
    leaving: &'a LeavingLocals<'b>,
    payloads: &'a HashSet<LocalId>,
    stamped: HashSet<LocalId>,
    moved_scrutinees: HashSet<LocalId>,
}

impl HirVisit for BinderScanner<'_, '_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::Match(m) = &expr.kind {
            self.note_match(m);
        }
        walk_hir_expr(self, expr);
    }
}

impl BinderScanner<'_, '_> {
    /// The local whose `DropEnumPayload` this body files, when `m` matches on
    /// one.
    fn built_scrutinee(&self, m: &HirMatch) -> Option<LocalId> {
        let HirExprKind::Local(local) = &m.scrutinee.kind else {
            return None;
        };
        self.enum_scrutinees.contains(*local).then_some(*local)
    }

    /// `true` when `m` matches on a parameter this body takes over.
    fn takes_over_scrutinee(&self, m: &HirMatch) -> bool {
        let HirExprKind::Param(param) = &m.scrutinee.kind else {
            return false;
        };
        self.surrendered.contains(*param)
    }

    fn note_match(&mut self, m: &HirMatch) {
        let built = self.built_scrutinee(m);
        if built.is_none() && !self.takes_over_scrutinee(m) {
            return;
        }
        let mut moved = false;
        for arm in &m.arms {
            let HirPattern::EnumVariant { bindings, .. } = &arm.pattern else {
                continue;
            };
            for (_, binder) in bindings {
                if self.leaving.contains(*binder) && self.payloads.contains(binder) {
                    self.stamped.insert(*binder);
                    moved = true;
                }
            }
        }
        // The local's payload now lives in the binder: the slot behind its tag
        // is cleared, so a later match or read of it must be refused rather
        // than bind null. A surrendered parameter has no later read to refuse.
        if let (true, Some(scrutinee)) = (moved, built) {
            self.moved_scrutinees.insert(scrutinee);
        }
    }
}

#[cfg(test)]
mod tests {
    // The end-to-end contract is the sample
    // `tests/samples/compile_pass/memory/match_payload_binder_handed_to_own.axle`;
    // these fixtures pin the position list the stamp treats as leaving.
    use axle_common::{Mutability, OwnershipKind};
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId, ParamId, StringId, TypeId};
    use axle_hir_core::positions::{FieldIndex, VariantIndex};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{
        HirAssignExpr, HirCallExpr, HirCallTarget, HirExpr, HirExprKind, HirLValue, HirMatch,
        HirMatchArm,
    };
    use axle_hir::program::{HirEnumVariant, HirFunction, HirParameter, HirProgram, HirTypeDef};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirThrowStmt, HirVariableDecl};

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn local(id: u32, ty: HirType) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            ty,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(value: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::IntLiteral(value),
        )
    }

    /// `fn eat(own|borrowed p : <param_ty>) : i32 { return 1; }` at
    /// `FunctionId(0)`.
    fn callee(param_ty: HirType, ownership: OwnershipKind) -> HirFunction {
        HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "eat".into(),
            params: vec![HirParameter {
                id: ParamId::new(0),
                name: "p".into(),
                ty: param_ty,
                ownership,
                span: sp(),
                ..Default::default()
            }],
            return_type: HirType::I32,
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Return(Some(int(1))), sp())],
                sp(),
            ),
            ..Default::default()
        }
    }

    /// `call(callee, [arg])`.
    fn call(fid: FunctionId, arg: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(fid),
                args: vec![arg],
                callee_span: sp(),
                effect: Default::default(),
            }),
        )
    }

    /// `enum Slot { Full(string), Empty }` registered at `TypeId(0)`.
    fn slot_enum() -> HirTypeDef {
        HirTypeDef::Enum {
            name: "Slot".into(),
            backing: HirType::I32,
            variants: vec![
                HirEnumVariant {
                    name: "Full".into(),
                    fields: vec![HirType::String],
                    discriminant: 0,
                    span: sp(),
                },
                HirEnumVariant {
                    name: "Empty".into(),
                    fields: Vec::new(),
                    discriminant: 1,
                    span: sp(),
                },
            ],
            traits: Vec::new(),
            methods: Vec::new(),
            span: sp(),
        }
    }

    /// `let s : Slot = Slot::Full("payload"); match s { Slot::Full(g) => <arm>,
    /// Slot::Empty => 0 }`, with `g` declared at `binder_ty`.
    fn scene(arm: HirExpr, binder_ty: HirType) -> (HirProgram, HirFunction) {
        let mut program = HirProgram::new();
        let enum_ty = program.push_type(slot_enum());
        let scrutinee = LocalId::new(0);
        let binder = LocalId::new(1);
        let ctor = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::User(enum_ty),
            HirExprKind::EnumCtor {
                enum_ty,
                variant_index: VariantIndex::new(0),
                discriminant: 0,
                payload: vec![HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::String,
                    HirExprKind::StringLiteral(StringId::new(0)),
                )],
            },
        );
        let decl = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: scrutinee,
                name: "s".into(),
                ty: HirType::User(enum_ty),
                init: Some(ctor),
                mutability: Mutability::Immutable,
            }),
            sp(),
        );
        let matched = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::I32,
            HirExprKind::Match(HirMatch {
                scrutinee: Box::new(local(u32::from(scrutinee), HirType::User(enum_ty))),
                arms: vec![
                    HirMatchArm {
                        pattern: HirPattern::EnumVariant {
                            enum_ty,
                            variant_index: VariantIndex::new(0),
                            discriminant: 0,
                            bindings: vec![(FieldIndex::new(0), binder)],
                        },
                        guard: None,
                        body: arm,
                        span: sp(),
                    },
                    HirMatchArm {
                        pattern: HirPattern::EnumVariant {
                            enum_ty,
                            variant_index: VariantIndex::new(1),
                            discriminant: 1,
                            bindings: Vec::new(),
                        },
                        guard: None,
                        body: int(0),
                        span: sp(),
                    },
                ],
            }),
        );
        let f = HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(1),
            name: "main".into(),
            params: Vec::new(),
            return_type: HirType::I32,
            locals: vec![
                HirLocal {
                    id: scrutinee,
                    name: "s".into(),
                    ty: HirType::User(enum_ty),
                    span: sp(),
                    ..Default::default()
                },
                HirLocal {
                    id: binder,
                    name: "g".into(),
                    ty: binder_ty,
                    span: sp(),
                    ..Default::default()
                },
            ],
            body: HirBlock::new(
                vec![decl, HirStmt::new(HirStmtKind::Expression(matched), sp())],
                sp(),
            ),
            ..Default::default()
        };
        (program, f)
    }

    fn stamped(program: &mut HirProgram) -> bool {
        run_and_flags(program).0
    }

    /// `(binder owns the payload, scrutinee's payload moved out)` for the
    /// fixture's match: the two halves of the partial move.
    fn run_and_flags(program: &mut HirProgram) -> (bool, bool) {
        run(program);
        let Some(main) = program.functions.iter().find(|f| f.name == "main") else {
            return (false, false);
        };
        let flag = |id: u32, read: fn(&HirLocal) -> bool| {
            main.locals
                .iter()
                .find(|l| l.id == LocalId::new(id))
                .is_some_and(read)
        };
        (
            flag(1, |l| l.binder_owns_payload),
            flag(0, |l| l.payload_moved_out),
        )
    }

    fn arm_block(stmt: HirStmt) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::Unit,
            HirExprKind::Block(Box::new(HirBlock::new(vec![stmt], sp()))),
        )
    }

    /// The transfer the model exists for: a binder handed to an `own`
    /// parameter leaves the arm, so the payload is the binder's to release.
    #[test]
    fn test_payload_binder_handed_to_own_is_stamped() {
        let (mut program, f) = scene(
            call(FunctionId::new(0), local(1, HirType::String)),
            HirType::String,
        );
        program.push_function(callee(HirType::String, OwnershipKind::Owned));
        program.push_function(f);
        assert!(
            stamped(&mut program),
            "a binder passed to an `own` parameter must take the payload"
        );
    }

    /// The twin: a borrowed callee reads the payload and the scrutinee keeps
    /// it, so neither half of the partial move is stamped.
    #[test]
    fn test_payload_binder_read_by_a_borrowed_callee_is_not_stamped() {
        let (mut program, f) = scene(
            call(FunctionId::new(0), local(1, HirType::String)),
            HirType::String,
        );
        program.push_function(callee(HirType::String, OwnershipKind::Borrowed));
        program.push_function(f);
        assert_eq!(
            run_and_flags(&mut program),
            (false, false),
            "a borrow is not a move: the scrutinee keeps the payload"
        );
    }

    /// The moving arm leaves the scrutinee partially alive, which the pass
    /// states on the local so the ownership flow can refuse a later read.
    #[test]
    fn test_payload_binder_move_marks_the_scrutinee() {
        let (mut program, f) = scene(
            call(FunctionId::new(0), local(1, HirType::String)),
            HirType::String,
        );
        program.push_function(callee(HirType::String, OwnershipKind::Owned));
        program.push_function(f);
        assert_eq!(
            run_and_flags(&mut program),
            (true, true),
            "the binder owns the payload and the scrutinee is partially dead"
        );
    }

    /// `return g` hands the payload to the caller, so the arm's exit releases
    /// nothing and the union slot must be cleared on the way out.
    #[test]
    fn test_payload_binder_returned_is_stamped() {
        let arm = arm_block(HirStmt::new(
            HirStmtKind::Return(Some(local(1, HirType::String))),
            sp(),
        ));
        let (mut program, f) = scene(arm, HirType::String);
        program.push_function(f);
        assert!(
            stamped(&mut program),
            "a returned binder leaves the frame with the payload"
        );
    }

    /// The same transfer spelled as the return value itself:
    /// `return match s { Slot::Full(g) => g, … }`. The binder leaves through a
    /// control-flow carrier, and missing it leaves the local enum's teardown
    /// releasing a payload the caller also owns.
    #[test]
    fn test_payload_binder_returned_through_a_value_position_match_is_stamped() {
        let (mut program, mut f) = scene(local(1, HirType::String), HirType::String);
        let HirStmtKind::Expression(matched) = &f.body.stmts[1].kind else {
            panic!("the fixture parks the match in statement position");
        };
        let matched = matched.clone();
        f.body.stmts[1] = HirStmt::new(HirStmtKind::Return(Some(matched)), sp());
        program.push_function(f);
        assert!(
            stamped(&mut program),
            "the returned match's arm value hands the binder out"
        );
    }

    /// `throw g` is the same exit one statement variant over.
    #[test]
    fn test_payload_binder_thrown_is_stamped() {
        let arm = arm_block(HirStmt::new(
            HirStmtKind::Throw(HirThrowStmt {
                value: local(1, HirType::String),
                thrown_class: None,
                value_owned: false,
                withheld: Vec::new(),
            }),
            sp(),
        ));
        let (mut program, f) = scene(arm, HirType::String);
        program.push_function(f);
        assert!(
            stamped(&mut program),
            "a thrown binder leaves the frame with the payload"
        );
    }

    /// `drop g` releases by hand: the payload leaves the arm.
    #[test]
    fn test_payload_binder_freed_by_hand_is_stamped() {
        let arm = arm_block(HirStmt::new(
            HirStmtKind::Free(local(1, HirType::String)),
            sp(),
        ));
        let (mut program, f) = scene(arm, HirType::String);
        program.push_function(f);
        assert!(
            stamped(&mut program),
            "`drop g` is the transfer the stamp must follow"
        );
    }

    /// A store into a place that outlives the binding parks the payload in the
    /// container, whose teardown releases it. A `string` store is co-owned and
    /// stays the source's, so the fixture uses a sole-owning object payload.
    #[test]
    fn test_payload_binder_stored_through_a_pointer_is_stamped() {
        let payload = HirType::HeapOwned(Box::new(HirType::User(TypeId::new(0))));
        let store = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            payload.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Deref(Box::new(HirExpr::new(
                    HirNodeId::new(0),
                    sp(),
                    HirType::Ptr(Some(Box::new(payload.clone()))),
                    HirExprKind::NullLiteral,
                ))),
                value: Box::new(local(1, payload.clone())),
            }),
        );
        let arm = arm_block(HirStmt::new(HirStmtKind::Expression(store), sp()));
        let (mut program, f) = scene(arm, payload);
        program.push_function(f);
        assert!(
            stamped(&mut program),
            "a store into an outliving place moves the payload"
        );
    }

    /// A scrutinee this body did not build (`let s = make();`) keeps the
    /// refusal: the pass cannot prove the release it would take over is one
    /// this body files.
    #[test]
    fn test_binder_of_a_call_result_scrutinee_is_not_stamped() {
        let (mut program, mut f) = scene(
            call(FunctionId::new(0), local(1, HirType::String)),
            HirType::String,
        );
        let HirStmtKind::VariableDecl(decl) = &mut f.body.stmts[0].kind else {
            panic!("the fixture declares the scrutinee first");
        };
        decl.init = Some(HirExpr::new(
            HirNodeId::new(0),
            sp(),
            decl.ty.clone(),
            HirExprKind::Error,
        ));
        program.push_function(callee(HirType::String, OwnershipKind::Owned));
        program.push_function(f);
        assert!(
            !stamped(&mut program),
            "an unproven scrutinee's binder is not taken over"
        );
    }

    /// A scalar payload owns nothing; a consuming position on it is a copy and
    /// must not make the scrutinee's union slot the binder's.
    #[test]
    fn test_scalar_payload_binder_handed_to_own_is_not_stamped() {
        let (mut program, f) = scene(
            call(FunctionId::new(0), local(1, HirType::I32)),
            HirType::I32,
        );
        program.push_function(callee(HirType::I32, OwnershipKind::Owned));
        program.push_function(f);
        assert!(
            !stamped(&mut program),
            "an integer payload owns no allocation to hand on"
        );
    }
}
