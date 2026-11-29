//! A `string` field's *superseded* value is released, and only where the
//! program proved it is safe.
//!
//! `drop_insertion` snapshots the old value of an owned field before a
//! `receiver.field = V` store and frees the snapshot right after the store, so
//! `V` is computed against a buffer that is still live. Every other owning field shape is
//! settled by its type; a `string` is not — the same type holds a literal, whose
//! release is a fault on static storage, and a fresh buffer, whose absence of one
//! is an allocation per store. So the eligibility reads
//! `owned_string_fields`, and this file is what says it reads it: with the fact
//! wired to a constant `false`, the class below emitted no release at all and
//! every rebind leaked a buffer the destructor never sees.
//!
//! Read on the **HIR**, not the IR, for the reason `emit::emit_hir` states:
//! the reclaim is one statement sema chose to splice, and by the time it is IR
//! it is a call indistinguishable from the destructor's own release of the same
//! field. The `-O3` module has all three methods inlined into `main`, where a
//! count answers nothing.
//!
//! The three assertions are one property in three directions, and the sample
//! carries all three so a fix in either direction cannot pass alone: the owning
//! class must release, the literal-storing class must not, and the class whose
//! new value reads the old one must release too, from the snapshot, because
//! the free runs after the concatenation has finished reading.

use super::support::{emit_hir, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/classes/class_string_field_rebind_releases_the_superseded_buffer.axle";

/// The old shape of the reclaim, a free of the field itself. It runs before the
/// store, so no body may carry it any more.
const FREE_OF_THE_FIELD: &str = "string_free(self.field#0)";

/// The read of the field the reclaim takes before the store, as the HIR dump
/// prints the tail of its declaration.
const SNAPSHOT_TAIL: &str = "= self.field#0;";

/// The store itself, for a field addressed through the method's `self`.
const STORE_HEAD: &str = "self.field#0 = ";

/// The release of the snapshot, a free of a local rather than of the field.
const SNAPSHOT_FREE_HEAD: &str = "string_free(local#";

/// The order a reclaimed rebind has in the dump: a snapshot of the field, the
/// store, then the free of the snapshot.
///
/// Positions are line numbers inside the body, found by the shape of each line
/// and not by a local's number, which the dump assigns by slot order.
fn assert_snapshot_store_release_order(body: &str) {
    let lines: Vec<&str> = body.lines().map(str::trim).collect();
    let position = |shape: &dyn Fn(&str) -> bool| lines.iter().position(|line| shape(line));
    let snapshot = position(&|line| {
        (line.starts_with("let ") || line.starts_with("var ")) && line.ends_with(SNAPSHOT_TAIL)
    });
    let store = position(&|line| line.starts_with(STORE_HEAD));
    let release = position(&|line| line.starts_with(SNAPSHOT_FREE_HEAD));
    assert!(
        matches!((snapshot, store, release), (Some(a), Some(b), Some(c)) if a < b && b < c),
        "the superseded buffer must be snapshotted, then the store run, then the \
         snapshot freed (snapshot {snapshot:?}, store {store:?}, free {release:?}):\n{body}"
    );
    assert!(
        !body.contains(FREE_OF_THE_FIELD),
        "a free of the field itself would run before the store reads it:\n{body}"
    );
}

/// The body of one function in the dump, by the name the dump prints.
///
/// Scoped rather than searched flat: the same statement appears in each class's
/// synthesised destructor, which releases the field's *final* value and is a
/// different decision entirely. A whole-dump `contains` therefore answers "yes"
/// on a program where no reclaim was spliced at all — the trap
/// `owned_string_elems_ir` documents one file over.
fn body_of<'a>(hir: &'a str, name: &str) -> &'a str {
    let needle = format!(" {name} {{");
    let start = hir
        .find(&needle)
        .unwrap_or_else(|| panic!("no `{name}` in the HIR dump:\n{hir}"));
    let rest = &hir[start..];
    let end = rest.find("\n    },").map(|i| i + 6).unwrap_or(rest.len());
    &rest[..end]
}

/// Every store writes a fresh producer, so each rebind supersedes a buffer this
/// object owns and nothing else names.
#[test]
fn owned_string_field_rebind_releases_the_superseded_buffer() {
    let hir = emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the rebind sample");
    let set = body_of(&hir, "Slot.set");
    assert_snapshot_store_release_order(set);
}

/// One literal store makes the whole field borrowed. Freeing here faults on
/// static storage, which is why the fact is program-wide and not per-store.
#[test]
fn literal_string_field_rebind_releases_nothing() {
    let hir = emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the rebind sample");
    let set = body_of(&hir, "Mixed.set");
    assert!(
        !set.contains(FREE_OF_THE_FIELD) && !set.contains(SNAPSHOT_FREE_HEAD),
        "a `string` field written from a literal holds static storage and must \
         not be released — this is a fault, not a leak:\n{set}"
    );
}

/// The new value reads the old one. The release is a free of a snapshot taken
/// before the store and run after it, so the concatenation has finished reading
/// the buffer by the time it is freed, and the superseded buffer is released
/// like any other.
#[test]
fn self_reading_string_field_rebind_releases_the_snapshot_after_the_store() {
    let hir = emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the rebind sample");
    let grow = body_of(&hir, "SelfRead.grow");
    assert_snapshot_store_release_order(grow);
}
