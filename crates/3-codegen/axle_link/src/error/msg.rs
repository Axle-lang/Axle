//! The wording of every failure this crate reports, so that a rewording is one
//! edit and no call site carries an inline `format!`.

use std::fmt::Display;

/// `Failed to run LLVM linker: <err>` — `Command::spawn` IO error.
pub fn linker_spawn_failed(err: impl Display) -> String {
    format!("Failed to run LLVM linker: {}", err)
}

/// `Linker failed (exit <code>): <stderr>` — non-zero exit from the
/// lld subprocess. The numeric exit code (or "terminated by signal"
/// when the process was killed without a code) is surfaced so a linker
/// that dies without writing to stderr still yields an actionable
/// diagnostic rather than a bare `Linker failed: `. The stable
/// `Linker failed` prefix is preserved.
pub fn linker_exit_failed(stderr: impl Display, code: Option<i32>) -> String {
    match code {
        Some(c) => format!("Linker failed (exit {}): {}", c, stderr),
        None => format!("Linker failed (terminated by signal): {}", stderr),
    }
}

/// `Failed to alias <link> → <target>: <err>` — symlink/copy of
/// the unversioned `ld.lld` driver alias.
pub fn linker_alias_failed(link: impl Display, target: impl Display, err: impl Display) -> String {
    format!("Failed to alias {} → {}: {}", link, target, err)
}

/// `Linker failed: <report>` — the in-process linker refused the link.
///
/// LLD's own report is the whole diagnostic, and it is carried verbatim: it
/// names the undefined symbol or the unreadable input, which is what the reader
/// acts on. The `Linker failed` prefix matches the spawning path's, so the two
/// read the same whichever one produced them.
pub fn lld_link_failed(report: &str) -> String {
    format!("Linker failed: {}", report.trim())
}

/// `The linker cannot run again in this process …` — LLD reported its state
/// spent, which is not a defect in what was handed to it.
///
/// Distinct from a refused link because the remedy is different, and a reader
/// who confused the two would go looking for a bad input that does not exist.
pub fn lld_unusable(report: &str) -> String {
    format!(
        "The linker cannot run again in this process — re-run the command. {}",
        report.trim()
    )
}

/// `Could not find a C compiler driver …` — no `cc` / `gcc` / `clang`
/// on PATH to drive the Unix link (the driver supplies CRT objects +
/// system libs).
pub fn cc_driver_not_found() -> &'static str {
    "Could not find a C compiler driver (cc / gcc / clang). \
     Install one (`sudo apt install gcc`) — Axle uses it to invoke \
     lld with the right system libs and CRT objects."
}

/// `Could not find ld.lld on PATH …` — LLD is absent on a Unix
/// target. Names the candidate spellings probed and the install hint.
pub fn ld_lld_not_found() -> &'static str {
    "Could not find ld.lld on PATH (looked for ld.lld, ld.lld-25, \
     ld.lld-24, … down to ld.lld-14). Install LLD: \
     `sudo apt install lld` (any version ≥ 14 works)."
}

/// `<VAR> env: <path>` — a library path override that is set but names nothing.
pub fn library_override_missing(variable: impl Display, path: impl Display) -> String {
    format!("{} env: {}", variable, path)
}

/// `<VAR> env (unset)` — a library override variable the search found empty.
pub fn library_override_unset(variable: impl Display) -> String {
    format!("{} env (unset)", variable)
}

/// `<VAR>: <path>` — a candidate under the directory a variable pointed to.
pub fn library_candidate_from_override(variable: impl Display, candidate: impl Display) -> String {
    format!("{}: {}", variable, candidate)
}

/// `  - <step>` — one line of the missing-library search trace.
pub fn library_search_step(step: impl Display) -> String {
    format!("  - {}", step)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_library_search_trace_lines_keep_their_wording() {
        assert_eq!(library_override_missing("AXLE_X", "/p"), "AXLE_X env: /p");
        assert_eq!(library_override_unset("AXLE_X"), "AXLE_X env (unset)");
        assert_eq!(
            library_candidate_from_override("AXLE_X", "/p"),
            "AXLE_X: /p"
        );
        assert_eq!(library_search_step("a"), "  - a");
    }

    #[test]
    fn test_linker_spawn_failed_embeds_err() {
        assert_eq!(
            linker_spawn_failed("ENOENT"),
            "Failed to run LLVM linker: ENOENT"
        );
    }

    /// [`linker_exit_failed`] has two branches on `code` — both must be
    /// exercised, since a `None`/`Some` mix-up would misreport a signal
    /// kill as "exit 0" or vice versa.
    #[test]
    fn test_linker_exit_failed_with_code_reports_exit_number() {
        assert_eq!(
            linker_exit_failed("undefined symbol foo", Some(1)),
            "Linker failed (exit 1): undefined symbol foo"
        );
    }

    #[test]
    fn test_linker_exit_failed_without_code_reports_signal_kill() {
        assert_eq!(
            linker_exit_failed("killed", None),
            "Linker failed (terminated by signal): killed"
        );
    }

    /// Both `linker_exit_failed` branches must share the stable "Linker
    /// failed" prefix the doc comment promises, and must still read
    /// distinctly from each other.
    #[test]
    fn test_linker_exit_failed_branches_share_prefix_but_differ() {
        let with_code = linker_exit_failed("x", Some(2));
        let without_code = linker_exit_failed("x", None);
        assert!(with_code.starts_with("Linker failed"));
        assert!(without_code.starts_with("Linker failed"));
        assert_ne!(with_code, without_code);
    }

    #[test]
    fn test_linker_alias_failed_orders_link_target_err() {
        assert_eq!(
            linker_alias_failed("ld.lld", "ld.lld-21", "EEXIST"),
            "Failed to alias ld.lld → ld.lld-21: EEXIST"
        );
    }

    /// The two "tool is missing" messages must each name their own tool
    /// distinctly — a copy-paste that left one saying "cc" while diagnosing
    /// the linker would send the user hunting for the wrong binary.
    #[test]
    fn test_tool_not_found_messages_are_distinct_and_name_their_tool() {
        let cc = cc_driver_not_found();
        let unix = ld_lld_not_found();
        assert!(cc.contains("cc / gcc / clang"));
        assert!(unix.contains("ld.lld"));
        assert_ne!(cc, unix);
    }

    /// The in-process linker's two outcomes must not read alike: one is a bad
    /// input, the other is this process's own state, and only the second is
    /// fixed by running the command again.
    #[test]
    fn test_lld_failure_messages_separate_a_refusal_from_an_unusable_linker() {
        let refused = lld_link_failed(
            "  undefined symbol: foo
",
        );
        let spent = lld_unusable("state is gone");
        assert_eq!(refused, "Linker failed: undefined symbol: foo");
        assert!(
            spent.contains("re-run the command"),
            "an unusable linker must say what clears it: {spent}"
        );
        assert_ne!(refused, spent);
    }
}
