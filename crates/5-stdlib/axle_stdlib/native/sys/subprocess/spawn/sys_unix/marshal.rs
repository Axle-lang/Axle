//! What `posix_spawnp` is handed instead of Rust strings: an argument vector
//! and an environment table, both NULL-terminated arrays of NUL-terminated
//! bytes.
//!
//! Entry: `&str`s owned by the builder. Exit: `CString`s the caller keeps
//! alive across the spawn — the pointer arrays built from them borrow, so
//! dropping the owners before the call would hand the OS freed memory.

use core::ffi::c_char;
use core::slice;
use std::ffi::CString;

use super::SpawnRefusal;

extern "C" {
    /// The process environment table: a NULL-terminated array of
    /// `NAME=VALUE` strings.
    ///
    /// Declared here because `libc` does not carry it. It is the executable
    /// image's symbol, which is what an Axle program always is.
    static environ: *const *const c_char;
}

/// The parent's table, to hand straight to a spawn that inherits it
/// unchanged.
///
/// `posix_spawnp` has no "inherit" spelling — an environment must be passed —
/// so the cheap path is passing back the very table the child's exec will
/// copy.
pub(super) fn parent_table() -> *const *mut c_char {
    // SAFETY: reading the table pointer. Nothing is dereferenced here; the
    // call this feeds copies the table into the child.
    unsafe { environ.cast::<*mut c_char>() }
}

/// Visit each `NAME=VALUE` entry of the parent's environment.
///
/// The slices point *into* the process table, which `setenv` may reallocate,
/// so they are consumed inside the walk and never held. `Process.setEnv`
/// refuses once a second thread exists, so a walk racing a write is not
/// reachable from Axle source.
fn for_each_parent_entry(mut visit: impl FnMut(&[u8])) {
    // SAFETY: `environ` is a NULL-terminated array of NUL-terminated strings
    // for as long as nothing rewrites it (see above). The two loops stop at
    // those terminators, so neither read leaves the table.
    unsafe {
        let mut cursor = environ;
        if cursor.is_null() {
            return;
        }
        while !(*cursor).is_null() {
            let entry = *cursor;
            let mut len = 0usize;
            while *entry.add(len) != 0 {
                len += 1;
            }
            visit(slice::from_raw_parts(entry.cast::<u8>(), len));
            cursor = cursor.add(1);
        }
    }
}

/// The child's environment: `None` to inherit the parent's table unchanged,
/// `Some` when an override has to be layered onto a copy of it.
pub(super) fn merged_env(
    overrides: &[(String, String)],
) -> Result<Option<Vec<CString>>, SpawnRefusal> {
    if overrides.is_empty() {
        return Ok(None);
    }
    // `NAME=value` is split at the first `=`, so a name that holds one would
    // be read back as a different name with a different value.
    if overrides
        .iter()
        .any(|(key, _)| key.is_empty() || key.as_bytes().contains(&b'='))
    {
        return Err(SpawnRefusal::Unrepresentable("an environment name"));
    }
    let mut out: Vec<CString> = Vec::new();
    for_each_parent_entry(|entry| {
        let name_len = entry.iter().position(|&b| b == b'=').unwrap_or(entry.len());
        let name = entry.get(..name_len).unwrap_or(entry);
        if overrides.iter().any(|(key, _)| key.as_bytes() == name) {
            return;
        }
        // An entry read out of the table is NUL-terminated by construction,
        // so it carries no interior NUL and this cannot fail.
        if let Ok(owned) = CString::new(entry.to_vec()) {
            out.push(owned);
        }
    });
    for (key, value) in overrides {
        let mut bytes = Vec::with_capacity(key.len() + value.len() + 1);
        bytes.extend_from_slice(key.as_bytes());
        bytes.push(b'=');
        bytes.extend_from_slice(value.as_bytes());
        out.push(
            CString::new(bytes)
                .map_err(|_| SpawnRefusal::Unrepresentable("an environment entry"))?,
        );
    }
    Ok(Some(out))
}

/// argv, with the command itself at index 0 as exec expects.
///
/// An interior NUL is refused rather than cut at: the string would end there,
/// and the child would run with an argument nobody wrote.
pub(super) fn argv_strings(command: &str, args: &[String]) -> Result<Vec<CString>, SpawnRefusal> {
    let mut out = Vec::with_capacity(args.len() + 1);
    out.push(CString::new(command).map_err(|_| SpawnRefusal::Unrepresentable("the command"))?);
    for arg in args {
        out.push(
            CString::new(arg.as_str()).map_err(|_| SpawnRefusal::Unrepresentable("an argument"))?,
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_merged_env_name_with_equals_sign_is_refused() {
        let overrides = [("A=B".to_string(), "x".to_string())];
        assert!(matches!(
            merged_env(&overrides),
            Err(SpawnRefusal::Unrepresentable(_))
        ));
    }

    #[test]
    fn test_merged_env_empty_name_is_refused() {
        let overrides = [(String::new(), "x".to_string())];
        assert!(merged_env(&overrides).is_err());
    }

    #[test]
    fn test_merged_env_plain_override_is_layered_on_the_table() {
        let overrides = [("AXLE_MERGED_ENV_PROBE".to_string(), "x".to_string())];
        let merged = merged_env(&overrides)
            .expect("a plain name is representable")
            .expect("an override asks for a copy of the table");
        assert!(merged
            .iter()
            .any(|entry| entry.as_bytes() == b"AXLE_MERGED_ENV_PROBE=x"));
    }
}
