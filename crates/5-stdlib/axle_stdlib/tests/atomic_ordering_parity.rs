//! The ordering the native atomic shims apply equals the ordering the compiler
//! stamps for the same method.
//!
//! Two hand-kept tables state one fact: `native/concurrent/atomics.rs` passes a
//! `core::sync::atomic::Ordering` per method, and
//! `axle_hir_core::tables::atomics::AtomicLowering::for_symbol` names the ordering codegen emits in
//! place of the call. A method inlined at one ordering and called at another
//! gives the same program two memory models depending on the optimiser, so the
//! native source is read here and every exported method is held to the stamp.

use std::fs;
use std::path::PathBuf;

use axle_hir_core::tables::atomics::{AtomicLowering, AtomicOrdering};

const EXPORT_PREFIX: &str = "fn __axle_stdlib_concurrent_Atomic";
const ORDERING_PATH: &str = "AtomicOrdering::";

/// The production half of the native file: the in-file tests call the same
/// methods and would add orderings of their own.
fn native_source() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("native/concurrent/atomics.rs");
    // The block finders below match LF-terminated lines; a checkout with CRLF
    // endings must read the same as one without.
    let text = fs::read_to_string(&path)
        .expect("native atomics source is readable")
        .replace("\r\n", "\n");
    match text.find("#[cfg(test)]") {
        Some(end) => text[..end].to_owned(),
        None => text,
    }
}

/// The text from `start` to the first line that is exactly `close`.
fn block_from<'a>(text: &'a str, start: usize, close: &str) -> &'a str {
    let rest = &text[start..];
    let end = rest.find(close).unwrap_or(rest.len());
    &rest[..end]
}

fn identifier_at(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// Every `AtomicOrdering::<Name>` the text spells, in order.
fn orderings_in(text: &str) -> Vec<&str> {
    text.match_indices(ORDERING_PATH)
        .map(|(at, _)| identifier_at(&text[at + ORDERING_PATH.len()..]))
        .collect()
}

/// The native orderings a method of `class` applies, found by following the
/// export to the `impl` method it calls.
fn native_orderings<'a>(source: &'a str, export_body: &str, class: &str) -> Vec<&'a str> {
    let after_closure = export_body
        .find("|a|")
        .map(|at| &export_body[at + "|a|".len()..])
        .expect("an exported atomic method calls its impl method in a closure over `a`");
    let call = after_closure
        .find("a.")
        .map(|at| identifier_at(&after_closure[at + "a.".len()..]))
        .expect("the closure calls the impl method on `a`");
    let impl_start = source
        .find(&format!("impl {class} {{"))
        .expect("the class has an impl block");
    let impl_block = block_from(source, impl_start, "\n}\n");
    let method_start = impl_block
        .find(&format!("pub fn {call}("))
        .expect("the impl holds the called method");
    orderings_in(block_from(impl_block, method_start, "\n    }\n"))
}

/// Whether the orderings a native method spells are the ones `ordering` states.
fn applies(applied: &[&str], ordering: AtomicOrdering) -> bool {
    match ordering {
        // A compare-and-set spells its success and failure orderings both.
        AtomicOrdering::SequentiallyConsistent => {
            !applied.is_empty() && applied.iter().all(|word| *word == "SeqCst")
        }
        AtomicOrdering::Acquire => applied == ["Acquire"],
        AtomicOrdering::Release => applied == ["Release"],
        // Success first, then failure: a failure cannot release, so it degrades
        // to acquire.
        AtomicOrdering::AcquireRelease => applied == ["AcqRel", "Acquire"],
    }
}

fn exports(source: &str) -> Vec<(String, usize)> {
    source
        .match_indices(EXPORT_PREFIX)
        .map(|(at, _)| {
            let name_start = at + "fn ".len();
            (identifier_at(&source[name_start..]).to_owned(), name_start)
        })
        .collect()
}

#[test]
fn test_native_orderings_equal_the_stamped_lowering() {
    let source = native_source();
    let mut checked = 0;
    for (name, start) in exports(&source) {
        if name.ends_with("_new") || name.ends_with("___release") {
            continue;
        }
        let lowering = AtomicLowering::for_symbol(&name)
            .unwrap_or_else(|| panic!("`{name}` is exported but has no AtomicLowering"));
        let class = name
            .strip_prefix("__axle_stdlib_concurrent_")
            .and_then(|rest| rest.split('_').next())
            .expect("an export names its class");
        let body = block_from(&source, start, "\n}\n");
        let applied = native_orderings(&source, body, class);
        assert!(
            applies(&applied, lowering.ordering),
            "`{name}`: native orderings {applied:?} differ from the stamped {:?}",
            lowering.ordering
        );
        checked += 1;
    }
    assert!(checked >= 26, "only {checked} atomic exports were compared");
}

#[test]
fn test_native_source_reader_sees_a_mismatch() {
    let source = "impl AtomicI32 {\n    pub fn get_acquire(&self) -> i32 {\n        self.0.load(AtomicOrdering::SeqCst)\n    }\n}\n";
    let export = "fn __axle_stdlib_concurrent_AtomicI32_getAcquire(handle: i64) -> i32 {\n    handles::with_or_default::<AtomicI32, i32>(handle, 0, |a| a.get_acquire())\n";
    let applied = native_orderings(source, export, "AtomicI32");
    assert_eq!(applied, ["SeqCst"]);
    assert!(!applies(&applied, AtomicOrdering::Acquire));
    assert!(applies(&applied, AtomicOrdering::SequentiallyConsistent));
}
