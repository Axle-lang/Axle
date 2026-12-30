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
//! the caller passes the classes [`super::run`] synthesised one for. Exit: every
//! facts-carrying class has both fields written, and they agree — a class whose
//! `dtor` is [`DtorOrigin::None`] and whose chain reaches no destructor is
//! [`Finalization::Trivial`].
//!
//! Split from [`super`] because it answers a different question from body
//! synthesis: that builds functions, this classifies them.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::{DtorOrigin, Finalization};

use axle_hir::program::{HirProgram, HirTypeDef};

/// Record on each class definition where its destructor comes from.
///
/// `synthesised` names the classes [`super::run`] appended a destructor for
/// this build; a class with a destructor outside it wrote its own — an
/// arbitrary body the owned-graph promotion must never elide, which is the
/// whole point of telling the two apart.
///
/// A no-op for a type that carries no [`axle_hir::program::ClassFacts`]: an `exception`
/// is a distinct circuit whose definition has no facts slot, so its destructor
/// stays known through the registry alone.
pub(super) fn stamp_dtor_origins(program: &mut HirProgram, synthesised: &HashSet<TypeId>) {
    let origins: Vec<(TypeId, DtorOrigin)> = program
        .functions
        .iter()
        .filter_map(|f| {
            let class = f.kind.destructor_class()?;
            let origin = if synthesised.contains(&class) {
                DtorOrigin::Synthesised(f.id)
            } else {
                DtorOrigin::UserWritten(f.id)
            };
            Some((class, origin))
        })
        .collect();
    for (class, origin) in origins {
        if let Some(facts) = program
            .types_def_mut(class)
            .and_then(|d| d.class_facts_mut())
        {
            facts.set_dtor(origin);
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

    let chain = TeardownChain {
        own: &own,
        bases: &bases,
    };
    let verdicts: Vec<(TypeId, Finalization)> =
        own.keys().map(|class| (*class, chain.of(*class))).collect();

    for (class, verdict) in verdicts {
        if let Some(facts) = program
            .types_def_mut(class)
            .and_then(|d| d.class_facts_mut())
        {
            // Written only when it moves. The schedule observer reports a pass
            // as having changed the program by comparing it before and after,
            // so re-stamping a class with the verdict it already carried makes
            // a pass that decided nothing report that it did — and "what did
            // this pass buy" stops being readable for every pass at once.
            if facts.finalization != verdict {
                facts.set_finalization(verdict);
            }
        }
    }
}

/// What each class runs at its teardown by itself, and the class it extends.
struct TeardownChain<'a> {
    own: &'a HashMap<TypeId, Finalization>,
    bases: &'a HashMap<TypeId, Option<TypeId>>,
}

impl TeardownChain<'_> {
    /// What tearing an instance of `class` down runs, its bases included.
    ///
    /// A base whose facts this build cannot see is an unread level of the chain, not an
    /// empty one: like a chain too long to follow, it may run anything.
    fn of(&self, class: TypeId) -> Finalization {
        let mut runs = Finalization::default();
        let mut level = Some(class);
        for _ in 0..=limits::MAX_INHERITANCE_DEPTH {
            let Some(current) = level else {
                return runs;
            };
            let Some(own) = self.own.get(&current) else {
                return Finalization::UserEffecting;
            };
            runs = runs.join(*own);
            level = self.bases.get(&current).copied().flatten();
        }
        match level {
            None => runs,
            Some(_) => Finalization::UserEffecting,
        }
    }
}
