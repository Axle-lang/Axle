//! Building the analysis units — one per function whose body is worth solving,
//! with everything it may assume at entry.
//!
//! Split from the pass entry so its phase sequence stays the pipeline it
//! describes, and the question *which bodies are analysed, and under what
//! assumptions* reads on its own. Two decisions live here and both are about
//! **cost**, never soundness: which tier a function belongs to, and whether
//! seeding a class invariant onto a place can pay for itself.

use std::collections::HashMap;

use axle_hir_core::ids::{ParamId, TypeId};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use super::harvest::Harvest;
use super::nonneg::{self, NonnegPremise};
use crate::hir_analyses::relational::domain::decompose;
use crate::hir_analyses::relational::domain::field_classes::FieldClasses;
use crate::hir_analyses::relational::domain::terms::Place;
use crate::hir_analyses::relational::domain::ty_facts;
use crate::hir_analyses::relational::graph::cfg::Cfg;
use crate::hir_analyses::relational::graph::field_barrier::WriteFacts;
use crate::hir_analyses::relational::interproc::size_ctx::SizeCtx;
use crate::hir_analyses::relational::interproc::whole_program::{SealState, Unit};
use crate::hir_analyses::relational::invariant::place_inv;
use crate::hir_analyses::relational::invariant::{HelperPreconditions, InvEdge};

/// Which tier of the analysis a function belongs to. Split on **cost**, never on
/// soundness: proposing whole-program candidates for the many methods a container
/// instantiation brings pushes a program past the candidate budget, at which
/// point the fixpoint drops every candidate and the caller's own facts fall with
/// them. A container method needs nothing global anyway.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tier {
    /// Takes part in the whole-program greatest fixpoint.
    WholeProgram,
    /// Solved alone, under no assumption — a body reconstructed from a
    /// precompiled generic body.
    Local,
}

impl Tier {
    pub(crate) fn of(f: &HirFunction) -> Self {
        match f.carried_body {
            true => Tier::Local,
            false => Tier::WholeProgram,
        }
    }
}

/// What every unit of one tier is built from: the program-wide tables a CFG
/// build and an entry seed read.
#[derive(Clone, Copy)]
pub(crate) struct UnitSources<'a> {
    pub(crate) size_ctx: &'a SizeCtx<'a>,
    /// The verified class invariants, by class.
    pub(crate) invariants: &'a HashMap<TypeId, Vec<InvEdge>>,
    /// What every call site of a grow helper establishes, by helper.
    pub(crate) helper_preconditions: &'a HelperPreconditions,
    /// The stamped no-write proofs: a call to a callee proven to write and free
    /// nothing cannot rebind a field, so it does not kill the field relations.
    pub(crate) write_facts: WriteFacts<'a>,
    /// What the solved units are read for.
    pub(crate) harvest: Harvest,
}

impl<'a> UnitSources<'a> {
    /// One analysis unit per function of `tier` whose body is worth solving.
    ///
    /// A template body is never emitted, only its monomorphised instances are,
    /// so an elision stamped on it would reach no machine code:
    /// `iter_source_functions` leaves it out.
    pub(crate) fn units(self, program: &HirProgram, tier: Tier) -> Vec<Unit<'a>> {
        program
            .iter_source_functions()
            .filter(|f| Tier::of(f) == tier)
            .filter_map(|f| self.unit_of(program, f))
            .collect()
    }

    /// The unit of `f`: its CFG, built from a clone of the body, its
    /// non-negativity witnesses, and the invariants it may assume at entry.
    /// `None` when the CFG builder refuses the body, or when nothing is read off a
    /// solve of it ([`Harvest::reads_any_of`]).
    ///
    /// The invariants are threaded into the CFG build only for a body that
    /// indexes through a place into one of its fields: a `let v = new C()` then
    /// seeds `C`'s invariant onto `v`'s place-rooted terms, and a later mutation
    /// drops it through the ordinary write and call-barrier kills, so a broken
    /// invariant is never trusted (`relational_placefield_local_reassign_traps`).
    ///
    /// The lower-bound witness is the literal-seed set `index_signedness`
    /// stamped plus the richer fixpoint: the stamped proof demotes any written
    /// local, so alone it misses `let i = 0; i = i + 1` and `h % cap`. Only a
    /// body kept as a unit pays for it.
    fn unit_of(self, program: &HirProgram, f: &HirFunction) -> Option<Unit<'a>> {
        let mut scan = Cfg::new_build(Some(self.size_ctx), f.receiver_param());
        scan.set_write_facts(self.write_facts);
        scan.set_field_classes(FieldClasses::of(program, f));

        let mut inv = self.receiver_invariant(f).to_vec();
        if PlaceFieldIndexing::found_in(f) {
            scan.set_invariants(self.invariants);
            inv.extend(self.parameter_invariants(f));
        }
        inv.extend(self.helper_preconditions.get(&f.id).into_iter().flatten());

        let mut body = f.body.clone();
        scan.walk(&mut body);
        if scan.bailed() || !self.harvest.reads_any_of(&scan) {
            return None;
        }

        Some(Unit {
            fid: f.id,
            name: f.name.clone(),
            scan,
            nonneg: nonneg::proven_nonneg_locals(&f.body, NonnegPremise::BoundedExecution),
            inv,
            param_count: f.params.len(),
            sealed: SealState::default(),
            harvest: self.harvest,
        })
    }

    /// The invariant of `f`'s own class, over `self`-rooted `Field` terms.
    ///
    /// In force only in a function that *has* a receiver: a `static fn` belongs to a
    /// class too, but its first parameter is an ordinary object whose fields are
    /// place-rooted, and seeding the self invariant would hand it `self`'s bounds.
    fn receiver_invariant(self, f: &HirFunction) -> &'a [InvEdge] {
        f.receiver_param()
            .and_then(|_| f.kind.class())
            .and_then(|class| self.invariants.get(&class))
            .map_or(&[], Vec::as_slice)
    }

    /// The class invariant of every other parameter, translated onto the terms
    /// rooted at that parameter.
    ///
    /// `arr.data[i]` then discharges from `arr.count <= arr.data.length` exactly as
    /// `self.data[i]` does. A parameter is a valid instance, since it went through
    /// its class's constructor and methods, so the invariant holds at entry.
    fn parameter_invariants(self, f: &HirFunction) -> Vec<InvEdge> {
        let receiver = f.receiver_param();
        f.params
            .iter()
            .filter(|p| receiver != Some(p.id))
            .filter_map(|p| {
                let class = ty_facts::class_of(&p.ty)?;
                Some((Place::Param(p.id.0), self.invariants.get(&class)?))
            })
            .flat_map(|(place, edges)| {
                edges
                    .iter()
                    .map(move |&edge| place_inv::place_invariant_edge(edge, place))
            })
            .collect()
    }
}

/// Whether a body indexes **through a place into one of its buffer fields**
/// (`v.data[i]`) — the only shape a class invariant instantiated onto that place
/// can discharge. A purely syntactic question, so it is asked before the CFG is
/// built.
///
/// It gates both instantiations, onto a constructed local's place and onto a
/// parameter's, because the edges it withholds are not free: they thicken the
/// state the whole-program fixpoint re-solves every round, and a body that only
/// calls methods on its container (`v.get(i)`) never names `v.data`, so they
/// bound nothing. `dijkstra_heap`'s `main` is the shape.
struct PlaceFieldIndexing {
    receiver: Option<ParamId>,
    found: bool,
}

impl PlaceFieldIndexing {
    fn found_in(f: &HirFunction) -> bool {
        let mut walk = PlaceFieldIndexing {
            receiver: f.receiver_param(),
            found: false,
        };
        walk.visit_block(&f.body);
        walk.found
    }

    /// Whether `e` is `place.field[..]`, `self` left out.
    fn is_place_field_index(&self, e: &HirExpr) -> bool {
        let HirExprKind::Index(index) = &e.kind else {
            return false;
        };
        let HirExprKind::Field(field) = &index.receiver.kind else {
            return false;
        };
        !decompose::is_self(&field.receiver, self.receiver)
    }
}

impl HirVisit for PlaceFieldIndexing {
    fn visit_expr(&mut self, e: &HirExpr) {
        self.found |= self.is_place_field_index(e);
        if !self.found {
            walk_hir_expr(self, e);
        }
    }
}
