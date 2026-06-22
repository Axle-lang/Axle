//! LLVM PassManager / linker / bitcode / object-emit / temp-dir
//! diagnostics — every site that wraps an LLVM-side or filesystem
//! IO error into a user-facing string.

/// PassManager error messages live here so the diagnostic-site
/// grep stays clean and the user sees a stable phrasing across
/// LLVM versions.
pub fn pass_manager_target_resolution_failed(detail: impl std::fmt::Display) -> String {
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

pub fn pass_manager_pipeline_failed(detail: impl std::fmt::Display) -> String {
    format!("LLVM pass pipeline failed: {}", detail)
}

/// `Failed to emit binary: <detail>` — user-facing wrapper for when
/// `module_to_binary_with_cpu` returns an error that does not already
/// carry its own wrapper.
pub fn failed_to_emit_binary(detail: impl std::fmt::Display) -> String {
    format!("Failed to emit binary: {}", detail)
}

/// `failed to create <path>: <err>` — directory creation IO error.
pub fn failed_to_create_dir(path: impl std::fmt::Display, err: impl std::fmt::Display) -> String {
    format!("failed to create {}: {}", path, err)
}

/// `failed to write <path>: <err>` — file write IO error.
pub fn failed_to_write_file(path: impl std::fmt::Display, err: impl std::fmt::Display) -> String {
    format!("failed to write {}: {}", path, err)
}

/// `failed to parse stdlib bitcode: <err>` — invalid `stdlib.bc`.
pub fn failed_to_parse_stdlib_bitcode(err: impl std::fmt::Display) -> String {
    format!("failed to parse stdlib bitcode: {}", err)
}

/// `module failed LLVM verification: <errors>` — a freshly-emitted
/// module is malformed (e.g. a return type that disagrees with its
/// `ret` operand). Caught at its source module instead of as an opaque
/// downstream failure at object emit / lld, on every user-facing emit
/// path (binary / ir / object / asm / bitcode).
pub fn module_verify_failed(errors: impl std::fmt::Display) -> String {
    format!("module failed LLVM verification:\n{}", errors)
}

/// `failed to parse <name>: <err>` — invalid bitcode buffer
/// (other than the dedicated stdlib path).
pub fn failed_to_parse_bitcode(
    name: impl std::fmt::Display,
    err: impl std::fmt::Display,
) -> String {
    format!("failed to parse {}: {}", name, err)
}

/// `llvm-link failed: <err>` — `Module::link_in_module` rejected
/// the user / stdlib pair.
pub fn llvm_link_failed(err: impl std::fmt::Display) -> String {
    format!("llvm-link failed: {}", err)
}

/// `llvm-link of <name> failed: <err>` — same shape, but for
/// `merge_bitcodes` where each input has a name.
pub fn llvm_link_of_failed(name: impl std::fmt::Display, err: impl std::fmt::Display) -> String {
    format!("llvm-link of {} failed: {}", name, err)
}

/// `Failed to run LLVM linker: <err>` — `Command::spawn` IO error.
pub fn linker_spawn_failed(err: impl std::fmt::Display) -> String {
    format!("Failed to run LLVM linker: {}", err)
}

/// `Linker failed (exit <code>): <stderr>` — non-zero exit from the
/// lld subprocess. The numeric exit code (or "terminated by signal"
/// when the process was killed without a code) is surfaced so a linker
/// that dies without writing to stderr still yields an actionable
/// diagnostic rather than a bare `Linker failed: `. The stable
/// `Linker failed` prefix is preserved.
pub fn linker_exit_failed(stderr: impl std::fmt::Display, code: Option<i32>) -> String {
    match code {
        Some(c) => format!("Linker failed (exit {}): {}", c, stderr),
        None => format!("Linker failed (terminated by signal): {}", stderr),
    }
}

/// `Failed to alias <link> → <target>: <err>` — symlink/copy of
/// the unversioned `ld.lld` driver alias.
pub fn linker_alias_failed(
    link: impl std::fmt::Display,
    target: impl std::fmt::Display,
    err: impl std::fmt::Display,
) -> String {
    format!("Failed to alias {} → {}: {}", link, target, err)
}

/// `Failed to parse LLVM IR: <err>` — `Context::create_module_from_ir`
/// rejected the IR string in `ir_to_binary`.
pub fn parse_llvm_ir_failed(err: impl std::fmt::Display) -> String {
    format!("Failed to parse LLVM IR: {}", err)
}

/// `Failed to get target: <err>` — `Target::from_triple` for the
/// triple stamped on the module.
pub fn target_lookup_failed(err: impl std::fmt::Display) -> String {
    format!("Failed to get target: {}", err)
}

/// `Failed to emit object file: <err>` — `TargetMachine::write_to_file`.
pub fn emit_object_failed(err: impl std::fmt::Display) -> String {
    format!("Failed to emit object file: {}", err)
}

/// `Could not find lld-link.exe …` — the MSVC-flavoured linker is
/// absent from PATH on a Windows target. Points the user at both
/// install paths (LLVM with lld) and the cross-compile escape hatch.
pub fn linker_not_found() -> &'static str {
    "Could not find lld-link.exe. Install a recent LLVM (any version with \
     lld) or ensure lld-link is in PATH. On Linux→Windows cross-compile, \
     use `clang -target x86_64-pc-windows-msvc -fuse-ld=lld-link` or invoke \
     `lld -flavor link` directly."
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
/// creation in `binary::object::create_temp_dir`.
pub fn temp_dir_create_failed(err: impl std::fmt::Display) -> String {
    format!("Failed to create temp directory: {}", err)
}

/// `Failed to create unique temp directory: <err>` — per-process
/// scratch subdir creation under the base temp dir.
pub fn unique_temp_dir_create_failed(err: impl std::fmt::Display) -> String {
    format!("Failed to create unique temp directory: {}", err)
}
