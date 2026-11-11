//! Class-invariant inference + assume-guarantee verification — **Stage 1**.
//!
//! The relational pass proves only *local* index bounds; a stdlib container's
//! internal `self.keys[slot]` rests on a non-local invariant (`keys.length ==
//! cap`, `mask == cap - 1`, `cap >= 1`, `len <= cap`) spanning constructor +
//! grow + accessor. This module derives that invariant, per class, as a set of
//! **verified** difference edges over self-field terms.
//!
//! **Inference** runs the field-term dataflow over the constructor and reads the
//! field-to-field relations proven at its exit (a candidate set). **Verification**
//! then gates each candidate by an assume-guarantee fixpoint: a candidate is
//! kept only if *every* method of the class re-establishes it at *every* exit,
//! assuming it at entry and re-injecting it after each `mut self` barrier (a
//! sibling call, inductively assumed to preserve it). Any method that cannot be
//! modelled, or that fails to re-prove a candidate, drops it — so the whole set
//! is sound-by-omission.
//!
//! # This output is consumed to elide checks
//! [`super::consume`] seeds a method's dataflow with these edges and stamps a
//! container's field-rooted access (`keys[h & self.mask]`) check-free. A wrong
//! invariant is therefore a **silent out-of-bounds read** — so every path a
//! candidate can be broken on (a field-rebinding method the fixpoint cannot
//! re-verify, an external store, an unverified `async` / `extern "C"` mutator) must
//! drop the edge naming that field.

use std::collections::{HashMap, HashSet};

use axle_hir::{HirFunction, HirFunctionKind, HirProgram, HirTypeDef, TypeId};

use axle_sema_kernel::dataflow::refine_greatest_fixpoint_batch;

use super::external_write::FieldWrites;
use super::field_mutation::{address_escaped_fields, rebound_fields};
use super::invariant_solve::{edge_at_exits, exit_state, field_edges, solve_body, ExitVerdict};
use super::literal_writes::literal_stores;
use super::static_lengths::static_length_edges;
use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::container::grow::GrowHelper;
use crate::hir_analyses::relational::container::grow_precondition::{
    precondition_edges, GrowScope,
};
use crate::hir_analyses::relational::container::positivity::{positivity_invariants, ClassScope};
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::methods::MethodTable;
use crate::hir_analyses::relational::trace;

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
/// the edges [`verify`] already assumes to let it re-establish the class
/// invariant, recorded so the helper's own accesses can use them too.
pub(crate) type HelperPreconditions = HashMap<axle_hir::FunctionId, Vec<InvEdge>>;

/// The verified invariant edges per class, in the analysis's own vocabulary.
pub(crate) fn class_invariants(
    program: &HirProgram,
    helpers: &HashMap<axle_hir::FunctionId, GrowHelper>,
    table: &MethodTable,
) -> (HashMap<TypeId, Vec<InvEdge>>, HelperPreconditions) {
    // Built once for the whole program: the positivity discharge asks it per
    // rebinding method, and the answer is a property of the program's call graph,
    // not of the class being verified.
    let calls = EnumeratedCalls::build(program);
    // Likewise every field store: each class asks the same walk its own question.
    let writes = FieldWrites::build(program);
    let mut by_class: HashMap<TypeId, Vec<&HirFunction>> = HashMap::new();
    // A template is never consumed, so verifying its `TypeParam`-field invariant
    // duplicates every instance's work. `is_source_body` is the same door
    // `external_write` asks of a writer, so the two agree on who is verified.
    for f in program.iter_source_functions() {
        if let Some(class) = f.kind.class() {
            by_class.entry(class).or_default().push(f);
        }
    }

    // A generic class's instances share its field layout and an invariant names only
    // field indices, so derive on the **first** instance of each template and share
    // with its siblings — the template's per-instantiation ctor gives `infer` nothing to read.
    let template_of: HashMap<TypeId, TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Class {
                template_id: Some(t),
                ..
            } => Some((*id, *t)),
            _ => None,
        })
        .collect();

    let mut out = HashMap::new();
    let mut preconditions: HelperPreconditions = HashMap::new();
    let mut derived_for_template: HashMap<TypeId, TypeId> = HashMap::new();
    let mut classes: Vec<(TypeId, Vec<&HirFunction>)> = by_class.into_iter().collect();
    classes.sort_by_key(|(c, _)| c.0);
    for (class, fns) in classes {
        // Asked before the template is claimed: an instance nothing constructs
        // has no constructor body to read, and letting it stand for its
        // siblings would leave the ones that run without an invariant.
        let Some(ctor) = fns
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }))
        else {
            continue;
        };
        // A sibling instantiation of a template already derived: share its
        // answer rather than re-running the same fixpoint over the same bodies.
        if let Some(t) = template_of.get(&class) {
            if derived_for_template.contains_key(t) {
                continue;
            }
            derived_for_template.insert(*t, class);
        }
        let candidates = infer(ctor, helpers, table);
        trace::invariant_stage(class.0, "ctor candidates", 0, candidates.len());
        trace::invariant_edges(class.0, "cand", &candidates);
        // Positivity (`cap >= 1`) is computed **before** the relational verify and
        // fed in as a permanent assumption: the `size <= cap` grow transfer needs
        // `cap >= 1` in the state to prove `cap' = cap * 2 > cap`.
        let scope = ClassScope {
            class,
            fns: &fns,
            program,
            calls: &calls,
        };
        let positivity = positivity_invariants(scope, &candidates);
        let mut verified = if candidates.is_empty() {
            Vec::new()
        } else {
            verify(&fns, &candidates, &positivity, helpers, table, class)
        };
        trace::invariant_stage(
            class.0,
            "assume-guarantee verify",
            candidates.len(),
            verified.len(),
        );
        let before_positivity = verified.len();
        verified.extend(positivity);
        trace::invariant_stage(class.0, "positivity", before_positivity, verified.len());
        // External-write soundness: field privacy is *unit*-level, so a sibling class
        // can store past the invariant. Drop any edge naming a field written from
        // outside the class — structural, not stdlib-vs-user.
        let external = writes.externally_written_fields(class);
        if !external.is_empty() {
            let before = verified.len();
            verified.retain(|&e| !edge_names_field(e, &external));
            trace::invariant_stage(class.0, "external write", before, verified.len());
        }
        // Address-escape soundness: a same-class method taking the address of a
        // participating field is an opaque store `verify` cannot follow, so a false
        // invariant would survive and elide an OOB read. Drop address-escaped fields.
        let escaped = address_escaped_fields(&fns);
        if !escaped.is_empty() {
            let before = verified.len();
            verified.retain(|&e| !edge_names_field(e, &escaped));
            trace::invariant_stage(class.0, "address escape", before, verified.len());
        }
        // A static array's length is its type's, so no store can withdraw it: added
        // after the gates that drop an edge naming a written field.
        verified.extend(static_length_edges(program, class));
        if verified.is_empty() {
            continue;
        }
        trace::invariant_edges(class.0, "publish", &verified);
        // The precondition `verify` assumed to let a grow helper re-prove the
        // invariant, recorded so the helper's **own** bounds solve assumes it too:
        // `__growTo` writes `self.data[i]` under `i < self.len` into `newCap` slots,
        // and `len <= newCap` is what says that is in range.
        //
        // No new trust: identical edges, identical gate. A helper must be
        // `__`-private (the rung confines its callers to the class, so the
        // enumerated call sites are the complete set) and *every* one of them
        // must discharge the precondition, or nothing is recorded.
        let positivity_fields = positive_fields(&verified);
        for f in &fns {
            let (false, Some(helper)) = (
                matches!(f.kind, HirFunctionKind::Constructor { .. }),
                helpers.get(&f.id).filter(|_| f.is_private()),
            ) else {
                continue;
            };
            let scope = GrowScope {
                positivity_fields: &positivity_fields,
                fns: &fns,
                class,
                table,
            };
            let edges = precondition_edges(f.id, helper, &verified, scope);
            if !edges.is_empty() {
                preconditions.insert(f.id, edges);
            }
        }
        out.insert(class, verified);
    }
    // The sharing pass: every other instantiation of a derived template shares
    // the answer derived for the first.
    let mut shared: Vec<(TypeId, Vec<InvEdge>)> = Vec::new();
    for (&instance, t) in &template_of {
        let Some(source) = derived_for_template.get(t) else {
            continue;
        };
        if *source == instance {
            continue;
        }
        if let Some(edges) = out.get(source) {
            shared.push((instance, edges.clone()));
        }
    }
    out.extend(shared);
    (out, preconditions)
}

/// Candidate edges: the field-to-field relations the constructor proves at exit.
fn infer(
    ctor: &HirFunction,
    helpers: &HashMap<axle_hir::FunctionId, GrowHelper>,
    table: &MethodTable,
) -> Vec<InvEdge> {
    let Some((scan, out)) = solve_body(ctor, &[], &[], helpers, table) else {
        return Vec::new();
    };
    let Some(exit) = exit_state(&scan, &out) else {
        return Vec::new();
    };
    field_edges(&scan.keys, &exit)
}

/// The assume-guarantee fixpoint: keep the edges every method re-proves at every
/// exit, assuming the current set. Shrinks monotonically to a stable set.
///
/// A method that never **rebinds** a field the invariant names (only reads it,
/// or does element stores `self.keys[slot] = v`) cannot change a
/// `keys.length == cap` / `mask == cap - 1` relation, so it preserves the
/// invariant *regardless of its control flow* — such a method is skipped, which
/// is what lets a container verify despite a `get` / probe loop the CFG builder
/// cannot model. Only a field-rebinding method (the constructor, `__rehashInto`)
/// is dataflow-verified; if one of those cannot be modelled, the class gets no
/// invariant (sound by omission).
fn verify(
    fns: &[&HirFunction],
    candidates: &[InvEdge],
    positivity: &[InvEdge],
    helpers: &HashMap<axle_hir::FunctionId, GrowHelper>,
    table: &MethodTable,
    class: TypeId,
) -> Vec<InvEdge> {
    // The positivity tier's own edges, for the grow-precondition discharge: its
    // scaled `self.cap * k` argument case needs `cap >= 0`.
    let positivity_fields = positive_fields(positivity);
    // The kernel drives the descent: every candidate starts assumed, each round
    // drops the ones no longer re-proved. The **batch** form shares one dataflow
    // solve per method across all candidates, where a per-candidate one re-runs it.
    let active = refine_greatest_fixpoint_batch(candidates.len(), |assumed_mask| {
        let current: Vec<InvEdge> = selected(candidates, assumed_mask);
        let inv_fields = invariant_fields(&current);
        let mut verdict = assumed_mask.to_vec();
        for f in fns {
            let rebound = rebound_fields(&f.body, &inv_fields, f.receiver_param());
            if rebound.is_empty() {
                continue;
            }
            // `positivity` (`cap >= 1`) is a separately-verified permanent
            // assumption that feeds the grow transfer — not a checked candidate.
            let is_ctor = matches!(f.kind, HirFunctionKind::Constructor { .. });
            let mut assumed: Vec<InvEdge> = if is_ctor {
                Vec::new()
            } else {
                current.iter().chain(positivity).copied().collect()
            };
            // Piece 4: a grow helper rebinds `cap` from an unconstrained param, so it
            // re-proves `X <= cap` only under `X <= newCap`, assumed iff every call
            // site discharges it — complete only for a **private** helper, so fail
            // closed on `is_private()` or `list.resize(0)` would falsely prove `len <= cap`.
            if let (false, true, Some(helper)) = (is_ctor, f.is_private(), helpers.get(&f.id)) {
                let scope = GrowScope {
                    positivity_fields: &positivity_fields,
                    fns,
                    class,
                    table,
                };
                assumed.extend(precondition_edges(f.id, helper, &current, scope));
            }
            match solve_body(f, &assumed, &assumed, helpers, table) {
                // Modellable: keep only the edges it re-proves at every exit.
                Some((scan, out)) => {
                    for (i, &e) in candidates.iter().enumerate() {
                        if !verdict[i] {
                            continue;
                        }
                        let refusal = match edge_at_exits(&scan, &out, e) {
                            ExitVerdict::Held => continue,
                            ExitVerdict::TermNotNamed => Refusal::TermNotNamed,
                            ExitVerdict::NotCarried { proven } => Refusal::NotReProven { proven },
                        };
                        verdict[i] = false;
                        trace::invariant_refusal(class.0, &f.name, refusal, e);
                    }
                }
                // Unmodellable: it might break any relation naming a field it
                // rebinds — drop exactly those, keep the rest (which it cannot
                // touch). A method that rebinds only `len` cannot invalidate
                // `keys.length == cap`. An edge survives when every write to
                // the field is a literal the edge admits.
                None => {
                    let literals = literal_stores(&f.body, &rebound, f.receiver_param());
                    for (i, &e) in candidates.iter().enumerate() {
                        if !verdict[i] || !edge_names_field(e, &rebound) {
                            continue;
                        }
                        if !literals.as_ref().is_some_and(|l| l.preserves(e)) {
                            verdict[i] = false;
                            trace::invariant_refusal(class.0, &f.name, Refusal::Unmodellable, e);
                        }
                    }
                }
            }
        }
        verdict
    });
    selected(candidates, &active)
}

/// The candidates the mask selects, in order.
fn selected(candidates: &[InvEdge], mask: &[bool]) -> Vec<InvEdge> {
    candidates
        .iter()
        .zip(mask)
        .filter(|(_, &keep)| keep)
        .map(|(&e, _)| e)
        .collect()
}

/// `true` when either endpoint of `edge` names a field in `fields`.
fn edge_names_field(edge: InvEdge, fields: &HashSet<u32>) -> bool {
    let (hi, lo, _) = edge;
    [field_index(hi), field_index(lo)]
        .into_iter()
        .flatten()
        .any(|i| fields.contains(&i))
}

/// The field indices an invariant edge set names.
fn invariant_fields(edges: &[InvEdge]) -> HashSet<u32> {
    edges
        .iter()
        .flat_map(|&(hi, lo, _)| [field_index(hi), field_index(lo)])
        .flatten()
        .collect()
}

/// The fields an edge set proves positive (`>= 1`): the `Field(f)` of a
/// `(Zero, Field(f), c ≤ -1)` edge.
///
/// The bound guard is load-bearing. A `(Zero, Field(f), +c)` edge states a
/// *ceiling*, not a floor, so admitting it would name a field the set never
/// proved `>= 1` — and the two callers (the grow-precondition discharge in
/// [`verify`] and in [`class_invariants`]) would then disagree on which fields
/// are positive.
fn positive_fields(edges: &[InvEdge]) -> HashSet<u32> {
    edges
        .iter()
        .filter_map(|&(hi, lo, c)| match (hi, lo) {
            (Term::Zero, Term::Field(f)) if c <= -1 => Some(f),
            _ => None,
        })
        .collect()
}

/// The field index a `Field` / `FieldLen` term names.
fn field_index(t: Term) -> Option<u32> {
    match t {
        Term::Field(i) | Term::FieldLen(i) => Some(i),
        Term::Zero
        | Term::Local(_)
        | Term::Param(_)
        | Term::Len(_)
        | Term::ContainerSize(_)
        | Term::PlaceField(_, _)
        | Term::PlaceFieldLen(_, _) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir_analyses::relational::domain::terms::KeyMap;
    use crate::hir_analyses::relational::invariant::invariant_solve::build_dbc;

    #[test]
    fn test_field_edges_extracts_a_transitive_field_relation() {
        // Intern cap=Field(0), mask=Field(1); relate them transitively through a
        // constructor argument Param(1): mask == cap − 1.
        let mut keys = KeyMap::new();
        let (cap, mask, n) = (Term::Field(0), Term::Field(1), Term::Param(1));
        let d = build_dbc(
            &mut keys,
            &[
                (cap, n, 0),   // cap − n ≤ 0
                (n, cap, 0),   // n − cap ≤ 0   (cap == n)
                (mask, n, -1), // mask − n ≤ −1
                (n, mask, 1),  // n − mask ≤ 1  (mask == n − 1)
            ],
        );
        let edges = field_edges(&keys, &d);
        // Only field↔field pairs are kept; the transitive `mask − cap ≤ −1` is
        // among them (queried, not stored — `n` is not a field term).
        assert!(
            edges.contains(&(mask, cap, -1)),
            "mask == cap − 1 must be extracted transitively: {edges:?}"
        );
        // The Param intermediary is never itself an invariant endpoint.
        assert!(
            edges.iter().all(|&(hi, lo, _)| hi != n && lo != n),
            "a non-field term must not appear in an invariant edge"
        );
    }
}
