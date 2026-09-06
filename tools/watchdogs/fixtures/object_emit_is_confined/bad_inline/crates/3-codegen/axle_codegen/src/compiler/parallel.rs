//! A codegen-unit worker that reaches LLVM's backend on its own — the shape
//! that skipped verification on every split `-O >= 1` build.

fn emit_one_unit(machine: &TargetMachine, module: &Module, object: &Path) -> Result<(), Error> {
    machine.write_to_file(module, FileType::Object, object).map_err(emit_failed)
}
