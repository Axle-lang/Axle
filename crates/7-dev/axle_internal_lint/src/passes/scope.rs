//! Which crates a rule applies to, and the one place that is written down.
//!
//! Most conventions are not workspace-wide. Sema *must* match on
//! `HirExprKind`; codegen must not. A diagnostic factory is a sema and codegen
//! duty and says nothing about the runtime. Each rule therefore carries the
//! crates it is about, and carries them as a named scope rather than as a
//! literal list repeated in the pass — a repeated list is what drifts: two
//! sibling gates each audit their own subset and report OK for the rest.

use crate::corpus::SourceFile;

/// The crates a rule reads.
pub struct Scope {
    crates: &'static [&'static str],
}

impl Scope {
    pub fn covers(&self, file: &SourceFile) -> bool {
        file.crate_name().is_some_and(|c| self.crates.contains(&c))
    }
}

/// Codegen alone — the side that transcribes: the lowering that writes the
/// IR, and the driver that optimises, emits and links what it wrote.
pub const CODEGEN: Scope = Scope {
    crates: &["axle_codegen_lowering", "axle_codegen"],
};

/// Codegen and its kernel: the emission surface, wherever it is written.
pub const CODEGEN_AND_KERNEL: Scope = Scope {
    crates: &[
        "axle_codegen_lowering",
        "axle_codegen",
        "axle_codegen_llvm_kernel",
    ],
};

/// Everywhere a linker could be reached: the back end, its kernel, and the
/// crate that builds the link line and spawns the Unix driver.
pub const LINKING: Scope = Scope {
    crates: &[
        "axle_codegen_lowering",
        "axle_codegen",
        "axle_codegen_llvm_kernel",
        "axle_link",
    ],
};

/// The two phases that produce user-facing diagnostics and HIR.
pub const SEMA_AND_CODEGEN: Scope = Scope {
    crates: &[
        "axle_sema",
        "axle_sema_core",
        "axle_sema_lowering",
        "axle_sema_passes",
        "axle_codegen_lowering",
        "axle_codegen",
    ],
};

/// Everywhere an FFI symbol name could be written by hand.
pub const ABI_WRITERS: Scope = Scope {
    crates: &[
        "axle_codegen_lowering",
        "axle_codegen",
        "axle_codegen_llvm_kernel",
        "axle_sema",
        "axle_sema_core",
        "axle_sema_lowering",
        "axle_sema_passes",
        "axle_hir",
        "axle_hir_core",
        "axle_hir_exports",
    ],
};

/// Sema alone — the side that decides.
pub const SEMA: Scope = Scope {
    crates: &[
        "axle_sema",
        "axle_sema_core",
        "axle_sema_facts",
        "axle_sema_lowering",
        "axle_sema_passes",
    ],
};

/// Every crate that can read the program's name tables: the three compiler
/// phases, and the editor / introspection surfaces that resolve a name against
/// them. A rule about what an identity is read from has to see whoever could
/// read it.
pub const NAME_TABLE_READERS: Scope = Scope {
    crates: &[
        "axle_sema",
        "axle_sema_core",
        "axle_sema_lowering",
        "axle_sema_passes",
        "axle_sema_facts",
        "axle_hir",
        "axle_codegen_lowering",
        "axle_codegen",
        "axle_lsp",
        "axle_mcp",
    ],
};

/// Every crate that names a thing of the HIR by its id: the vocabulary, the tree and its
/// exported form, the phases, and the tools that read them. The kernels are left out:
/// they number the nodes of a graph.
pub const ID_CARRIERS: Scope = Scope {
    crates: &[
        "axle_hir_core",
        "axle_hir",
        "axle_hir_exports",
        "axle_sema",
        "axle_sema_core",
        "axle_sema_facts",
        "axle_sema_decisions",
        "axle_sema_lowering",
        "axle_sema_passes",
        "axle_codegen_lowering",
        "axle_codegen",
        "axle_lsp",
        "axle_mcp",
    ],
};

/// The crates that write a fact onto the HIR: the one that declares the
/// field and its accessors, and the sema crates that conclude it. A fact is written
/// from sema and declared in `axle_hir`, so a rule about its writers has to see
/// both — the declaring crate to allow the setter, the deciding crate to catch
/// the bare assignment.
pub const SEMA_AND_HIR: Scope = Scope {
    crates: &[
        "axle_sema",
        "axle_sema_core",
        "axle_sema_facts",
        "axle_sema_lowering",
        "axle_sema_passes",
        "axle_hir",
    ],
};
