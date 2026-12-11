//! Publishing the derived class invariants onto the program.
//!
//! [`invariant`](super::invariant) derives them in the analysis's own term vocabulary, which
//! can name locals, parameters and arbitrary places. What a *class* invariant may
//! say is much narrower — a relation among the class's own fields — so the
//! published [`HirClassInvariant`] cannot express anything else. Translating here,
//! at the boundary, is what keeps that guarantee a property of the type rather
//! than a convention a later writer has to remember.

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirClassInvariant, HirFieldTerm, HirProgram};

use super::{class_invariants, HelperPreconditions, InvEdge};
use crate::hir_analyses::relational::container::grow::GrowHelper;
use crate::hir_analyses::relational::domain::terms::Term;
use crate::hir_analyses::relational::methods::MethodTable;

/// Derive every class's verified invariant, **publish it on the program**
/// ([`axle_hir::program::HirProgram::class_invariants`]), and return it in the analysis's
/// own term vocabulary for [`super::consume`] to seed
/// a method's bounds-elision dataflow with.
///
/// The published form is the narrower [`HirClassInvariant`] — field indices and
/// a bound, nothing that could name a local or a node. That is the whole of what
/// a class invariant can say, and keeping the published type unable to express
/// more is what stops a later writer from parking something else there.
pub(crate) fn publish_class_invariants(
    program: &mut HirProgram,
    helpers: &HashMap<axle_hir_core::ids::FunctionId, GrowHelper>,
    table: &MethodTable,
) -> (HashMap<TypeId, Vec<InvEdge>>, HelperPreconditions) {
    let (derived, preconditions) = class_invariants(program, helpers, table);
    let mut published: HashMap<TypeId, Vec<HirClassInvariant>> = HashMap::new();
    for (&class, edges) in &derived {
        let kept: Vec<HirClassInvariant> = edges.iter().filter_map(|&e| to_hir(e)).collect();
        if !kept.is_empty() {
            published.insert(class, kept);
        }
    }
    program.set_class_invariants(published);
    program.mark_analysis_ran(|ran| &mut ran.class_invariants);
    (derived, preconditions)
}

/// An [`InvEdge`] as the published [`HirClassInvariant`], or `None` when either
/// side is a term a class invariant cannot carry.
///
/// Not an error path — `field_edges` already restricts itself to self-rooted
/// terms — but a total function rather than a panicking one, so a future term
/// added to the analysis vocabulary is silently *dropped* from the published set
/// instead of being mis-encoded. Dropping costs an elision; mis-encoding would
/// cost a bounds check.
fn to_hir(edge: InvEdge) -> Option<HirClassInvariant> {
    fn term(t: Term) -> Option<HirFieldTerm> {
        match t {
            Term::Zero => Some(HirFieldTerm::Zero),
            Term::Field(i) => Some(HirFieldTerm::Field(i)),
            Term::FieldLen(i) => Some(HirFieldTerm::FieldLen(i)),
            Term::Local(_)
            | Term::Param(_)
            | Term::Len(_)
            | Term::ContainerSize(_)
            | Term::PlaceField(_, _)
            | Term::PlaceFieldLen(_, _) => None,
        }
    }
    let (hi, lo, bound) = edge;
    Some(HirClassInvariant {
        hi: term(hi)?,
        lo: term(lo)?,
        bound,
    })
}
