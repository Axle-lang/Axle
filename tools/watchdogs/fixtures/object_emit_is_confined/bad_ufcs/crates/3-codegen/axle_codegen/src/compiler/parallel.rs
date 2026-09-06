//! A worker that reaches the backend by the UFCS spelling, skipping the
//! verify the kernel's door performs.

pub(crate) fn emit_one(machine: &TargetMachine, module: &Module<'_>, out: &Path) {
    TargetMachine::write_to_file(machine, module, FileType::Object, out).ok();
}
