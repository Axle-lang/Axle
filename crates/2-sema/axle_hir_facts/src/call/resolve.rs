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

use std::collections::{HashMap, HashSet};

use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmtKind, TypeId, TypeIndices,
};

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
pub struct FunctionIndex {
    at: HashMap<FunctionId, usize>,
}

impl FunctionIndex {
    /// Index every function of the program.
    pub fn new(program: &HirProgram) -> Self {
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
    pub fn of(&self, fid: FunctionId) -> Option<usize> {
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
pub struct CtorIndex {
    by_class: HashMap<TypeId, FunctionId>,
    /// The handle classes whose synthesised `_new` declares `throws`.
    ///
    /// Read off the ctor the synthesising pass nominated in
    /// [`axle_hir::ClassFacts::handle_ctor`], the only entry that says which
    /// of a handle class's methods is its constructor. The miss on
    /// `by_class` is structural for these classes (the ctor is registered
    /// under its mangled symbol, not `ctor_of`), so the error set has to be
    /// carried on the miss itself or every consumer would re-read it.
    handle_ctor_throws: HashSet<TypeId>,
}

impl CtorIndex {
    /// Index every class' constructor.
    pub fn build(program: &HirProgram) -> Self {
        Self::build_with(program, &FunctionIndex::new(program))
    }

    /// [`Self::build`] for a caller that already holds the program's
    /// [`FunctionIndex`], so the graph build does not index the function
    /// table twice.
    pub fn build_with(program: &HirProgram, functions: &FunctionIndex) -> Self {
        // Every miss goes **into** the set, and there are two of them: a class
        // that nominates no ctor at all (`abandon_dispatch` clears the
        // nomination on a metadata drift, and leaves the class on the handle
        // circuit), and one whose nomination cannot be situated in the
        // function table. Both say the same thing — the error set could not be
        // read — and reading "no error set" out of either is the one direction
        // that swallows an exception at every `new C(...)`. The scan is keyed
        // on handle-class membership rather than on the nomination, so the
        // absent nomination is a miss here instead of falling out of the walk.
        let handle_ctor_throws = program
            .stdlib_handle_classes
            .iter()
            .copied()
            .filter(|class| {
                let nominated = program
                    .types
                    .get(class.0 as usize)
                    .and_then(|(_, def)| def.class_facts())
                    .and_then(|facts| facts.handle_ctor);
                let Some(fid) = nominated else {
                    return true;
                };
                functions
                    .of(fid)
                    .and_then(|at| program.functions.get(at))
                    .is_none_or(|f| !f.throws.is_empty())
            })
            .collect();
        Self {
            by_class: program.ctor_fid_by_class(),
            handle_ctor_throws,
        }
    }

    /// The constructor of `class`, when one is registered by name.
    pub fn get(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }

    /// The constructor edge of `class` — resolved, or a miss carrying whether
    /// the class is a stdlib handle and whether that handle's `_new` declares
    /// `throws` (see [`CallEdge::UnresolvedCtor`]).
    pub(crate) fn edge(&self, program: &HirProgram, class: TypeId) -> CallEdge {
        match self.get(class) {
            Some(fid) => CallEdge::Ctor(fid),
            None => {
                let stdlib_handle = program.stdlib_handle_classes.contains(&class);
                CallEdge::UnresolvedCtor {
                    class,
                    stdlib_handle,
                    // Derived here, not read from a distant invariant: only a
                    // handle class nominates a `handle_ctor` to read the set
                    // from, and this line is what makes the field's doc true.
                    handle_ctor_throws: stdlib_handle && self.handle_ctor_throws.contains(&class),
                }
            }
        }
    }
}

/// Class `TypeId` → its destructor's `FunctionId`, built once.
///
/// The destructor a compiler-inserted teardown runs is named by the class, not
/// by a call site, so a reader of call sites alone never sees the body.
#[derive(Debug)]
pub struct DtorIndex {
    by_class: HashMap<TypeId, FunctionId>,
}

impl DtorIndex {
    /// Index every class' destructor, through the one registry the program
    /// resolves them by.
    pub fn build(program: &HirProgram) -> Self {
        Self {
            by_class: TypeIndices::compute(program).destructors,
        }
    }

    /// The destructor of `class`, when one is registered.
    pub fn get(&self, class: TypeId) -> Option<FunctionId> {
        self.by_class.get(&class).copied()
    }
}

/// The body a compiler-inserted teardown statement runs on the frame that
/// executes it: the class destructor of a stack or owned object, or the
/// handle class's native release. `None` for a statement that runs no
/// user-visible body.
pub fn resolve_cleanup_stmt(dtors: &DtorIndex, kind: &HirStmtKind) -> Option<FunctionId> {
    if let HirStmtKind::StackDtor { class, .. }
    | HirStmtKind::DropOwnedObject {
        class_id: Some(class),
        ..
    } = kind
    {
        return dtors.get(*class);
    }
    if let HirStmtKind::CloseStdlibHandle { teardown, .. } = kind {
        return Some(*teardown);
    }
    None
}

/// The destructor a compiler-inserted `Shared<T>` release runs when it drops
/// the last reference — over-approximated to every release, since whether it
/// is the last is decided at run time.
pub fn resolve_cleanup_expr(dtors: &DtorIndex, kind: &HirExprKind) -> Option<FunctionId> {
    if let HirExprKind::RefcountDec {
        class_id: Some(class),
        ..
    } = kind
    {
        return dtors.get(*class);
    }
    None
}

/// Classify one call target.
///
/// Exhaustive over [`HirCallTarget`], so a new target kind must be classified
/// here — in the one place — rather than falling into a consumer's default,
/// which is how a target reaches five passes with five different verdicts.
pub fn resolve_target(program: &HirProgram, ctors: &CtorIndex, target: &HirCallTarget) -> CallEdge {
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
    // The constructor sema resolved for this site, when it stamped one: a class
    // may declare several, and the edge must reach the one the site runs —
    // resolving by class would reach the first, missing a throwing constructor
    // behind it. A class with no constructor of its own carries no stamp, and
    // falls back to the class-level (ancestor) edge.
    if let Some(fid) = expr.allocation_ctor_fid() {
        return Some(CallEdge::Body(fid));
    }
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
/// twice — `param::store_away` reads it for the allocation edge, and any pass
/// that later resolves one will need the same shift for the same reason.
pub(crate) const ALLOC_SELF_OFFSET: usize = 1;
