//! The callees a hoisted loop may call without losing its precheck.
//!
//! A precheck speaks for the array's length and for every value it reads at the
//! preheader, for the whole nest. A call keeps that true when its callee can
//! neither move an array nor change a value the precheck read — and, because
//! the precheck traps before iterations the loop might not reach, when the call
//! also returns normally. This is a different claim from the LLVM `memory(...)`
//! summary [`axle_hir::analysis::PurityInfo`] holds, and weaker in one respect:
//! an abort that never returns is irrelevant to an array's length (it is the
//! fatal trap the precheck already stands in for), whereas the summary must not
//! call a body that may abort read-only.
//!
//! So the two are kept apart, and nothing here reads or writes a purity stamp
//! it does not already trust.
//!
//! # What a stable callee is
//!
//! A user function whose body is a source body, and:
//!
//!   * returns normally or traps — `termination.will_return`; a callee that may
//!     never return would turn a program that hangs into one that traps;
//!   * lets no exception out — `may_throw()` is false; an exception leaves the
//!     loop early, so the accesses after the call would not run and the
//!     precheck would trap for an iteration the program never reached;
//!   * does not use the arena, whose reset at exit is a free;
//!   * passes the region scan ([`super::scan`]) as a body — no free, release,
//!     destructor, constructor, suspension or `synchronized`, no store through
//!     a pointer, no call it cannot name;
//!   * stores only what [`super::callee_stores`] admits;
//!   * calls only stable callees.
//!
//! The last clause is a **least** fixpoint ([`dataflow::grow_fixpoint`]): a
//! function joins once every callee it names has, so a call cycle never joins.
//! A call through a trait names every implementer of the slot (the dispatch
//! rows, coercion boxes included), and each one is judged as a body of its own:
//! one that is not stable, or a slot some row lacks, keeps the whole call out.
//!
//! A cycle holding no unsafe operation would be sound to admit (nothing in it
//! can run one), but `will_return` already refuses recursion, so admitting it
//! here would add nothing it could not justify.
//!
//! A callee already proven by [`axle_hir::analysis::PurityInfo`] to write
//! nothing and free nothing is stable with no store to report: that stamp is
//! stricter than every clause above except `will_return`, which the purity
//! classifier gets for free (it admits no loop, branch or call into code it has
//! not classified).
//!
//! # What the verdict carries
//!
//! The field slots the callee stores, transitively. They are writes of the
//! calling region: a bound or an index that reads one of them is no longer
//! invariant, and the scan files them with the region's own stores.

use std::collections::{HashMap, HashSet};

use axle_hir::{FieldSlot, FunctionId, HirFunction, HirProgram};

use axle_sema_kernel::dataflow;

use super::callee_stores::stored_slots;
use super::run::ProgramFacts;
use super::scan::scan_region;

/// The functions a call may reach without invalidating a hoisted precheck, each
/// with the field slots its execution stores.
#[derive(Default)]
pub(super) struct StableCallees {
    slots: HashMap<FunctionId, HashSet<FieldSlot>>,
}

impl StableCallees {
    /// The slots `callee` stores, or `None` when it is not known stable.
    pub(super) fn stored_slots(&self, callee: FunctionId) -> Option<&HashSet<FieldSlot>> {
        self.slots.get(&callee)
    }

    /// A table in which each of `callees` stores nothing.
    pub(super) fn storing_nothing(callees: impl IntoIterator<Item = FunctionId>) -> Self {
        Self {
            slots: callees.into_iter().map(|id| (id, HashSet::new())).collect(),
        }
    }

    /// A table naming the slots each callee stores.
    #[cfg(test)]
    pub(super) fn storing(callees: impl IntoIterator<Item = (FunctionId, Vec<FieldSlot>)>) -> Self {
        Self {
            slots: callees
                .into_iter()
                .map(|(id, slots)| (id, slots.into_iter().collect()))
                .collect(),
        }
    }

    /// Derive the stable callees of `program` into `facts.stable`.
    ///
    /// `facts` supplies the method table and class families the body scan
    /// resolves with. The scan runs against an optimistic table, which the
    /// fixpoint then narrows; `facts.stable` holds only the narrowed result on
    /// return.
    pub(super) fn derive(program: &HirProgram, facts: &mut ProgramFacts) {
        let proven = purity_proven(program);
        let candidates: Vec<&HirFunction> = program
            .iter_source_functions()
            .filter(|f| !proven.contains(&f.id) && returns_without_unwinding(program, f))
            .collect();

        // A call to any candidate is optimistically stable while the bodies are
        // scanned, so the scan reports only what a body does itself and which
        // functions it calls; the fixpoint below withdraws the optimism.
        facts.stable = Self::storing_nothing(
            proven
                .iter()
                .copied()
                .chain(candidates.iter().map(|f| f.id)),
        );

        let bodies: HashMap<FunctionId, Body> = candidates
            .iter()
            .filter_map(|f| Some((f.id, Body::of(f, facts)?)))
            .collect();

        let mut stable = Self::storing_nothing(proven.iter().copied()).slots;
        let ids: Vec<u32> = bodies.keys().map(|id| id.0).collect();
        dataflow::grow_fixpoint(&ids, |raw, _| {
            let id = FunctionId::new(raw);
            let Some(body) = bodies.get(&id) else {
                return false;
            };
            if !body
                .callees
                .iter()
                .all(|callee| stable.contains_key(callee))
            {
                return false;
            }
            let mut slots = body.stores.clone();
            for callee in &body.callees {
                slots.extend(stable[callee].iter().copied());
            }
            stable.insert(id, slots);
            true
        });
        facts.stable = Self { slots: stable };
    }
}

/// One candidate's own contribution, before its callees are judged.
struct Body {
    stores: HashSet<FieldSlot>,
    callees: Vec<FunctionId>,
}

impl Body {
    /// The body's own stores and calls, or `None` when the body itself is
    /// disqualified.
    fn of(function: &HirFunction, facts: &ProgramFacts) -> Option<Self> {
        let region = scan_region(&function.body, &[], facts);
        if region.relocator.is_some() {
            return None;
        }
        Some(Self {
            stores: stored_slots(&function.body)?,
            callees: region.callees,
        })
    }
}

/// Whether control always comes back from `function`, with no exception and no
/// arena reset on the way.
fn returns_without_unwinding(program: &HirProgram, function: &HirFunction) -> bool {
    !function.uses_arena
        && !function.may_throw()
        && program
            .termination
            .get(&function.id)
            .is_some_and(|info| info.will_return)
}

/// The callees whose purity stamp already says they write nothing and free
/// nothing: a call to one has no path to move an array or change a value. If
/// the optional `nofree` pass did not run, fewer callees pass, never a wrong
/// one.
fn purity_proven(program: &HirProgram) -> HashSet<FunctionId> {
    program
        .purity
        .iter()
        .filter(|(_, info)| info.no_free && info.memory_effect.writes_nothing())
        .map(|(id, _)| *id)
        .collect()
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::analysis::{MemoryEffect, PurityInfo, TerminationInfo};
    use axle_hir::{
        AccessBytes, ArrayElementCleanup, ArraySize, ErrorMask, HirAssignExpr, HirBlock,
        HirCallExpr, HirCallTarget, HirElse, HirExpr, HirExprKind, HirIfStmt, HirLValue, HirNodeId,
        HirStmt, HirStmtKind, HirType, LocalId, TraitBoxRow, TypeId,
    };
    use axle_hir_facts::call::trait_rows::TraitRows;

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), sp(), ty, kind)
    }

    fn int() -> HirExpr {
        expr(HirType::I32, HirExprKind::IntLiteral(1))
    }

    fn class_object() -> HirExpr {
        expr(
            HirType::HeapOwned(Box::new(HirType::User(TypeId::new(3)))),
            HirExprKind::SelfExpr,
        )
    }

    fn statement(e: HirExpr) -> HirStmt {
        HirStmt::new(HirStmtKind::Expression(e), sp())
    }

    fn call(callee: u32) -> HirStmt {
        statement(expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(callee)),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        ))
    }

    fn store(target: HirLValue, value: HirExpr) -> HirStmt {
        statement(expr(
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        ))
    }

    fn scalar_field_store(index: u32) -> HirStmt {
        store(
            HirLValue::Field {
                receiver: Box::new(class_object()),
                index,
                origin: TypeId::new(3),
                bytes: AccessBytes::default(),
            },
            int(),
        )
    }

    fn array_field_store() -> HirStmt {
        let grown = expr(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(0)),
        );
        store(
            HirLValue::Field {
                receiver: Box::new(class_object()),
                index: 0,
                origin: TypeId::new(3),
                bytes: AccessBytes::default(),
            },
            grown,
        )
    }

    fn raw_store() -> HirStmt {
        store(
            HirLValue::Deref(Box::new(expr(HirType::Ptr(None), HirExprKind::NullLiteral))),
            int(),
        )
    }

    fn free(array: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::FreeArray {
                ptr: array,
                element_cleanup: ArrayElementCleanup::None,
            },
            sp(),
        )
    }

    /// A function whose body is `stmts`, stamped as returning and not throwing.
    fn function(id: u32, stmts: Vec<HirStmt>) -> HirFunction {
        HirFunction {
            id: FunctionId::new(id),
            body: HirBlock::new(stmts, sp()),
            ..Default::default()
        }
    }

    fn program_of(functions: Vec<HirFunction>) -> HirProgram {
        let mut program = HirProgram::default();
        for f in &functions {
            program.termination.insert(
                f.id,
                TerminationInfo {
                    will_return: true,
                    must_progress: true,
                },
            );
        }
        program.functions = functions;
        program
    }

    fn derive(program: &HirProgram) -> StableCallees {
        let mut facts = ProgramFacts::default();
        StableCallees::derive(program, &mut facts);
        facts.stable
    }

    fn slot(index: u32) -> FieldSlot {
        FieldSlot {
            origin: TypeId::new(3),
            index,
        }
    }

    #[test]
    fn test_derive_scalar_field_store_is_stable_and_reports_its_slot() {
        let program = program_of(vec![function(0, vec![scalar_field_store(2)])]);
        let stable = derive(&program);
        assert_eq!(
            stable.stored_slots(FunctionId::new(0)),
            Some(&HashSet::from([slot(2)]))
        );
    }

    /// The slots of a callee's callees are the caller's slots too.
    #[test]
    fn test_derive_stored_slots_accumulate_up_the_call_chain() {
        let program = program_of(vec![
            function(0, vec![scalar_field_store(2)]),
            function(1, vec![call(0), scalar_field_store(5)]),
        ]);
        let stable = derive(&program);
        assert_eq!(
            stable.stored_slots(FunctionId::new(1)),
            Some(&HashSet::from([slot(2), slot(5)]))
        );
    }

    #[test]
    fn test_derive_purity_proven_native_is_stable_storing_nothing() {
        let mut native = function(0, vec![]);
        native.is_native = true;
        let mut program = program_of(vec![native, function(1, vec![call(0)])]);
        program.purity.insert(
            FunctionId::new(0),
            PurityInfo {
                memory_effect: MemoryEffect::None,
                no_free: true,
                no_sync: true,
            },
        );
        let stable = derive(&program);
        assert_eq!(
            stable.stored_slots(FunctionId::new(1)),
            Some(&HashSet::new())
        );
    }

    #[test]
    fn test_derive_native_without_a_purity_proof_is_not_stable_and_taints_its_caller() {
        let mut native = function(0, vec![]);
        native.is_native = true;
        let program = program_of(vec![native, function(1, vec![call(0)])]);
        let stable = derive(&program);
        assert_eq!(stable.stored_slots(FunctionId::new(0)), None);
        assert_eq!(stable.stored_slots(FunctionId::new(1)), None);
    }

    /// `self.data = grown`: the array every holder of the object reads moves.
    #[test]
    fn test_derive_callee_that_reassigns_an_array_field_is_refused() {
        let program = program_of(vec![function(0, vec![array_field_store()])]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    #[test]
    fn test_derive_callee_that_frees_is_refused() {
        let freed = expr(
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(0)),
        );
        let program = program_of(vec![function(0, vec![free(freed)])]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    #[test]
    fn test_derive_callee_that_writes_through_a_raw_pointer_is_refused() {
        let program = program_of(vec![function(0, vec![raw_store()])]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    const TRAIT: TypeId = TypeId::new(1);

    fn trait_call(method_index: u32) -> HirStmt {
        statement(expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::TraitMethod {
                    trait_id: TRAIT,
                    method_index,
                },
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        ))
    }

    /// `functions` with one dispatch row of `TRAIT` per entry of `rows`.
    fn derive_with_rows(functions: Vec<HirFunction>, rows: &[&[u32]]) -> StableCallees {
        const FIRST_BOX_CLASS: u32 = 100;
        let mut program = program_of(functions);
        for (class, shims) in rows.iter().enumerate() {
            program.trait_box_rows.push(TraitBoxRow {
                trait_id: TRAIT,
                value_ty: HirType::I32,
                box_class: TypeId::new(FIRST_BOX_CLASS + class as u32),
                shims: shims.iter().copied().map(FunctionId::new).collect(),
            });
        }
        let mut facts = ProgramFacts {
            trait_rows: TraitRows::of(&program),
            ..Default::default()
        };
        StableCallees::derive(&program, &mut facts);
        facts.stable
    }

    /// Every implementer of the slot is stable: the caller is, and it stores
    /// what any of them stores.
    #[test]
    fn test_derive_trait_call_is_stable_when_every_implementer_is() {
        let stable = derive_with_rows(
            vec![
                function(0, vec![trait_call(0)]),
                function(1, vec![scalar_field_store(2)]),
                function(2, vec![scalar_field_store(5)]),
            ],
            &[&[1], &[2]],
        );
        assert_eq!(
            stable.stored_slots(FunctionId::new(0)),
            Some(&HashSet::from([slot(2), slot(5)]))
        );
    }

    #[test]
    fn test_derive_trait_call_is_refused_when_one_implementer_is_not_stable() {
        let stable = derive_with_rows(
            vec![
                function(0, vec![trait_call(0)]),
                function(1, vec![scalar_field_store(2)]),
                function(2, vec![array_field_store()]),
            ],
            &[&[1], &[2]],
        );
        assert!(stable.stored_slots(FunctionId::new(1)).is_some());
        assert_eq!(stable.stored_slots(FunctionId::new(2)), None);
        assert_eq!(stable.stored_slots(FunctionId::new(0)), None);
    }

    #[test]
    fn test_derive_trait_call_is_refused_when_an_implementer_throws() {
        let mut throwing = function(2, vec![]);
        throwing.set_escapes(ErrorMask::unnamed());
        let stable = derive_with_rows(
            vec![
                function(0, vec![trait_call(0)]),
                function(1, vec![]),
                throwing,
            ],
            &[&[1], &[2]],
        );
        assert_eq!(stable.stored_slots(FunctionId::new(0)), None);
    }

    #[test]
    fn test_derive_trait_call_is_refused_when_a_row_lacks_the_slot() {
        let stable = derive_with_rows(
            vec![
                function(0, vec![trait_call(1)]),
                function(1, vec![]),
                function(2, vec![]),
            ],
            &[&[1, 2], &[2]],
        );
        assert_eq!(stable.stored_slots(FunctionId::new(0)), None);
    }

    /// An implementer that reaches the caller again never joins.
    #[test]
    fn test_derive_trait_call_through_a_cycle_is_not_stable() {
        let stable = derive_with_rows(vec![function(0, vec![trait_call(0)])], &[&[0]]);
        assert_eq!(stable.stored_slots(FunctionId::new(0)), None);
    }

    /// A trait, indirect or imported target names no single body.
    #[test]
    fn test_derive_callee_calling_an_unresolved_target_is_refused() {
        let trait_call = statement(expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::TraitMethod {
                    trait_id: TypeId::new(1),
                    method_index: 0,
                },
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        ));
        let indirect = statement(expr(
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(expr(
                    HirType::Unit,
                    HirExprKind::NullLiteral,
                ))),
                args: vec![],
                callee_span: sp(),
                effect: Default::default(),
            }),
        ));
        let program = program_of(vec![
            function(0, vec![trait_call]),
            function(1, vec![indirect]),
        ]);
        let stable = derive(&program);
        assert_eq!(stable.stored_slots(FunctionId::new(0)), None);
        assert_eq!(stable.stored_slots(FunctionId::new(1)), None);
    }

    /// A body the unsafe branch of which is a free taints it whole: the scan
    /// sees both arms.
    #[test]
    fn test_derive_callee_stable_on_one_branch_and_freeing_on_the_other_is_refused() {
        let condition = expr(HirType::Bool, HirExprKind::BoolLiteral(true));
        let freeing_arm = HirBlock::new(
            vec![free(expr(
                HirType::Array {
                    elem: Box::new(HirType::I32),
                    size: ArraySize::Dynamic,
                },
                HirExprKind::Local(LocalId::new(0)),
            ))],
            sp(),
        );
        let branch = HirStmt::new(
            HirStmtKind::If(HirIfStmt {
                condition,
                then_block: HirBlock::new(vec![scalar_field_store(1)], sp()),
                else_arm: Some(HirElse::Block(freeing_arm)),
            }),
            sp(),
        );
        let program = program_of(vec![function(0, vec![branch])]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    /// A self-call: nothing in the cycle is unsafe, yet the cycle never joins.
    #[test]
    fn test_derive_direct_recursion_is_not_stable() {
        let program = program_of(vec![function(0, vec![call(0)])]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    #[test]
    fn test_derive_mutual_recursion_is_not_stable_and_taints_its_caller() {
        let program = program_of(vec![
            function(0, vec![call(1)]),
            function(1, vec![call(0)]),
            function(2, vec![call(0)]),
        ]);
        let stable = derive(&program);
        for id in 0..3 {
            assert_eq!(stable.stored_slots(FunctionId::new(id)), None, "{id}");
        }
    }

    /// A callee that may never return, throws, or resets an arena is judged
    /// before its body is read.
    #[test]
    fn test_derive_callee_that_may_not_return_or_unwinds_is_refused() {
        let mut never_returns = program_of(vec![function(0, vec![])]);
        never_returns.termination.clear();
        assert_eq!(
            derive(&never_returns).stored_slots(FunctionId::new(0)),
            None,
            "no termination proof"
        );

        let mut throws = function(0, vec![]);
        throws.set_escapes(ErrorMask::unnamed());
        let program = program_of(vec![throws]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);

        let mut arena = function(0, vec![]);
        arena.uses_arena = true;
        assert_eq!(
            derive(&program_of(vec![arena])).stored_slots(FunctionId::new(0)),
            None
        );
    }

    #[test]
    fn test_derive_async_callee_is_not_a_candidate() {
        let mut coroutine = function(0, vec![]);
        coroutine.is_async = true;
        let program = program_of(vec![coroutine]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    /// A read-only stamp is not evidence the body cannot free.
    #[test]
    fn test_derive_read_only_purity_without_nofree_is_not_stable() {
        let native = |id| {
            let mut f = function(id, vec![]);
            f.is_native = true;
            f
        };
        let mut program = program_of(vec![
            native(0),
            native(1),
            function(2, vec![call(0)]),
            function(3, vec![call(1)]),
        ]);
        program.purity.insert(
            FunctionId::new(0),
            PurityInfo {
                memory_effect: MemoryEffect::ReadOnly,
                no_free: false,
                no_sync: false,
            },
        );
        program.purity.insert(
            FunctionId::new(1),
            PurityInfo {
                memory_effect: MemoryEffect::ArgMemRead,
                no_free: true,
                no_sync: false,
            },
        );
        let stable = derive(&program);
        assert_eq!(stable.stored_slots(FunctionId::new(2)), None);
        assert!(stable.stored_slots(FunctionId::new(3)).is_some());
    }

    /// A body with no write and no unwinding is still refused when the termination
    /// analysis does not prove it returns: a call that never returns would turn a
    /// hang into the trap the precheck raises.
    #[test]
    fn test_derive_callee_not_proven_to_return_is_refused_even_with_no_writes() {
        let mut program = program_of(vec![function(0, vec![])]);
        program.termination.insert(
            FunctionId::new(0),
            TerminationInfo {
                will_return: false,
                must_progress: true,
            },
        );
        assert_eq!(derive(&program).stored_slots(FunctionId::new(0)), None);
    }

    /// A throwing caller is itself refused, and the callee it calls is judged on
    /// its own body: the caller's unwinding does not taint the callee.
    #[test]
    fn test_derive_throwing_caller_does_not_taint_the_stable_callee_it_calls() {
        let mut program = program_of(vec![
            function(0, vec![scalar_field_store(2)]),
            function(1, vec![call(0)]),
        ]);
        program.functions[1].set_escapes(ErrorMask::unnamed());
        let stable = derive(&program);
        assert_eq!(
            stable.stored_slots(FunctionId::new(0)),
            Some(&HashSet::from([slot(2)]))
        );
        assert_eq!(stable.stored_slots(FunctionId::new(1)), None);
    }

    /// A callee that resets an arena is refused, and so is every caller of it: the
    /// reset is a free the caller's precheck cannot see.
    #[test]
    fn test_derive_caller_of_an_arena_resetting_callee_is_refused() {
        let mut arena = function(0, vec![]);
        arena.uses_arena = true;
        let program = program_of(vec![arena, function(1, vec![call(0)])]);
        assert_eq!(derive(&program).stored_slots(FunctionId::new(1)), None);
    }

    /// The hoist samples, whose callees the hoist admits or refuses.
    const HOIST_SAMPLES: &[&str] = &[
        "loop_hoist_callee_stores.axle",
        "loop_hoist_method_call.axle",
        "loop_hoist_method_call_writes_keeps_guard.axle",
        "loop_hoist_trait_method_call.axle",
        "loop_hoist_trait_method_call_writes_keeps_guard.axle",
    ];

    /// Every callee this walk admits, the one write summary admits with the
    /// same slots: the summary can replace the walk without refusing a callee
    /// the hoist relies on, or forgetting a slot it files. Floored by one
    /// admitted callee that stores a field.
    #[test]
    fn test_derive_and_the_write_summary_agree_on_every_admitted_callee_of_the_hoist_samples() {
        let samples = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/samples/compile_pass/optimize");
        let mut storing = 0;
        for name in HOIST_SAMPLES {
            let source =
                std::fs::read_to_string(samples.join(name)).expect("the sample is on disk");
            let program = crate::tests::analyze_code(&source).expect("the sample compiles");
            let mut facts = ProgramFacts {
                methods: program.method_functions().collect(),
                families: super::super::writes::ClassFamilies::of(&program),
                trait_rows: TraitRows::of(&program),
                ..ProgramFacts::default()
            };
            StableCallees::derive(&program, &mut facts);
            for f in &program.functions {
                let Some(walked) = facts.stable.stored_slots(f.id) else {
                    continue;
                };
                let walked: std::collections::BTreeSet<FieldSlot> =
                    walked.iter().copied().collect();
                storing += usize::from(!walked.is_empty());
                assert_eq!(
                    f.writes_when_called.stored_slots(),
                    Some(walked),
                    "{name}: `{}`",
                    f.name
                );
            }
        }
        assert!(
            storing > 0,
            "no admitted callee stores a field: the agreement is vacuous"
        );
    }
}
