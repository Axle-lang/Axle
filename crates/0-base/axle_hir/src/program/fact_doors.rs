//! The write doors of the program-wide facts a sema pass concludes (CONV-040).
//!
//! A fact is written through its `set_*` / `extend_*` / `record_*` door and
//! nowhere else, so `git grep set_<fact>` names who concludes it and the write
//! lands at one point where its invariant can be held. A read stays bare. The
//! fields stay `pub` only because the `..Default::default()` construction of
//! CONV-026 needs them visible; the door, not visibility, confines the writer.

use std::collections::{HashMap, HashSet};

use axle_common::SimdCapabilities;
use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
use axle_hir_core::verdict::{BranchPredictability, ColdArm};
use axle_interval::Interval;

use axle_sema_kernel::relational::Dbc;

use super::facts::class_invariant::HirClassInvariant;
use super::facts::enum_teardown::{EnumTeardown, PayloadField};
use super::facts::loop_guard::HirLoopGuardRanges;
use super::model::dispatch_tables::{ImplMethod, TraitDefaultImpl, TraitEdgeArgs};
use super::model::type_def::HirTypeDef;
use super::HirProgram;

impl HirProgram {
    /// Replace the sites behind every class's sharing verdict — the one write
    /// door of [`crate::OwnershipProofs::sharing_witnesses`]. The list is sorted here, so a report
    /// read from it is byte-stable whatever order the analysis found the sites.
    pub fn set_sharing_witnesses(
        &mut self,
        mut witnesses: Vec<axle_hir_core::verdict::SharingWitness>,
    ) {
        witnesses.sort();
        witnesses.dedup();
        self.ownership_proofs.sharing_witnesses = witnesses;
    }

    /// Record what each field owns of its payload — the one write door of
    /// [`crate::OwnershipProofs::field_payloads`]. Written once, by `synth_destructors`,
    /// before the destructors that read it exist.
    pub fn set_field_payloads(&mut self, payloads: crate::program::FieldPayloadOwnership) {
        self.ownership_proofs.field_payloads = Some(payloads);
    }

    /// Record the enum payloads whose array may share an object — the one write door of
    /// [`crate::OwnershipProofs::shared_payload_arrays`]. `drop_insertion` alone calls it,
    /// before it releases any enum.
    pub fn set_shared_payload_arrays(&mut self, shared: HashSet<PayloadField>) {
        self.ownership_proofs.shared_payload_arrays = shared;
    }

    /// Record the type arguments a class states for a generic trait it lists.
    /// The lowering of a class's `:` clause writes the rows, and generic
    /// instantiation copies a template's rows onto each instance with the
    /// arguments substituted.
    pub fn record_trait_edge_args(&mut self, edge: TraitEdgeArgs) {
        self.trait_edge_args.push(edge);
    }

    /// Declare `definition` as the struct that stands for an owning tuple.
    pub fn push_tuple_struct(&mut self, definition: HirTypeDef) -> TypeId {
        let id = self.push_type(definition);
        self.tuple_structs.insert(id);
        id
    }

    /// Record that `id` is declared by `module` — see [`Self::type_modules`]
    /// for why only the *declaring* module may be passed.
    pub fn set_type_module(&mut self, id: TypeId, module: impl Into<String>) {
        self.type_modules.insert(id, module.into());
    }

    /// The module that declares `id`, or `None` when the declaration site is
    /// unknown — the type's identity outside this compilation is then its bare
    /// name.
    pub fn type_module(&self, id: TypeId) -> Option<&str> {
        self.type_modules.get(&id).map(String::as_str)
    }

    /// Mark `id` as a stdlib-handle class. Only
    /// `hir_builder::stdlib_class` calls this; every codegen path choosing
    /// between the `i64`-handle ABI and the heap-pointer ABI consults
    /// [`Self::stdlib_handle_classes`].
    pub fn add_stdlib_handle_class(&mut self, id: TypeId) {
        self.stdlib_handle_classes.insert(id);
    }

    /// Register `close_fid` as the native-`close` teardown of handle class `id`.
    /// Only `stdlib_class::synthesize` calls this, paired with
    /// [`Self::add_stdlib_handle_class`]. Absence means the class is never
    /// auto-closed at scope exit.
    pub fn add_stdlib_handle_teardown(&mut self, id: TypeId, close_fid: FunctionId) {
        self.stdlib_handle_teardowns.insert(id, close_fid);
    }

    /// The native `close` teardown of handle class `id`, or `None` when the
    /// class declares none. Read by the
    /// [`crate::stmt::HirStmtKind::CloseStdlibHandle`] lowering.
    pub fn stdlib_handle_teardown(&self, id: TypeId) -> Option<FunctionId> {
        self.stdlib_handle_teardowns.get(&id).copied()
    }

    /// Mark `id` as a class synthesised from stdlib metadata (handle, value or
    /// namespace); see [`Self::stdlib_classes`] for why codegen must keep its
    /// layout frozen. Written by every synthesis path, so the door names them.
    pub fn add_stdlib_class(&mut self, id: TypeId) {
        self.stdlib_classes.insert(id);
    }

    /// Mark `id` as a stdlib-synthesised throwable class; see
    /// [`Self::stdlib_exception_classes`].
    pub fn add_stdlib_exception_class(&mut self, id: TypeId) {
        self.stdlib_exception_classes.insert(id);
    }

    /// Stamp [`Self::uses_arena`]; `hir_analyses::arena_usage` alone calls it.
    pub fn set_uses_arena(&mut self, uses_arena: bool) {
        self.uses_arena = uses_arena;
    }

    /// Record that a `throw` / `try` / `catch` was built — [`Self::uses_exceptions`].
    /// Three lowering sites conclude it, one per construct.
    pub fn record_uses_exceptions(&mut self) {
        self.uses_exceptions = true;
    }

    /// Publish [`Self::link_libs`] once the pass schedule has run, so no pass
    /// reads a half-written list.
    pub fn set_link_libs(&mut self, link_libs: Vec<String>) {
        self.link_libs = link_libs;
    }

    /// Record [`Self::planned_simd`]; the sema pipeline alone calls it, before
    /// its first pass.
    pub fn set_planned_simd(&mut self, planned_simd: SimdCapabilities) {
        self.planned_simd = planned_simd;
    }

    /// Publish [`Self::discharged_faults`]; `hir_analyses::relational` concludes
    /// it from the whole-program solve's discharges.
    pub fn set_discharged_faults(&mut self, discharged_faults: HashSet<HirNodeId>) {
        self.discharged_faults = discharged_faults;
    }

    /// Replace [`Self::nonneg_values`] with `range`'s intraprocedural marks.
    ///
    /// A replace, not a merge: `range` re-interprets every body from scratch, so
    /// its map is the whole intraprocedural answer and must clear any earlier
    /// round's. `nonneg_params` then extends the result, and the schedule keeps
    /// `range` before it so the extend lands on a complete base.
    pub fn set_nonneg_values(&mut self, nonneg_values: HashMap<HirNodeId, Interval>) {
        self.nonneg_values = nonneg_values;
    }

    /// Add `nonneg_params`'s interprocedural marks to [`Self::nonneg_values`].
    /// An extend, since a replace would wipe every intraprocedural mark; growth
    /// is monotone, a mark being added only on proof.
    pub fn extend_nonneg_values(&mut self, marks: HashMap<HirNodeId, Interval>) {
        self.nonneg_values.extend(marks);
    }

    /// Replace [`Self::loop_guard_ranges`] with `range`'s intraprocedural answer,
    /// for the reason [`Self::set_nonneg_values`] is a replace.
    pub fn set_loop_guard_ranges(&mut self, ranges: HashMap<HirNodeId, HirLoopGuardRanges>) {
        self.loop_guard_ranges = ranges;
    }

    /// Add the guard ranges a parameter-seeded re-interpretation proved. An entry
    /// replaces the one for the same guard: a seeded run answers for the same
    /// loop under a premise every visible call site proves, so its ranges are
    /// the tighter and equally sound reading.
    pub fn extend_loop_guard_ranges(&mut self, ranges: HashMap<HirNodeId, HirLoopGuardRanges>) {
        self.loop_guard_ranges.extend(ranges);
    }

    /// Record that every function's template, arena and raise-set stamps
    /// describe its body as it stands. `hir_analyses::effects::body_stamps` calls
    /// it after deriving them, and `branch_outline` after splitting bodies it
    /// proved leave them true.
    pub fn record_body_stamps_fresh(&mut self) {
        self.analyses_run.body_stamps = true;
    }

    /// Record that the stamps of [`Self::record_body_stamps_fresh`] may not
    /// describe the bodies. Called by the table doors that add or replace a
    /// function and by the pass driver after a rewrite that does not keep them.
    pub fn forget_body_stamps(&mut self) {
        self.analyses_run.body_stamps = false;
    }

    /// Whether the stamps of [`Self::record_body_stamps_fresh`] still describe
    /// the bodies. `false` is the safe answer: the reader derives them again.
    pub fn body_stamps_are_fresh(&self) -> bool {
        self.analyses_run.body_stamps
    }

    /// Record that `escape_analysis` ran, the proof `drop_insertion` asserts
    /// before it decides who owes a release.
    pub fn record_escape_analysis_ran(&mut self) {
        self.analyses_run.escape_analysis = true;
    }

    /// Publish [`Self::class_invariants`]; `hir_analyses::relational` concludes
    /// it from the assume-guarantee fixpoint it verified.
    pub fn set_class_invariants(
        &mut self,
        class_invariants: HashMap<TypeId, Vec<HirClassInvariant>>,
    ) {
        self.class_invariants = class_invariants;
    }

    /// Publish [`Self::call_interface_facts`]; `hir_analyses::relational`
    /// concludes it from what each caller proves about its actuals.
    pub fn set_call_interface_facts(&mut self, call_interface_facts: HashMap<HirNodeId, Dbc>) {
        self.call_interface_facts = call_interface_facts;
    }

    /// Publish [`Self::requires_zero_init`]; `hir_analyses::zero_init` alone
    /// concludes it, one verdict per class.
    pub fn set_requires_zero_init(&mut self, requires_zero_init: HashMap<TypeId, bool>) {
        self.requires_zero_init = requires_zero_init;
    }

    /// Record that the program holds vector code, so `main` opens with the
    /// SIMD dispatch init: the lowering of a vector builtin. The flag only
    /// rises.
    pub fn set_uses_simd(&mut self) {
        self.uses_simd = true;
    }

    /// Publish [`Self::thread_local_shared_classes`]; `hir_analyses::thread_locality`
    /// alone concludes it.
    pub fn set_thread_local_shared_classes(&mut self, classes: HashSet<TypeId>) {
        self.thread_local_shared_classes = classes;
    }

    /// Stamp [`Self::program_weak_free`]; `hir_analyses::shared_weak_usage` alone
    /// concludes it.
    pub fn set_program_weak_free(&mut self, program_weak_free: bool) {
        self.program_weak_free = program_weak_free;
    }

    /// Publish [`Self::enum_teardowns`]; `hir_analyses::enum_teardown` alone
    /// concludes it, one entry per enum that owns a payload.
    pub fn set_enum_teardowns(&mut self, enum_teardowns: HashMap<TypeId, EnumTeardown>) {
        self.enum_teardowns = enum_teardowns;
    }

    /// Publish [`Self::class_teardown_fns`]; `synth_destructors` alone calls it,
    /// with the functions it has just appended.
    pub fn set_class_teardown_fns(&mut self, class_teardown_fns: HashMap<TypeId, FunctionId>) {
        self.class_teardown_fns = class_teardown_fns;
    }

    /// Publish [`Self::address_taken`]; `hir_analyses::address_taken` alone
    /// concludes it.
    pub fn set_address_taken(&mut self, address_taken: HashSet<FunctionId>) {
        self.address_taken = address_taken;
    }

    /// Publish [`Self::cold_functions`]; `hir_analyses::cold_fn` alone concludes
    /// it, rewriting the whole set on each run.
    pub fn set_cold_functions(&mut self, cold_functions: HashSet<FunctionId>) {
        self.cold_functions = cold_functions;
    }

    /// Publish [`Self::cold_if_arms`]; `hir_analyses::cold_fn` alone concludes it.
    pub fn set_cold_if_arms(&mut self, cold_if_arms: HashMap<HirNodeId, ColdArm>) {
        self.cold_if_arms = cold_if_arms;
    }

    /// Publish [`Self::unpredictable_branches`];
    /// `hir_analyses::loops::unpredictable_branch` alone concludes it.
    pub fn set_unpredictable_branches(&mut self, branches: HashSet<HirNodeId>) {
        self.unpredictable_branches = branches;
    }

    /// The verdict for the `if` whose condition has node id `condition`.
    pub fn branch_predictability(&self, condition: HirNodeId) -> BranchPredictability {
        match self.unpredictable_branches.contains(&condition) {
            true => BranchPredictability::Unpredictable,
            false => BranchPredictability::Unknown,
        }
    }

    /// Replace [`Self::impl_methods`] with the methods the primitive-bound
    /// dispatch pass kept.
    pub fn set_impl_methods(&mut self, impl_methods: Vec<ImplMethod>) {
        self.impl_methods = impl_methods;
    }

    /// Record a trait default method body grafted onto an implementing class.
    pub fn record_trait_default_impl(&mut self, default_impl: TraitDefaultImpl) {
        self.trait_default_impls.push(default_impl);
    }

    /// Record an impl-block method body lowered to a free function.
    pub fn record_impl_method(&mut self, method: ImplMethod) {
        self.impl_methods.push(method);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_branch_predictability_reads_the_stamped_condition_id() {
        const STAMPED: u32 = 7;
        let mut program = HirProgram::new();
        program.set_unpredictable_branches(HashSet::from([HirNodeId::new(STAMPED)]));
        assert_eq!(
            program.branch_predictability(HirNodeId::new(STAMPED)),
            BranchPredictability::Unpredictable
        );
        assert_eq!(
            program.branch_predictability(HirNodeId::new(STAMPED + 1)),
            BranchPredictability::Unknown
        );
    }
}
