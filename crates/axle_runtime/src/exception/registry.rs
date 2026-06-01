//! Process-wide exception-class registry: `class_name → class_id`.
//!
//! Codegen assigns each user-program class a `TypeId`; that integer
//! drives every `catch` dispatcher's compare. Native FFI code in
//! `axle_stdlib` doesn't know those ids — they vary per compilation — so
//! codegen emits a `main` prologue registering `(class_name, class_id)`
//! pairs here, and native callers look the id up by name when they throw.
//!
//! Write-once for the lifetime of a binary (re-registration overwrites
//! harmlessly — the same name always maps to the same id). `RwLock`
//! because the pattern is read-heavy: one write per class at startup,
//! a read on every native throw and every unhandled-exception
//! diagnostic.

use std::collections::HashMap;
use std::ffi::CStr;
use std::os::raw::c_char;
use std::sync::OnceLock;

use parking_lot::RwLock;

static EXCEPTION_REGISTRY: OnceLock<RwLock<HashMap<String, u32>>> = OnceLock::new();

fn registry() -> &'static RwLock<HashMap<String, u32>> {
    EXCEPTION_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Bind `class_name` (a NUL-terminated `.rodata` string) to `class_id`
/// (the compile-time `TypeId.0`). Codegen emits one call per
/// user-visible class as the first thing `main` does.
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
    let name = match CStr::from_ptr(name_ptr).to_str() {
        Ok(s) => s.to_string(),
        Err(_) => return,
    };
    registry().write().insert(name, class_id);
}

/// Look up the class id for a (possibly module-qualified) class name.
/// The stdlib uses fully-qualified names like `"std/lang::IOException"`
/// but codegen registers each class under its short name
/// (`"IOException"`), so strip everything up to and including the last
/// `::` before the lookup. Returns `None` on a registry miss.
pub(crate) fn id_for_name(name: &str) -> Option<u32> {
    let short = name.rsplit_once("::").map_or(name, |(_, s)| s);
    registry().read().get(short).copied()
}

/// Reverse-lookup the registered class name for `id` — used by the
/// unhandled-exception diagnostic so the user sees `class=IOException`
/// instead of a bare id. `None` when the id was never registered.
pub(crate) fn name_for_id(id: u32) -> Option<String> {
    EXCEPTION_REGISTRY.get().and_then(|m| {
        m.read()
            .iter()
            .find(|(_, &v)| v == id)
            .map(|(n, _)| n.clone())
    })
}
