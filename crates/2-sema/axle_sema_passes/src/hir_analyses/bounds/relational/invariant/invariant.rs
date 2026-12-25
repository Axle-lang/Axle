//! Class-invariant inference + assume-guarantee verification — **Stage 1**.
//!
//! The relational pass proves only *local* index bounds; a stdlib container's
//! internal `self.keys[slot]` rests on a non-local invariant (`keys.length ==
//! cap`, `mask == cap - 1`, `cap >= 1`, `len <= cap`) spanning constructor +
//! grow + accessor. This module derives that invariant, per class, as a set of
//! **verified** difference edges over self-field terms.
//!
//! **Inference** runs the field-term dataflow over the constructor and reads
//! the field-to-field relations proven at its exit (a candidate set).
//!
//! **Verification** then gates each candidate by an assume-guarantee fixpoint:
//! a candidate is kept only if *every* method of the class re-establishes it at
//! *every* exit, assuming it at entry and re-injecting it after each `mut self`
//! barrier (a sibling call, inductively assumed to preserve it). Any method
//! that cannot be modelled, or that fails to re-prove a candidate, drops it —
//! so the whole set is sound-by-omission.
//!
//! | Module | Holds |
//! |---|---|
//! | this one | the edge vocabulary, and the walk over the program's classes |
//! | `class_derivation` | one class, from candidates to published edges |
//! | `verify` | one round of the assume-guarantee descent |
//! | `template_instances` | which instance of a generic class derives for its siblings |
//! | `invariant_solve` | solving a body and reading its exits |
//! | `edge_fields` | which fields an edge names |
//!
//! # This output is consumed to elide checks
//! [`super::consume`] seeds a method's dataflow with these edges and stamps a
//! container's field-rooted access (`keys[h & self.mask]`) check-free. A wrong
//! invariant is therefore a **silent out-of-bounds read** — so every path a
//! candidate can be broken on (a field-rebinding method the fixpoint cannot
//! re-verify, an external store, an unverified machine / `extern "C"` mutator) must
//! drop the edge naming that field.

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, TypeId};

use axle_hir::program::{HirFunction, HirProgram};

use super::class_derivation::{ClassDerivation, ProgramScope};
use super::external_write::FieldWrites;
use super::invariant_solve::SolveTables;
use super::template_instances::TemplateInstances;
use crate::hir_analyses::callee_lists::CallerLists;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::container::grow::GrowHelper;
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::methods::MethodTable;

/// A class-invariant edge over field terms: `hi - lo <= c`, holding at every
/// method's entry (and re-established at every exit).
pub(crate) type InvEdge = (Term, Term, i128);

/// Why one method withdrew one candidate.
///
/// A count says a set shrank and nothing about why, and diagnosing one
/// withdrawal by bisecting hand-written Axle costs a session: private helper
/// against public, with the copy loop and without, with the conditional and
/// without, down to a four-statement body. Every one of those questions is
/// answered by naming *which method* dropped *which edge* by *which route*.
///
/// The three routes are three different repairs, which is why they are not one
/// "failed": make the body analysable, supply the premise its exit is missing,
/// or nothing at all because the body cannot name the terms.
///
/// The vocabulary is the decision journal's (`Outcome::Declined(Blocker)` with
/// its `what_would_unblock`), so routing refusals into the journal changes the
/// sink and not the vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The solver could not model the body, so every edge naming a field it
    /// rebinds went with it. Repair: make the body analysable.
    Unmodellable,
    /// The body does not intern both terms, so it states nothing about this
    /// edge. Repair: none — it has nothing to say.
    TermNotNamed,
    /// The solver ran and the exit state does not carry the edge, with the
    /// tightest bound it did prove. Repair: supply the premise that exit is
    /// missing.
    NotReProven { proven: i128 },
}

impl Refusal {
    /// The short name a report prints and a reader greps for.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Refusal::Unmodellable => "unmodellable",
            Refusal::TermNotNamed => "term-not-named",
            Refusal::NotReProven { .. } => "not-re-proven",
        }
    }

    /// What would let this candidate through — the premise, never a restatement
    /// of the refusal.
    pub(crate) fn what_would_unblock(self) -> &'static str {
        match self {
            Refusal::Unmodellable => "make the body analysable, or stop it rebinding the field",
            Refusal::TermNotNamed => "nothing — this body never names both terms",
            Refusal::NotReProven { .. } => "give this exit the premise that relates the two terms",
        }
    }
}

/// Per grow helper, the entry precondition its **own** bounds solve may assume —
/// the edges the verification already assumes to let it re-establish the class
/// invariant, recorded so the helper's own accesses can use them too.
pub(crate) type HelperPreconditions = HashMap<axle_hir_core::ids::FunctionId, Vec<InvEdge>>;

/// The verified invariant edges per class, in the analysis's own vocabulary.
///
/// Classes are derived in id order, so the instance that stands for a template
/// is the same from one build to the next. A class with no constructor body
/// has nothing to infer from and is skipped before it can claim its template.
pub(crate) fn class_invariants(
    program: &HirProgram,
    helpers: &HashMap<FunctionId, GrowHelper>,
    table: &MethodTable,
) -> (HashMap<TypeId, Vec<InvEdge>>, HelperPreconditions) {
    let scope = ProgramScope {
        program,
        calls: EnumeratedCalls::build(program),
        callers: CallerLists::of(program),
        writes: FieldWrites::build(program),
        tables: SolveTables {
            program,
            helpers,
            table,
        },
    };
    let mut templates = TemplateInstances::of(program);
    let mut invariants = HashMap::new();
    let mut preconditions = HelperPreconditions::new();
    for (class, fns) in source_methods_by_class(program) {
        let derivation = ClassDerivation {
            scope: &scope,
            class,
            fns: &fns,
        };
        let Some(constructor) = derivation.constructor() else {
            continue;
        };
        if !templates.derives(class) {
            continue;
        }
        let verified = derivation.verified_edges(constructor);
        if verified.is_empty() {
            continue;
        }
        preconditions.extend(derivation.helper_preconditions(&verified));
        invariants.insert(class, verified);
    }
    templates.share(&mut invariants);
    (invariants, preconditions)
}

/// The source methods of every class, classes in id order.
///
/// A template body is never consumed, so verifying its `TypeParam`-field
/// invariant would repeat every instance's work. `iter_source_functions` is the
/// door `external_write` asks of a writer, so the two agree on who is verified.
fn source_methods_by_class(program: &HirProgram) -> Vec<(TypeId, Vec<&HirFunction>)> {
    let mut by_class: HashMap<TypeId, Vec<&HirFunction>> = HashMap::new();
    for f in program.iter_source_functions() {
        if let Some(class) = f.kind.class() {
            by_class.entry(class).or_default().push(f);
        }
    }
    let mut classes: Vec<_> = by_class.into_iter().collect();
    classes.sort_by_key(|(class, _)| class.0);
    classes
}
