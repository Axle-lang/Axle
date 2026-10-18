//! Loop bounds-check hoisting — replace the per-iteration guards of a counted
//! loop nest's array accesses with one precheck per access group, before the
//! nest.
//!
//! The third bounds-elision analysis, beside [`super::range`] and
//! [`super::bounds_dom`]: it targets loops whose bound is a runtime value. Each
//! guarded access's index is read as a canonical recurrence over the nest's
//! counters, cursors and derived locals
//! ([`axle_hir_facts::loops::canon`]); accesses to one array that differ by a
//! literal form a group; a group's span over the nest is checked once in the
//! preheader ([`axle_hir::HirBoundsPrecheck`], transcribed by codegen) and its
//! guards are flipped to `Elided`.
//!
//! # Soundness
//!
//! A wrong hoist is an out-of-bounds access with the trap gone; a precheck
//! stricter than the guards is a trap the program never had. A group is
//! prechecked only when every obligation holds:
//!
//!   * **The loop is counted and its induction exact** — no wrap before the
//!     limit, a `while` comparing in the induction's own type
//!     ([`nest::induction_exact`]).
//!   * **The window comes from accesses that run on every iteration** — and
//!     the body cannot be left early ([`unconditional`]).
//!   * **One signed width, or none** — the kernel's wrap argument then makes
//!     every elided index the checked one, and a failing precheck a trap the
//!     loop would have hit ([`groups`], `axle_sema_kernel::induction::span`).
//!   * **Every value the precheck reads holds for the whole nest** — the
//!     bounds, the array's length, each place the index reads: no place the
//!     region writes, none declared inside, no field reached through a shared
//!     object ([`keys::field_base`]).
//!   * **Nothing in the region can move an array** — no user call, release,
//!     destructor, suspension or `synchronized` block ([`scan::BodyScan`]).
//!
//! A call is exempt only on a stamp: a pure builtin / SIMD call, or a callee
//! whose purity is a read-shaped `MemoryEffect` **and** `no_free` — the array's
//! length moves only through a write or a free. The callee is the function the
//! target names: a free function, or a method (class dispatch is static, so a
//! `Method` target is one body). Anything else, `Unknown` included, keeps its
//! guards ([`scan::BodyScan::call_can_move_an_array`]).
//!
//! An unsynchronised concurrent mutation of a shared array is a data race with
//! or without the guard. Like its siblings the pass only ever writes `Elided`.

mod base;
mod bound_invariance;
mod exactness;
mod groups;
mod keys;
mod nest;
mod scan;
mod sites;
mod unconditional;
mod verdict;
mod writes;

use std::collections::{HashMap, HashSet};

use axle_hir::decision::Blocker;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt_mut, HirVisit, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirProgram, HirStmt, HirType, LocalId,
    MethodId, NodeIdAllocator, TypeId,
};

use axle_hir_facts::place::addr_taken::{self, AddressTaken};

use crate::hir_analyses::index_signedness::compute_nonneg_locals;
use bound_invariance::bound_is_invariant;
use nest::{LoopRef, Nest, NestEnv};
use scan::{scan_region, RegionFacts};
use sites::SiteEnv;
use verdict::loop_declined;

pub(crate) use groups::width_of;
/// Re-exported so [`crate::hir_passes::loops::auto_vectorize`] asks
/// non-negativity of the same reader rather than a second inline `n >= 0`.
pub(crate) use keys::nonneg_literal;

/// Stamp loop bounds prechecks across every source body
/// ([`axle_hir::HirFunction::is_source_body`]).
///
/// The template skip is load-bearing for soundness AND for the stdlib
/// optimisation: a generic template compiled at stdlib-build time is stored as a
/// class's carried `generic_body`; hoisting it there would flip its `arr[i]`
/// guard to `Elided` while the precheck (stamped on the loop, not the `Index`)
/// does not round-trip through the generic-body clone — leaving each instance
/// with an elided guard and no trap. Skipping the template keeps the carried
/// body `Checked`; the concrete **instance** (a carried body with
/// `is_template_body == false`) is then hoisted here, at use time, where its
/// precheck references the instance's own locals and is emitted straight to
/// codegen. So the stdlib collections DO get the elision — just on the instance,
/// never the template.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = ProgramFacts {
        pure: write_free_callees(program),
        methods: program.method_functions().collect(),
        families: writes::ClassFamilies::of(program),
    };
    // `groups::hoist` splices cloned bounds, bases and receivers into the
    // prechecks; it re-stamps them from this allocator to keep node ids unique
    // program-wide (I-SEMA-5).
    let mut ids = program.take_node_id_allocator();
    for function in program.iter_source_functions_mut() {
        let addr = addr_taken::collect(&function.body);
        let local_types: HashMap<LocalId, &HirType> = function
            .locals
            .iter()
            .map(|local| (local.id, &local.ty))
            .collect();
        // Read off the whole body: a loop's induction is bound by its header,
        // outside the loop body a covered index sits in.
        let nonneg = compute_nonneg_locals(&function.body);
        let mut hoister = Hoister {
            ids: &mut ids,
            program: &facts,
            addr: &addr,
            local_types: &local_types,
            nonneg: &nonneg,
        };
        hoister.visit_block(&mut function.body);
    }
    program.restore_node_id_allocator(ids);
}

/// What the hoist reads off the whole program, once, before any body is
/// rewritten.
#[derive(Default)]
pub(in crate::hir_analyses) struct ProgramFacts {
    /// See [`write_free_callees`].
    pure: HashSet<FunctionId>,
    /// The function each `(class, method)` pair names. Dispatch on a class is
    /// static (there is no vtable), so a `Method` target is one function.
    methods: HashMap<(TypeId, MethodId), FunctionId>,
    /// The class each field store is recorded against ([`writes`]).
    families: writes::ClassFamilies,
}

impl ProgramFacts {
    /// The one function a call target names, or `None` for a target that
    /// dispatches at run time or names no body.
    fn callee_of(&self, target: &HirCallTarget) -> Option<FunctionId> {
        target.named_function(|class, method| self.methods.get(&(class, method)).copied())
    }
}

/// The callees that neither write memory
/// ([`MemoryEffect::writes_nothing`](axle_hir::analysis::MemoryEffect::writes_nothing))
/// nor free: a call to one has no path to move a hoisted array. If the
/// optional `nofree` pass did not run, fewer callees pass, never a wrong one.
fn write_free_callees(program: &HirProgram) -> HashSet<FunctionId> {
    program
        .purity
        .iter()
        .filter(|(_, info)| info.no_free && info.memory_effect.writes_nothing())
        .map(|(id, _)| *id)
        .collect()
}

/// Walks each body; at every counted loop attempts the hoist, then descends so
/// nested loops are handled too — an access an enclosing nest already covered
/// is `Elided` by then and is no site of the inner one.
struct Hoister<'a> {
    ids: &'a mut NodeIdAllocator,
    program: &'a ProgramFacts,
    addr: &'a AddressTaken,
    local_types: &'a HashMap<LocalId, &'a HirType>,
    /// The locals `≥ 0` everywhere in the function, the operand signs a covered
    /// index's overflow claim rests on.
    nonneg: &'a HashSet<LocalId>,
}

impl HirVisitMut for Hoister<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let Some(mut looped) = stmt.kind.as_loop_mut() {
            let hoist = LoopRef::of(looped.as_loop()).and_then(|l| self.plan(l));
            if let (Some(hoist), (body, Some(prechecks))) = (hoist, looped.body_and_prechecks()) {
                groups::flip(body, &hoist.covered, self.nonneg);
                prechecks.extend(hoist.prechecks);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

impl Hoister<'_> {
    /// The hoist of the nest rooted at `looped`, or `None` when the loop is not
    /// counted, or its region disqualifies it.
    fn plan(&mut self, looped: LoopRef<'_>) -> Option<groups::Hoist> {
        let shape = looped.shape(self.addr)?;
        let header = looped.header();
        let region = scan_region(looped.body(), &header, self.program);
        if let Some(relocator) = region.relocator {
            loop_declined(shape.limit, Blocker::LoopContainsCall, relocator);
            return None;
        }
        let RegionFacts {
            mutated, declared, ..
        } = &region;
        let invariant = |e: &HirExpr| bound_is_invariant(e, mutated) && !reads_any(e, declared);
        if !invariant(shape.limit) {
            loop_declined(
                shape.limit,
                Blocker::BoundNotLoopInvariant,
                "the body writes a place the loop bound reads",
            );
            return None;
        }
        let env = NestEnv {
            addr: self.addr,
            local_types: self.local_types,
            invariant: &invariant,
        };
        let nest = Nest::of(looped, shape, &env)?;
        let sites = sites::collect(
            &nest,
            &SiteEnv {
                mutated,
                declared,
                invariant: &invariant,
            },
        );
        Some(groups::hoist(&nest, &sites, self.ids))
    }
}

/// Whether `e` reads any of `locals` — a value that does not exist at the
/// preheader when the region declares it.
fn reads_any(e: &HirExpr, locals: &HashSet<LocalId>) -> bool {
    let mut reads = Reads {
        locals,
        found: false,
    };
    reads.visit_expr(e);
    reads.found
}

struct Reads<'a> {
    locals: &'a HashSet<LocalId>,
    found: bool,
}

impl HirVisit for Reads<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if matches!(&expr.kind, HirExprKind::Local(id) if self.locals.contains(id)) {
            self.found = true;
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_hir::analysis::{MemoryEffect, PurityInfo};

    use super::*;

    /// A read-only effect is not evidence the body cannot free.
    #[test]
    fn test_write_free_callees_excludes_a_read_only_callee_not_proven_free() {
        let mut program = HirProgram::new();
        let unproven_free = PurityInfo {
            memory_effect: MemoryEffect::ReadOnly,
            no_free: false,
            no_sync: false,
        };
        program.purity.insert(FunctionId::new(7), unproven_free);
        let proven_free = PurityInfo {
            memory_effect: MemoryEffect::ArgMemRead,
            no_free: true,
            no_sync: false,
        };
        program.purity.insert(FunctionId::new(9), proven_free);

        let pure = write_free_callees(&program);

        assert!(!pure.contains(&FunctionId::new(7)));
        assert!(pure.contains(&FunctionId::new(9)));
    }
}
