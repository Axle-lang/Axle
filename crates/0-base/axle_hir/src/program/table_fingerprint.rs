//! The program's own decision tables, hashed for the pass-effect fingerprint.
//!
//! This half of the fingerprint lives beside the program because it takes the
//! struct apart field by field, the private ones included: a table added to
//! [`HirProgram`] has to be named here or the build stops. The walk over the
//! bodies is `crate::integrity`'s, which calls in.
//!
//! The rendering helpers are shared with that walk, so one field boundary and
//! one notion of order hold for the whole number.

use std::fmt::{self, Debug, Write as _};
use std::hash::{Hash, Hasher};

use super::{FieldPayloadOwnership, HirProgram, OwnershipProofs};

/// Byte hashed after every field. It is not valid UTF-8, so no rendered value
/// can contain it.
const FIELD_BOUNDARY: u8 = 0xff;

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
pub(crate) fn debug_hash(value: &impl Debug, h: &mut impl Hasher) {
    // Infallible: the sink below never errors, and a hasher has nothing to
    // report back.
    let _ = write!(HashSink { hasher: h }, "{value:?}");
    // A boundary, so that two adjacent fields cannot render as one value that
    // a different pair also renders as.
    h.write_u8(FIELD_BOUNDARY);
}

/// A [`std::fmt::Write`] sink that forwards straight into a hasher.
struct HashSink<'a, H: Hasher> {
    hasher: &'a mut H,
}

impl<H: Hasher> fmt::Write for HashSink<'_, H> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.hasher.write(s.as_bytes());
        Ok(())
    }
}

/// Hash a sequence whose order is itself a fact — a reordering is a change.
pub(crate) fn ordered<T: Debug>(items: impl IntoIterator<Item = T>, h: &mut impl Hasher) {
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
pub(crate) fn unordered<T: Debug>(items: impl IntoIterator<Item = T>, h: &mut impl Hasher) {
    let mut rendered: Vec<String> = items.into_iter().map(|item| format!("{item:?}")).collect();
    rendered.sort_unstable();
    rendered.hash(h);
}

impl HirProgram {
    /// Hash the program-level tables: every decision that is about a *type*, a
    /// *call site* or the program as a whole rather than about one expression.
    ///
    /// Taken apart by pattern with no `..`, so a table added to the program
    /// cannot reach the schedule observer as silence.
    pub(crate) fn hash_side_tables<H: Hasher>(&self, h: &mut H) {
        let HirProgram {
            // Walked below, facts and body both.
            functions: _,
            types,
            // Lowering scaffolding, not a program fact: a slot is in here only
            // between pass 1 reserving it and pass 3 filling it in, so the set is
            // empty everywhere a fingerprint is taken. Hashing it would hash the
            // constant it is by then.
            reserved_types: _,
            globals,
            strings,
            // Derived from `strings`: an entry here exists because one exists
            // there, so hashing it would restate the line above.
            string_index: _,
            stdlib_handle_classes,
            stdlib_classes,
            type_modules,
            stdlib_handle_teardowns,
            stdlib_opaque_returns,
            stdlib_returned_arguments,
            reraises_captured_exception,
            stdlib_exception_classes,
            // The id allocator's high-water mark. Minting an id is not a decision,
            // and the node that carries it is hashed where it lands.
            node_ids: _,
            // Derived, and held in a map whose iteration order is not stable —
            // hashing it would make two encodings of one program differ.
            errors: _,
            cold_functions,
            cold_if_arms,
            unpredictable_branches,
            purity,
            termination,
            nonneg_values,
            loop_guard_ranges,
            fn_return_bounds,
            discharged_faults,
            class_invariants,
            call_interface_facts,
            subclass_closure,
            trait_dispatch_rows,
            trait_call_dispatchers,
            class_teardown_fns,
            enum_teardowns,
            tuple_structs,
            trait_destroy_fns,
            trait_impl_closure,
            layout_repr,
            field_slots,
            inline_fields,
            requires_zero_init,
            uses_simd,
            uses_hash_key,
            uses_arena,
            uses_exceptions,
            program_weak_free,
            is_stdlib_build,
            // Published by the sema entry point after the schedule this hash
            // brackets, so no pass can have changed it.
            link_libs: _,
            // Stamped before the first pass and never rewritten by one.
            planned_simd: _,
            impl_methods,
            trait_default_impls,
            trait_edge_args,
            class_when_methods,
            trait_box_rows,
            address_taken,
            // The per-analysis has-run bitmask: an analysis flips its own bit from
            // the schedule's `on_ran` hook inside the window this hash brackets, so
            // hashing it would report every analysis as having changed something.
            analyses_run: _,
            owned_string_array_fields,
            thread_local_shared_classes,
            ownership_proofs,
        } = self;
        let OwnershipProofs {
            sharing_witnesses,
            field_payloads,
            shared_payload_arrays,
        } = ownership_proofs;

        // Declarations. The type table carries the layout a class was written
        // with, and an instantiation appended by lowering is a change to it.
        ordered(types, h);
        ordered(globals, h);
        // The bytes, not the count: a rewrite of an interned literal that mints no
        // new entry is still a change.
        ordered(strings, h);

        // Front-end facts about the merged stdlib surface.
        unordered(stdlib_handle_classes, h);
        unordered(stdlib_classes, h);
        unordered(type_modules, h);
        unordered(stdlib_handle_teardowns, h);
        unordered(stdlib_opaque_returns, h);
        unordered(stdlib_returned_arguments, h);
        // A lowering fact that feeds `may_throw`, so it is hashed like one: a
        // verb's registration moves the seed set, and that moves every caller's
        // poll.
        unordered(reraises_captured_exception, h);
        unordered(stdlib_exception_classes, h);

        // Effects and purity.
        unordered(cold_functions, h);
        unordered(cold_if_arms, h);
        unordered(unpredictable_branches, h);
        unordered(purity, h);
        unordered(termination, h);
        unordered(discharged_faults, h);

        // Destruction and ownership.
        unordered(owned_string_array_fields, h);
        unordered(thread_local_shared_classes, h);
        unordered(enum_teardowns, h);
        unordered(tuple_structs, h);
        ordered(sharing_witnesses, h);
        unordered(shared_payload_arrays, h);
        field_payloads.is_some().hash(h);
        if let Some(FieldPayloadOwnership {
            owned_strings,
            shared_slots,
        }) = field_payloads
        {
            unordered(owned_strings, h);
            unordered(shared_slots, h);
        }

        // The proof tables: what a guard was allowed to drop, and on what bound.
        unordered(nonneg_values, h);
        unordered(loop_guard_ranges, h);
        unordered(fn_return_bounds, h);
        unordered(class_invariants, h);
        unordered(call_interface_facts, h);

        // Dispatch.
        unordered(subclass_closure, h);
        unordered(trait_dispatch_rows, h);
        unordered(trait_call_dispatchers, h);
        unordered(class_teardown_fns, h);
        unordered(trait_destroy_fns, h);
        unordered(trait_impl_closure, h);
        unordered(address_taken, h);
        ordered(impl_methods, h);
        ordered(trait_default_impls, h);
        ordered(trait_edge_args, h);
        ordered(class_when_methods, h);
        ordered(trait_box_rows, h);

        // Layout. Whether a class carries an RTTI header, and whether a fresh
        // allocation of it needs its zero-fill — neither is written anywhere else,
        // and both are what codegen emits.
        unordered(requires_zero_init, h);

        // Where a field sits, and whether its child lives inside the parent. Both
        // are side tables in which an absent entry means declaration order and a
        // pointer field, so an un-run analysis reads as the authored layout.
        // Neither is stamped on `HirField`; `layout_repr` is the
        // author's refusal of both and what codegen reads to set the packed flag.
        unordered(layout_repr, h);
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
        debug_hash(uses_arena, h);
        debug_hash(uses_exceptions, h);
        debug_hash(program_weak_free, h);
        debug_hash(is_stdlib_build, h);
    }
}
