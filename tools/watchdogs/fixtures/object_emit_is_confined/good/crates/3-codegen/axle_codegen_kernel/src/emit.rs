//! The door: verification and the write, together, in the one place allowed to
//! name the backend call.

pub fn verify_and_write(
    machine: &TargetMachine,
    module: &Module<'_>,
    file_type: FileType,
    path: &Path,
) -> Result<EmitTimings, BackendError> {
    module.verify().map_err(|e| BackendError::InvalidModule(e.to_string()))?;
    machine
        .write_to_file(module, file_type, path)
        .map_err(|e| BackendError::WriteFailed(e.to_string()))?;
    Ok(EmitTimings::default())
}
