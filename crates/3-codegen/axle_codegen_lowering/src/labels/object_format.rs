//! Names that reach the object file rather than the IR dump: ELF section names and the producer identification.

// ── ELF per-function section names ───────────────────────────────────────────
//
// `post_link::apply_section_partitioning` puts every defined function in its own
// section — the manual equivalent of `-ffunction-sections` — so ELF's
// `--gc-sections` can drop an unreferenced one. The suffix is the function's own
// mangled name. Globals are deliberately NOT sectioned (a thread-local in a
// `.data.*` section is a link-time flag conflict).

/// `.text.<name>` — per-function code section.
pub fn ll_text_section(name: &str) -> String {
    format!(".text.{}", name)
}

// ── Producer identification ──────────────────────────────────────────────────
//
// A bitcode blob built by another toolchain (the runtime archive's Rust half)
// folds its `llvm.ident` into the module; `Module::rename_producer`
// rewrites the string those entries carry to the one below, so the emitted
// module names this compiler and no toolchain it did not run.

/// What the producer entries are rewritten to.
pub const LL_IDENT_PRODUCER: &str = "Axle";
