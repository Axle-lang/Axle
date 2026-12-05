//! LLVM PassManager / linker / bitcode / object-emit / temp-dir
//! diagnostics — every site that wraps an LLVM-side or filesystem
//! IO error into a user-facing string.

use std::fmt::Display;

/// PassManager error messages live here so the diagnostic-site
/// grep stays clean and the user sees a stable phrasing across
/// LLVM versions.
pub fn pass_manager_target_resolution_failed(detail: impl Display) -> String {
    format!("PassManager: failed to resolve target: {}", detail)
}

pub fn pass_manager_target_machine_failed() -> &'static str {
    "PassManager: failed to create TargetMachine"
}

/// `Failed to create target machine` — `Target::create_target_machine`
/// returned `None` on the object-emit path (`binary::object`). Kept as
/// a factory so the wording is not an inline literal at the diagnostic
/// site (CONV-008).
pub fn target_machine_create_failed() -> &'static str {
    "Failed to create target machine"
}

/// `Failed to emit binary: <detail>` — user-facing wrapper for when
/// `module_to_binary_with_cpu` returns an error that does not already
/// carry its own wrapper.
pub fn failed_to_emit_binary(detail: impl Display) -> String {
    format!("Failed to emit binary: {}", detail)
}

/// `failed to create <path>: <err>` — directory creation IO error.
pub fn failed_to_create_dir(path: impl Display, err: impl Display) -> String {
    format!("failed to create {}: {}", path, err)
}

/// `failed to write <path>: <err>` — file write IO error.
pub fn failed_to_write_file(path: impl Display, err: impl Display) -> String {
    format!("failed to write {}: {}", path, err)
}

/// `module failed LLVM verification: <errors>` — a freshly-emitted
/// module is malformed (e.g. a return type that disagrees with its
/// `ret` operand). Caught at its source module instead of as an opaque
/// downstream failure at object emit / lld, on every user-facing emit
/// path (binary / ir / object / asm / bitcode).
pub fn module_verify_failed(errors: impl Display) -> String {
    format!("module failed LLVM verification:\n{}", errors)
}

/// `failed to parse <name>: <err>` — invalid bitcode buffer
/// (other than the dedicated stdlib path).
pub fn failed_to_parse_bitcode(name: impl Display, err: impl Display) -> String {
    format!("failed to parse {}: {}", name, err)
}

/// `llvm-link of <name> failed: <err>` — the linker rejected a named
/// bitcode input (`merge_bitcodes`, stdlib fold).
pub fn llvm_link_of_failed(name: impl Display, err: impl Display) -> String {
    format!("llvm-link of {} failed: {}", name, err)
}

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

/// `Failed to parse LLVM IR: <err>` — `Context::create_module_from_ir`
/// rejected the IR string in `ir_to_binary`.
pub fn parse_llvm_ir_failed(err: impl Display) -> String {
    format!("Failed to parse LLVM IR: {}", err)
}

/// `Failed to get target: <err>` — `Target::from_triple` for the
/// triple stamped on the module.
pub fn target_lookup_failed(err: impl Display) -> String {
    format!("Failed to get target: {}", err)
}

/// `Failed to emit object file: <err>` — `TargetMachine::write_to_file`.
pub fn emit_object_failed(err: impl Display) -> String {
    format!("Failed to emit object file: {}", err)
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

/// `Failed to create temp directory: <err>` — base `temp_dir`
/// creation in `object::scratch::create_temp_dir`.
pub fn temp_dir_create_failed(err: impl Display) -> String {
    format!("Failed to create temp directory: {}", err)
}

/// `Failed to create unique temp directory: <err>` — per-process
/// scratch subdir creation under the base temp dir.
pub fn unique_temp_dir_create_failed(err: impl Display) -> String {
    format!("Failed to create unique temp directory: {}", err)
}

/// A codegen-unit worker unwound, so it carries no error of its own — and a
/// build one object short would fail at the linker naming a symbol that
/// explains nothing.
pub fn codegen_unit_worker_panicked(index: usize, detail: Option<&str>) -> String {
    match detail {
        Some(detail) => format!(
            "codegen unit {} failed while emitting its object file: {}",
            index, detail
        ),
        None => format!(
            "codegen unit {} failed while emitting its object file",
            index
        ),
    }
}

/// A unit index with no plan behind it — the two lists the split build walks
/// are built together, so this is an internal inconsistency, not user input.
pub const CODEGEN_UNIT_PLAN_MISSING: &str = "codegen unit index has no plan";

/// Emission failed with no error to carry — unreachable on the single-object
/// path, kept so narrowing a list of errors to one never needs a panic.
pub const EMIT_FAILED_WITHOUT_DETAIL: &str = "object emission failed";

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
    fn test_pass_manager_target_resolution_failed_embeds_detail() {
        assert_eq!(
            pass_manager_target_resolution_failed("bad triple"),
            "PassManager: failed to resolve target: bad triple"
        );
    }

    /// [`pass_manager_target_machine_failed`] and
    /// [`target_machine_create_failed`] both describe "TargetMachine
    /// creation failed" but at two different call sites (PassManager vs
    /// the object-emit path) — a search-and-replace on one must not
    /// silently make the other say the same thing, which would blur
    /// which stage actually failed in a bug report.
    #[test]
    fn test_pass_manager_and_object_emit_target_machine_messages_are_distinct() {
        assert_ne!(
            pass_manager_target_machine_failed(),
            target_machine_create_failed()
        );
        assert_eq!(
            pass_manager_target_machine_failed(),
            "PassManager: failed to create TargetMachine"
        );
        assert_eq!(
            target_machine_create_failed(),
            "Failed to create target machine"
        );
    }

    #[test]
    fn test_failed_to_emit_binary_embeds_detail() {
        assert_eq!(
            failed_to_emit_binary("disk full"),
            "Failed to emit binary: disk full"
        );
    }

    /// `failed_to_create_dir` / `failed_to_write_file` share the
    /// `(path, err)` argument shape — a transposed call would produce a
    /// message with the error text where the path should be. Pin the
    /// argument order for each.
    #[test]
    fn test_failed_to_create_dir_orders_path_then_err() {
        assert_eq!(
            failed_to_create_dir("/tmp/axle", "permission denied"),
            "failed to create /tmp/axle: permission denied"
        );
    }

    #[test]
    fn test_failed_to_write_file_orders_path_then_err() {
        assert_eq!(
            failed_to_write_file("out.o", "no space left"),
            "failed to write out.o: no space left"
        );
    }

    #[test]
    fn test_module_verify_failed_embeds_multiline_errors() {
        assert_eq!(
            module_verify_failed("line 1\nline 2"),
            "module failed LLVM verification:\nline 1\nline 2"
        );
    }

    /// `failed_to_parse_bitcode` names the buffer then the error, so a
    /// diagnostic clearly says which bitcode input failed to parse.
    #[test]
    fn test_failed_to_parse_bitcode_orders_name_then_err() {
        assert_eq!(
            failed_to_parse_bitcode("user.bc", "truncated"),
            "failed to parse user.bc: truncated"
        );
    }

    /// [`llvm_link_of_failed`] names the input and embeds the linker error.
    #[test]
    fn test_llvm_link_of_failed_names_input_and_err() {
        assert_eq!(
            llvm_link_of_failed("stdlib.bc", "bad module"),
            "llvm-link of stdlib.bc failed: bad module"
        );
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

    #[test]
    fn test_parse_llvm_ir_failed_embeds_err() {
        assert_eq!(
            parse_llvm_ir_failed("unexpected token"),
            "Failed to parse LLVM IR: unexpected token"
        );
    }

    #[test]
    fn test_target_lookup_failed_embeds_err() {
        assert_eq!(
            target_lookup_failed("unknown triple"),
            "Failed to get target: unknown triple"
        );
    }

    #[test]
    fn test_emit_object_failed_embeds_err() {
        assert_eq!(
            emit_object_failed("write error"),
            "Failed to emit object file: write error"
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

    #[test]
    fn test_temp_dir_create_failed_embeds_err() {
        assert_eq!(
            temp_dir_create_failed("EACCES"),
            "Failed to create temp directory: EACCES"
        );
    }

    /// [`temp_dir_create_failed`] (base dir) and
    /// [`unique_temp_dir_create_failed`] (per-process subdir) describe
    /// two different failure points in the same call chain — they must
    /// read distinctly so a failure report says which directory step
    /// broke.
    #[test]
    fn test_unique_temp_dir_create_failed_distinct_from_base() {
        let base = temp_dir_create_failed("EACCES");
        let unique = unique_temp_dir_create_failed("EACCES");
        assert_ne!(base, unique);
        assert_eq!(unique, "Failed to create unique temp directory: EACCES");
    }
}
