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
//! [`crate::hir_analyses::relational::consume`] seeds a method's dataflow with these edges and stamps a
//! container's field-rooted access (`keys[h & self.mask]`) check-free. A wrong
//! invariant is therefore a **silent out-of-bounds read** — so every path a
//! candidate can be broken on (a field-rebinding method the fixpoint cannot
//! re-verify, an external store, an unverified `async` / `extern "C"` mutator) must
//! drop the edge naming that field.

use std::collections::{HashMap, HashSet};

use axle_hir::{HirFunction, HirFunctionKind, HirProgram, HirTypeDef, TypeId};

use axle_sema_kernel::dataflow::refine_greatest_fixpoint_batch;

use crate::hir_analyses::enumerated_calls::EnumeratedCalls;
use crate::hir_analyses::relational::external_write::FieldWrites;
use crate::hir_analyses::relational::field_mutation::{address_escaped_fields, rebound_fields};
use crate::hir_analyses::relational::grow::{GrowHelper, MethodTable};
use crate::hir_analyses::relational::grow_precondition::precondition_edges;
use crate::hir_analyses::relational::invariant_solve::{
    edge_at_exits, exit_state, field_edges, solve_body, ExitVerdict,
};
use crate::hir_analyses::relational::positivity::{positivity_invariants, ClassScope};
use crate::hir_analyses::relational::terms::Term;
use crate::hir_analyses::relational::trace;

/// A class-invariant edge over field terms: `hi - lo <= c`, holding at every
/// method's entry (and re-established at every exit).
pub(super) type InvEdge = (Term, Term, i128);

/// Why one method withdrew one candidate.
///
/// The tier used to report a count — `16 -> 2` — and a count says a set shrank
/// and nothing about why. Diagnosing one withdrawal cost a session of bisecting
/// hand-written Axle: private helper against public, with the copy loop and
/// without, with the conditional and without, down to a four-statement body.
/// Every one of those questions is answered by naming *which method* dropped
/// *which edge* by *which route*.
///
/// The three routes are three different repairs, which is why they are not one
/// "failed": make the body analysable, supply the premise its exit is missing,
/// or nothing at all because the body cannot name the terms.
///
/// The vocabulary is the decision journal's (`Outcome::Declined(Blocker)` with
/// its `what_would_unblock`): when that lands here, the sink changes and the
/// vocabulary does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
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
    pub(super) fn label(self) -> &'static str {
        match self {
            Refusal::Unmodellable => "unmodellable",
            Refusal::TermNotNamed => "term-not-named",
            Refusal::NotReProven { .. } => "not-re-proven",
        }
    }

    /// What would let this candidate through — the premise, never a restatement
    /// of the refusal.
    pub(super) fn what_would_unblock(self) -> &'static str {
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
pub(super) type HelperPreconditions = HashMap<axle_hir::FunctionId, Vec<InvEdge>>;

/// The verified invariant edges per class, in the analysis's own vocabulary.
pub(super) fn class_invariants(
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
    for f in program.iter_user_functions() {
        // Skip async/native and un-instantiated generic **templates**: a
        // template is never consumed (only its monomorphised instances are), so
        // verifying its `TypeParam`-field invariant is pure duplicated work — the
        // `HashMap` template alongside every `HashMap<K, V>` instance.
        //
        // `is_template_body`, not `carried_body`. The latter says the body was
        // reconstructed from a precompiled `generic_body`, so the *mutating*
        // ownership transforms must leave it alone; it is true of every instance
        // too. Reading it here excluded exactly the classes this tier exists for
        // — a stdlib container's own invariant was never derived, so its internal
        // `self.data[slot]` could never elide. Deriving a relation among fields
        // is not an ownership transform, so that contract does not apply.
        //
        // `external_write` must keep using this same predicate: it decides which
        // writes count as coming from outside the class, and a method nobody
        // verifies must not also be invisible as a writer.
        if f.is_async || f.is_native || f.is_template_body {
            continue;
        }
        if let Some(class) = f.kind.class() {
            by_class.entry(class).or_default().push(f);
        }
    }

    // A generic class's instances share its field layout, and an invariant names
    // only field indices — so `ArrayList<i64>`'s answer is `ArrayList<string>`'s.
    // The template itself cannot be the carrier: its constructor is synthesised
    // per instantiation, so there is nothing for `infer` to read. Derive on the
    // **first** instance of each template and share with its siblings.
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
        // A sibling instantiation of a template already derived: share its
        // answer rather than re-running the same fixpoint over the same bodies.
        if let Some(t) = template_of.get(&class) {
            if derived_for_template.contains_key(t) {
                continue;
            }
            derived_for_template.insert(*t, class);
        }
        let Some(ctor) = fns
            .iter()
            .find(|f| matches!(f.kind, HirFunctionKind::Constructor { .. }))
        else {
            continue;
        };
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
        // External-write soundness. Verification assumes the class's own methods
        // are the only mutators of its fields — but field privacy is *unit*-level
        // (a no-op between user classes in one file), so a sibling class can
        // store past the invariant. Drop any edge naming a field written from
        // **outside** the class. A stdlib container has no such write (user code
        // cannot store its private fields — E0004), so its invariant is kept; a
        // user container whose fields a sibling mutates loses it. Structural, not
        // stdlib-vs-user.
        let external = writes.externally_written_fields(class);
        if !external.is_empty() {
            let before = verified.len();
            verified.retain(|&e| !edge_names_field(e, &external));
            trace::invariant_stage(class.0, "external write", before, verified.len());
        }
        // Address-escape soundness. A same-class method that takes the address of
        // a participating field (`let p = &self.mask; *p = -1`) opens an opaque
        // store channel `verify` cannot follow: an `&self.field` reads as a
        // *barrier*, which the assume-guarantee step re-injects the candidate
        // across (as if a verified sibling call preserved it) — so the false
        // invariant survives and its consumer elides an out-of-bounds
        // `keys[h & mask]` read. `externally_written_fields` catches the escape
        // only in a *non-modelled* function; a modelled method's `&self.field` is
        // its blind spot. Drop any edge naming an address-escaped field — the
        // same "opaque mutation channel ⟹ no invariant" rule, structural.
        let escaped = address_escaped_fields(&fns);
        if !escaped.is_empty() {
            let before = verified.len();
            verified.retain(|&e| !edge_names_field(e, &escaped));
            trace::invariant_stage(class.0, "address escape", before, verified.len());
        }
        if verified.is_empty() {
            continue;
        }
        trace::invariant_edges(class.0, "publish", &verified);
        // The same precondition `verify` assumed to let a grow helper re-prove
        // the invariant, now recorded so the helper's **own** bounds solve can
        // assume it too. Without this the helper proves the class invariant for
        // everyone else and cannot bound its own copy loop — `__growTo` writes
        // `self.data[i]` under `i < self.len` into a buffer of `newCap` slots,
        // and `len <= newCap` is exactly what says that is in range.
        //
        // No new trust: identical edges, identical gate. A helper must be
        // `__`-private (the rung confines its callers to the class, so the
        // enumerated call sites are the complete set) and *every* one of them
        // must discharge the precondition, or nothing is recorded.
        let positivity_fields: HashSet<u32> = verified
            .iter()
            .filter_map(|&(hi, lo, c)| match (hi, lo) {
                (Term::Zero, Term::Field(f)) if c <= -1 => Some(f),
                _ => None,
            })
            .collect();
        for f in &fns {
            let (false, Some(helper)) = (
                matches!(f.kind, HirFunctionKind::Constructor { .. }),
                helpers.get(&f.id).filter(|_| f.is_private()),
            ) else {
                continue;
            };
            let edges = precondition_edges(
                f.id,
                helper,
                &verified,
                &positivity_fields,
                &fns,
                class,
                table,
            );
            if !edges.is_empty() {
                preconditions.insert(f.id, edges);
            }
        }
        out.insert(class, verified);
    }
    // The sharing pass: every other instantiation of a derived template.
    let shared: Vec<(TypeId, Vec<InvEdge>)> = template_of
        .iter()
        .filter_map(|(&instance, t)| {
            let source = derived_for_template.get(t)?;
            (*source != instance).then(|| out.get(source).map(|e| (instance, e.clone())))?
        })
        .collect();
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
    // The fields the positivity tier proved `>= 1` — a `(Zero, Field(f), _)`
    // edge. The grow-precondition discharge needs `cap >= 0` for its scaled
    // `self.cap * k` argument case.
    let positivity_fields: HashSet<u32> = positivity
        .iter()
        .filter_map(|&(hi, lo, _)| (hi == Term::Zero).then(|| field_index(lo)).flatten())
        .collect();
    // The kernel drives the descent: start with every candidate assumed, and let
    // each round drop the ones no longer re-proved. The **batch** form is the
    // right one here — a round costs one dataflow solve *per method*, shared by
    // every candidate, where a per-candidate predicate would re-run the same
    // solve once per edge.
    let active = refine_greatest_fixpoint_batch(candidates.len(), |assumed_mask| {
        let current: Vec<InvEdge> = selected(candidates, assumed_mask);
        let inv_fields = invariant_fields(&current);
        let mut verdict = assumed_mask.to_vec();
        for f in fns {
            let rebound = rebound_fields(&f.body, &inv_fields);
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
            // Piece 4: a grow helper (`__growTo`) rebinds `cap` from an
            // unconstrained param, so it re-proves `X <= cap` at exit only under the
            // precondition `X <= newCap`, assumed iff every call site discharges it
            // (`grow_precondition`). That enumeration is complete only for a
            // **private** helper (the rung confines callers to the class); a public one
            // takes an arbitrary `newCap` from outside, so its precondition is
            // unverifiable — fail closed on `is_private()` (mirrors `positivity.rs`),
            // else a `list.resize(0)` would falsely prove `len <= cap` (a silent OOB).
            if let (false, true, Some(helper)) = (is_ctor, f.is_private(), helpers.get(&f.id)) {
                assumed.extend(precondition_edges(
                    f.id,
                    helper,
                    &current,
                    &positivity_fields,
                    fns,
                    class,
                    table,
                ));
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
                // `keys.length == cap`.
                None => {
                    for (i, &e) in candidates.iter().enumerate() {
                        if verdict[i] && edge_names_field(e, &rebound) {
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
    use crate::hir_analyses::relational::invariant_solve::build_dbc;
    use crate::hir_analyses::relational::terms::KeyMap;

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
