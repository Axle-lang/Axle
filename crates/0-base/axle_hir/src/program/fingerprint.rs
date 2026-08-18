//! What a pass changed, hashed once for everyone who has to ask.
//!
//! # Pipeline role
//!
//! Sema decides and stamps; codegen reads and never re-derives (CONV-001). The
//! schedule observer (`axle_sema::hir_analyses::pass_watch`) answers *which
//! pass stopped touching my program* by taking this hash either side of every
//! scheduled pass. That answer is only as complete as the enumeration below:
//! a decision this walk does not reach is a pass reported as having changed
//! nothing, about the very program it changed — a wrong answer wearing the
//! shape of a right one.
//!
//! So the enumeration lives here, beside the definitions, for the reason
//! [`crate::decision::fields`] does: a consumer in another crate cannot notice
//! that a table was added to [`HirProgram`], and would go on reporting the
//! pass that fills it as inert.
//!
//! # A decision is stamped at four levels, and all four are hashed
//!
//! | level | example | reached by |
//! |---|---|---|
//! | expression | `Index::check` | [`crate::decision::fields::for_each`] |
//! | local | `HirLocal::slot_class` | [`hash_function_facts`] |
//! | function | `HirFunction::may_throw` | [`hash_function_facts`] |
//! | program | [`HirProgram::div_guard_safe`] | [`hash_side_tables`] |
//!
//! The last is not a curiosity. A side table keyed by node, function or type
//! is the shape a decision takes whenever its *absence* has to mean the
//! unoptimised answer: an un-run analysis leaves the table empty, and empty is
//! the guard kept, the zero-fill emitted, the identity layout. That safety is
//! bought by writing the decision nowhere a body walk can see it — so
//! `div_guard`, `zero_init` and every proof table would read as inert on the
//! programs they changed.
//!
//! # Exhaustive by construction
//!
//! Every struct here is taken apart by pattern, with no `..` arm: a field
//! added to `HirProgram`, `HirFunction` or `HirLocal` breaks this file until
//! someone classifies it. That is the same guardian as an exhaustive
//! dispatcher (CONV-003) — the omission a reader would never see becomes a
//! compile error.
//!
//! # Entry / exit
//!
//! Entry: any [`HirProgram`], at any point in the pipeline. Exit: bytes fed to
//! the caller's hasher, and nothing else — this reads the program and stamps
//! nothing on it. Two calls over one unchanged program agree, which is what
//! makes a difference between two calls mean something; anything whose
//! iteration order is not a fact about the program is sorted before it is
//! hashed.

use super::function::{HirFunction, HirLambda};
use super::HirProgram;
use crate::decision::fields::for_each;
use crate::visitor::{walk_hir_expr, walk_hir_function, walk_hir_lambda, HirVisit};
use crate::{HirExpr, HirStmt};
use std::fmt::{Debug, Write as _};
use std::hash::{Hash, Hasher};

/// Hash everything a later stage reads off `program`.
///
/// The one entry point: the side tables, then every function and lambda —
/// facts first, body walked.
pub fn hash_program<H: Hasher>(program: &HirProgram, h: &mut H) {
    hash_side_tables(program, h);
    Fingerprint { h }.visit_program(program);
}

/// Feed a value's `Debug` rendering straight into the hasher.
///
/// `Debug` rather than `Hash` because these are the types of an L0 HIR: some
/// carry an `f64`, which cannot derive `Hash` at all, and deriving it on the
/// rest would be a second enumeration to keep in step with the first. A
/// derived `Debug` renders every field by construction, so it also cannot go
/// stale the way a hand-written hash would.
///
/// Written through the hasher instead of through a `String`: this runs over
/// the whole program once per scheduled pass, and one allocation per field
/// would be the cost of the whole mechanism.
fn debug_hash(value: &impl Debug, h: &mut impl Hasher) {
    // Infallible: the sink below never errors, and a hasher has nothing to
    // report back.
    let _ = write!(HashSink(h), "{value:?}");
    // A boundary, so that two adjacent fields cannot render as one value that
    // a different pair also renders as.
    h.write_u8(0xff);
}

/// A [`std::fmt::Write`] sink that forwards straight into a hasher.
struct HashSink<'a, H: Hasher>(&'a mut H);

impl<H: Hasher> std::fmt::Write for HashSink<'_, H> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// Hash a sequence whose order is itself a fact — a reordering is a change.
fn ordered<T: Debug>(items: impl IntoIterator<Item = T>, h: &mut impl Hasher) {
    for item in items {
        debug_hash(&item, h);
    }
}

/// Hash a collection whose iteration order is **not** a fact about the program.
///
/// A `HashMap` / `HashSet` yields its entries in an order the hasher and the
/// insertion history choose. Hashing them as they come would make this number
/// move when the program did not, and every pass would be reported as having
/// changed something — the same tool, broken in the opposite direction.
fn unordered<T: Debug>(items: impl IntoIterator<Item = T>, h: &mut impl Hasher) {
    let mut rendered: Vec<String> = items.into_iter().map(|item| format!("{item:?}")).collect();
    rendered.sort_unstable();
    rendered.hash(h);
}

/// Hash the program-level tables: every decision that is about a *type*, a
/// *call site* or the program as a whole rather than about one expression.
///
/// Taken apart by pattern with no `..`, so a table added to [`HirProgram`]
/// cannot reach the schedule observer as silence.
fn hash_side_tables<H: Hasher>(program: &HirProgram, h: &mut H) {
    let HirProgram {
        // Walked below, facts and body both.
        functions: _,
        types,
        lambdas: _,
        globals,
        strings,
        // Derived from `strings`: an entry here exists because one exists
        // there, so hashing it would restate the line above.
        string_index: _,
        stdlib_handle_classes,
        stdlib_classes,
        stdlib_handle_teardowns,
        stdlib_opaque_string_returns,
        stdlib_exception_classes,
        // The id allocator's high-water mark. Minting an id is not a decision,
        // and the node that carries it is hashed where it lands.
        node_ids: _,
        may_throw,
        cold_functions,
        cold_if_arms,
        synth_dtor_classes,
        dtor_elided_containers,
        purity,
        termination,
        tail_call_sites,
        inlined_ctor_sites,
        div_guard_safe,
        loop_invariant_divisors,
        nonneg_values,
        fn_return_bounds,
        assume_suppressed,
        discharged_faults,
        class_invariants,
        call_interface_facts,
        fn_entry_facts,
        fn_exit_summaries,
        call_site_unwind_cleanups,
        subclass_closure,
        trait_dispatch_rows,
        trait_impl_closure,
        frozen_layout_types,
        field_slots,
        inline_fields,
        tagless_classes,
        requires_zero_init,
        uses_simd,
        uses_hash_key,
        uses_exceptions,
        strict_error_model,
        program_weak_free,
        is_stdlib_build,
        impl_self_methods,
        trait_default_impls,
        class_when_methods,
        trait_box_rows,
        address_taken,
        // The per-analysis has-run bitmask. An analysis flips its own bit from
        // the schedule's `on_ran` hook — inside the window this hash brackets —
        // so hashing it would report every one of them as having changed
        // something, whatever it concluded. It answers "did this pass run",
        // which is the question the observer is already answering by
        // construction.
        analyses_run: _,
        owned_string_array_fields,
        thread_local_shared_classes,
    } = program;

    // Declarations. The type table carries the layout a class was written
    // with, and an instantiation appended by lowering is a change to it.
    ordered(types, h);
    ordered(globals, h);
    // Literal text, not a decision — but a fold that mints one is, and the
    // count is what says so.
    strings.len().hash(h);

    // Front-end facts about the merged stdlib surface.
    unordered(stdlib_handle_classes, h);
    unordered(stdlib_classes, h);
    unordered(stdlib_handle_teardowns, h);
    unordered(stdlib_opaque_string_returns, h);
    unordered(stdlib_exception_classes, h);

    // Effects and purity.
    unordered(may_throw, h);
    unordered(cold_functions, h);
    unordered(cold_if_arms, h);
    unordered(purity, h);
    unordered(termination, h);
    unordered(discharged_faults, h);
    unordered(call_site_unwind_cleanups, h);

    // Destruction and ownership.
    unordered(synth_dtor_classes, h);
    unordered(dtor_elided_containers, h);
    unordered(owned_string_array_fields, h);
    unordered(thread_local_shared_classes, h);

    // The proof tables: what a guard was allowed to drop, and on what bound.
    unordered(tail_call_sites, h);
    unordered(inlined_ctor_sites, h);
    unordered(div_guard_safe, h);
    unordered(loop_invariant_divisors, h);
    unordered(nonneg_values, h);
    unordered(fn_return_bounds, h);
    unordered(assume_suppressed, h);
    unordered(class_invariants, h);
    unordered(call_interface_facts, h);
    unordered(fn_entry_facts, h);
    unordered(fn_exit_summaries, h);

    // Dispatch.
    unordered(subclass_closure, h);
    unordered(trait_dispatch_rows, h);
    unordered(trait_impl_closure, h);
    unordered(address_taken, h);
    ordered(impl_self_methods, h);
    ordered(trait_default_impls, h);
    ordered(class_when_methods, h);
    ordered(trait_box_rows, h);

    // Layout. Whether a class carries an RTTI header, and whether a fresh
    // allocation of it needs its zero-fill — neither is written anywhere else,
    // and both are what codegen emits.
    unordered(tagless_classes, h);
    unordered(requires_zero_init, h);

    // Where a field sits, and whether its child lives inside the parent. Both
    // are the side-table shape this module's header describes: an absent entry
    // means declaration order and a pointer field, so an un-run analysis reads
    // as the layout the source was written with. Neither is stamped on
    // `HirField`, so the body walk cannot see them — `field_layout` and
    // `field_inline` would report as inert on every type they rearranged.
    // `frozen_layout_types` is the author's refusal of both, and it is what
    // those passes read to decide they may not.
    unordered(frozen_layout_types, h);
    unordered(field_slots, h);
    // Flattened to `(type, field)` pairs rather than hashed as entries: the
    // value is a `HashSet`, whose `Debug` order is not a fact about the
    // program, and rendering it whole would move this number when nothing did.
    unordered(
        inline_fields
            .iter()
            .flat_map(|(ty, fields)| fields.iter().map(move |field| (ty, field))),
        h,
    );

    // Whole-program modes.
    debug_hash(uses_simd, h);
    debug_hash(uses_hash_key, h);
    debug_hash(uses_exceptions, h);
    debug_hash(strict_error_model, h);
    debug_hash(program_weak_free, h);
    debug_hash(is_stdlib_build, h);
}

/// Hash everything a function carries apart from its body — its own analysis
/// stamps and those of its locals.
///
/// Taken apart by pattern for the reason [`hash_side_tables`] is: a stamp
/// added to [`HirFunction`] that nobody hashes is a pass reported as inert.
fn hash_function_facts(function: &HirFunction, h: &mut impl Hasher) {
    let HirFunction {
        id,
        name,
        crate_id,
        kind,
        params,
        self_abi,
        return_type,
        // The bulk of the program, and the one part with its own walk: its
        // stamps are hashed node by node by the visitor this feeds.
        body: _,
        throws,
        is_async,
        is_native,
        is_inline,
        visibility,
        accessor,
        locals,
        next_local_id,
        nonneg_locals,
        span,
        fp_mode,
        may_throw,
        returns_owned_string,
        returns_fresh_alloc,
        uses_arena,
        ctor_inits_all,
        effective_return_type,
        tail_expr_returns,
        inline_hint,
        link_name,
        intrinsic,
        upsert_role,
        async_frame,
        async_owned_string_fields,
        is_template_body,
        carried_body,
        type_params,
        closure_env,
    } = function;

    debug_hash(id, h);
    debug_hash(name, h);
    debug_hash(crate_id, h);
    debug_hash(kind, h);
    ordered(params, h);
    debug_hash(self_abi, h);
    debug_hash(return_type, h);
    ordered(throws, h);
    debug_hash(is_async, h);
    debug_hash(is_native, h);
    debug_hash(is_inline, h);
    debug_hash(visibility, h);
    debug_hash(accessor, h);
    // A local is where `slot_class`, the FFI-string ownership stamp and the
    // static element count land. `HirLocal` derives `Debug`, so a stamp added
    // to it reaches this line without anyone editing it.
    ordered(locals, h);
    debug_hash(next_local_id, h);
    unordered(nonneg_locals, h);
    debug_hash(span, h);
    debug_hash(fp_mode, h);
    debug_hash(may_throw, h);
    debug_hash(returns_owned_string, h);
    debug_hash(returns_fresh_alloc, h);
    debug_hash(uses_arena, h);
    debug_hash(ctor_inits_all, h);
    debug_hash(effective_return_type, h);
    debug_hash(tail_expr_returns, h);
    debug_hash(inline_hint, h);
    debug_hash(link_name, h);
    debug_hash(intrinsic, h);
    // The part this method plays in its container's lookup-then-update. Read
    // by `hir_passes::upsert_idiom`, which fuses nothing when it is `None` —
    // so it is a stamp the pipeline acts on, and a pass that sets one is a
    // pass that changed the program.
    debug_hash(upsert_role, h);
    debug_hash(async_frame, h);
    ordered(async_owned_string_fields, h);
    debug_hash(is_template_body, h);
    debug_hash(carried_body, h);
    ordered(type_params, h);
    debug_hash(closure_env, h);
}

/// The same for a lambda: everything but the body, which the walk takes.
fn hash_lambda_facts(lambda: &HirLambda, h: &mut impl Hasher) {
    let HirLambda {
        id,
        params,
        return_type,
        body: _,
        is_async,
        span,
    } = lambda;
    debug_hash(id, h);
    ordered(params, h);
    debug_hash(return_type, h);
    debug_hash(is_async, h);
    debug_hash(span, h);
}

/// The body walk: one decision field at a time, plus the shape carrying them.
struct Fingerprint<'a, H: Hasher> {
    h: &'a mut H,
}

impl<H: Hasher> HirVisit for Fingerprint<'_, H> {
    fn visit_function(&mut self, function: &HirFunction) {
        hash_function_facts(function, self.h);
        walk_hir_function(self, function);
    }

    fn visit_lambda(&mut self, lambda: &HirLambda) {
        hash_lambda_facts(lambda, self.h);
        walk_hir_lambda(self, lambda);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        // The statement shape, so a release the drop pass inserted registers
        // as such rather than only through the expressions it happens to hold.
        std::mem::discriminant(&stmt.kind).hash(self.h);
        crate::visitor::walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        for_each(expr, |field| {
            field.name.hash(self.h);
            field.value.hash(self.h);
            // The provenance too: a field re-proved by a different pass under a
            // different rule is the same value reached a different way, and a
            // reader asking which pass changed something wants that reported.
            field.provenance.hash(self.h);
        });
        // The shape itself, so a rewrite that adds or removes nodes registers
        // even when every stamp on the survivors is unchanged.
        std::mem::discriminant(&expr.kind).hash(self.h);
        walk_hir_expr(self, expr);
    }
}
