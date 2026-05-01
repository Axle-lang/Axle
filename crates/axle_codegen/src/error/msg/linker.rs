//! LLVM PassManager / linker / bitcode / object-emit / temp-dir
//! diagnostics — every site that wraps an LLVM-side or filesystem
//! IO error into a user-facing string.

/// Audit P5 maintenance M4: PassManager error messages live
/// here so the diagnostic-site grep stays clean and the user
/// sees a stable phrasing across LLVM versions.
pub fn pass_manager_target_resolution_failed(detail: impl std::fmt::Display) -> String {
    format!("PassManager: failed to resolve target: {}", detail)
}

pub fn pass_manager_target_machine_failed() -> &'static str {
    "PassManager: failed to create TargetMachine"
}

pub fn pass_manager_pipeline_failed(detail: impl std::fmt::Display) -> String {
    format!("LLVM pass pipeline failed: {}", detail)
}

/// `Failed to emit binary: <detail>` — wrapper utilisateur quand
/// `module_to_binary_with_cpu` retourne une erreur qui ne porte
/// pas déjà son propre wrapper.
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

/// `Linker failed: <stderr>` — non-zero exit from the lld
/// subprocess.
pub fn linker_exit_failed(stderr: impl std::fmt::Display) -> String {
    format!("Linker failed: {}", stderr)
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
