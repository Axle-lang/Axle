//! The system libraries a Windows link names — the one list.
//!
//! Read three times: the link line asks for each one, a sysroot is complete
//! only when it holds each one, and a failed link is recognised as a missing
//! toolchain when LLD's report names one. A library added here is covered by
//! all three at once.

/// One import library a Windows image links, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemLib {
    /// The file name the linker is asked for.
    pub file: &'static str,
    /// What pulls it in.
    pub serves: &'static str,
}

/// Every system library a Windows link names, in link-line order.
///
/// `ucrt`, `msvcrt` and `vcruntime` select the **dynamic** C runtime; the
/// static one is refused by name on the same line (`LINKER_NO_STATIC_CRT`).
pub const WINDOWS_SYSTEM_LIBS: [SystemLib; 10] = [
    SystemLib {
        file: "kernel32.lib",
        serves: "process, memory and file primitives of Rust std and the runtime",
    },
    SystemLib {
        file: "ntdll.lib",
        serves: "the native calls Rust std makes below kernel32",
    },
    SystemLib {
        file: "user32.lib",
        serves: "the runtime's OS bindings",
    },
    SystemLib {
        file: "ws2_32.lib",
        serves: "sockets",
    },
    SystemLib {
        file: "advapi32.lib",
        serves: "security and registry calls of Rust std",
    },
    SystemLib {
        file: "userenv.lib",
        serves: "the user profile directory",
    },
    SystemLib {
        file: "ucrt.lib",
        serves: "the universal C runtime",
    },
    SystemLib {
        file: "msvcrt.lib",
        serves: "the C runtime startup that enters `main`",
    },
    SystemLib {
        file: "vcruntime.lib",
        serves: "the compiler support routines of the C runtime",
    },
    SystemLib {
        file: "bcrypt.lib",
        serves: "the random source behind the hash seed",
    },
];

/// The system libraries LLD's `report` says it could not open.
///
/// Asked of the report rather than predicted before the link: LLD finds a
/// Visual Studio install by means this compiler does not reproduce, so the
/// only exact answer to "are they there" is the link itself.
pub(crate) fn system_libs_missing_in(report: &str) -> Vec<&'static str> {
    WINDOWS_SYSTEM_LIBS
        .iter()
        .map(|lib| lib.file)
        .filter(|file| report.contains(&format!("could not open '{file}'")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_system_libs_missing_in_report_names_each_unopened_library() {
        let report = "lld-link: error: could not open 'kernel32.lib': no such file or directory\n\
                      lld-link: error: could not open 'ucrt.lib': no such file or directory";

        assert_eq!(
            system_libs_missing_in(report),
            vec!["kernel32.lib", "ucrt.lib"]
        );
    }

    /// The twin: a link that failed for another reason, or for a library the
    /// user named, is not a missing toolchain.
    #[test]
    fn test_system_libs_missing_in_report_ignores_other_failures() {
        let undefined = "lld-link: error: undefined symbol: frobnicate";
        let user_lib = "lld-link: error: could not open 'SDL2.lib': no such file or directory";

        assert!(system_libs_missing_in(undefined).is_empty());
        assert!(system_libs_missing_in(user_lib).is_empty());
    }

    #[test]
    fn test_system_libs_table_names_each_file_once() {
        let mut files: Vec<&str> = WINDOWS_SYSTEM_LIBS.iter().map(|lib| lib.file).collect();
        files.sort_unstable();
        files.dedup();

        assert_eq!(files.len(), WINDOWS_SYSTEM_LIBS.len());
    }
}
