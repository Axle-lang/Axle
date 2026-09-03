//! The same violation after rustfmt has broken the chain — the formatted shape
//! a single-line grep would miss.

fn emit_one_unit(machine: &TargetMachine, module: &Module, object: &Path) -> Result<(), Error> {
    machine
        .write_to_file(module, FileType::Object, object)
        .map_err(emit_failed)
}
