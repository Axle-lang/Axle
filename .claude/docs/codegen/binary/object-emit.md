# Object emit — `TargetMachine::write_to_file`

`crates/axle_codegen/src/binary/object.rs` — converts the LLVM module to an object file (`.o` / `.obj`) via `TargetMachine`.

## Flow

```rust
fn emit_object(module: &Module, target: &TargetSpec, out_path: &Path) -> Result<()> {
    let triple = target.to_llvm_triple();
    let machine = TargetMachine::get_default()
        .create_target_machine(
            &triple, "generic", "",
            OptimizationLevel::Default,
            RelocMode::PIC, CodeModel::Default,
        )?;
    machine.write_to_file(&module, FileType::Object, out_path)?;
    Ok(())
}
```

## File type

- `FileType::Object` → `.o` (ELF / COFF / Mach-O per triple)
- `FileType::Assembly` → `.s` (assembly text) — used by `--emit=asm`

## Optimization level

`OptimizationLevel::Default` = LLVM `-O2`. Codegen emits the same level regardless of CLI `-O`:
- **HIR transforms** (sema) are `-O` gated
- The **LLVM backend** always runs at `-O2` (otherwise catastrophic perf even at `-O0`)

Tracking for clean decoupling: [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md).

## Reloc / code model

- `RelocMode::PIC` — needed for ELF + Mach-O
- `CodeModel::Default` — auto, works for user-size binaries

## See also

- [`target-spec.md`](target-spec.md) — TargetSpec determining triple
- [`linker.md`](linker.md) — links the object file into a binary
- [`lib-lookup.md`](lib-lookup.md) — which libs are linked
