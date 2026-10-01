//! Recognising a hand-written `realloc` — an allocation that supersedes a
//! buffer whose contents are copied into it and which is then released. A
//! growable container grows by hand: bind the old buffer, allocate a bigger
//! one, copy the live prefix across, free the old. That is `realloc` spelled
//! out over four statements, and nothing in the HIR says so — each piece reads
//! as an unrelated allocation, loop and free.
//!
//! Entry: `run`, the whole program, a rewriting pass in the analyses schedule
//! after `alloc_routing` and `template_body`. Exit: the allocation stamped with
//! `supersedes`, the copy and the free deleted, and the program's
//! `has_buffer_realloc` raised.
//!
//! The pattern detail lives in `recognise` (the shape) and `places` (the place
//! holding the buffer).
//!
//! # The two spellings of the idiom
//!
//! Stamping the relationship makes the *pair* the fact — this allocation
//! replaces that buffer — because codegen then hands both to `realloc` and the
//! copy disappears rather than merely getting cheaper. Two directions re-point
//! the place, recognised separately because what can observe the old buffer
//! differs:
//!
//! ```text
//! let old = place; place = malloc(n); copy(place <- old); free_array(old)
//! ```
//!
//! Here the allocation itself re-points the place, so the old buffer survives
//! only in `old`; scanning the block for every other mention of that local is
//! then a complete proof that nothing reads it after the rewrite — a local is
//! not reachable from a callee, so a statement that does not name it cannot
//! observe it.
//!
//! ```text
//! let tmp = malloc(n); copy(tmp <- place); free_array(place); place = tmp
//! ```
//!
//! Here the new buffer is bound to a temp and the place is published
//! afterwards, so the old buffer lives in the place itself — which any callee
//! reaching the receiver can read. The span between the allocation and the
//! store is therefore required to be inert, not merely unmentioned.
//!
//! # What the stamp asserts
//!
//! [`HirReallocSource`] carries the buffer being replaced (`old`), the element
//! count the deleted copy preserved (`preserved`) and whether that copy's
//! accesses were proven in bounds or guarded (`copy_bounds: CopyBounds`). A
//! `Proven` copy needs nothing more: `realloc` keeps `min(old, new)` bytes on
//! its own, so the count is the witness for dropping it. A `Checked` copy keeps
//! its guard, as one comparison in front of the `realloc` — a count past either
//! length aborts exactly where the loop would have.
//!
//! The deletion is **conditional on the stamp landing**. Both halves address
//! the same statement, so a mismatch is unreachable — but if it ever became
//! reachable, deleting the copy and the free without recording who refills the
//! buffer is precisely the silent miscompile this pass must never produce.
//! Leaving the statements alone costs the optimisation and nothing else.
//!
//! # Which compilation may rewrite a body
//!
//! A native shim has no body; an async body is a state machine whose statement
//! order no longer matches the source path; an un-instantiated template body
//! answers every gate off `TypeParam` and is never emitted. In a stdlib build
//! the destructive rewrite is admissible only for a body lowered *only* here —
//! [`body_stays_in_this_compilation`] admits a method of a concrete class,
//! carried onward as bitcode alone, and refuses a generic class's method, a
//! generic function, a trait method and a free function, some because they
//! travel and the rest because a refusal costs one copy.
//!
//! # The hazard this creates
//!
//! Recorded by the pass that creates it: a stamped allocation rewrites a live
//! `[ capacity | length ]` header in place, which is the one thing that makes
//! a length load non-invariant — see [`HirProgram::has_buffer_realloc`].

use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    HirBlock, HirExprKind, HirFunction, HirMallocArray, HirProgram, HirReallocSource, HirStmt,
    HirStmtKind, HirTypeDef,
};

use crate::hir_passes::idioms::realloc_idiom::recognise::{find, Plan};

mod places;
mod recognise;
#[cfg(test)]
mod tests;

/// Rewrite every recognised allocation / copy / free into one stamped
/// allocation.
pub(crate) fn run(program: &mut HirProgram) {
    // Decided before the mutable walk: the verdict reads the type table, which
    // the walk holds borrowed.
    let rewritable: Vec<bool> = program
        .functions
        .iter()
        .map(|f| may_rewrite(program, f))
        .collect();
    let mut grew = false;
    for (f, allowed) in program.functions.iter_mut().zip(rewritable) {
        if allowed {
            grew |= rewrite_block(&mut f.body);
        }
    }
    // Recorded by the pass that creates the hazard: a stamped allocation
    // rewrites a live `[ capacity | length ]` header in place, which is the one
    // thing that makes a length load non-invariant.
    program.has_buffer_realloc |= grew;
    program.analyses_run.realloc_idiom = true;
}

/// Whether this body may be rewritten in this compilation.
///
/// The first refusal is [`HirFunction::is_source_body`]; on top of it a stdlib
/// build rewrites only a body that stays in this compilation (module docs).
fn may_rewrite(program: &HirProgram, f: &HirFunction) -> bool {
    if !f.is_source_body() {
        return false;
    }
    !program.is_stdlib_build || body_stays_in_this_compilation(program, f)
}

/// Whether this stdlib-build body is lowered *only* here — the proof that the
/// destructive rewrite cannot reach a compilation that expects the shape whole
/// (module docs). A method of a concrete class is carried onward as bitcode
/// alone, so it is the one body this returns `true` for; a generic class's
/// method, a generic function, a trait method and a free function are all
/// refused, some because they travel and the rest because a refusal costs one
/// copy.
fn body_stays_in_this_compilation(program: &HirProgram, f: &HirFunction) -> bool {
    if !f.type_params.is_empty() {
        return false;
    }
    let Some(class) = f.kind.class() else {
        return false;
    };
    matches!(
        program.type_def(class),
        HirTypeDef::Class { type_params, .. } if type_params.is_empty()
    )
}

/// Recognise the idiom in `block` and in every block nested under it.
///
/// Descent is the visitor's, not this pass's: a statement kind added later that
/// carries a block is reached because `walk_hir_block_mut` reaches it, so the
/// recogniser cannot quietly stop seeing part of a body. The rewrite runs on the
/// enclosing block *before* the walk descends, which is the order that matters —
/// [`find`] reads a flat statement list, and a nested block is a separate one.
///
/// Answers whether any stamp landed, so the caller can record that this program
/// contains a grow — see [`HirProgram::has_buffer_realloc`].
fn rewrite_block(block: &mut HirBlock) -> bool {
    let mut folder = Folder { stamped: false };
    folder.visit_block(block);
    folder.stamped
}

/// The rewrite, as a visitor whose only hook is the block itself.
struct Folder {
    /// Whether any allocation in this body was stamped.
    stamped: bool,
}

impl HirVisitMut for Folder {
    fn visit_block(&mut self, block: &mut HirBlock) {
        if let Some(plan) = find(block) {
            self.stamped |= apply(block, plan);
        }
        walk_hir_block_mut(self, block);
    }
}

/// Stamp the allocation and drop the two statements it subsumes.
///
/// The deletion is **conditional on the stamp landing**. Both halves address the
/// same statement, so a mismatch is unreachable — but if it ever became
/// reachable, deleting the copy and the free without recording who refills the
/// buffer is precisely the silent miscompile this pass must never produce, and
/// it would look identical to a successful rewrite from the outside. Leaving the
/// statements alone costs the optimisation and nothing else.
///
/// Answers whether the stamp landed, which is the same answer.
fn apply(block: &mut HirBlock, plan: Plan) -> bool {
    let Some(alloc) = malloc_at_mut(&mut block.stmts[plan.alloc]) else {
        return false;
    };
    alloc.supersedes = Some(Box::new(HirReallocSource {
        old: Box::new(plan.old_expr),
        preserved: Box::new(plan.preserved),
        copy_bounds: plan.copy_bounds,
    }));
    // Descending, so the earlier index stays valid.
    block.stmts.remove(plan.free);
    block.stmts.remove(plan.copy);
    true
}

/// The array allocation a statement performs, whichever way it binds the
/// result — a store into a place or a fresh binding.
fn malloc_at_mut(st: &mut HirStmt) -> Option<&mut HirMallocArray> {
    let value = match &mut st.kind {
        HirStmtKind::Expression(e) => match &mut e.kind {
            HirExprKind::Assign(a) => &mut a.value.kind,
            _ => return None,
        },
        HirStmtKind::VariableDecl(d) => &mut d.init.as_mut()?.kind,
        _ => return None,
    };
    match value {
        HirExprKind::MallocArray(m) => Some(m),
        _ => None,
    }
}
