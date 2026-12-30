//! Factory inlining at the binding site — a pre-check transform that turns an
//! allocation the escape analysis cannot see into one it already handles.
//!
//! `escape_promote` is intra-procedural and cannot look through `let a = make(i)` —
//! inside `make` the allocation *is* returned, an escape there, so it stays
//! `HeapAlloc`: a `malloc` and a `free` per call.
//!
//! Entry: the pre-check HIR. Exit: [`run`] rewrites each eligible `let x =
//! f(pure args)` into the allocation `f` returns, with the statements the body
//! owes around it, so the spliced `new C(...)` is a site `ctor_inline` then
//! opens and `escape_promote` promotes.
//!
//! What the caller gets is then its **own** verdict, not the factory's:
//! a scope-local binding promotes to the stack, and one whose value is stored
//! into a buffer that outlives it stays on the heap.
//!
//! The un-inlined `f` stays in the program: a call in any other position still
//! reaches it.
//!
//! # Why a pre-check inline is admissible
//!
//! Inlining must **follow** the safety walkers, because a substituted body can
//! surface consume / borrow patterns the `Call` never exposed — and then
//! `ownership::check` reports on shapes the user did not write. This pass claims
//! the same licence `ctor_inline` does: it invents **no new ownership edge**, since
//! `let a = make(i)` where `make` returns `HeapOwned<Node>` already makes the caller
//! the sole owner of a fresh object; the splice only makes the site visible.
//!
//! The conditions that licence rests on are the refusal of an `own` parameter,
//! which would move its argument in the caller's scope, and — for a body that
//! builds its object before returning it — the proof that every call on the object
//! keeps nothing of it and cannot raise: an exception edge or a parked object in
//! the spliced statements would move the object's cleanup onto the caller's
//! unwind edge. Every other gate is there to keep the pass small; those keep it
//! sound.
//!
//! # The gate
//!
//! Only a `let x = f(args);` site qualifies, whose callee `f` (a function, a class
//! method resolved on its static type, or a static method) has one of the two
//! bodies [`shape`] describes, and whose arguments are all duplicable values
//! ([`axle_hir::expr::HirExpr::is_duplicable_operand`]). A call in any other position — an
//! argument of another call, a receiver, a discarded statement — needs a temporary
//! to land in and stays a call.
//!
//! A body is never recursive through this pass: a binding's call is not
//! revisited, so the walk terminates whatever the call graph.
//!
//! The splice itself is [`axle_hir::build::splice_expr`] and [`axle_hir::build::splice_stmts`]
//! over the shared [`axle_hir::build::PositionalArgs`], in `axle_hir` rather than the
//! kernel because it names `HirExpr`.
//!
//! Placement: pre-check, before `ctor_inline` and therefore before
//! `escape_promote`; an allocation exposed after the escape pass has run is
//! invisible to it. Disabled on the LSP path: hover on the call would find a
//! `new T(...)` the user never wrote at that position.

mod shape;
mod site;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use axle_hir_core::ids::{FunctionId, MethodId, TypeId};

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

use crate::hir_passes::LocalMinter;

use shape::{Factory, LazyFacts};
use site::Splicer;

/// Splice every eligible factory call bound by a `let` into the allocation it
/// would have returned.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let factories = factory_table(program);
    if factories.is_empty() {
        return;
    }
    let slots = factory_slots(program, &factories);
    let mut ids = program.take_node_id_allocator();
    for f in &mut program.functions {
        // A factory is not spliced into itself, and stating it here keeps the
        // walk from depending on what a body happens to call.
        if factories.contains_key(&f.id) {
            continue;
        }
        let mut minter = LocalMinter::for_function(f);
        Splicer {
            factories: &factories,
            slots: &slots,
            caller_mode: f.fp_mode,
            ids: &mut ids,
            minter: &mut minter,
        }
        .visit_block(&mut f.body);
        minter.commit_to(f);
    }
    program.restore_node_id_allocator(ids);
}

/// Every function whose body is a shape the splice opens, keyed by its id.
fn factory_table(program: &HirProgram) -> HashMap<FunctionId, Factory> {
    let facts = LazyFacts::over(program);
    program
        .functions
        .iter()
        .filter_map(|f| Factory::of(program, &facts, f).map(|factory| (f.id, factory)))
        .collect()
}

/// The `(class, slot)` pairs a method call names a factory by.
fn factory_slots(
    program: &HirProgram,
    factories: &HashMap<FunctionId, Factory>,
) -> HashMap<(TypeId, MethodId), FunctionId> {
    program
        .method_functions()
        .filter(|(_, function)| factories.contains_key(function))
        .collect()
}
