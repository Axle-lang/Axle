//! The array half of owned-string ownership: free the **elements** of a
//! local `string[]` whose strings this scope alone owns.
//!
//! [`super`] answers the same question for a scalar `let s : string =
//! <producer>`. A local `string[]` had no answer at all: the scope-exit
//! release frees the pointer buffer and never walks the strings, so a
//! function that fills an array with `I64::toString(i)` and abandons it
//! leaks every payload — a cost that grows with the product of the array
//! length and the number of arrays, so it is invisible on a small case and
//! dominates RSS on a large one.
//!
//! # Which way conservative runs
//!
//! Every unproven condition leaves the array's cleanup exactly as
//! `drop_insertion` emitted it, which **leaks** the payloads. That is the
//! safe direction and the one this pass always falls back to, because the
//! failure it is guarding against is the opposite: freeing a string a
//! `HashMap` has taken ownership of is a double free.
//!
//! # What has to be true for an array to own its elements
//!
//! 0. **This scope allocated the buffer.** The binding's initialiser is a
//!    `malloc<string>(n)` and nothing else. An array that arrives by any
//!    other route holds payloads someone else filled in, and the clearest
//!    case is the one that caught this pass out: a container's rehash binds
//!    `let oldKeys : string[] = self.keys`, **moves** every payload into the
//!    fresh table, and frees the old buffer bare. Upgrading that free to a
//!    per-slot walk releases every string the new table now owns. An alias
//!    also has no stores of its own, so a rule that only inspected stores
//!    would find nothing to object to and pass it — which is exactly what
//!    happened (seven samples crashed, `hashset_string_grow_dedup` among
//!    them).
//! 1. **Every store is a fresh owner, and its own value is discarded.**
//!    `arr[i] = <owned producer>` (the same [`super::produces_owned_string`]
//!    the scalar side uses) or a string literal — `axle_string_free` no-ops
//!    on a literal's static length tag, so a mixed array is still safe to
//!    walk. A store of anything else (a parameter, a field, another array's
//!    element) is a borrow or a co-owner and disqualifies the array. So does
//!    a store used as a *value*: an assignment's value is the pointer it just
//!    stored, so `pool[0] = <producer>` as a block's tail hands the caller
//!    the very payload the scope-exit walk then frees.
//! 2. **The array itself is never handed over.** Passing `arr` to a callee
//!    exposes it to stores this pass cannot see — a `fill(arr)` that parks
//!    borrowed strings in it would turn the element walk into a double
//!    free. Any appearance of the local other than as the receiver of an
//!    index disqualifies it, which also covers returning it, storing it in
//!    a field, and aliasing it into another binding.
//! 3. **No element read escapes.** `m.put(arr[i], v)` moves the element
//!    into the map; `return arr[i]` hands it to the caller — and
//!    `drop_insertion`'s return hoist would then copy the pointer out
//!    *before* the free, so the caller receives freed memory. The retaining
//!    positions are enumerated below, and an element read reaching any of
//!    them disqualifies the array.
//!
//!    Binding the element to a name — `let v : string = arr[i]` — is *not*
//!    one of them, but only because the binding is then **followed**:
//!    `disqualify` tracks it as an alias of the payload and judges every
//!    appearance of `v` by the same rows as `arr[i]` itself, so a laundered
//!    read that reaches a retaining position still disqualifies. The
//!    binding's **type** is what separates it from an ordinary read —
//!    `let n : i32 = arr[i].length` cannot be holding a payload.
//!
//! Reads in every other position stay fine, which is what makes the pass
//! useful rather than vacuous: `arr[i].length`, a comparison, printing —
//! the shapes every real program uses — keep the array freeable.
//!
//! ## What the guards prove, and what they do not
//!
//! `owned_string_elems_ir.rs` pins both directions of the decision, counting
//! the walks inside *user* functions so a container destructor's identical loop
//! cannot certify a disqualified array. The run corpus is the double-free
//! tripwire, and the alias tracking is proven load-bearing by
//! `string_array_freed_even_when_elements_reach_a_map.axle`: it holds two arrays,
//! one passed straight to `put` and one laundered through a binding, and the
//! guard requires **both** to be walked.
//!
//! Condition 0 is **defence in depth**, and its absence is not currently
//! observable: every alias-of-someone-else's-buffer shape reachable today is
//! also caught by conditions 2 or 3 (the rehash by the launder clause, a
//! hand-written grow by the escaping-store clause). It stays because it
//! answers the cheapest and most basic question — is this buffer even ours —
//! so the reasoning does not rest on three other rules each being complete.
//! Do not read the lack of a failing test for it as evidence it is dead.
//!
//! # Why here, and why it rewrites rather than stamps
//!
//! This runs in `ffi_string_ownership`'s stage, which is the one point in
//! the pipeline where both halves are true: `drop_insertion` has already
//! emitted the release statements (so there is something to upgrade), and
//! `returns_owned_string` has already run (so the producer facts are
//! complete). A stamp would need a field on `HirLocal` and a consumer that
//! runs later; the release statement is right there, so the pass upgrades
//! it in place — the same shape as `realloc_idiom` subsuming a free
//! `drop_insertion` inserted.

mod disqualify;

use std::collections::HashSet;

use disqualify::disqualified_arrays;

use axle_hir::visitor::{
    walk_hir_block_mut, walk_hir_function, walk_hir_stmt, HirVisit, HirVisitMut,
};
use axle_hir::{
    ArrayElementCleanup, HirBlock, HirExpr, HirExprKind, HirFunction, HirProgram, HirStmt,
    HirStmtKind, HirType, LocalId,
};

use super::facts::OwnedStringFacts;

/// Upgrade the element cleanup of every local `string[]` proven to own its
/// payloads, in every user function.
pub(super) fn compute(program: &mut HirProgram) {
    let facts = OwnedStringFacts::build(program);
    for f in program.functions.iter_mut() {
        if f.is_native {
            continue;
        }
        upgrade_function(f, &facts);
    }
}

fn upgrade_function(f: &mut HirFunction, facts: &OwnedStringFacts) {
    let candidates = candidate_arrays(f);
    if candidates.is_empty() {
        return;
    }
    let disqualified = disqualified_arrays(f, &candidates, facts);
    let owning: HashSet<u32> = candidates.difference(&disqualified).copied().collect();
    if owning.is_empty() {
        return;
    }
    let mut rewriter = CleanupUpgrade { owning: &owning };
    rewriter.visit_block(&mut f.body);
}

/// The candidates: locals that are **both** released here as a `string[]`
/// buffer *and* allocated here by a `malloc<string>(n)` — conditions 0 and
/// the existence of a release to upgrade, in one walk.
///
/// Reading the emitted *release statement* rather than the local's type is
/// deliberate: `drop_insertion` is what decides which bindings own an array
/// buffer at all (through its alias / move-out / explicit-free defuses), and
/// re-deriving that from the type would be a second opinion on a question
/// already answered — and a wrong one wherever those defuses applied.
///
/// Condition 0 (allocated here) rules out an array that arrives holding
/// payloads someone else put there. The case that matters is a container's
/// rehash — `let oldKeys : string[] = self.keys` stores nothing of its own,
/// moves every payload into the fresh table, and frees the old buffer bare,
/// so a per-slot walk there double-frees the new table's keys.
/// `string[N](v)` (`ArrayRepeat`) is excluded for a different reason: one
/// value is copied into every slot, so the slots alias each other and the
/// walk would free one payload N times.
fn candidate_arrays(f: &HirFunction) -> HashSet<u32> {
    #[derive(Default)]
    struct Collector {
        released: HashSet<u32>,
        allocated: HashSet<u32>,
    }
    impl HirVisit for Collector {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            match &stmt.kind {
                // The shape `emit_dec` produces for a header-prefixed libc
                // buffer with no per-element cleanup — the only one this pass
                // can turn into an element walk, because `FreeArray` codegen
                // reads the length header and frees the base at `ptr - 16`. A
                // huge/mmap buffer (`free_size: Some`) or a header-less one
                // keeps `DropArray` and its leak.
                HirStmtKind::DropArray {
                    ptr,
                    has_header: true,
                    free_size: None,
                }
                // A dynamic `T[]` local already goes out through `FreeArray`;
                // only its cleanup needs upgrading.
                | HirStmtKind::FreeArray {
                    ptr,
                    element_cleanup: ArrayElementCleanup::None,
                } => {
                    if let Some(local) = string_array_local(ptr) {
                        self.released.insert(local);
                    }
                }
                HirStmtKind::VariableDecl(decl) => {
                    if let Some(init) = decl.init.as_ref() {
                        if matches!(init.kind, HirExprKind::MallocArray(_)) {
                            self.allocated.insert(decl.local.0);
                        }
                    }
                }
                _ => {}
            }
            walk_hir_stmt(self, stmt);
        }
    }
    let mut c = Collector::default();
    walk_hir_function(&mut c, f);
    c.released.intersection(&c.allocated).copied().collect()
}

/// The local id behind a release statement's `ptr`, when that local holds a
/// buffer of `string` elements. A `malloc<string>(n)` binding and a `string[]`
/// slot both spell it `Array { Dynamic, string }`; the headerless
/// `string[N](v)` constructor keeps `HeapOwned<string>`, and its release
/// carries the same upgrade.
fn string_array_local(ptr: &HirExpr) -> Option<u32> {
    let HirExprKind::Local(LocalId(id)) = ptr.kind else {
        return None;
    };
    let elem_is_string = match &ptr.ty {
        HirType::HeapOwned(elem) => matches!(elem.as_ref(), HirType::String),
        HirType::Array { elem, .. } => matches!(elem.as_ref(), HirType::String),
        _ => false,
    };
    elem_is_string.then_some(id)
}

/// Rewrite the release statement of every owning array into the per-slot
/// walk.
struct CleanupUpgrade<'a> {
    owning: &'a HashSet<u32>,
}

impl HirVisitMut for CleanupUpgrade<'_> {
    fn visit_block(&mut self, block: &mut HirBlock) {
        for stmt in block.stmts.iter_mut() {
            let upgrade = match &stmt.kind {
                HirStmtKind::DropArray {
                    ptr,
                    has_header: true,
                    free_size: None,
                }
                | HirStmtKind::FreeArray {
                    ptr,
                    element_cleanup: ArrayElementCleanup::None,
                } => string_array_local(ptr).filter(|id| self.owning.contains(id)),
                _ => None,
            };
            if upgrade.is_none() {
                continue;
            }
            let ptr = match &stmt.kind {
                HirStmtKind::DropArray { ptr, .. } | HirStmtKind::FreeArray { ptr, .. } => {
                    ptr.clone()
                }
                _ => continue,
            };
            stmt.kind = HirStmtKind::FreeArray {
                ptr,
                element_cleanup: ArrayElementCleanup::FreeString,
            };
        }
        walk_hir_block_mut(self, block);
    }
}
