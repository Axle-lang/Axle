//! Names of the locals, fields and functions the compiler mints: lifted
//! temporaries, coroutine frame parts, outlined tails and the fallback labels a
//! diagnostic prints when a source name was never recorded.
//!
//! Each convention lives here once so the pass that mints a name and the pass
//! that recognises it cannot drift. A `$` in a produced name cannot appear in a
//! source identifier.

use crate::ids::{LocalId, ParamId};
use crate::positions::FieldIndex;

use super::member_keys::is_internal;

/// What every ownership temporary starts with ([`own_argument_temp`],
/// [`own_operand_temp`], [`own_tail_temp`], [`own_discarded_temp`]). The `$`
/// cannot appear in a source identifier, so the prefix names a local the author
/// never wrote.
pub const OWN_TEMP_PREFIX: &str = "own$";

/// What [`own_operand_temp`] names start with: [`OWN_TEMP_PREFIX`] and the
/// operand marker.
pub const OWN_OPERAND_TEMP_PREFIX: &str = "own$operand$";

/// Whether `name` belongs to a local the compiler minted rather than one the
/// author declared: an [`is_internal`] name (`__` or `$` prefixed) or an
/// ownership temporary.
///
/// A check that reports on the author's bindings asks this, because a temporary
/// has no declaration to blame and its release is filed by the pass that made it.
pub fn is_compiler_temporary(name: &str) -> bool {
    is_internal(name) || name.starts_with(OWN_TEMP_PREFIX)
}

/// Name of the local that carries an owned rvalue argument lifted ahead of the
/// call it was passed to, so a release can be filed against it. The `$` cannot
/// appear in a user identifier, so it never collides with a real local.
///
/// Example: `own_argument_temp(LocalId::new(4))` → `"own$arg$4"`.
pub fn own_argument_temp(local: LocalId) -> String {
    format!("{OWN_TEMP_PREFIX}arg${local}")
}

/// Name of the local that carries a plain scalar operand evaluated ahead of a
/// later operand's lifted argument, so the lifted value runs after it. Same `$`
/// reasoning as [`own_argument_temp`].
///
/// Example: `own_operand_temp(LocalId::new(4))` → `"own$operand$4"`.
pub fn own_operand_temp(local: LocalId) -> String {
    format!("{OWN_OPERAND_TEMP_PREFIX}{local}")
}

/// Name of the local that carries a block's value once its tail call's
/// arguments needed statements ahead of it. Same `$` reasoning as
/// [`own_argument_temp`].
///
/// Example: `own_tail_temp(LocalId::new(4))` → `"own$tail$4"`.
pub fn own_tail_temp(local: LocalId) -> String {
    format!("{OWN_TEMP_PREFIX}tail${}", local)
}

/// Name of the local that holds an owned value a statement computes and
/// discards (`make();` for a `make` handing back a `Shared<T>`), so the
/// scope exit releases it. Same `$` reasoning as [`own_argument_temp`].
///
/// Example: `own_discarded_temp(LocalId::new(4))` → `"own$discard$4"`.
pub fn own_discarded_temp(local: LocalId) -> String {
    format!("{OWN_TEMP_PREFIX}discard${local}")
}

/// The function a heavy branch of `parent` is moved into so `parent` folds
/// small (`axle_sema_passes::hir_passes::branch_outline`). The `$` cannot appear in a
/// source identifier, so the name never collides with user code.
pub fn outlined_tail(parent: &str) -> String {
    format!("{parent}$tail")
}

/// Synthetic class name for the coroutine frame of a machine —
/// the heap struct holding `__state` (word 0), the moved-in params,
/// the frame-resident locals and the pending-handle slots. The `$`
/// can't appear in a source identifier, so frame classes can never
/// collide with (or be named by) user code.
pub fn machine_frame_name(fn_name: &str) -> String {
    format!("__MachineFrame${}", fn_name)
}

/// The marker [`machine_clone_name`] appends.
const MACHINE_CLONE_SUFFIX: &str = "$machine";

/// The name of a plain function's machine clone — the second body a `spawn`
/// runs as a state machine. The `$` keeps it from colliding with, or being
/// named by, a source identifier, and the stem keeps the natural function's
/// name readable in a dump or a diagnostic.
pub fn machine_clone_name(fn_name: &str) -> String {
    format!("{fn_name}{MACHINE_CLONE_SUFFIX}")
}

/// The name a diagnostic shows for `fn_name`: a machine clone answers for the
/// function it was cut from, whose name is the one the source wrote.
pub fn natural_function_name(fn_name: &str) -> &str {
    fn_name
        .strip_suffix(MACHINE_CLONE_SUFFIX)
        .unwrap_or(fn_name)
}

/// Field 0 of every coroutine frame — the state word the runtime
/// pump reads. The name is shared by the frame synthesiser and any
/// diagnostic that renders the frame layout.
pub const MACHINE_STATE_FIELD: &str = "__state";

/// Frame-field index of [`MACHINE_STATE_FIELD`]. The state word is always
/// the first field, so the synthesiser (which pushes it first), the
/// state-store rewrite, and the dispatch's `__state == k` read all key
/// off this one constant — if the layout ever prefixes another word,
/// the three sites move together.
pub const MACHINE_STATE_FIELD_INDEX: FieldIndex = FieldIndex::new(0);

/// The rewritten resume function's sole parameter (the frame
/// pointer).
pub const MACHINE_FRAME_PARAM_NAME: &str = "__frame";

/// The id of [`MACHINE_FRAME_PARAM_NAME`]. The rewrite replaces every original
/// parameter reference with a frame field before any `Param` node of this id
/// is minted, so it can never collide with a source parameter; the lowering
/// that reads the frame back names it through this constant.
pub const MACHINE_FRAME_PARAM_ID: ParamId = ParamId::new(0);

/// Pending-handle slot appended to a frame per await site.
pub fn machine_pend_field_name(index: FieldIndex) -> String {
    format!("__pend_{}", index)
}

/// Deadline slot appended to a frame per await site that has one.
pub fn machine_deadline_field_name(index: FieldIndex) -> String {
    format!("__deadline_{}", index)
}

/// Temporary minted by await normalisation
/// (`let __awN = await fut;`).
pub fn machine_await_temp_name(id: LocalId) -> String {
    format!("__aw_{}", id)
}

/// Temporary minted by await normalisation for an operand written before a wait
/// (`let __op_N = first();` in `first() + await second`).
pub fn machine_operand_temp_name(id: LocalId) -> String {
    format!("__op_{}", id)
}

/// Temporary minted by await normalisation for what a choice that waits yields,
/// or for which of its arms runs (`let __ch_N; if (c) { __ch_N = a; } …`).
pub fn machine_choice_temp_name(id: LocalId) -> String {
    format!("__ch_{}", id)
}

/// Flag minted by machine lowering for a loop that waits: false until the loop
/// has run one turn (`let __lpN = false;`).
pub fn machine_loop_turned_name(id: LocalId) -> String {
    format!("__lp_{}", id)
}

/// Temporary minted by machine lowering to hold a frame field a `throw` hands
/// to its exception (`let __thwN = __frame.field; throw E(__thwN);`).
///
/// The read is hoisted so the frame slot can be cleared before the exception
/// leaves: the frame's teardown descriptor still frees the field on the paths
/// that do not throw.
pub fn machine_throw_temp_name(id: LocalId) -> String {
    format!("__thw_{}", id)
}

/// Temporary minted by machine lowering to hold a frame field a departing value
/// leaves (`let __dep_N = __frame.field; __frame.field = null; eat(__dep_N);`),
/// so the slot is clear before the move and the teardown cannot free it again.
pub fn machine_departure_temp_name(id: LocalId) -> String {
    format!("__dep_{}", id)
}

/// Temporary minted by the reference-count balance to read once a `Shared`
/// source that runs a call (`let __shrN = slots[next()];`), so the count it
/// raises is raised on the value handed on.
pub fn shared_read_temp_name(id: LocalId) -> String {
    format!("__shr{}", id)
}

/// Temporary minted by the materialize-temps pass to hoist an owned
/// string subexpression into its own local (`let __strtmpN = …;`).
pub fn string_temp_name(id: LocalId) -> String {
    format!("__strtmp{}", id)
}

/// Entry binding minted by drop-insertion for an `own` parameter this scope is
/// the sole owner of (`let __owned_xs = xs;`).
///
/// `own` transfers the storage, and a scope releases what it holds through a
/// *declaration* — the release is filed against one and the emission order is
/// keyed by one. The binding is what an author writes to obtain the release;
/// the pass writes the same thing, under a name minted here so the convention
/// has one home rather than a `format!` in the pass.
pub fn owned_param_binding_name(param: &str) -> String {
    format!("__owned_{}", param)
}

/// Temporary minted by drop-insertion to hold a part of the place a store writes,
/// when the value of the store is read
/// (`f(made().node = b)` is `f({ let __placeN = made(); … })`).
pub fn store_target_name(id: LocalId) -> String {
    format!("__place{}", id)
}

/// Temporary minted by drop-insertion to hold a return value across the
/// scope-exit releases (`let __retN = <value>; …frees…; return __retN;`).
pub fn return_temp_name(id: LocalId) -> String {
    format!("__ret{}", id)
}

/// What a field-release temporary starts with. The `$` cannot appear in a
/// source identifier, so the prefix names a local only [`field_release_temp`]
/// mints.
const FIELD_RELEASE_TEMP_PREFIX: &str = "__fieldrel$";

/// What a drop flag starts with. The `$` cannot appear in a source identifier,
/// so the prefix names a local only [`moved_flag_temp`] mints.
const MOVED_FLAG_TEMP_PREFIX: &str = "__moved$";

/// Name of the boolean that records, at run time, whether `local` was handed to
/// a callee that releases it: the scope-exit release of `local` runs only while
/// the flag is clear.
///
/// Example: `moved_flag_temp(LocalId::new(4))` → `"__moved$4"`.
pub fn moved_flag_temp(local: LocalId) -> String {
    format!("{MOVED_FLAG_TEMP_PREFIX}{local}")
}

/// What the owner of a chosen branch is stated in. The `$` cannot appear in a
/// source identifier, so the prefix names a local only [`foreign_branch_temp`]
/// mints.
const FOREIGN_BRANCH_TEMP_PREFIX: &str = "__foreign$";

/// Name of the boolean that records, at run time, whether the branch that gave
/// `local` its value yielded storage somebody else releases.
///
/// Example: `foreign_branch_temp(LocalId::new(4))` → `"__foreign$4"`.
pub fn foreign_branch_temp(local: LocalId) -> String {
    format!("{FOREIGN_BRANCH_TEMP_PREFIX}{local}")
}

/// Name of the local a destructor binds a copy of an enum field to, so the
/// tag-keyed payload release has a local to read. The name only labels the
/// local; the whole-program field proof tells the copy apart by its
/// `LocalRole`.
///
/// Example: `field_release_temp(LocalId::new(4))` → `"__fieldrel$4"`.
pub fn field_release_temp(local: LocalId) -> String {
    format!("{FIELD_RELEASE_TEMP_PREFIX}{local}")
}

/// Fallback display label for a local whose source name was never
/// recorded — e.g. compiler-synthesised temporaries surfacing in a
/// diagnostic. Format: `local#{id}`.
pub fn fallback_local_label(id: LocalId) -> String {
    format!("local#{}", id)
}

/// Fallback display label for a parameter whose source name was
/// never recorded. Format: `param#{id}`.
pub fn fallback_param_label(id: ParamId) -> String {
    format!("param#{}", id)
}

/// Display label for a borrowed address that is not a named binding, in a
/// diagnostic about the caller's storage.
pub const ADDRESS_EXPRESSION_LABEL: &str = "<address-expression>";

/// Fallback display label for a class field whose declaring type
/// declares no field at that index — the identity the HIR carries
/// when the type table cannot name it. Format: `field#{index}`.
pub fn fallback_field_label(index: FieldIndex) -> String {
    format!("field#{}", index)
}

/// Synthetic name for the `i`-th positional parameter when the
/// frontend has no source name to attach (stdlib native bindings,
/// generated thunks, etc.). Format: `arg{i}`.
pub fn synthetic_arg_name(i: usize) -> String {
    format!("arg{}", i)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every temporary a pass can mint is recognised, and a name an author can
    /// write is not.
    #[test]
    fn test_own_operand_temp_starts_with_its_prefix() {
        let name = own_operand_temp(LocalId::new(4));
        assert!(name.starts_with(OWN_OPERAND_TEMP_PREFIX));
        assert!(OWN_OPERAND_TEMP_PREFIX.starts_with(OWN_TEMP_PREFIX));
    }

    #[test]
    fn test_every_minted_temporary_is_a_compiler_temporary() {
        let local = LocalId::new(4);
        for name in [
            own_argument_temp(local),
            own_tail_temp(local),
            own_operand_temp(local),
            own_discarded_temp(local),
            return_temp_name(LocalId::new(4)),
            store_target_name(LocalId::new(4)),
            field_release_temp(local),
            string_temp_name(LocalId::new(4)),
            machine_await_temp_name(LocalId::new(4)),
            machine_operand_temp_name(LocalId::new(4)),
            machine_choice_temp_name(LocalId::new(4)),
            machine_loop_turned_name(LocalId::new(4)),
            machine_departure_temp_name(LocalId::new(4)),
            owned_param_binding_name("xs"),
        ] {
            assert!(is_compiler_temporary(&name), "{name}");
        }
        assert!(!is_compiler_temporary("stream"));
        assert!(!is_compiler_temporary("own"));
        assert!(!is_compiler_temporary("owner"));
    }
}
