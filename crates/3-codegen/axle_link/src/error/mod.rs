//! What can go wrong between a set of object files and an executable.
//!
//! [`LinkError`] is this crate's error enum. None of its variants carries a
//! span: every failure here is about a file, a toolchain or the host, never
//! about a place in the program being compiled.

pub(crate) mod msg;

/// A failure to link the image, or to find what the link needs.
#[derive(Debug, Clone, thiserror::Error)]
pub enum LinkError {
    /// The linker could not be run, or refused the link line.
    #[error("Link error: {message}")]
    Failed { message: String },

    /// One of the Axle staticlibs a binary links (`lib_lookup`'s `ARCHIVES`)
    /// was not found in any searched location. A variant of its own, checked
    /// before any code is generated, so a missing file is never reported as a
    /// back-end failure.
    ///
    /// `searched` carries every path tried, in order, because the usual cause
    /// is a tree where the archive exists under a layout the search does not
    /// cover.
    #[error(
        "{lib_name} not found.\n\
             Searched (in order):\n\
             {searched}\n\
             Drop {lib_name} next to axle.exe, or set AXLE_LIB_DIR to its folder."
    )]
    RuntimeLibNotFound { lib_name: String, searched: String },

    /// The Windows system libraries an image links (`system_libs`) were not
    /// found.
    ///
    /// They ship with neither Axle nor Windows, so this is the first thing a
    /// machine without Visual Studio meets, and it is reported as a missing
    /// toolchain with the two ways out instead of as a linker failure about a
    /// file the user never named.
    #[error(
        "Windows system libraries not found: {missing}.\n\
             Looked in: {searched}\n\
             Install the Visual Studio Build Tools with \"Desktop development with C++\", \
             or set AXLE_SYSROOT to a folder holding crt/lib, sdk/lib/um and sdk/lib/ucrt.\n\
             `axle toolchain status` shows what this machine has."
    )]
    SystemLibsNotFound { missing: String, searched: String },
}

/// A [`LinkError::Failed`] from its message, so a `map_err` site stays one
/// line.
pub(crate) fn link_failed(message: impl Into<String>) -> LinkError {
    LinkError::Failed {
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The missing-archive message names the library and every path searched,
    /// because the usual cause is an archive sitting under a layout the search
    /// does not cover, and the list is the only clue the user gets.
    #[test]
    fn test_runtime_lib_not_found_names_the_library_and_every_searched_path() {
        let error = LinkError::RuntimeLibNotFound {
            lib_name: "libaxle_runtime.a".to_string(),
            searched: "/opt/axle/lib\n/home/u/lib".to_string(),
        };
        let text = error.to_string();
        assert!(text.contains("libaxle_runtime.a not found."), "got: {text}");
        assert!(text.contains("/opt/axle/lib\n/home/u/lib"), "got: {text}");
        assert!(text.contains("AXLE_LIB_DIR"), "got: {text}");
    }

    /// The missing system-library report names what is absent, where it looked,
    /// and the variable that overrides the location; without the last one the
    /// user has no way out but to reinstall.
    #[test]
    fn test_system_libs_not_found_names_the_missing_libraries_and_the_override() {
        let error = LinkError::SystemLibsNotFound {
            missing: "ucrt.lib".to_string(),
            searched: "/sdk/lib".to_string(),
        };
        let text = error.to_string();
        assert!(
            text.contains("Windows system libraries not found: ucrt.lib."),
            "got: {text}"
        );
        assert!(text.contains("Looked in: /sdk/lib"), "got: {text}");
        assert!(text.contains("AXLE_SYSROOT"), "got: {text}");
    }
}
