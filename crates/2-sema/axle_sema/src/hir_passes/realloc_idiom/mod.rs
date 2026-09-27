//! Recognising a hand-written `realloc` — an allocation that supersedes a
//! buffer whose contents are copied into it and which is then released.
//!
//! The place holding the buffer can be re-pointed either before the copy or
//! after it, and both spellings occur:
//!
//! ```text
//! let old = self.data;            // bind the buffer about to be replaced
//! self.data = malloc<T>(newCap);  // a bigger one, straight into the place
//! arraycopy(self.data, old, ..n); // carry the live prefix across
//! free_array(old);                // release the old block
//! ```
//!
//! ```text
//! let bigger = malloc<T>(newCap);    // a bigger one, bound to a temp
//! arraycopy(bigger, self.data, ..n); // carry the live prefix across
//! free_array(self.data);             // release the old block
//! self.data = bigger;                // publish the replacement
//! ```
//!
//! Either way those statements are one `realloc`. Stamping the pair on the
//! allocation ([`axle_hir::HirReallocSource`]) and deleting the copy and the
//! free lets codegen hand both to the allocator, which extends the block in
//! place whenever it can — deleting the copy outright rather than making it
//! cheaper.
//!
//! **Not a growth optimisation.** The fact recognised here is *a buffer is
//! copied into another and then released*; growing a container is one instance,
//! and shrink-to-fit, a compaction, or any move between two owned buffers are
//! the same shape. Keying on the copy and the free rather than on a grow helper
//! is what makes that so. The free itself need not be written by hand: an owned
//! field re-pointed by a store is released by the statement
//! `drop_insertion::field_store` splices in ahead of it, and that statement is
//! the same fact spelled by the compiler.
//!
//! # Why this is the most dangerous rewrite in this file's neighbourhood
//!
//! It **deletes a free**. A wrong recognition leaks, or keeps using a buffer the
//! allocator has already moved. So every gate below defaults to leaving the
//! statements exactly as they are:
//!
//! - the old buffer is named *nowhere* between the allocation and the free
//!   — read or written —
//!   except by the copy — after the rewrite that span names memory `realloc`
//!   may have moved. Past the free it was already dangling, and any alias
//!   surviving there was invalid before the rewrite too: `realloc` moves the
//!   block, `free` invalidated it, and neither leaves a reader anything to
//!   observe;
//! - the copy's source is the old buffer and its destination the new one, at
//!   the same offsets, so `realloc` keeping `min(old, new)` bytes at their
//!   original positions subsumes it;
//! - the free releases the **block only** ([`axle_hir::ArrayElementCleanup::None`]);
//!   a free that also tears elements down is not a `realloc`, which moves those
//!   elements into the new block rather than destroying them;
//! - the allocation is in the tier the C allocator owns
//!   ([`axle_hir::HirAllocStrategy::LibcMalloc`]) and is not zero-filled —
//!   `realloc` cannot honour a zeroing contract on the tail it adds, and no
//!   other tier's deallocator pairs with it;
//! - the old buffer is freed exactly once, by the `realloc` that consumes it:
//!   the free is deleted in the same step that stamps the allocation, and the
//!   two halves are applied together or not at all.
//!
//! The publishing spelling carries one obligation the other does not. Its place
//! keeps naming the old block until the store, so between the allocation and
//! the store the place is stale — and unlike a local, a place hanging off `self`
//! is reachable from any callee. The recogniser therefore requires that span to
//! be straight-line and inert: the copy, the free and the store are adjacent,
//! and anything between the allocation and the copy is a binding whose
//! initialiser is a pure arithmetic leaf naming nothing of the old buffer. No
//! call, no branch, no early exit can sit in the window, so nothing can observe
//! the stale place and no path can leave the block with it unpublished.
//!
//! Anything else is left alone, which costs an optimisation and never a buffer.
//!
//! # Which compilation may rewrite a body
//!
//! The rewrite is **destructive and one-shot**: the stamp and the deletion are
//! two halves of one fact, and the deletion consumes the very shape the
//! recognition keys on. So a body that is lowered here and re-lowered somewhere
//! else must not be touched, because [`axle_hir::HirMallocArray::supersedes`]
//! does not travel (the payload holds node ids of a body that is renumbered on
//! monomorphisation, and the field is `#[serde(skip)]`). Rewriting such a body
//! would ship one whose copy and free are gone and whose stamp is not — an
//! allocation nothing fills, and one no later run can recognise again, because
//! the copy and the free it would match are the ones already deleted.
//!
//! Exactly one class of body is re-lowered elsewhere: the one `stdlib_metadata`
//! carries. A generic stdlib class's method travels as a serialised
//! `generic_body` and is monomorphised per user compile; a trait's default
//! method travels the same way and is grafted onto each implementor. Everything
//! else compiled during the stdlib build — a concrete class's method — is
//! lowered once, right here, and reaches user programs as bitcode that no later
//! pass reads.
//!
//! [`body_stays_in_this_compilation`] is the gate, and it is written to prove
//! the *staying*, never the travelling: a body earns the rewrite only by being
//! a method of a concrete (non-generic) class, so a free function, a generic
//! class's method, a generic function and a trait method are all refused
//! together. That direction matters — a body wrongly thought to stay is the
//! silent miscompile above, while a body wrongly thought to travel costs one
//! allocation's worth of copy. The carry rule itself lives in
//! `axle_stdlib::build_modules::metadata`; should it ever widen to carry more
//! than generic-class and trait-default bodies, this gate must widen with it.
//!
//! In a user compile nothing travels onward, so every body is rewritable and
//! the carried container bodies are recognised there, on the monomorphised
//! instance codegen actually emits.
//!
//! # Why an un-instantiated generic template is excluded
//!
//! A user compile holds `ArrayList<T>`'s method *twice*: the template still
//! spelled over `TypeParam(0)`, and one fully substituted clone per
//! `ArrayList<C>` the program mentions. Only the clone is emitted
//! ([`axle_hir::HirFunction::is_template_body`] — codegen skips the template),
//! and only the clone can answer this pass's questions.
//!
//! On the template every gate reads the *spelling* rather than the element type:
//! `ArrayElementCleanup::classify` has no arm for `TypeParam`, so the free looks
//! block-only and the allocation looks not-zero-filled — for **every** element
//! type at once, including the `Shared<U>` and owned-class ones whose concrete
//! instance this pass refuses. Recognising there answers the question for a type
//! that does not exist yet, and answers it with the one verdict that is never
//! refused.
//!
//! Hence the [`axle_hir::HirFunction::is_template_body`] skip below, and hence
//! this pass's schedule slot *after* `template_body` — read any earlier and the
//! flag is the template's own stale `true`, carried by every clone.

use axle_hir::visitor::{walk_hir_block_mut, HirVisitMut};
use axle_hir::{
    HirBlock, HirExprKind, HirFunction, HirMallocArray, HirProgram, HirReallocSource, HirStmt,
    HirStmtKind, HirTypeDef,
};

use crate::hir_passes::realloc_idiom::recognise::{find, Plan};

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
/// A native shim has no body; an async body is a state machine whose statement
/// order no longer matches the source path; an un-instantiated template answers
/// every gate off `TypeParam` and is never emitted — see the module docs.
fn may_rewrite(program: &HirProgram, f: &HirFunction) -> bool {
    if f.is_native || f.is_async || f.is_template_body {
        return false;
    }
    !program.is_stdlib_build || body_stays_in_this_compilation(program, f)
}

/// Whether this stdlib-build body is lowered *only* here — the proof that the
/// destructive rewrite cannot reach a compilation that expects the shape whole.
///
/// Proves the staying, never the travelling (module docs): a method of a
/// concrete class is carried onward as bitcode alone, so it is the one body
/// this returns `true` for. A generic class's method, a generic function, a
/// trait method and a free function are all refused — some of them travel, and
/// for the rest the refusal costs one copy.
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
