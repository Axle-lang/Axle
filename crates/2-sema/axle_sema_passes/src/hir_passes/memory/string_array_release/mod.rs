//! Free the **elements** of a local
//! `string[]` whose strings this scope alone owns.
//!
//! [`crate::hir_analyses::ffi_string_ownership`] answers the same question for a scalar `let s : string = <producer>`.
//! For `string[]` the scope-exit release frees the pointer buffer and never walks
//! the strings, so filling an array with `I64::toString(i)` and abandoning it
//! leaks every payload — invisible on a small case, dominating RSS on a large one.
//!
//! # Which way conservative runs
//!
//! Every unproven condition leaves the cleanup exactly as `drop_insertion` emitted
//! it, which **leaks** the payloads. That is the safe direction: the failure
//! guarded against is the opposite — freeing a string a `HashMap` has taken
//! ownership of is a double free.
//!
//! # What has to be true for an array to own its elements
//!
//! 0. **This scope allocated the buffer**, by a `new string[n]` or a literal, and
//!    nothing else. An array arriving by any other route holds payloads someone else
//!    filled in: a container's rehash binds `let oldKeys : string[] = self.keys`,
//!    **moves** every payload into the fresh table, and frees the old buffer bare;
//!    a per-slot walk there releases every string the new table now owns. An alias
//!    also has no stores of its own, so a store-only rule would find nothing to
//!    object to.
//! 1. **Every store is a fresh owner, and its own value is discarded.**
//!    `arr[i] = <owned producer>` (or a literal — `axle_string_free` no-ops on a
//!    literal's static length tag, so a mixed array is safe to walk); a parameter,
//!    a field or another array's element is a borrow or a co-owner and
//!    disqualifies. So does a store used as a *value*: an assignment's value is the
//!    pointer it stored, so `pool[0] = <producer>` as a block's tail hands the
//!    caller the very payload the scope-exit walk then frees.
//! 2. **The array itself is never handed over.** Passing `arr` exposes it to stores
//!    this pass cannot see — a `fill(arr)` parking borrowed strings would turn the
//!    walk into a double free. Any appearance other than the receiver of an index
//!    disqualifies, covering return, field store and aliasing.
//! 3. **No element read escapes.** `m.put(arr[i], v)` moves the element into the
//!    map; `return arr[i]` hands it to the caller, and `drop_insertion`'s return
//!    hoist copies the pointer out *before* the free. Binding the element to a
//!    name — `let v : string = arr[i]` — is fine only because `disqualify`
//!    **follows** it as an alias and judges every appearance of `v` by the same
//!    rows; the binding's **type** separates it from an ordinary read.
//!
//! A read that is used and dropped stays fine, which makes the pass useful rather than
//! vacuous: `arr[i].length`, a comparison, `"x" + arr[i]`, printing. The table is in
//! [`disqualify`].
//!
//! `owned_string_elems_ir.rs` pins both directions, counting walks inside *user*
//! functions so a container destructor's identical loop cannot certify a
//! disqualified array. Condition 0 is **defence in depth** — every
//! alias-of-someone-else's-buffer shape is also caught by conditions 2 or 3, so no
//! sample fails without it; it stays because it answers the cheapest question, is
//! this buffer even ours, so the reasoning does not rest on three other rules each
//! being complete.
//!
//! # Why here, and why it rewrites rather than stamps
//!
//! This runs behind the blocking checks, the one point in the pipeline where
//! both of its inputs exist: `drop_insertion` has already
//! emitted the release statements (so there is something to upgrade), and
//! `returns_owned_string` has already run (so the producer facts are
//! complete). A stamp would need a field on `HirLocal` and a consumer that
//! runs later; the release statement is right there, so the pass upgrades
//! it in place — the same shape as `realloc_idiom` subsuming a free
//! `drop_insertion` inserted.

mod disqualify;
#[cfg(test)]
mod disqualify_tests;

use std::collections::HashSet;

use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArrayElementCleanup, ReleaseShape};

use axle_hir::build::{HeldValue, Release};
use axle_hir::expr::HirExpr;
use axle_hir::program::{HirFunction, HirProgram, NodeIdAllocator};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_block_mut, walk_hir_function, walk_hir_stmt, HirVisit, HirVisitMut,
};

use crate::hir_analyses::ffi_string_ownership::OwnedStringFacts;
use disqualify::disqualified_arrays;

/// Upgrade the element cleanup of every local `string[]` proven to own its
/// payloads, in every user function.
pub(crate) fn run(program: &mut HirProgram) {
    let facts = OwnedStringFacts::build(program);
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        upgrade_function(f, &facts, &mut ids);
    }
    program.restore_node_id_allocator(ids);
}

fn upgrade_function(f: &mut HirFunction, facts: &OwnedStringFacts, ids: &mut NodeIdAllocator) {
    let candidates = candidate_arrays(f);
    if candidates.is_empty() {
        return;
    }
    let disqualified = disqualified_arrays(f, &candidates, facts);
    let owning: HashSet<LocalId> = candidates.difference(&disqualified).copied().collect();
    if owning.is_empty() {
        return;
    }
    let mut rewriter = CleanupUpgrade {
        owning: &owning,
        ids,
    };
    rewriter.visit_block(&mut f.body);
}

/// The release statement this pass can turn into an element walk, with the
/// pointer it releases. `DropArray` with a header and no `free_size` is the
/// shape `emit_dec` produces for a header-prefixed libc buffer with no
/// per-element cleanup, and a dynamic `T[]` local goes out through `FreeArray`
/// with none either — `FreeArray` codegen reads the length header and frees the
/// base at `ptr - 16`. A huge/mmap buffer (`free_size: Some`) or a header-less
/// one keeps its release and its leak.
fn upgradable_release(kind: &HirStmtKind) -> Option<&HirExpr> {
    match kind {
        HirStmtKind::DropArray {
            ptr,
            has_header: true,
            free_size: None,
        }
        | HirStmtKind::FreeArray {
            ptr,
            element_cleanup: ArrayElementCleanup::None,
        } => Some(ptr),
        _ => None,
    }
}

/// The candidates: locals that are **both** released here as a `string[]`
/// buffer *and* allocated here by a `new string[n]` or a literal — conditions 0 and
/// the existence of a release to upgrade, in one walk.
///
/// Reading the emitted *release statement* rather than the local's type is
/// deliberate: `drop_insertion` is what decides which bindings own an array
/// buffer at all (through its alias / move-out / explicit-free defuses), and
/// re-deriving that from the type would be a second opinion on a question
/// already answered — and a wrong one wherever those defuses applied.
///
/// `string[N](v)` (`ArrayRepeat`) is excluded from condition 0 for a reason of
/// its own: one value is copied into every slot, so the slots alias each other
/// and the walk would free one payload N times.
fn candidate_arrays(f: &HirFunction) -> HashSet<LocalId> {
    #[derive(Default)]
    struct Collector {
        released: HashSet<LocalId>,
        allocated: HashSet<LocalId>,
    }
    impl HirVisit for Collector {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let Some(ptr) = upgradable_release(&stmt.kind) {
                if let Some(local) = string_array_local(ptr) {
                    self.released.insert(local);
                }
            }
            if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
                if let Some(init) = decl.init.as_ref() {
                    if init.elements_of_a_new_buffer().is_some() {
                        self.allocated.insert(decl.local);
                    }
                }
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut c = Collector::default();
    walk_hir_function(&mut c, f);
    c.released.intersection(&c.allocated).copied().collect()
}

/// The local id behind a release statement's `ptr`, when that local holds a
/// buffer of `string` elements. A `new string[n]` binding and a `string[]`
/// slot both spell it `Array { Dynamic, string }`; the headerless
/// `string[N](v)` constructor keeps `HeapOwned<string>`, and its release
/// carries the same upgrade.
fn string_array_local(ptr: &HirExpr) -> Option<LocalId> {
    let local = ptr.reads_local()?;
    let elem_is_string = match &ptr.ty {
        HirType::HeapOwned(elem) => matches!(elem.as_ref(), HirType::String),
        HirType::Array { elem, .. } => matches!(elem.as_ref(), HirType::String),
        _ => false,
    };
    elem_is_string.then_some(local)
}

/// Rewrite the release statement of every owning array into the per-slot
/// walk.
struct CleanupUpgrade<'a> {
    owning: &'a HashSet<LocalId>,
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for CleanupUpgrade<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        for stmt in block.stmts.iter_mut() {
            let Some(released) = upgradable_release(&stmt.kind) else {
                continue;
            };
            if !string_array_local(released).is_some_and(|id| self.owning.contains(&id)) {
                continue;
            }
            let array = HeldValue::unproven(released.clone());
            let walked = ReleaseShape::Array(ArrayElementCleanup::FreeString);
            *stmt = Release::Owned(walked).statement_over(array, self.ids, stmt.span);
        }
        walk_hir_block_mut(self, block);
    }
}
