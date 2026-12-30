//! Process-wide exception-class registry: `class_name → class_id`.
//!
//! Codegen assigns each user-program class a `TypeId`; that integer
//! drives every `catch` dispatcher's compare. Native FFI code in
//! `axle_stdlib` doesn't know those ids — they vary per compilation — so
//! `main`'s prologue registers the program's `(class_name, class_id)` table
//! here in one call, and native callers look the id up by name when they throw.
//!
//! Write-once for the lifetime of a binary (re-registration overwrites
//! harmlessly — the same name always maps to the same id). `RwLock`
//! because the pattern is read-heavy: one write per class at startup,
//! a read on every native throw and every unhandled-exception
//! diagnostic.

use core::ffi::c_char;
use core::ffi::CStr;
use std::collections::HashMap;

use axle_common::lang::exception_name;

use crate::hash::FxBuildHasher;
use crate::sync::RwLock;

/// The table, on the crate's seedless hasher rather than on `RandomState`:
/// the keys are the class names the compiled program registers in `main`'s
/// prologue — fixed at compile time, never reached by a program's input — and
/// the seeded default costs an entropy read at the first registration in
/// every binary. The condition under which that trade stops holding is in
/// [`crate::hash`].
type ClassMap = HashMap<String, u32, FxBuildHasher>;

/// Built at compile time rather than behind a `OnceLock`, whose lazy-init cell
/// would leave an undefined symbol in the object holding this crate's
/// `extern "C"` entry points, followed by the linker into `std` in every
/// program. An empty `HashMap` allocates nothing until its first insertion, so
/// the static costs a lock word and an empty table.
static EXCEPTION_REGISTRY: RwLock<ClassMap> =
    RwLock::new(HashMap::with_hasher(FxBuildHasher::new()));

/// Bind `class_name` (a NUL-terminated `.rodata` string) to `class_id`
/// (the number of its compile-time `TypeId`). Not emitted by codegen, which registers
/// through [`axle_register_exception_classes`]; kept for Rust-side callers.
///
/// # Safety
/// `name_ptr` must be NUL-terminated UTF-8 (the codegen-emitted string
/// globals satisfy that). `null` is a no-op so accidental zero-init
/// globals don't panic.
#[no_mangle]
pub unsafe extern "C" fn axle_register_exception_class(name_ptr: *const c_char, class_id: u32) {
    if name_ptr.is_null() {
        return;
    }
    if let Ok(name) = CStr::from_ptr(name_ptr).to_str() {
        bind(&mut EXCEPTION_REGISTRY.write(), name, class_id);
    }
}

/// Store `name` under the short form [`id_for_name`] looks up by, so a
/// registration made under a module-qualified name stays reachable.
fn bind(registry: &mut ClassMap, name: &str, class_id: u32) {
    registry.insert(exception_name::short(name).to_string(), class_id);
}

/// One row of the table [`axle_register_exception_classes`] walks: the
/// `{ ptr, u32 }` C layout, padding included, that codegen builds the array
/// global with.
#[repr(C)]
pub struct ExceptionClassEntry {
    /// NUL-terminated class name, in `.rodata`.
    pub name: *const c_char,
    /// The number of the compile-time `TypeId` the name maps to.
    pub class_id: u32,
}

/// Byte offset of the class id in a row: one pointer word, then the `u32`.
const CLASS_ID_OFFSET: usize = core::mem::size_of::<*const c_char>();

// The array global codegen builds is `{ ptr, i32 }` with padded packing (see
// `emit_class_registry`); a row is two words wide on the 64-bit targets this
// runtime supports.
const _: () = {
    assert!(core::mem::offset_of!(ExceptionClassEntry, name) == 0);
    assert!(core::mem::offset_of!(ExceptionClassEntry, class_id) == CLASS_ID_OFFSET);
    assert!(core::mem::size_of::<ExceptionClassEntry>() == 2 * CLASS_ID_OFFSET);
};

/// Bind a whole table of `(name, id)` rows in one call — what `main`'s
/// prologue uses, so a program pays one call and one array global for its
/// exception classes rather than one of each per class.
///
/// # Safety
/// `table` must point at `count` consecutive [`ExceptionClassEntry`], each
/// holding a NUL-terminated UTF-8 name (the codegen-emitted array satisfies
/// both). A null `table` or a non-positive `count` is a no-op.
#[no_mangle]
pub unsafe extern "C" fn axle_register_exception_classes(
    table: *const ExceptionClassEntry,
    count: i64,
) {
    if table.is_null() || count <= 0 {
        return;
    }
    // One write lock for the batch. The rows are fixed at compile time, so the
    // per-class take/drop the singular form pays buys nothing here.
    let mut registry = EXCEPTION_REGISTRY.write();
    for i in 0..count as usize {
        let entry = &*table.add(i);
        if entry.name.is_null() {
            continue;
        }
        if let Ok(name) = CStr::from_ptr(entry.name).to_str() {
            bind(&mut registry, name, entry.class_id);
        }
    }
}

/// Look up the class id for a (possibly module-qualified) class name.
/// The stdlib uses fully-qualified names like `"std/lang::IOException"` but
/// codegen registers each class under its short name (`"IOException"`), so the
/// lookup goes through [`exception_name::short`] — the one statement of that
/// rule, shared with the compiler side. Returns `None` on a registry miss.
pub(crate) fn id_for_name(name: &str) -> Option<u32> {
    EXCEPTION_REGISTRY
        .read()
        .get(exception_name::short(name))
        .copied()
}

/// Whether any class was registered at all. Empty means codegen emitted no
/// prologue — a program with no `try` / `catch` / `throw` — so a name that
/// misses is that program rather than a registration gap.
pub(crate) fn is_empty() -> bool {
    EXCEPTION_REGISTRY.read().is_empty()
}

/// Reverse-lookup the registered class name for `id` — used by the
/// unhandled-exception diagnostic so the user sees `class=IOException`
/// instead of a bare id. `None` when the id was never registered.
pub(crate) fn name_for_id(id: u32) -> Option<String> {
    EXCEPTION_REGISTRY
        .read()
        .iter()
        .find(|(_, &v)| v == id)
        .map(|(n, _)| n.clone())
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::ptr;

    use super::*;

    /// Register a name under a fresh, test-scoped id so parallel tests
    /// sharing the one process-wide registry never collide on the same
    /// key. Each test picks its own name AND id from a private range.
    fn register(name: &str, id: u32) {
        let c = CString::new(name).expect("no interior NUL");
        // SAFETY: `c` is a live NUL-terminated C string for the duration
        // of this call.
        unsafe { axle_register_exception_class(c.as_ptr(), id) };
    }

    #[test]
    fn test_register_and_lookup_by_short_name_round_trips() {
        register("RegistryProbeShort", 9001);
        assert_eq!(id_for_name("RegistryProbeShort"), Some(9001));
    }

    #[test]
    fn test_lookup_strips_module_qualifier_before_matching() {
        // Codegen registers classes under their short name, but the
        // stdlib looks them up fully-qualified (`"std/lang::X"`) — the
        // qualifier must be stripped before the registry compare, or
        // every stdlib-raised exception would silently fail to resolve
        // its class id and dispatch to `NO_CLASS_ID` instead.
        register("RegistryProbeQualified", 9002);
        assert_eq!(
            id_for_name("std/io::RegistryProbeQualified"),
            Some(9002),
            "a fully-qualified lookup must match the short-name registration"
        );
    }

    #[test]
    fn test_lookup_unknown_name_returns_none() {
        assert_eq!(id_for_name("RegistryProbeNeverRegistered"), None);
    }

    #[test]
    fn test_reverse_lookup_recovers_the_registered_name() {
        register("RegistryProbeReverse", 9003);
        assert_eq!(name_for_id(9003), Some("RegistryProbeReverse".to_string()));
    }

    #[test]
    fn test_reverse_lookup_unknown_id_returns_none() {
        // An id nothing ever registered (well outside every test's private
        // range) must answer `None`, not alias an unrelated class.
        assert_eq!(name_for_id(u32::MAX - 1), None);
    }

    #[test]
    fn test_null_name_pointer_is_a_noop() {
        let before = id_for_name("RegistryProbeNullGuard");
        assert_eq!(before, None);
        // SAFETY: a null pointer is the documented no-op case; the
        // function returns before any dereference.
        unsafe { axle_register_exception_class(ptr::null(), 9004) };
        // Still unregistered — the null call must not have inserted
        // anything (e.g. under an empty-string key) that a later
        // real registration could collide with.
        assert_eq!(id_for_name("RegistryProbeNullGuard"), None);
        assert_eq!(name_for_id(9004), None);
    }

    #[test]
    fn test_reregistration_of_the_same_name_overwrites_the_id() {
        // Write-once "for the lifetime of a binary" is the intended
        // production usage, but a re-registration (e.g. a second `main`
        // in an embedding scenario) must overwrite harmlessly rather than
        // leaving a stale id the new class_id can never reach.
        register("RegistryProbeOverwrite", 9005);
        assert_eq!(id_for_name("RegistryProbeOverwrite"), Some(9005));
        register("RegistryProbeOverwrite", 9006);
        assert_eq!(id_for_name("RegistryProbeOverwrite"), Some(9006));
    }

    #[test]
    fn test_register_a_qualified_name_is_reachable_by_lookup() {
        register("std/io::RegistryProbeQualifiedKey", 9007);
        assert_eq!(id_for_name("RegistryProbeQualifiedKey"), Some(9007));
        assert_eq!(id_for_name("std/io::RegistryProbeQualifiedKey"), Some(9007));
    }
}
