//! What a module records about the target it is built for: its triple, its
//! data layout and its position-independence flags.
//!
//! Entry: an empty module and a triple (before any instruction exists), then
//! the relocation model once the emission driver knows it. Exit: a module whose
//! triple, layout and flags agree with the machine that will emit it.
//!
//! Pure LLVM mechanism: it names no source-language type.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use inkwell::targets::{TargetData, TargetTriple};

use axle_common::relocation::Reloc;
use axle_common::IntBits;

use super::target::{build_machine, OptLevel, DEFAULT_RELOC, GENERIC_CPU};
use crate::builder::Types;
use crate::module::ir_module::Module;
use crate::widths::SignFill;

/// Pin `module` to `triple`, giving it that target's data layout.
///
/// LLVM reads the ABI alignment of a load or store from the module's data
/// layout **at the moment the instruction is created**, not when the module is
/// printed. A layout installed later leaves every already-emitted instruction
/// carrying the alignments of whatever layout was in place when it was built —
/// which is how an x86 layout comes to sit under an AArch64 triple with the
/// instructions to match. So this runs on an empty module, before a single
/// instruction exists.
///
/// A module that already carries a layout keeps it while the triple is
/// unchanged: repeated pins over one compilation are a no-op rather than a
/// re-scrape. A pin to another triple installs that triple's layout, because a
/// kept layout would sit under a triple it was not made for.
///
/// A triple LLVM cannot resolve leaves the module on LLVM's default layout
/// rather than failing: every triple that reaches here was validated upstream,
/// so a miss means the linked LLVM lacks that backend — and the emit still
/// gates the output.
pub fn pin_to_triple(module: &Module<'_>, triple: &str) {
    let module = module.llvm();
    let same_target = module.get_triple().as_str().to_bytes() == triple.as_bytes();
    module.set_triple(&TargetTriple::create(triple));
    if same_target && !module.get_data_layout().as_str().to_bytes().is_empty() {
        return;
    }
    if let Some(layout) = layout_of(triple) {
        module.set_data_layout(&TargetData::create(&layout).get_data_layout());
    }
}

/// LLVM's names for the two module flags that record a position-independent
/// build, and the level clang emits under `-fPIC -fPIE`.
///
/// Fixed LLVM vocabulary rather than an Axle concept, and read by the backend
/// rather than by anything this crate emits — so they live beside the machine
/// whose relocation model they have to agree with.
const FLAG_PIC_LEVEL: &str = "PIC Level";
const FLAG_PIE_LEVEL: &str = "PIE Level";
const PIC_PIE_LEVEL: u64 = 2;

/// Record on `module` the relocation policy `reloc` names, so what the module
/// says and what the machine emitting it was built for cannot disagree.
///
/// Stamped **only** for [`Reloc::Pic`]: a static build is position-*dependent*,
/// and the flags would contradict the absolute relocations codegen emits —
/// which is how a linker comes to choose PIE for an object that is not.
///
/// Separate from [`pin_to_triple`] because it runs later: the triple and layout
/// are pinned on an empty module, before the first instruction exists, while
/// the relocation model is only known once the emission driver has read the
/// compiler's options. Idempotent, because a module flag is write-once and a
/// second write is what `verify()` rejects.
pub fn pin_reloc_flags<'ctx>(module: &Module<'ctx>, reloc: Reloc, types: Types<'ctx>) {
    if reloc != Reloc::Pic {
        return;
    }
    let level = types
        .int(IntBits::B32)
        .const_bits(PIC_PIE_LEVEL, SignFill::Zeroed);
    module.set_flag_once(FLAG_PIC_LEVEL, level);
    module.set_flag_once(FLAG_PIE_LEVEL, level);
}

/// `true` when `module` records a position-independent build.
#[must_use]
pub fn records_pic(module: &Module<'_>) -> bool {
    module.has_flag(FLAG_PIC_LEVEL)
}

/// The data layout `triple` imposes, cached process-wide.
///
/// Canonical per triple — CPU, features, optimisation level and relocation
/// model do not influence it — so the scrape uses a generic machine, and the
/// first miss (a machine construction) is paid once.
fn layout_of(triple: &str) -> Option<String> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    // A poisoned lock is recovered rather than propagated: the map carries no
    // cross-key invariant, so a panic in another thread leaves it coherent, and
    // degrading to a permanent miss would rebuild a machine at every pin for
    // the rest of the process.
    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(cached) = guard.get(triple) {
            return cached.clone();
        }
    }
    let layout = build_machine(triple, GENERIC_CPU, "", OptLevel::None, DEFAULT_RELOC)
        .ok()
        .map(|m| m.data_layout());
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(triple.to_string(), layout.clone());
    layout
}
