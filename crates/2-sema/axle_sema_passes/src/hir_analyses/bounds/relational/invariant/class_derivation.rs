//! The invariant of one class, from its constructor's candidates to the edges
//! published for it.
//!
//! The stages, in order, each traced with the size of the set it leaves:
//!
//! | # | Stage | Effect on the set |
//! |---|---|---|
//! | 1 | constructor candidates | the field relations its exits prove |
//! | 2 | positivity | `field >= 1` edges, verified apart and assumed by stage 3 |
//! | 3 | assume-guarantee verification | drops what a rebinding method breaks |
//! | 4 | external writes | drops every edge naming a field written from outside |
//! | 5 | address escapes | drops every edge naming a field whose address is taken |
//! | 6 | static lengths | adds `FieldLen == N` for a `T[N]` field |
//!
//! Positivity comes before the verification because the `size <= cap` grow
//! transfer needs `cap >= 1` in the state to prove `cap' = cap * 2 > cap`.
//!
//! Stages 4 and 5 are the soundness gates the dataflow cannot hold. Field
//! privacy is unit-level, so a sibling class can store past the invariant; and
//! a method taking a field's address makes an opaque store the verification
//! cannot follow. Either would leave a false invariant, hence an elided
//! out-of-bounds read, so both drop by field rather than by proof.
//!
//! Stage 6 runs after the gates: a static array's length is its type's, so no
//! store can withdraw it.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::program::{HirFunction, HirProgram};

use super::edge_fields::{edge_names_field, positive_fields};
use super::external_write::FieldWrites;
use super::field_mutation::address_escaped_fields;
use super::invariant_solve::{ConstructorSolves, SolveTables};
use super::static_lengths::static_length_edges;
use super::verify::{verify, VerifyScope};
use super::{HelperPreconditions, InvEdge};
use crate::hir_analyses::callee_lists::CallerLists;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::container::grow_precondition::{
    precondition_edges, GrowScope,
};
use crate::hir_analyses::relational::container::positivity::{positivity_invariants, ClassScope};
use crate::hir_analyses::relational::trace;

/// What every class derivation reads about the program, built once: each class
/// asks the call graph and the field stores its own question.
pub(super) struct ProgramScope<'a> {
    pub(super) program: &'a HirProgram,
    pub(super) calls: EnumeratedCalls,
    pub(super) callers: CallerLists,
    pub(super) writes: FieldWrites,
    pub(super) tables: SolveTables<'a>,
}

/// One class and its source methods, under the program it belongs to.
pub(super) struct ClassDerivation<'a> {
    pub(super) scope: &'a ProgramScope<'a>,
    pub(super) class: TypeId,
    pub(super) fns: &'a [&'a HirFunction],
}

impl ClassDerivation<'_> {
    /// The first constructor of the class, whose exits give the candidates.
    pub(super) fn constructor(&self) -> Option<&HirFunction> {
        self.fns.iter().copied().find(|f| f.is_constructor())
    }

    /// The edges published for the class: the stages of the module doc, run
    /// from `constructor`'s candidates.
    pub(super) fn verified_edges(&self, constructor: &HirFunction) -> Vec<InvEdge> {
        let class = self.class;
        let mut constructors = ConstructorSolves::new(self.scope.tables);
        let candidates = constructors
            .of(constructor)
            .map(|solved| solved.field_relations())
            .unwrap_or_default();
        trace::invariant_stage(class, "ctor candidates", 0, candidates.len());
        trace::invariant_edges(class, "cand", &candidates);

        let positivity = positivity_invariants(self.class_scope(), &candidates);
        let mut verified = match candidates.is_empty() {
            true => Vec::new(),
            false => verify(
                self.verify_scope(&positivity),
                &candidates,
                &mut constructors,
            ),
        };
        trace::invariant_stage(
            class,
            "assume-guarantee verify",
            candidates.len(),
            verified.len(),
        );
        let before_positivity = verified.len();
        verified.extend(positivity);
        trace::invariant_stage(class, "positivity", before_positivity, verified.len());

        let externally_written = self.scope.writes.externally_written_fields(self.class);
        self.drop_edges_naming(&mut verified, &externally_written, "external write");
        let address_escaped = address_escaped_fields(self.fns);
        self.drop_edges_naming(&mut verified, &address_escaped, "address escape");

        verified.extend(static_length_edges(self.scope.program, self.class));
        if !verified.is_empty() {
            trace::invariant_edges(class, "publish", &verified);
        }
        verified
    }

    /// Per private grow helper of the class, the precondition its own bounds
    /// solve may assume under the published `verified` set.
    ///
    /// These are the edges the verification assumed to let the helper re-prove
    /// the invariant: `__growTo` writes `self.data[i]` under `i < self.len`
    /// into `newCap` slots, and `len <= newCap` is what says that is in range.
    ///
    /// No new trust: identical edges under the identical gate. The helper must
    /// be private, so the class's call sites are the complete set, and every
    /// one of them must discharge the precondition or nothing is recorded.
    pub(super) fn helper_preconditions(&self, verified: &[InvEdge]) -> HelperPreconditions {
        let positivity_fields = positive_fields(verified);
        let grow = GrowScope {
            program: self.scope.program,
            positivity_fields: &positivity_fields,
            fns: self.fns,
            class: self.class,
            table: self.scope.tables.table,
        };
        self.fns
            .iter()
            .filter(|f| !f.is_constructor() && f.is_private())
            .filter_map(|f| {
                let helper = self.scope.tables.helpers.get(&f.id)?;
                let edges = precondition_edges(f.id, helper, verified, grow);
                (!edges.is_empty()).then_some((f.id, edges))
            })
            .collect()
    }

    /// Drop every edge naming one of `fields`, tracing the stage when it had
    /// anything to look at.
    fn drop_edges_naming(
        &self,
        edges: &mut Vec<InvEdge>,
        fields: &HashSet<FieldIndex>,
        stage: &str,
    ) {
        if fields.is_empty() {
            return;
        }
        let before = edges.len();
        edges.retain(|&edge| !edge_names_field(edge, fields));
        trace::invariant_stage(self.class, stage, before, edges.len());
    }

    fn class_scope(&self) -> ClassScope<'_> {
        ClassScope {
            class: self.class,
            fns: self.fns,
            program: self.scope.program,
            calls: &self.scope.calls,
            callers: &self.scope.callers,
        }
    }

    fn verify_scope<'s>(&'s self, positivity: &'s [InvEdge]) -> VerifyScope<'s> {
        VerifyScope {
            fns: self.fns,
            positivity,
            tables: self.scope.tables,
            class: self.class,
        }
    }
}
