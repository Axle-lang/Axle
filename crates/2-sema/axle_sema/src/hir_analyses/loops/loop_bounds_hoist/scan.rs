//! Gather a loop region's disqualifiers, shared by every loop form: the places
//! written, the locals declared inside, and whether anything can relocate or
//! release a buffer.
//!
//! [`super::groups`] reads the answer against each access group; a call is
//! judged off the [`super::stable_callees::StableCallees`] [`super::run()`]
//! hands in ([`BodyScan::note_call`]), and the field slots such a callee stores
//! join the region's writes.
//!
//! The walk sees the whole region, branches included: a relocation that only
//! happens sometimes still relocates. Which accesses happen *always* is the
//! opposite claim, and [`super::unconditional`] is what establishes it.

use std::collections::HashSet;

use axle_hir::builtins::builtin_writes_caller_memory;
use axle_hir::visitor::{walk_hir_expr, walk_hir_lvalue, walk_hir_stmt, HirVisit};
use axle_hir::{
    FunctionId, HirBlock, HirCallExpr, HirCallTarget, HirExpr, HirLValue, HirStmt, HirStmtKind,
    LocalId, NodeEffect,
};

use super::keys::{array_key, ArrayKey, FieldSlot};
use super::run::ProgramFacts;
use super::writes::Mutated;

/// What a scan of a loop region found: the places it writes, the locals it
/// declares, and whether anything in it can relocate or release an array
/// buffer behind the hoister's back.
pub(super) struct RegionFacts<'f> {
    pub(super) mutated: Mutated<'f>,
    pub(super) declared: HashSet<LocalId>,
    /// The body shape that can move an array behind the hoister's back, named
    /// rather than flagged: this is the premise the reader has to make untrue,
    /// and "the body may relocate the array" does not say whether to hoist a
    /// call out or an `await`.
    ///
    /// The first one found stands for the region — a second one changes nothing
    /// about what has to go.
    pub(super) relocator: Option<&'static str>,
    /// Every user function the region calls whose body the call resolved to,
    /// in the order met: the edges [`super::stable_callees`] closes over.
    pub(super) callees: Vec<FunctionId>,
}

/// The relocator a call that is not provably inert files.
const CALL_MAY_MOVE_AN_ARRAY: &str = "a call that can free or reallocate the array";

/// Walk a loop's `body` and the `header` expressions it re-evaluates each
/// iteration (a `while`'s condition, a `for`'s condition and update).
pub(super) fn scan_region<'f>(
    body: &HirBlock,
    header: &[&HirExpr],
    program: &'f ProgramFacts,
) -> RegionFacts<'f> {
    let mut scan = BodyScan {
        facts: RegionFacts {
            mutated: Mutated::new(&program.families),
            declared: HashSet::new(),
            relocator: None,
            callees: Vec::new(),
        },
        program,
    };
    scan.visit_block(body);
    for e in header {
        scan.visit_expr(e);
    }
    scan.facts
}

struct BodyScan<'a> {
    facts: RegionFacts<'a>,
    program: &'a ProgramFacts,
}

impl BodyScan<'_> {
    /// Note the body shape that disqualifies the hoist, keeping the first.
    fn note_relocator(&mut self, what: &'static str) {
        self.facts.relocator.get_or_insert(what);
    }

    /// Judge a call off the stamps of every function it can run: the one it
    /// names, or each implementer of a [`HirCallTarget::TraitMethod`] slot. A
    /// target whose bodies are not all known ([`HirCallTarget::Indirect`], a
    /// trait slot with no whole set, …), or any one of them with no stable
    /// verdict, keeps the guard. Stable callees leave the array alone but their
    /// field stores are writes of this region, so the bound and the indices are
    /// asked against them too.
    fn note_call(&mut self, c: &HirCallExpr) {
        if !runs_user_code(&c.target) {
            return;
        }
        let program = self.program;
        let reached = program.callees_of(&c.target).and_then(|callees| {
            callees
                .into_iter()
                .map(|callee| Some((callee, program.stable.stored_slots(callee)?)))
                .collect::<Option<Vec<_>>>()
        });
        let Some(reached) = reached else {
            self.note_relocator(CALL_MAY_MOVE_AN_ARRAY);
            return;
        };
        for (callee, slots) in reached {
            self.facts.callees.push(callee);
            for slot in slots {
                self.facts.mutated.record_slot(*slot);
            }
        }
    }
}

impl HirVisit for BodyScan<'_> {
    /// Enumerated for the same reason [`BodyScan::visit_expr`] is: a statement
    /// left unclassified leaves `relocator` empty, and the loop is hoisted.
    ///
    /// This pass is scheduled after `drop_insertion`, so a loop body
    /// legitimately contains the cleanup family — and none of those statements
    /// holds an `HirExprKind::Call` for the expression walk to find, only the
    /// place they act on.
    ///
    /// A destructor is arbitrary user code with a call's full reach, and
    /// a release hands a block back to the allocator, so both are relocators
    /// that the expression walk alone would never see.
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                self.facts.declared.insert(decl.local);
            }

            // Runs a user destructor, or releases a block the allocator may
            // hand straight back to the next allocation.
            HirStmtKind::Free(_)
            | HirStmtKind::FreeArray { .. }
            | HirStmtKind::StringFree(_)
            | HirStmtKind::MutexDestroy(_)
            | HirStmtKind::CloseStdlibHandle { .. }
            | HirStmtKind::CancelFutureHandle { .. }
            | HirStmtKind::StackDtor { .. }
            | HirStmtKind::DropOwnedObject { .. }
            | HirStmtKind::DropTraitObject { .. }
            | HirStmtKind::DropEnumPayload { .. }
            | HirStmtKind::DropArray { .. }
            | HirStmtKind::DropClosureEnv { .. }
            | HirStmtKind::ReclaimSlot { .. } => {
                self.note_relocator("a release or destructor in the body")
            }

            // A base constructor, invoked with no `Call` node to classify.
            HirStmtKind::SuperCall(_) => self.note_relocator("a constructor call in the body"),

            // A monitor is a synchronisation point: another thread that holds
            // it may reallocate a shared array between two iterations, and
            // the program is race-free by the lock, not by accident.
            HirStmtKind::Synchronized(_) => self.note_relocator("a synchronized block in the body"),

            // Everything else reaches an array only through the expressions the walk
            // below visits: the control-flow statements, `Expression`, `Return`, `Throw`,
            // `Block`, `Defer`, the bulk element writes, a nested item, and an unlowered one.
            HirStmtKind::Expression(_)
            | HirStmtKind::Return(_)
            | HirStmtKind::Throw(_)
            | HirStmtKind::If(_)
            | HirStmtKind::While(_)
            | HirStmtKind::DoWhile(_)
            | HirStmtKind::ForLoop(_)
            | HirStmtKind::ForOf(_)
            | HirStmtKind::Break
            | HirStmtKind::Continue
            | HirStmtKind::TryCatch(_)
            | HirStmtKind::Defer(_)
            | HirStmtKind::Block(_)
            | HirStmtKind::ArrayFill(_)
            | HirStmtKind::ArrayCopy(_)
            | HirStmtKind::ArrayMove(_)
            | HirStmtKind::NestedItem(_)
            | HirStmtKind::Error => {}
        }
        walk_hir_stmt(self, stmt);
    }

    /// Matched exhaustively over [`NodeEffect`] because the default runs the
    /// *unsafe* way: an unclassified node leaves `relocator` empty, the
    /// per-iteration guard is replaced by one preheader precheck, and an access
    /// past the relocated buffer's end is then unguarded — an out-of-bounds
    /// write, not a lost elision.
    fn visit_expr(&mut self, expr: &HirExpr) {
        match expr.kind.effect() {
            // A call that runs user code can reach an array through an alias
            // and reallocate it; see `BodyScan::note_call`.
            NodeEffect::Call(c) => self.note_call(c),

            // A constructor is an ordinary call. A disposition that emits none
            // is `Pure`: `InlinedAtSite` spliced its body into this block as
            // ordinary statements, so this same walk sees whatever it does.
            NodeEffect::Construct => self.note_relocator("a constructor call in the body"),

            // Another thread or task can reallocate the array at this point.
            NodeEffect::TaskRuntime => self.note_relocator("a task-runtime call in the body"),

            // At the last owner a release runs the class `drop()`, arbitrary
            // code with the same reach as a call.
            NodeEffect::Release => {
                self.note_relocator("a buffer release in the body, which can run a destructor")
            }

            // `&arr` opens an opaque mutation channel to the array binding.
            NodeEffect::AddressOf(inner) => {
                if let Some(key) = array_key(inner) {
                    self.facts.mutated.record(key);
                }
            }

            // An index's coverage is decided in `groups`, against the control
            // flow this walk ignores; a store is recorded by `visit_lvalue`;
            // a read moves nothing.
            NodeEffect::ReadIndirect
            | NodeEffect::ReadField
            | NodeEffect::Write
            | NodeEffect::Pure => {}
        }
        walk_hir_expr(self, expr);
    }

    fn visit_lvalue(&mut self, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Local(id) => {
                self.facts.mutated.record(ArrayKey::Local(*id));
            }
            HirLValue::Param(id) => {
                self.facts.mutated.record(ArrayKey::Param(*id));
            }

            // Reassigning a field swaps the array every receiver of that
            // storage reads, whichever receiver the store names — `(*p).data`
            // included (`super::writes`).
            HirLValue::Field { index, origin, .. } => self.facts.mutated.record_slot(FieldSlot {
                origin: *origin,
                index: *index,
            }),

            // An element store `arr[i] = v` leaves the length untouched, so it
            // disqualifies nothing.
            HirLValue::Index { .. } => {}

            // A write through a pointer can rebind a struct owning a tracked
            // array field, and no `ArrayKey` names the pointee.
            HirLValue::Deref(_) => self.note_relocator("a store through an unkeyed place"),

            // A statement that failed to lower writes no binding.
            HirLValue::Error => {}
        }
        walk_hir_lvalue(self, lvalue);
    }
}

/// Whether a call target runs arbitrary user code (and so could reallocate
/// an array through an alias). Pure builtins and SIMD ops compute over
/// values and never reach the caller's array bindings, so they are safe in
/// a hoisted loop body.
///
/// The coarse half: [`BodyScan::note_call`] still exempts a callee the
/// [`super::stable_callees`] fixpoint admits.
pub(super) fn runs_user_code(target: &HirCallTarget) -> bool {
    // Read the effect off the SSOT builtin table rather than the `Builtin` spelling:
    // a builtin that writes caller memory must reach the "runs user code" branch, or an
    // elided bound turns into an OOB. No `_`: a new target must be classified.
    match target {
        HirCallTarget::Builtin(id) => builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => op.has_side_effect(),
        HirCallTarget::Function(_)
        | HirCallTarget::Method { .. }
        | HirCallTarget::TraitMethod { .. }
        | HirCallTarget::Constructor(_)
        | HirCallTarget::Indirect(_)
        | HirCallTarget::Import(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArraySize, BoundsCheckPolicy, BuiltinId, CallEffect, FunctionId,
        HirAssignExpr, HirExprKind, HirIndexExpr, HirLenSource, HirNodeId, HirSynchronizedStmt,
        HirType, IndexSignedness, MethodId, MonitorExclusion, TypeId,
    };

    use super::*;
    use crate::hir_analyses::loop_bounds_hoist::stable_callees::StableCallees;
    use axle_common::Mutability;
    use axle_hir::{HirVariableDecl, ParamId};

    fn no_pure_callees() -> ProgramFacts {
        ProgramFacts::default()
    }

    fn pure_callee(function: u32) -> ProgramFacts {
        ProgramFacts {
            stable: StableCallees::storing_nothing([FunctionId::new(function)]),
            ..Default::default()
        }
    }

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn int(v: i128) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(v),
        )
    }

    fn deref_of(inner: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Deref(Box::new(inner)),
        )
    }

    /// A dynamic `i32[]` place — the receiver shape [`array_key`] accepts.
    fn array_local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Array {
                elem: Box::new(HirType::I32),
                size: ArraySize::Dynamic,
            },
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    /// A loop body of one statement: `arr[i]` read, guard `Checked`, with the
    /// length source under test. `arr` is `Local(0)`, `i` is `Local(1)`.
    fn body_indexing_by(len_source: HirLenSource) -> HirBlock {
        let access = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(array_local(0)),
                idx: Box::new(local(1)),
                idx_signedness: IndexSignedness::default(),
                check: BoundsCheckPolicy::Checked,
                len_source,
                bytes: AccessBytes::default(),
            }),
        );
        HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(access), Span::dummy())],
            Span::dummy(),
        )
    }

    #[test]
    fn test_runs_user_code_builtin_calls_do_not_disqualify_the_loop() {
        assert!(!runs_user_code(&HirCallTarget::Builtin(BuiltinId::new(0))));
        assert!(runs_user_code(&HirCallTarget::Function(FunctionId::new(0))));
    }

    #[test]
    fn test_scan_region_call_to_a_memory_none_callee_leaves_it_hoistable() {
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts.push(HirStmt::new(
            HirStmtKind::Expression(plain_call(4)),
            Span::dummy(),
        ));
        let program = pure_callee(4);
        let facts = scan_region(&body, &[], &program);
        assert_eq!(facts.relocator, None);
    }

    #[test]
    fn test_scan_region_call_to_a_callee_purity_declined_keeps_the_guard() {
        let program = no_pure_callees();
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts.push(HirStmt::new(
            HirStmtKind::Expression(plain_call(4)),
            Span::dummy(),
        ));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(
            facts.relocator,
            Some("a call that can free or reallocate the array")
        );
    }

    /// A method call is judged off the function it statically names: one whose
    /// stamp is write-free leaves the loop hoistable, one that is not keeps the
    /// guard.
    #[test]
    fn test_scan_region_method_call_is_judged_by_the_function_it_names() {
        let method_call = |class: u32| {
            let mut call = plain_call(4);
            if let HirExprKind::Call(c) = &mut call.kind {
                c.target = HirCallTarget::Method {
                    class: TypeId::new(class),
                    method: MethodId::new(0),
                };
            }
            call
        };
        let program = ProgramFacts {
            stable: StableCallees::storing_nothing([FunctionId::new(9)]),
            methods: HashMap::from([
                ((TypeId::new(3), MethodId::new(0)), FunctionId::new(9)),
                ((TypeId::new(4), MethodId::new(0)), FunctionId::new(8)),
            ]),
            ..Default::default()
        };
        let relocator = |class: u32| {
            let mut body = body_indexing_by(HirLenSource::Header);
            body.stmts.push(HirStmt::new(
                HirStmtKind::Expression(method_call(class)),
                Span::dummy(),
            ));
            scan_region(&body, &[], &program).relocator
        };
        assert_eq!(
            relocator(3),
            None,
            "a write-free method keeps the loop hoistable"
        );
        assert_eq!(
            relocator(4),
            Some("a call that can free or reallocate the array"),
            "a method with no write-free stamp keeps the guard"
        );
        assert_eq!(
            relocator(5),
            Some("a call that can free or reallocate the array"),
            "a method that resolves to no function keeps the guard"
        );
    }

    /// A trait call is judged off every body its slot can run: the loop keeps
    /// its precheck only when all of them are stable, and files the slots of
    /// all of them.
    #[test]
    fn test_scan_region_trait_call_is_judged_by_every_body_its_slot_reaches() {
        const TRAIT: TypeId = TypeId::new(6);
        const FIRST_BOX_CLASS: u32 = 100;
        let slot = FieldSlot {
            origin: TypeId::new(2),
            index: 1,
        };
        let program_with = |stable: StableCallees, rows: Vec<Vec<u32>>| {
            let mut hir = axle_hir::HirProgram::default();
            for (class, shims) in rows.into_iter().enumerate() {
                hir.trait_box_rows.push(axle_hir::TraitBoxRow {
                    trait_id: TRAIT,
                    value_ty: HirType::I32,
                    box_class: TypeId::new(FIRST_BOX_CLASS + class as u32),
                    shims: shims.into_iter().map(FunctionId::new).collect(),
                });
            }
            ProgramFacts {
                stable,
                trait_rows: axle_hir_facts::call::trait_rows::TraitRows::of(&hir),
                ..Default::default()
            }
        };
        fn scanned(program: &ProgramFacts, method_index: u32) -> RegionFacts<'_> {
            let mut call = plain_call(0);
            if let HirExprKind::Call(c) = &mut call.kind {
                c.target = HirCallTarget::TraitMethod {
                    trait_id: TRAIT,
                    method_index,
                };
            }
            let mut body = body_indexing_by(HirLenSource::Header);
            body.stmts
                .push(HirStmt::new(HirStmtKind::Expression(call), Span::dummy()));
            scan_region(&body, &[], program)
        }

        let all_stable = program_with(
            StableCallees::storing([
                (FunctionId::new(4), vec![slot]),
                (FunctionId::new(5), vec![]),
            ]),
            vec![vec![4], vec![5]],
        );
        let facts = scanned(&all_stable, 0);
        assert_eq!(facts.relocator, None);
        assert_eq!(facts.callees, vec![FunctionId::new(4), FunctionId::new(5)]);
        assert!(facts.mutated.stores_to(slot));

        let one_unstable = program_with(
            StableCallees::storing_nothing([FunctionId::new(4)]),
            vec![vec![4], vec![5]],
        );
        assert_eq!(
            scanned(&one_unstable, 0).relocator,
            Some(CALL_MAY_MOVE_AN_ARRAY),
            "one implementer with no stable verdict keeps the guard"
        );
        assert_eq!(
            scanned(&all_stable, 1).relocator,
            Some(CALL_MAY_MOVE_AN_ARRAY),
            "a slot a row lacks is not a whole set"
        );
        assert_eq!(
            scanned(&program_with(StableCallees::default(), vec![]), 0).relocator,
            Some(CALL_MAY_MOVE_AN_ARRAY),
            "a trait nobody implements names no body"
        );
    }

    /// A stable callee that stores a field leaves the array alone, yet the
    /// store is a write of the region: a bound or an index reading that slot
    /// must see it, or the precheck would speak for a value the call moved.
    #[test]
    fn test_scan_region_stable_callee_slots_join_the_regions_writes() {
        let slot = FieldSlot {
            origin: TypeId::new(2),
            index: 1,
        };
        let program = ProgramFacts {
            stable: StableCallees::storing([(FunctionId::new(4), vec![slot])]),
            ..Default::default()
        };
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts.push(HirStmt::new(
            HirStmtKind::Expression(plain_call(4)),
            Span::dummy(),
        ));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(facts.relocator, None);
        assert_eq!(facts.callees, vec![FunctionId::new(4)]);
        assert!(facts.mutated.stores_to(slot));
        assert!(!facts.mutated.stores_to(FieldSlot {
            origin: TypeId::new(2),
            index: 0,
        }));
    }

    fn plain_call(function: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(function)),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    /// The body `arr[i]; refdec(x);` — a `RefcountDec` runs the class `drop()`
    /// on the last release, which is user code with the same reach as a call
    /// and can free the array behind the hoist. Without the classification it
    /// falls through as inert and the loop is hoisted.
    #[test]
    fn test_scan_region_refcount_dec_may_relocate_the_array() {
        let program = no_pure_callees();
        let dec = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::RefcountDec {
                nullability: Default::default(),
                class_id: None,
                inner: Box::new(local(2)),
                atomicity: Default::default(),
                last_drop: Default::default(),
            },
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(dec), Span::dummy()));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(
            facts.relocator,
            Some("a buffer release in the body, which can run a destructor"),
            "the refusal has to name the shape, not just report one"
        );
    }

    /// `(*p).x = v`: no key names the receiver, but the store still reaches
    /// its field's storage, which every alias of `*p` reads.
    #[test]
    fn test_scan_region_field_store_through_unkeyed_deref_receiver_records_its_slot() {
        let program = no_pure_callees();
        let store = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(deref_of(local(2))),
                    index: 0,
                    origin: TypeId::new(1),
                    bytes: AccessBytes::default(),
                },
                value: Box::new(int(7)),
            }),
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(store), Span::dummy()));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(facts.relocator, None);
        assert!(facts.mutated.stores_to(FieldSlot {
            origin: TypeId::new(1),
            index: 0,
        }));
    }

    #[test]
    fn test_scan_region_deref_store_poisons_the_loop() {
        let program = no_pure_callees();
        let store = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Deref(Box::new(local(2))),
                value: Box::new(int(7)),
            }),
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(store), Span::dummy()));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(facts.relocator, Some("a store through an unkeyed place"));
    }

    /// The mirror: an arithmetic body leaves the array where it is.
    #[test]
    fn test_scan_region_pure_arithmetic_does_not_relocate_the_array() {
        let program = no_pure_callees();
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(int(3)), Span::dummy()));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(facts.relocator, None);
    }

    /// A `synchronized` block is where another thread may have reallocated a
    /// shared array; a precheck taken before it says nothing after it.
    #[test]
    fn test_scan_region_synchronized_block_may_relocate_the_array() {
        let program = no_pure_callees();
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts.push(HirStmt::new(
            HirStmtKind::Synchronized(HirSynchronizedStmt {
                lock: local(2),
                body: HirBlock::empty(Span::dummy()),
                exclusion: MonitorExclusion::default(),
            }),
            Span::dummy(),
        ));
        let facts = scan_region(&body, &[], &program);
        assert_eq!(facts.relocator, Some("a synchronized block in the body"));
    }

    /// An indirect call names no body, so nothing shows it leaves the array alone.
    #[test]
    fn test_scan_region_indirect_call_keeps_the_guard() {
        let program = no_pure_callees();
        let call = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Indirect(Box::new(local(4))),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(call), Span::dummy()));
        assert_eq!(
            scan_region(&body, &[], &program).relocator,
            Some(CALL_MAY_MOVE_AN_ARRAY)
        );
    }

    /// Rebinding a parameter is a write to that parameter's binding alone.
    #[test]
    fn test_scan_region_param_rebind_is_recorded_under_its_own_id() {
        let program = no_pure_callees();
        let rebind = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Param(ParamId::new(1)),
                value: Box::new(int(7)),
            }),
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts
            .push(HirStmt::new(HirStmtKind::Expression(rebind), Span::dummy()));
        let facts = scan_region(&body, &[], &program);
        assert!(facts.mutated.rebinds(&ArrayKey::Param(ParamId::new(1))));
        assert!(!facts.mutated.rebinds(&ArrayKey::Param(ParamId::new(2))));
    }

    /// `&arr` opens a channel to the array binding that no later statement shows,
    /// so the binding counts as rebound for the whole region, with no relocation.
    #[test]
    fn test_scan_region_address_of_an_array_records_its_binding() {
        let program = no_pure_callees();
        let address = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::AddrOf(Box::new(array_local(2))),
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts.push(HirStmt::new(
            HirStmtKind::Expression(address),
            Span::dummy(),
        ));
        let facts = scan_region(&body, &[], &program);
        assert!(facts.mutated.rebinds(&ArrayKey::Local(LocalId::new(2))));
        assert_eq!(facts.relocator, None);
    }

    /// A local declared in the region does not exist at the preheader, so the
    /// region records it as declared.
    #[test]
    fn test_scan_region_declared_local_is_collected_as_declared() {
        let program = no_pure_callees();
        let declaration = HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(7),
                name: "t".into(),
                ty: HirType::I32,
                init: None,
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        );
        let mut body = body_indexing_by(HirLenSource::Header);
        body.stmts.push(declaration);
        let facts = scan_region(&body, &[], &program);
        assert!(facts.declared.contains(&LocalId::new(7)));
        assert!(!facts.declared.contains(&LocalId::new(8)));
    }
}
