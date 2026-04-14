//! Standard library module registry.

/// List of all standard library modules provided by the Axle runtime.
/// These modules are automatically imported when referenced in user code.
pub const STDLIB_MODULES: &[&str] = &["std/io", "std/concurrent", "std/collections", "std/net"];
