//! Recording what a class's teardown *is*, once the destructors exist.
//!
//! # Pipeline role
//!
//! [`super::run`] has just settled which functions are destructors and which
//! classes it synthesised one for. This turns that into the two facts a later
//! pass reads instead of re-deriving: [`DtorOrigin`] — who wrote this class's
//! destructor — and [`Finalization`] — what running its teardown, base chain
//! included, actually does.
//!
//! # Entry / exit invariants
//!
//! Entry: every destructor this build will have is on `program.functions`, and
//! `synth_dtor_classes` names the ones this pass appended. Exit: every
//! facts-carrying class has both fields written, and they agree — a class whose
//! `dtor` is [`DtorOrigin::None`] and whose chain reaches no destructor is
//! [`Finalization::Trivial`].
//!
//! Split from [`super`] because it answers a different question from body
//! synthesis: that builds functions, this classifies them.

use std::collections::HashMap;

use axle_common::limits;
use axle_hir::{DtorOrigin, Finalization, HirFunctionKind, HirProgram, HirTypeDef, TypeId};

/// Record on each class definition where its destructor comes from.
///
/// Read off the two things this pass has just settled: which functions are
/// destructors, and which classes it synthesised one for
/// ([`HirProgram::synth_dtor_classes`]). A class with a destructor outside that
/// set wrote its own — an arbitrary body the owned-graph promotion must never
/// elide, which is the whole point of telling the two apart.
///
/// A no-op for a type that carries no [`axle_hir::ClassFacts`]: an `exception`
/// is a distinct circuit whose definition has no facts slot, so its destructor
/// stays known through the registry alone.
pub(super) fn stamp_dtor_origins(program: &mut HirProgram) {
    let synthesised = program.synth_dtor_classes.clone();
    let origins: Vec<(TypeId, DtorOrigin)> = program
        .functions
        .iter()
        .filter_map(|f| match f.kind {
            HirFunctionKind::Destructor { class, .. } => Some((
                class,
                if synthesised.contains(&class) {
                    DtorOrigin::Synthesised(f.id)
                } else {
                    DtorOrigin::UserWritten(f.id)
                },
            )),
            _ => None,
        })
        .collect();
    for (class, origin) in origins {
        if let Some(facts) = program
            .types_def_mut(class)
            .and_then(|d| d.class_facts_mut())
        {
            facts.dtor = origin;
        }
    }
    stamp_finalization(program);
}

/// Fold each class's own [`DtorOrigin`] with its base chain's into the
/// [`Finalization`] a tier decision reads.
///
/// # Why the chain has to be walked
///
/// [`DtorOrigin`] answers about one function. A `class B : A` where `B` owns a
/// field and `A` wrote a `drop()` gets a **synthesised** destructor of its own
/// — its tail invokes `A::__dtor`, so `B`'s teardown runs user code while its
/// own origin says `Synthesised`. Reading the origin alone and calling that
/// inert is how a bulk-reclaiming tier would skip the user's `drop()` at the
/// moment it recycles the chunk.
///
/// So the verdict folds up the chain with [`Finalization::join`], which keeps
/// the least inert answer any level supplies.
///
/// # What an unwalkable chain answers
///
/// A `base` link that does not resolve, or a chain deeper than
/// [`MAX_INHERITANCE_DEPTH`](axle_common::limits::MAX_INHERITANCE_DEPTH),
/// stops the walk at [`Finalization::UserEffecting`] rather than at what it had
/// accumulated. The bound exists for a cycle a malformed program could carry,
/// and a cycle is precisely the case where the accumulated answer is a claim
/// about a chain nobody finished reading.
fn stamp_finalization(program: &mut HirProgram) {
    let own: HashMap<TypeId, Finalization> = program
        .types
        .iter()
        .filter_map(|(tid, def)| {
            let facts = def.class_facts()?;
            Some((
                *tid,
                match facts.dtor {
                    DtorOrigin::None => Finalization::Trivial,
                    DtorOrigin::Synthesised(_) => Finalization::FieldRelease,
                    DtorOrigin::UserWritten(_) => Finalization::UserEffecting,
                },
            ))
        })
        .collect();
    let bases: HashMap<TypeId, Option<TypeId>> = program
        .types
        .iter()
        .filter_map(|(tid, def)| match def {
            HirTypeDef::Class { base, .. } | HirTypeDef::Exception { base, .. } => {
                Some((*tid, *base))
            }
            _ => None,
        })
        .collect();

    let verdicts: Vec<(TypeId, Finalization)> = own
        .keys()
        .map(|tid| {
            let mut acc = own.get(tid).copied().unwrap_or_default();
            let mut probe = bases.get(tid).copied().flatten();
            let mut walked = 0;
            while let Some(b) = probe {
                walked += 1;
                if walked > limits::MAX_INHERITANCE_DEPTH {
                    acc = Finalization::UserEffecting;
                    break;
                }
                // A base whose facts this build cannot see is an unread level
                // of the chain, not an empty one.
                let Some(base_own) = own.get(&b).copied() else {
                    acc = Finalization::UserEffecting;
                    break;
                };
                acc = acc.join(base_own);
                probe = bases.get(&b).copied().flatten();
            }
            (*tid, acc)
        })
        .collect();

    for (class, verdict) in verdicts {
        if let Some(facts) = program
            .types_def_mut(class)
            .and_then(|d| d.class_facts_mut())
        {
            // Written only when it moves. The schedule observer reports a pass
            // as having changed the program by comparing it before and after,
            // so re-stamping a class with the verdict it already carried makes
            // a pass that decided nothing report that it did — and the answer
            // to "what did this pass buy" stops being readable for every pass
            // at once.
            if facts.finalization != verdict {
                facts.finalization = verdict;
            }
        }
    }
}
