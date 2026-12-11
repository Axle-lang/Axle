//! The pass driver: build the shared fact tables once, then rewrite every user
//! body through one rewriter. [`run`] is the pass's only door.

use axle_common::abi::fn_name;
use axle_hir_core::tables::builtins;

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

use axle_sema_facts::ownership::retention::OwnershipFacts;
use axle_sema_facts::ownership::strings::OwnedStringProducers;

use super::rewriter::{Copier, ProgramFacts, Rewriter};
use crate::hir_passes::memory::exception_message::ExceptionMessages;

/// Wrap every surviving-source `string` argument of a consuming container
/// mutator, every one an exception would take, and every view of a message that
/// leaves its handler in a `__string_clone`, leaving a fresh producer's buffer
/// to be handed over as-is.
pub(crate) fn run(program: &mut HirProgram) {
    // No builtin, no rewrite: every argument would then reach the callee bare
    // and a surviving source be freed by its holder, so the pass is
    // load-bearing, not an optimisation. The append-only `BUILTINS` table makes
    // `None` here unreachable; the early return exists only to keep this file
    // panic-free.
    let Some(clone) = builtins::id_for(fn_name::STRING_CLONE) else {
        return;
    };
    let ownership = OwnershipFacts::build(program);
    // The shared producer set, never a local `filter`: the exclusion an inline
    // rebuild drops is exactly the one that decides whether
    // `m.put(e.getMessage(), v)` hands the container the exception's own field.
    let producers = OwnedStringProducers::build(program);
    let messages = ExceptionMessages::build(program);
    let facts = ProgramFacts {
        ownership: &ownership,
        producers: &producers,
        messages: &messages,
    };
    let mut ids = program.take_node_id_allocator();
    for f in program.iter_user_functions_mut() {
        let mut rewriter = Rewriter::of(f, &facts, Copier::new(&mut ids, clone));
        rewriter.visit_block(&mut f.body);
        rewriter.acquire_body_tail(&mut f.body);
    }
    program.restore_node_id_allocator(ids);
}
