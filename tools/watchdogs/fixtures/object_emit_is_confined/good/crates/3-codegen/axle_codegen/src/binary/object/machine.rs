//! The Axle-side caller: it chooses the machine and files the timings, and
//! reaches the backend only through the kernel.

// A commented call is prose, not a call: `machine.write_to_file(...)` here
// must not trip the gate, or the real `emit.rs` header would.
pub(crate) fn write_module(
    module: &Module<'_>,
    output: &Path,
    emit: &ObjectEmit<'_>,
) -> Result<(), CodegenError> {
    let spent = axle_codegen_kernel::machine::verify_and_write(machine, module, emit.file_type, output)
        .map_err(backend_error)?;
    timings::record(emit.prof, timings::VERIFY, timings::BACKEND_DEPTH, spent.verify);
    Ok(())
}
