//! A `string` field's *superseded* value is released, and only where the
//! program proved it is safe.
//!
//! `drop_insertion` frees the old value of an owned field immediately before a
//! `receiver.field = V` store overwrites it. Every other owning field shape is
//! settled by its type; a `string` is not — the same type holds a literal, whose
//! release is a fault on static storage, and a fresh buffer, whose absence of one
//! is an allocation per store. So the eligibility reads
//! `owned_string_fields`, and this file is what says it reads it: with the fact
//! wired to a constant `false`, the class below emitted no release at all and
//! every rebind leaked a buffer the destructor never sees.
//!
//! Read on the **HIR**, not the IR, for the reason `support::emit_hir` states:
//! the reclaim is one statement sema chose to splice, and by the time it is IR
//! it is a call indistinguishable from the destructor's own release of the same
//! field. The `-O3` module has all three methods inlined into `main`, where a
//! count answers nothing.
//!
//! The three assertions are one property in three directions, and the sample
//! carries all three so a fix in either direction cannot pass alone: the owning
//! class must release, the literal-storing class must not, and the class whose
//! new value reads the old one must not — that free would land on the buffer
//! the concatenation is still reading.

use super::support::{emit_hir, workspace_root};

const SAMPLE: &str =
    "tests/samples/compile_pass/classes/class_string_field_rebind_releases_the_superseded_buffer.axle";

/// The reclaim statement as the HIR dump prints it, for a field addressed
/// through the method's `self`.
const RECLAIM: &str = "string_free(self.field#0)";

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
    assert!(
        set.contains(RECLAIM),
        "a `string` field every store fills with a producer must release the \
         value a rebind supersedes — without it the destructor frees the last \
         buffer and every earlier one leaks:\n{set}"
    );
}

/// One literal store makes the whole field borrowed. Freeing here faults on
/// static storage, which is why the fact is program-wide and not per-store.
#[test]
fn literal_string_field_rebind_releases_nothing() {
    let hir = emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the rebind sample");
    let set = body_of(&hir, "Mixed.set");
    assert!(
        !set.contains(RECLAIM),
        "a `string` field written from a literal holds static storage and must \
         not be released — this is a fault, not a leak:\n{set}"
    );
}

/// The new value reads the old one, so the reclaim's before-the-store free
/// would run on the buffer the concatenation is still reading.
#[test]
fn self_reading_string_field_rebind_releases_nothing() {
    let hir = emit_hir(&workspace_root().join(SAMPLE)).expect("HIR emit for the rebind sample");
    let grow = body_of(&hir, "SelfRead.grow");
    assert!(
        !grow.contains(RECLAIM),
        "a store whose value reads the field it overwrites must decline the \
         reclaim — the free is spliced before the store, so it would release \
         what the value is still reading:\n{grow}"
    );
}
