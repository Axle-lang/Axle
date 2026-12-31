//! Internal-invariant diagnostics — surfaced when a compiler stage
//! observes state that an earlier pass should have prepared. They
//! route through the normal diagnostic channel so a tooling change
//! that skips a pass shows up as a real error instead of a process
//! abort.
//!
//! `internal.rs` is strictly compiler-bug territory; the user-facing
//! `wrong_argument_count` (E0006) lives in `error/msg/access.rs` next
//! to the other call-site diagnostics.

use axle_hir_core::ids::LocalId;
use axle_hir_core::positions::FieldIndex;

use axle_diagnostics::Span;

use axle_sema_ownership::decide::Refusal;
use axle_sema_ownership::CountRefusal;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

impl SemanticError {
    def_error!(
        pre_pass_missing(what: &str) = E0001,
        "internal: pre-registration pass did not register {what}; \
         this is a compiler bug — please report it"
    );

    def_error!(
        stdlib_metadata_unknown_type(name: &str) = E0001,
        "internal: stdlib metadata references unknown type `{name}` — \
         the compiled `stdlib_meta.bin` is out of sync with the running \
         compiler. Rebuild the stdlib (clean + rebuild `axle_stdlib`)"
    );

    def_error!(
        cleanup_local_type_missing(local_id: LocalId) = E0001,
        "internal: cleanup pass observed LocalId({local_id}) registered for \
         scope-exit cleanup but absent from the function's local type table; \
         the per-function local table fell out of sync with the scope tracker. \
         This is a compiler bug — please report it"
    );

    def_error!(
        ownership_loop_unsettled(walk: &str, turns: u32) = E0001,
        "internal: the {walk} walk of this loop was still changing after {turns} \
         turns, more than its body and its lattice allow; a use of a moved or \
         released binding could be accepted past this point. This is a compiler \
         bug — please report it"
    );

    def_error!(
        drop_insertion_scope_imbalance() = E0001,
        "internal: drop_insertion observed an empty scope stack at a \
         pop / last_mut site where one was expected; the per-block push / \
         pop discipline drifted. This is a compiler bug — please report it"
    );

    def_error!(
        drop_flag_door_unreached(local_id: LocalId, planned: usize, reached: usize) = E0001,
        "internal: drop_insertion planned {planned} departure(s) of LocalId({local_id}) \
         behind its drop flag and the walk reached {reached}; a departure the walk \
         does not mark would leave the flag clear while the value leaves, and the \
         exit would release it a second time. This is a compiler bug — please \
         report it"
    );

    def_error!(
        drop_insertion_unreleased_storage(function: &str, count: usize) = E0001,
        "internal: `{function}` acquires storage that no exit releases and no \
         producer handed to another owner ({count} allocation(s)); set \
         `AXLE_OWNERSHIP_AUDIT` to name them. This is a compiler bug — please \
         report it"
    );

    def_error!(
        inheritance_clause_refused(name: &str) = E0001,
        "internal: the inheritance clause of `{name}` found its type slot \
         reserved as neither a class nor an exception; the pre-registration \
         pass and the clause pass disagree on the declaration. This is a \
         compiler bug — please report it"
    );

    def_error!(
        retention_unconverged(rounds: usize) = E0001,
        "internal: the constructor retention solve did not converge in {rounds} \
         rounds; every verdict only climbs, so the walk lost that property. \
         This is a compiler bug — please report it"
    );

    def_error!(
        callee_returns_refinement_lost(function: &str) = E0001,
        "internal: the call verdict of `{function}` is proven before the \
         teardown walks and lost once they are known; the refined solve must \
         prove at least what the early one did. This is a compiler bug — \
         please report it"
    );

    def_error!(
        stdlib_metadata_id_drift(what: &str, id: u32) = E0001,
        "internal: stdlib metadata carried a {what} id ({id}) with no \
         user-program mapping — the compiled `stdlib_meta.bin` id tables \
         fell out of sync with the running compiler (collector / remapper \
         lockstep break). Rebuild the stdlib (clean + rebuild `axle_stdlib`)"
    );

    def_error!(
        stdlib_metadata_class_cycle(name: &str) = E0001,
        "internal: stdlib metadata describes a class hierarchy that cycles \
         through `{name}`'s `extends` chain — the compiled `stdlib_meta.bin` \
         is malformed. Rebuild the stdlib (clean + rebuild `axle_stdlib`)"
    );

    def_error!(
        stdlib_metadata_cross_class_method_slot(class: &str, callee: &str) = E0001,
        "internal: `{class}`'s carried generic body calls a method on `{callee}`, \
         and a carried body addresses methods by the stdlib build's slot \
         numbers. This pass re-maps `{class}`'s own slots and is handed no \
         table for `{callee}`, so the call would dispatch through whichever \
         method inherited that slot on the user side. `{class}` dispatches \
         nothing rather than dispatching wrongly: route the call through a \
         method of `{class}`, or through a free function"
    );

    def_error!(
        stdlib_metadata_parent_layout_unfinished(child: &str, parent: &str) = E0001,
        "internal: `{child}` inherits `{parent}`, whose own layout is not \
         finished — `{parent}` was reached again through one of its own \
         descendants before it could be laid out, so `{child}` has no \
         inherited fields to prepend. Declaring `{parent}`'s field as the \
         base type, or breaking the reference, is what the stdlib source has \
         to change"
    );

    def_error!(
        builtin_generic_wrapper_desync(name: &str) = E0001,
        "internal: `builtin_generic_wrapper` accepted `{name}` but the \
         resolver has no constructor arm for it; the two lists fell out \
         of sync. This is a compiler bug — please report it"
    );

    def_error!(
        vector_op_has_no_method_form(op: &str, built_by: &str) = E0001,
        "internal: `{op}` reached the vector-method dispatcher; it has no \
         method form and should only be built by `{built_by}`. This is a \
         compiler bug — please report it"
    );

    def_error!(
        invalid_compound_operator() = E0001,
        "internal: compound-assignment lowering received an operator that \
         is neither arithmetic, bitwise, nor short-circuit; the parser's \
         `compound_to_binary_op` table and sema's `classify_*` table fell \
         out of sync. This is a compiler bug — please report it"
    );

    def_error!(
        inferred_leaked_into_hir() = E0001,
        "internal: an `Inferred` type reached HIR construction; sema should \
         have resolved every `auto` / inferred annotation before lowering. \
         This is a compiler bug — please report it"
    );

    def_error!(
        pass_schedule_invalid(detail: &str) = E0001,
        "internal: a pass schedule failed its order validation ({detail}); \
         the schedule table and its `requires` fell out of sync. This is a \
         compiler bug — please report it"
    );

    def_error!(
        drop_insertion_without_escape_verdict() = E0001,
        "internal: `drop_insertion` ran before the escape analysis, so no \
         allocation carries a verdict to read; the pass schedule is out of \
         order. This is a compiler bug — please report it"
    );

    def_error!(
        enum_teardown_not_sole(holder: &str, field: &str) = E0001,
        "internal: the destructor of `{holder}` still releases the enum payload \
         of `{field}`, but the field plan found a second holder of that payload \
         (a copy of the field, or a store that does not move a unique owner in), \
         so the release would free storage a live name still reads. The pruning \
         of unproven teardowns missed it. This is a compiler bug — please report it"
    );

    def_error!(
        constructor_field_release_not_named(constructor: &str, field: FieldIndex) = E0001,
        "internal: the constructor `{constructor}` releases field #{field} when \
         it raises, but its raising-path owner does not name that field, so the \
         release rests on no proof that nothing else holds the value. This is a \
         compiler bug — please report it"
    );

    def_error!(
        enum_teardown_missing(holder: &str, field: &str) = E0001,
        "internal: the field plan proves `{holder}` the only holder of the enum \
         payload of `{field}`, but no destructor of `{holder}` releases it, so \
         the payload leaks at teardown. The destructor's existence or its \
         candidate teardown was lost before the plan was solved. This is a \
         compiler bug — please report it"
    );

    def_error!(
        lowering_invariant_broken(pass: &str, detail: &str) = E0001,
        "internal: `{pass}` found its input breaking an invariant an earlier \
         stage establishes ({detail}). This is a compiler bug — please report it"
    );

    def_error!(
        allocation_without_release_verdict() = E0001,
        "internal: `drop_insertion` left this allocation with no release \
         verdict, so nothing says who releases it. A producer that handles \
         its shape files none. This is a compiler bug — please report it"
    );

    def_error!(
        store_without_release_verdict() = E0001,
        "internal: `drop_insertion` left this store with no verdict on the value \
         it displaces, so nothing says whether it is released. A reclaim that \
         handles its shape files none. This is a compiler bug — please report it"
    );

    def_error!(
        value_released_twice() = E0001,
        "internal: the finished body releases a value here a second time, after \
         every path to this point released it. A pass copied or moved a release. \
         This is a compiler bug — please report it"
    );

    /// The decision centre refused the site: the refusal's prose lives here,
    /// with the other diagnostic text, not on the kernel's verdict.
    pub fn allocation_release_refused(refusal: Refusal, span: Span) -> Self {
        let reason = match refusal {
            Refusal::NoRuleClaimed => {
                "the value outlives its frame and no departure accounts for it"
            }
            Refusal::TwoRulesClaimed => "two departures on one path each claim the release",
            Refusal::MixedArms => "exclusive branches answer with different kinds of owner",
        };
        Self::new(
            ErrorCode::E0001,
            format!(
                "internal: `drop_insertion` could not decide who releases this \
                 allocation ({reason}). This is a compiler bug — please report it"
            ),
            span,
        )
    }

    def_error!(
        count_without_verdict() = E0001,
        "internal: `drop_insertion` never settled whether this `Shared` name gives its \
         count back. This is a compiler bug — please report it"
    );

    /// The count rule refused a name: what was seen of it cannot all be true.
    pub fn count_refused(refusal: CountRefusal, span: Span) -> Self {
        let reason = match refusal {
            CountRefusal::DroppedWithoutARaise => {
                "its count came with the value, yet the raise and the return were both dropped"
            }
            CountRefusal::ConsumedWithoutACount => {
                "a transition consumes a count this name never took"
            }
            CountRefusal::SettledTwice => "two walks of its declaration answered differently",
        };
        Self::new(
            ErrorCode::E0001,
            format!(
                "internal: `drop_insertion` could not decide whether this `Shared` name \
                 gives its count back ({reason}). This is a compiler bug — please report it"
            ),
            span,
        )
    }

    def_error!(
        handle_store_not_cleared(handle: &str) = E0001,
        "internal: a store of launch handle `{handle}` was not followed by the \
         statement clearing it, so the exit cancel would abandon a task its new \
         holder still awaits. This is a compiler bug — please report it"
    );

    def_error!(
        reached_body_already_dropped(function: &str) = E0001,
        "internal: `{function}` is reached by the program, but its body was \
         dropped before the checks as one nothing reaches; a step after that \
         pruning minted a call the pruning could not see. This is a compiler \
         bug — please report it"
    );

    def_error!(
        instantiation_shape_invalid(name: &str) = E0001,
        "internal: instantiating generic template `{name}` produced a type \
         shape that is neither `User` / `HeapOwned` / `HeapShared` nor a \
         reported `Error`; the allocation site cannot reduce it to a class \
         `TypeId`. This is a compiler bug — please report it"
    );

    def_error!(
        instance_name_not_registered(instance: &str) = E0001,
        "internal: generic instance `{instance}` was instantiated but its name \
         was not registered for the crate being lowered, so a nested occurrence \
         of it cannot be resolved. This is a compiler bug — please report it"
    );

    def_error!(
        generic_method_clone_failed(class: &str) = E0001,
        "internal: cloning a method of generic class `{class}` for one of \
         its instantiations failed (an invalid template FunctionId or a \
         symbol-mangling failure); silently dropping it would compact the \
         instance's method table and shift every later MethodId slot, \
         mis-dispatching the instance. This is a compiler bug — please \
         report it"
    );
}

/// Per-kind `pre_pass_missing` label formatters — keep the diagnostic
/// wording identical across the seven `lower_decls` registration
/// sites without re-inlining `format!`. The returned string is the
/// `what` argument of [`SemanticError::pre_pass_missing`].
pub mod pre_pass_label {
    use axle_hir::program::DeclaredKind;

    pub fn function(name: &str) -> String {
        format!("top-level fn `{}`", name)
    }
    /// The label of a top-level type declaration, from the kind its
    /// reservation carries. The one place a `DeclaredKind` becomes the noun a
    /// diagnostic uses.
    pub fn type_decl(kind: DeclaredKind, name: &str) -> String {
        match kind {
            DeclaredKind::Struct => format!("struct `{}`", name),
            DeclaredKind::Class => format!("class `{}`", name),
            DeclaredKind::Exception => format!("exception `{}`", name),
            DeclaredKind::Trait => format!("trait `{}`", name),
            DeclaredKind::Enum => format!("enum `{}`", name),
            DeclaredKind::Alias => format!("type alias `{}`", name),
        }
    }
    pub fn method(key: &str) -> String {
        format!("class method `{}`", key)
    }
    pub fn constructor(key: &str) -> String {
        format!("constructor `{}`", key)
    }
    pub fn destructor(key: &str) -> String {
        format!("destructor `{}`", key)
    }
}
