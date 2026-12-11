//! Which allocations escape, asked of the bodies as they stand.
//!
//! [`stamp_escapes`](super::stamp_escapes) answers the same question for the
//! passes after it, by stamping each allocation. A transform that runs *before*
//! that stamp and needs the answer for a decision of its own (`ctor_inline`, which
//! must leave a container on the call when nothing frees it on the way out of a
//! raising constructor) reads it here: a read-only walk, no stamp written, so the
//! mandatory row still finds every allocation unproven.
//!
//! The verdict per body is [`collect_escaped_block`], the call `stamp_escapes`
//! makes too, so the two cannot disagree on a body both read. Only the choice
//! of bodies differs: a splice rewrites the bodies `is_rewritable_body` names
//! and never a lambda, so those are the ones asked about here.
//!
//! Entry: any program. Exit: the program is untouched.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;

use axle_hir::program::HirProgram;

use axle_sema_facts::ownership::retention::OwnershipFacts;

use super::collector::{collect_escaped_block, EscapeBody};
use super::result_tables::ResultTables;
use crate::hir_passes::memory::drop_insertion::TakenFields;

/// The `HeapAlloc` nodes, across every body a pass may rewrite, whose value
/// outlives the scope that allocated it.
///
/// An id a node-id minter never issued is not keyable, so a verdict about it
/// would be a verdict about every synthetic node at once: the caller treats such
/// an allocation as escaping.
pub(in crate::hir_passes) fn escaping_allocations(program: &HirProgram) -> HashSet<HirNodeId> {
    let facts = OwnershipFacts::build(program);
    let torn_down = program.destructor_classes();
    let results = ResultTables::of(program, &facts);
    let calls = results.call_moves(&facts, &program.stdlib_handle_teardowns);
    program
        .functions
        .iter()
        .filter(|function| function.is_rewritable_body())
        .flat_map(|function| {
            let taken = TakenFields::of(function, &program.types);
            let body = EscapeBody {
                block: &function.body,
                taken: &taken,
            };
            collect_escaped_block(body, calls, &torn_down).escapes
        })
        .collect()
}
