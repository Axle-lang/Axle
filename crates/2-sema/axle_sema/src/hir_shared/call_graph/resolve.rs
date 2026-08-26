//! The one resolution of a call site to the body it enters.
//!
//! Entry: a [`HirProgram`] plus a [`CtorIndex`] built from it. Exit: a total
//! [`CallEdge`] per target, and per allocation node that runs a constructor.
//!
//! Every interprocedural pass calls into here from inside its own body walk,
//! so the resolution costs no extra traversal and exists in one copy. The
//! three facts it settles are the three that were being re-derived: the
//! positional `Function` / `Method` lookup, the class → constructor name
//! index, and the fact that a `new T(...)` carries a constructor edge the
//! expression walk sees as an allocation rather than a call.

use std::collections::HashMap;

use axle_hir::{FunctionId, HirCallTarget, HirExpr, HirProgram, TypeId};

use super::edge::CallEdge;

/// `FunctionId` → its position in `program.functions`, built once.
///
/// `push_function` mints ids densely, so the id **is** the index today. Every
/// table built by enumerating that vector is addressed by position and every
/// resolution answers with an id, so the two meet at each seam between them —
/// and agree only by a property nothing enforces. A mismatch costs no panic:
/// both numbers are in range, so a lookup lands on another function's row and
/// answers confidently about the wrong body.
#[derive(Debug)]
pub(crate) struct FunctionIndex {
    at: HashMap<FunctionId, usize>,
}

impl FunctionIndex {
    /// Index every function of the program.
    pub(crate) fn new(program: &HirProgram) -> Self {
        Self {
            at: program
                .functions
                .iter()
                .enumerate()
                .map(|(i, f)| (f.id, i))
                .collect(),
        }
    }

    /// The position of `fid`, or `None` for an id this program does not hold.
    ///
    /// Propagated, never defaulted: a caller that cannot situate a callee has
    /// learned something, and each loses a different thing by dropping it.
    pub(crate) fn of(&self, fid: FunctionId) -> Option<usize> {
        self.at.get(&fid).copied()
    }
}

/// Class `TypeId` → its constructor's `FunctionId`, built once.
///
/// Wraps [`HirProgram::ctor_fid_by_class`] so a consumer holds the index as a
/// named value with the miss classification attached, rather than a bare map
/// each pass re-interprets. Build it once per pass run and hand it to every
/// [`resolve_target`] / [`resolve_alloc`] call: the map costs O(F + T) and
/// building it per call site would be O(F · sites).
#[derive(Debug)]
pub(crate) struct CtorIndex {
    by_class: HashMap<TypeId, FunctionId>,
}

impl CtorIndex {
    /// Index every class' constructor.
    pub(crate) fn build(program: &HirProgram) -> Self {
        Self {
            by_class: program.ctor_fid_by_class(),
        }
    }

    /// The constructor of `class`, when one is registered by name.
    pub(crate) fn get(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }

    /// The constructor edge of `class` — resolved, or a miss carrying whether
    /// the class is a stdlib handle (see [`CallEdge::UnresolvedCtor`]).
    pub(crate) fn edge(&self, program: &HirProgram, class: TypeId) -> CallEdge {
        match self.get(class) {
            Some(fid) => CallEdge::Ctor(fid),
            None => CallEdge::UnresolvedCtor {
                class,
                stdlib_handle: program.stdlib_handle_classes.contains(&class),
            },
        }
    }
}

/// Classify one call target.
///
/// Exhaustive over [`HirCallTarget`], so a new target kind must be classified
/// here — in the one place — rather than falling into a consumer's default,
/// which is how a target reaches five passes with five different verdicts.
pub(crate) fn resolve_target(
    program: &HirProgram,
    ctors: &CtorIndex,
    target: &HirCallTarget,
) -> CallEdge {
    match target {
        HirCallTarget::Function(_) | HirCallTarget::Method { .. } => {
            match program.resolve_call_fid(target) {
                Some(fid) => CallEdge::Body(fid),
                None => CallEdge::UnresolvedBody,
            }
        }
        HirCallTarget::Constructor(class) => ctors.edge(program, *class),
        HirCallTarget::TraitMethod {
            trait_id,
            method_index,
        } => CallEdge::TraitSlot {
            trait_id: *trait_id,
            method_index: *method_index,
        },
        HirCallTarget::Indirect(_) | HirCallTarget::Import(_) => CallEdge::Opaque,
        HirCallTarget::Builtin(_) | HirCallTarget::VectorBuiltin { .. } => CallEdge::Intrinsic,
    }
}

/// The constructor edge an allocation expression carries, if it is one.
///
/// `new T(args)` lowers to `HeapAlloc` / `StackAlloc` / `SharedAlloc` /
/// `ArenaAlloc`, never to a `HirCallTarget::Constructor`, so a walk that only
/// inspects `Call` nodes misses the ctor body entirely. The alloc-variant set
/// lives once in [`HirExpr::allocation_ctor_type`], in lock-step with
/// `alloc_tier`, so a new allocation kind cannot silently drop the edge.
pub(crate) fn resolve_alloc(
    program: &HirProgram,
    ctors: &CtorIndex,
    expr: &HirExpr,
) -> Option<CallEdge> {
    expr.allocation_ctor_type()
        .map(|class| ctors.edge(program, class))
}

/// The argument-position shift a constructor edge applies.
///
/// A constructor's parameter 0 is the implicit receiver, and an allocation
/// node's `args` are the value arguments only — so the caller's argument `i`
/// lands on the callee's parameter `i + 1`. An explicit `Call` carries its
/// receiver in `args` already and shifts by 0.
///
/// Named here rather than spelled at its call site because an off-by-one
/// attributes a store to the wrong parameter, and the fix then has to be found
/// twice — `param_store_away` reads it for the allocation edge, and any pass
/// that later resolves one will need the same shift for the same reason.
pub(crate) const ALLOC_SELF_OFFSET: usize = 1;
