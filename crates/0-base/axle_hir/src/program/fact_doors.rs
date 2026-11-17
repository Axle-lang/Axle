//! The write doors of the program-wide facts a sema pass concludes (CONV-040).
//!
//! A fact is written through its `set_*` / `extend_*` / `record_*` door and
//! nowhere else, so `git grep set_<fact>` names who concludes it and the write
//! lands at one point where its invariant can be held. A read stays bare. The
//! fields stay `pub` only because the `..Default::default()` construction of
//! CONV-026 needs them visible; the door, not visibility, confines the writer.

use std::collections::{HashMap, HashSet};

use axle_sema_kernel::interval::Interval;
use axle_sema_kernel::relational::Dbc;

use super::facts::class_invariant::HirClassInvariant;
use super::facts::loop_guard::HirLoopGuardRanges;
use super::model::dispatch_tables::{ImplMethod, TraitDefaultImpl, TraitEdgeArgs};
use super::HirProgram;
use crate::ids::{FunctionId, HirNodeId, TypeId};
use crate::stmt::ColdArm;

impl HirProgram {
    /// Replace the sites behind every class's sharing verdict — the one write
    /// door of [`OwnershipProofs::sharing_witnesses`]. The list is sorted here, so a report
    /// read from it is byte-stable whatever order the analysis found the sites.
    pub fn set_sharing_witnesses(&mut self, mut witnesses: Vec<crate::SharingWitness>) {
        witnesses.sort();
        witnesses.dedup();
        self.ownership_proofs.sharing_witnesses = witnesses;
    }

    /// Record the type arguments a class states for a generic trait it lists.
    /// The lowering of a class's `:` clause writes the rows, and generic
    /// instantiation copies a template's rows onto each instance with the
    /// arguments substituted.
    pub fn record_trait_edge_args(&mut self, edge: TraitEdgeArgs) {
        self.trait_edge_args.push(edge);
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
    /// [`crate::HirStmtKind::CloseStdlibHandle`] lowering.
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

    /// Publish [`Self::may_throw`]; `hir_analyses::may_throw` alone concludes it.
    pub fn set_may_throw_table(&mut self, may_throw: HashSet<FunctionId>) {
        self.may_throw = may_throw;
    }

    /// Publish [`Self::tail_call_sites`]; `hir_analyses::tail_call` alone
    /// concludes it.
    pub fn set_tail_call_sites(&mut self, tail_call_sites: HashSet<HirNodeId>) {
        self.tail_call_sites = tail_call_sites;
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

    /// Publish [`Self::thread_local_shared_classes`]; `hir_analyses::thread_locality`
    /// alone concludes it.
    pub fn set_thread_local_shared_classes(&mut self, classes: HashSet<TypeId>) {
        self.thread_local_shared_classes = classes;
    }

    /// Publish [`OwnershipProofs::self_contained_ctors`]; `hir_analyses::ctor_self_containment`
    /// alone concludes it.
    pub fn set_self_contained_ctors(&mut self, ctors: HashSet<FunctionId>) {
        self.ownership_proofs.self_contained_ctors = ctors;
    }

    /// Publish [`OwnershipProofs::released_enum_fields`]; `hir_builder::synth_dtor` alone
    /// concludes it, from the destructor bodies it emits.
    pub fn set_released_enum_fields(&mut self, fields: HashSet<(TypeId, u32)>) {
        self.ownership_proofs.released_enum_fields = fields;
    }

    /// Stamp [`Self::program_weak_free`]; `hir_analyses::shared_weak_usage` alone
    /// concludes it.
    pub fn set_program_weak_free(&mut self, program_weak_free: bool) {
        self.program_weak_free = program_weak_free;
    }

    /// Publish [`Self::address_taken`]; `hir_analyses::address_taken` alone
    /// concludes it.
    pub fn set_address_taken(&mut self, address_taken: HashSet<FunctionId>) {
        self.address_taken = address_taken;
    }

    /// Publish [`Self::cold_if_arms`]; `hir_analyses::cold_fn` alone concludes it.
    pub fn set_cold_if_arms(&mut self, cold_if_arms: HashMap<HirNodeId, ColdArm>) {
        self.cold_if_arms = cold_if_arms;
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
