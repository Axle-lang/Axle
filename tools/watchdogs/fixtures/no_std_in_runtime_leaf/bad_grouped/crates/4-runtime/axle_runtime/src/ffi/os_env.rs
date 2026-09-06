//! The seam that reads the environment.

use std::{env, ptr};

/// Whether the named variable is set.
pub fn is_set(name: &str) -> bool {
    let _ = ptr::null::<u8>();
    env::var_os(name).is_some()
}
