//! Resolving declared roles into the five slots the rewrite emits.
//!
//! Every container type in the program is offered its own method table: each
//! method that declared an [`UpsertRole`] claims one of the five parts, and a
//! type that filled all five **and proved the two that matter** gets an entry.
//! **No method name is read** — the roles are what the authors wrote, and a
//! container that declared nothing is simply absent, which is what leaves its
//! calls alone.
//!
//! A declaration says *which* method plays a part. It does not say the part is
//! safe to play: the rewrite carries a slot index across the read and the write,
//! so a `slot_read` or `slot_write` that rehashed would have it write through a
//! stale index. That is the one thing here that is not taken on the author's
//! word — [`super::slot_preserving`] proves it,
//! and a container whose claim is not proven is absent exactly like one that
//! declared nothing.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{MapUpsertOps, UpsertRole};

use axle_hir::program::{HirProgram, HirTypeDef};

use axle_sema_decisions::{record, recording, Blocker, Decision, Outcome, Subject};

use super::{shape, PASS_NAME};

/// Which container types offered a complete set of roles, and in which slots.
pub(super) type UpsertOps = HashMap<TypeId, MapUpsertOps>;

/// Resolve every container in `program` that declared all five roles.
///
/// A type that declared some but not all is left out: the rewrite needs all
/// three emit targets, and recognising a pair it cannot replace would be work
/// with no result. Two methods claiming the same role is the same case — the
/// container did not say which, so nothing here decides for it.
pub(super) fn resolve(program: &HirProgram, preserving: &HashSet<FunctionId>) -> UpsertOps {
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            let methods = methods_of(def)?;
            let ops = ops_of(program, methods, preserving, type_name(def));
            ops.map(|ops| (*id, ops))
        })
        .collect()
}

/// The name a report shows for a container.
fn type_name(def: &HirTypeDef) -> &str {
    match def {
        HirTypeDef::Class { name, .. } | HirTypeDef::Struct { name, .. } => name,
        HirTypeDef::Exception { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => "",
    }
}

/// File one container's verdict, naming the container so a reader can tell
/// which one was left out.
///
/// Only containers that declared *something* reach here. Every other class in
/// the program would otherwise appear as a refusal, and an answer drowned in
/// hundreds of irrelevant ones is the same as no answer.
/// `detail` is a closure, not a string: the journal's whole cost discipline is
/// that nothing is formatted when nobody is recording, and a `String` argument
/// would be built at every call site of a pass that runs on every compilation.
fn verdict(name: &str, outcome: Outcome, detail: impl FnOnce() -> String) {
    if !recording() {
        return;
    }
    let detail = format!("`{name}`: {}", detail());
    record(move || Decision {
        pass: PASS_NAME,
        function: None,
        node: None,
        subject: Subject::SlotFusion,
        outcome,
        detail,
    });
}

/// A type definition's method table, for the definitions that have one.
fn methods_of(def: &HirTypeDef) -> Option<&[axle_hir_core::ids::FunctionId]> {
    match def {
        HirTypeDef::Class { methods, .. } | HirTypeDef::Struct { methods, .. } => Some(methods),
        HirTypeDef::Exception { .. }
        | HirTypeDef::Trait { .. }
        | HirTypeDef::Enum { .. }
        | HirTypeDef::Alias { .. } => None,
    }
}

/// The five slots this method table declares, or `None` if it does not declare
/// exactly one method per role — or if the two that run against a live slot are
/// not proven to leave it addressing what it addressed.
fn ops_of(
    program: &HirProgram,
    methods: &[FunctionId],
    preserving: &HashSet<FunctionId>,
    name: &str,
) -> Option<MapUpsertOps> {
    let mut claimed: HashMap<UpsertRole, MethodId> = HashMap::new();
    let mut duplicated: Option<UpsertRole> = None;
    for (slot, fid) in methods.iter().enumerate() {
        let Some(role) = program.try_function(*fid).and_then(|f| f.upsert_role) else {
            continue;
        };
        // A second claimant makes the role ambiguous, and picking either would
        // be this pass deciding what the container declined to.
        if claimed.insert(role, MethodId::new(slot as u32)).is_some() {
            duplicated = Some(role);
        }
    }
    // A container that named none of the roles is not a candidate and has no
    // verdict to report — only one that tried is answered.
    if claimed.is_empty() {
        return None;
    }
    if let Some(role) = duplicated {
        verdict(name, Outcome::Declined(Blocker::RoleSetIncomplete), || {
            format!("two methods claim the {role:?} role")
        });
        return None;
    }
    if claimed.len() < 5 {
        verdict(name, Outcome::Declined(Blocker::RoleSetIncomplete), || {
            let missing: Vec<&str> = [
                (UpsertRole::Lookup, "lookup"),
                (UpsertRole::Insert, "insert"),
                (UpsertRole::Probe, "probe"),
                (UpsertRole::SlotRead, "slot_read"),
                (UpsertRole::SlotWrite, "slot_write"),
            ]
            .into_iter()
            .filter(|(role, _)| !claimed.contains_key(role))
            .map(|(_, label)| label)
            .collect();
            format!("no method declared {}", missing.join(", "))
        });
        return None;
    }
    let ops = MapUpsertOps {
        lookup: *claimed.get(&UpsertRole::Lookup)?,
        update: *claimed.get(&UpsertRole::Insert)?,
        locate: *claimed.get(&UpsertRole::Probe)?,
        value_at: *claimed.get(&UpsertRole::SlotRead)?,
        set_value_at: *claimed.get(&UpsertRole::SlotWrite)?,
    };

    // The probe hands the index out and the insert runs on the arm that has
    // none, so those two are free to rehash. The read and the write run with the
    // index live, and only they need the proof.
    let proven = |slot: MethodId| {
        methods
            .get(slot.index())
            .is_some_and(|fid| preserving.contains(fid))
    };
    if !proven(ops.value_at) || !proven(ops.set_value_at) {
        let which = if proven(ops.value_at) {
            "slot_write"
        } else {
            "slot_read"
        };
        verdict(
            name,
            Outcome::Declined(Blocker::SlotWriteMayMoveStorage),
            || {
                format!(
                    "`{which}` is not proven to leave a taken slot addressing what it addressed"
                )
            },
        );
        return None;
    }
    // And the three the rewrite synthesises calls to must have the shape it
    // calls them with — nothing has type-checked those calls, because they do
    // not exist until this pass writes them.
    if !shape::is_callable(program, methods, &ops) {
        verdict(
            name,
            Outcome::Declined(Blocker::MethodShapeNotCallable),
            || {
                "probe, slot_read or slot_write cannot be called the way the rewrite emits it"
                    .to_string()
            },
        );
        return None;
    }
    verdict(
        name,
        Outcome::Applied(Reason::RolesDeclaredAndProven),
        || "five roles declared, and both addressed methods proven".to_string(),
    );
    Some(ops)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId};
    use axle_hir_core::positions::FieldIndex;
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::AccessBytes;

    use axle_hir::expr::{HirExpr, HirExprKind};
    use axle_hir::program::{HirFunction, HirParameter};
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn p(ty: HirType) -> HirParameter {
        HirParameter {
            id: ParamId::new(0),
            name: "x".into(),
            ty,
            ownership: Default::default(),
            span: sp(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            body_keep: Default::default(),
            nullability: Default::default(),
            passing: Default::default(),
            abi_attrs: Default::default(),
            slot_class: Default::default(),
            ..Default::default()
        }
    }

    /// `return self.field#0[param#1];` — a body that indexes with the slot
    /// parameter, which is what `shape` reads to learn where the slot goes.
    fn indexes_the_slot() -> Vec<axle_hir::stmt::HirStmt> {
        let ex = |ty: HirType, kind: HirExprKind| HirExpr::new(HirNodeId::new(0), sp(), ty, kind);
        let arr = ex(
            HirType::I64,
            HirExprKind::Field(axle_hir::expr::HirFieldExpr {
                receiver: Box::new(ex(HirType::Unit, HirExprKind::SelfExpr)),
                index: FieldIndex::new(0),
                origin: TypeId::new(0),
                load_attrs: Default::default(),
                bytes: AccessBytes::default(),
                receiver_storage: Default::default(),
            }),
        );
        let read = ex(
            HirType::I64,
            HirExprKind::Index(axle_hir::expr::HirIndexExpr {
                receiver: Box::new(arr),
                idx: Box::new(ex(HirType::I64, HirExprKind::Param(ParamId::new(1)))),
                idx_signedness: Default::default(),
                check: Default::default(),
                len_source: Default::default(),
                bytes: AccessBytes::default(),
            }),
        );
        vec![HirStmt::new(HirStmtKind::Return(Some(read)), sp())]
    }

    /// A method carrying `role`, shaped so `shape::is_callable` accepts it.
    ///
    /// The shape is deliberately *valid* rather than stubbed out: `resolve` runs
    /// both other gates, so a fixture that failed one of them would make every
    /// assertion below pass for a reason that has nothing to do with roles.
    fn method(id: u32, role: Option<UpsertRole>, arity: usize) -> HirFunction {
        let addressed = matches!(
            role,
            Some(UpsertRole::SlotRead) | Some(UpsertRole::SlotWrite)
        );
        HirFunction {
            id: FunctionId::new(id),
            upsert_role: role,
            params: vec![p(HirType::I64); arity],
            return_type: if matches!(role, Some(UpsertRole::SlotWrite)) {
                HirType::Unit
            } else {
                HirType::I64
            },
            body: HirBlock::new(
                if addressed {
                    indexes_the_slot()
                } else {
                    Vec::new()
                },
                sp(),
            ),
            ..Default::default()
        }
    }

    /// A class whose method table is `funcs`, in order.
    fn class_of(funcs: &[HirFunction]) -> HirTypeDef {
        HirTypeDef::Class {
            name: "M".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: funcs.iter().map(|f| f.id).collect(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: sp(),
        }
    }

    /// Resolve one container with every method counted as slot-preserving, so a
    /// refusal below is this file's and not the proof's.
    fn resolved(funcs: Vec<HirFunction>) -> UpsertOps {
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        let preserving: HashSet<FunctionId> = funcs.iter().map(|f| f.id).collect();
        program.functions = funcs;
        resolve(&program, &preserving)
    }

    /// The five roles, on methods `shape::is_callable` accepts: probe takes two,
    /// the rest take three, and the two addressed ones index with parameter 1.
    fn five() -> Vec<HirFunction> {
        vec![
            method(0, Some(UpsertRole::Lookup), 3),
            method(1, Some(UpsertRole::Insert), 3),
            method(2, Some(UpsertRole::Probe), 2),
            method(3, Some(UpsertRole::SlotRead), 3),
            method(4, Some(UpsertRole::SlotWrite), 3),
        ]
    }

    /// A container that declares nothing is simply absent — the case that leaves
    /// every ordinary class alone.
    #[test]
    fn test_roles_a_container_declaring_nothing_is_absent() {
        let funcs = vec![method(0, None, 3), method(1, None, 3)];
        assert!(resolved(funcs).is_empty());
    }

    /// Four of five is not five. The rewrite needs all three emit targets, so a
    /// partial declaration buys nothing and is refused rather than half-used.
    #[test]
    fn test_roles_each_missing_role_leaves_the_container_out() {
        for drop_at in 0..5 {
            let mut funcs = five();
            funcs[drop_at].upsert_role = None;
            assert!(
                resolved(funcs).is_empty(),
                "dropping role #{drop_at} must leave the container out"
            );
        }
    }

    /// Two claimants for one role: the container did not say which, so nothing
    /// here decides for it.
    #[test]
    fn test_roles_a_duplicated_role_refuses_the_whole_container() {
        for role in [
            UpsertRole::Lookup,
            UpsertRole::Insert,
            UpsertRole::Probe,
            UpsertRole::SlotRead,
            UpsertRole::SlotWrite,
        ] {
            let mut funcs = five();
            funcs.push(method(5, Some(role), 3));
            assert!(
                resolved(funcs).is_empty(),
                "two methods claiming {role:?} must refuse the container"
            );
        }
    }

    /// An extra method carrying no role changes nothing.
    #[test]
    fn test_roles_an_unannotated_method_is_ignored() {
        let mut funcs = five();
        funcs.push(method(5, None, 3));
        assert_eq!(resolved(funcs).len(), 1);
    }

    /// The slot recorded for a role is its **index in the method table**, not
    /// the function id — the two differ as soon as a class is not the first one
    /// declared, and a rewrite that confused them would call the wrong body.
    #[test]
    fn test_roles_a_slot_is_a_table_index_not_a_function_id() {
        let funcs = vec![
            method(40, Some(UpsertRole::Lookup), 3),
            method(41, Some(UpsertRole::Insert), 3),
            method(42, Some(UpsertRole::Probe), 2),
            method(43, Some(UpsertRole::SlotRead), 3),
            method(44, Some(UpsertRole::SlotWrite), 3),
        ];
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        // Function ids 40..44 index a table that must be that long.
        let mut all: Vec<HirFunction> = (0..40).map(|i| method(i, None, 3)).collect();
        all.extend(funcs.iter().cloned());
        let preserving: HashSet<FunctionId> = all.iter().map(|f| f.id).collect();
        program.functions = all;
        let ops = resolve(&program, &preserving);
        let got = ops.get(&TypeId::new(0)).expect("the container resolves");
        assert_eq!(got.lookup, MethodId::new(0), "slots index the method table");
        assert_eq!(got.set_value_at, MethodId::new(4));
    }

    /// The declaration is not enough on its own: a `slot_write` the proof did
    /// not clear leaves the container out, exactly like a missing role.
    #[test]
    fn test_roles_an_unproven_slot_write_refuses_the_container() {
        let funcs = five();
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        let preserving: HashSet<FunctionId> = funcs
            .iter()
            .map(|f| f.id)
            .filter(|id| *id != FunctionId::new(4))
            .collect();
        program.functions = funcs;
        assert!(resolve(&program, &preserving).is_empty());
    }

    /// And an unproven `slot_read`, for the same reason.
    #[test]
    fn test_roles_an_unproven_slot_read_refuses_the_container() {
        let funcs = five();
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        let preserving: HashSet<FunctionId> = funcs
            .iter()
            .map(|f| f.id)
            .filter(|id| *id != FunctionId::new(3))
            .collect();
        program.functions = funcs;
        assert!(resolve(&program, &preserving).is_empty());
    }

    /// The probe hands the index out before there is one to invalidate, so its
    /// verdict is not asked for.
    #[test]
    fn test_roles_an_unproven_probe_does_not_refuse_the_container() {
        let funcs = five();
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        let preserving: HashSet<FunctionId> = funcs
            .iter()
            .map(|f| f.id)
            .filter(|id| *id != FunctionId::new(2))
            .collect();
        program.functions = funcs;
        assert_eq!(
            resolve(&program, &preserving).len(),
            1,
            "the probe runs before the slot exists; it may rehash"
        );
    }

    /// And the insert runs on the arm that holds no slot.
    #[test]
    fn test_roles_an_unproven_insert_does_not_refuse_the_container() {
        let funcs = five();
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        let preserving: HashSet<FunctionId> = funcs
            .iter()
            .map(|f| f.id)
            .filter(|id| *id != FunctionId::new(1))
            .collect();
        program.functions = funcs;
        assert_eq!(resolve(&program, &preserving).len(), 1);
    }

    /// A `struct` may declare the roles too — the mechanism is about what a type
    /// says, not about which keyword introduced it.
    #[test]
    fn test_roles_a_struct_may_declare_the_roles() {
        let funcs = five();
        let def = HirTypeDef::Struct {
            name: "S".into(),
            fields: Vec::new(),
            traits: Vec::new(),
            methods: funcs.iter().map(|f| f.id).collect(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
        };
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), def));
        let preserving: HashSet<FunctionId> = funcs.iter().map(|f| f.id).collect();
        program.functions = funcs;
        assert_eq!(resolve(&program, &preserving).len(), 1);
    }

    /// A definition with no method table cannot declare a role at all.
    #[test]
    fn test_roles_a_definition_without_methods_is_skipped() {
        let mut program = HirProgram::default();
        program.types.push((
            TypeId::new(0),
            HirTypeDef::Alias {
                name: "A".into(),
                target: HirType::I64,
                span: sp(),
            },
        ));
        assert!(resolve(&program, &HashSet::new()).is_empty());
    }

    /// Two containers resolve independently: one bad declaration must not cost
    /// the other its fusion.
    #[test]
    fn test_roles_one_bad_container_does_not_refuse_another() {
        let good = five();
        let mut bad: Vec<HirFunction> = five()
            .into_iter()
            .map(|mut f| {
                f.id = FunctionId::new(u32::from(f.id) + 10);
                f
            })
            .collect();
        bad[4].upsert_role = None;

        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&good)));
        program.types.push((TypeId::new(1), class_of(&bad)));
        let mut all: Vec<HirFunction> = good;
        all.extend((5..10).map(|i| method(i, None, 3)));
        all.extend(bad);
        let preserving: HashSet<FunctionId> = all.iter().map(|f| f.id).collect();
        program.functions = all;

        let ops = resolve(&program, &preserving);
        assert!(ops.contains_key(&TypeId::new(0)), "the good one resolves");
        assert!(!ops.contains_key(&TypeId::new(1)), "the bad one does not");
    }

    /// A method table naming a function id that does not exist resolves nothing.
    #[test]
    fn test_roles_a_dangling_method_id_is_skipped() {
        let funcs = five();
        let mut methods: Vec<FunctionId> = funcs.iter().map(|f| f.id).collect();
        methods.push(FunctionId::new(99));
        let def = HirTypeDef::Class {
            name: "M".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            facts: Default::default(),
            span: sp(),
        };
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), def));
        let preserving: HashSet<FunctionId> = funcs.iter().map(|f| f.id).collect();
        program.functions = funcs;
        assert_eq!(
            resolve(&program, &preserving).len(),
            1,
            "a dangling entry carries no role, so it changes nothing"
        );
    }

    // ── what a reader is told ───────────────────────────────────────────────
    //
    // The refusal is the point: without a filed decision, asking why a container
    // did not fuse answers "no opportunity in this program" — the schedule
    // observer's verdict, not the gate's — and that is false when a gate refused
    // it.

    use axle_sema_decisions::{recorder, Blocker, Decision, Outcome, Subject};

    /// Resolve under a recorder and hand back what was filed about slot fusion.
    fn journal(funcs: Vec<HirFunction>) -> Vec<Decision> {
        let r = recorder().expect("a fresh thread is not recording");
        let _ = resolved(funcs);
        r.take()
            .into_iter()
            .filter(|d| d.subject == Subject::SlotFusion)
            .collect()
    }

    /// A container that fuses says so, and names itself.
    #[test]
    fn test_journal_records_a_container_that_fuses() {
        let log = journal(five());
        assert_eq!(log.len(), 1, "one verdict per candidate container");
        assert!(log[0].outcome.applied());
        assert!(log[0].detail.contains("`M`"), "got {:?}", log[0].detail);
    }

    /// A missing role is named, so a reader learns *which* one to declare
    /// rather than that something was wrong.
    #[test]
    fn test_journal_names_the_role_that_was_not_declared() {
        let mut funcs = five();
        funcs[4].upsert_role = None;
        let log = journal(funcs);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::RoleSetIncomplete)
        );
        assert!(
            log[0].detail.contains("slot_write"),
            "the missing role must be named: {:?}",
            log[0].detail
        );
    }

    /// A duplicated role reads differently from a missing one.
    #[test]
    fn test_journal_distinguishes_a_duplicated_role() {
        let mut funcs = five();
        funcs.push(method(5, Some(UpsertRole::Probe), 2));
        let log = journal(funcs);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::RoleSetIncomplete)
        );
        assert!(log[0].detail.contains("two methods claim"));
    }

    /// An unproven addressed method names the proof that is missing, not the
    /// declaration — which is the whole distinction the proof introduced.
    #[test]
    fn test_journal_names_the_unproven_method() {
        let funcs = five();
        let mut program = HirProgram::default();
        program.types.push((TypeId::new(0), class_of(&funcs)));
        let preserving: HashSet<FunctionId> = funcs
            .iter()
            .map(|f| f.id)
            .filter(|id| *id != FunctionId::new(4))
            .collect();
        program.functions = funcs;

        let r = recorder().expect("a fresh thread is not recording");
        let _ = resolve(&program, &preserving);
        let log: Vec<Decision> = r
            .take()
            .into_iter()
            .filter(|d| d.subject == Subject::SlotFusion)
            .collect();

        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::SlotWriteMayMoveStorage)
        );
        assert!(log[0].detail.contains("slot_write"));
    }

    /// A shape the rewrite cannot call reads as its own refusal, not as a
    /// missing role — the two are fixed by different edits.
    #[test]
    fn test_journal_distinguishes_an_uncallable_shape() {
        let mut funcs = five();
        funcs[4].params.pop();
        let log = journal(funcs);
        assert_eq!(log.len(), 1);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::MethodShapeNotCallable)
        );
    }

    /// **A class that declared nothing files nothing.** Every other class in
    /// the program would otherwise report a refusal, and an answer buried under
    /// hundreds of irrelevant ones is the same as no answer.
    #[test]
    fn test_journal_is_silent_about_a_container_that_never_asked() {
        let funcs = vec![method(0, None, 3), method(1, None, 3)];
        assert!(journal(funcs).is_empty());
    }

    /// And nothing is built at all when no one is recording — the closure is
    /// the mechanism, and a compilation that never asks pays one thread-local
    /// read.
    #[test]
    fn test_journal_costs_nothing_when_not_recording() {
        assert!(!axle_sema_decisions::recording());
        let _ = resolved(five());
    }
}
