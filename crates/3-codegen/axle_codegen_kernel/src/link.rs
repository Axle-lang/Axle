//! Module linking — the raw inkwell plumbing for folding one module's
//! bodies into another, kept out of the back-end's pipeline.
//!
//! A back-end merges auxiliary modules into the module it is building at
//! two points: linking pre-compiled bitcode blobs verbatim (stdlib /
//! runtime bodies), and importing textual-IR leaves it wants the
//! optimiser to *inline* rather than call across a static-library
//! boundary. Both share the same "parse a buffer into a fresh module →
//! `link_in_module`" dance; the import path additionally re-tags each
//! definition `available_externally` and strips its host-CPU tuning
//! attributes so the inliner never blocks on a feature-subset check.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09). The
//! *decision* to import a given blob, and how its failure is phrased for
//! the user, stays in `axle_codegen`; this module only assembles the IR
//! it is told to and reports which step failed as a [`ModuleLinkError`].

use inkwell::attributes::AttributeLoc;
use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module};

/// LLVM's fixed IR string-attribute key naming the CPU a function was
/// tuned for (e.g. `"target-cpu"="skylake"`). Fixed LLVM IR vocabulary,
/// not an Axle concept — a back-end both *stamps* it on host-tuned
/// definitions and *strips* it when importing a leaf for inlining, so it
/// lives here in one place for both.
pub const LL_ATTR_TARGET_CPU: &str = "target-cpu";

/// LLVM's fixed IR string-attribute key naming the enabled feature set
/// (e.g. `"target-features"="+avx2,+fma"`). Paired with
/// [`LL_ATTR_TARGET_CPU`]; see its note.
pub const LL_ATTR_TARGET_FEATURES: &str = "target-features";

/// The refusal a non-NUL-terminated (or empty) buffer earns, worded once
/// for the three entry points that share the guard. LLVM's parser reads one
/// byte past the length it is handed and requires it to be NUL; inkwell
/// asserts that invariant on the buffer constructors, so an unterminated
/// blob would abort the process instead of surfacing a diagnostic.
const ERR_NOT_NUL_TERMINATED: &str =
    "the IR buffer must be NUL-terminated for LLVM's parser (it reads one byte past the length)";

/// Why a module could not be folded into its destination. Carries the
/// LLVM-side detail so the caller can phrase its own typed diagnostic
/// without the kernel knowing the back-end's error type or message
/// factories.
#[derive(Debug)]
pub enum ModuleLinkError {
    /// The buffer could not be parsed into a module
    /// (`create_module_from_ir` / `parse_bitcode_from_buffer` failed).
    /// Carries LLVM's message.
    Parse(String),
    /// `link_in_module` rejected the parsed module (symbol clash,
    /// datalayout / triple mismatch, …). Carries LLVM's message.
    Link(String),
}

/// Refuse a buffer LLVM's parser cannot read: it must end with a NUL byte
/// (and therefore be non-empty).
///
/// The three entry points below hand their slice to an inkwell
/// `MemoryBuffer` constructor that **asserts** this — an empty slice even
/// indexes out of bounds — so an unterminated blob aborts the process from a
/// crate whose whole contract is typed errors. One `.last()` turns that abort
/// into a [`ModuleLinkError::Parse`] the caller already renders.
fn require_nul_terminated(bytes: &[u8]) -> Result<(), ModuleLinkError> {
    match bytes.last() {
        Some(0) => Ok(()),
        _ => Err(ModuleLinkError::Parse(ERR_NOT_NUL_TERMINATED.to_string())),
    }
}

/// Parse a **textual** LLVM-IR blob and fold it into `dest` with every
/// definition re-tagged `available_externally` and its host-CPU tuning
/// attributes stripped, so the optimiser inlines the leaves at their call
/// sites instead of calling across an opaque static-library boundary. The
/// real definitions live elsewhere (the linked staticlib), so
/// `available_externally` emits no competing symbol and any non-inlined
/// call still resolves.
///
/// `name` labels the memory buffer (it surfaces in LLVM's own
/// diagnostics). The blob **must** be NUL-terminated — inkwell's buffer
/// constructor asserts it — which is checked here and returned as a
/// [`ModuleLinkError::Parse`] rather than left to abort the process.
///
/// `dest`'s triple / data layout are copied onto the parsed module before
/// linking to rule out a spurious mismatch in `link_in_module` when the
/// two describe the same target in different spellings.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `ir_text` is not NUL-terminated or does
/// not parse; [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub fn import_ir_as_available_externally<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    ir_text: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    require_nul_terminated(ir_text)?;
    let buf = MemoryBuffer::create_from_memory_range_copy(ir_text, name);
    let extra = ctx
        .create_module_from_ir(buf)
        .map_err(|e| ModuleLinkError::Parse(e.to_string()))?;
    extra.set_triple(&dest.get_triple());
    extra.set_data_layout(&dest.get_data_layout());
    relabel_defs_as_available_externally(&extra);
    dest.link_in_module(extra)
        .map_err(|e| ModuleLinkError::Link(e.to_string()))
}

/// Parse a **bitcode** blob and fold it into `dest` verbatim, so passes
/// see its bodies (cross-module inlining, IPO) and the linker finds every
/// symbol it defines. No re-tagging: the bodies keep their original
/// linkage, which is the point — this is a plain merge.
///
/// `name` labels the memory buffer for LLVM's diagnostics.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `bitcode` is not NUL-terminated or does
/// not parse; [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub fn link_bitcode_module<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    bitcode: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    // `bitcode` is inkwell's own `write_bitcode_to_memory` output — it carries
    // the trailing nul terminator `create_from_memory_range` requires and
    // strips via `len - 1`. (A `--emit=bitcode` *file* has that nul trimmed
    // off for strict external readers; a blob that took that trip back through
    // the filesystem is what the guard below catches.)
    require_nul_terminated(bitcode)?;
    let buf = MemoryBuffer::create_from_memory_range(bitcode, name);
    let extra = Module::parse_bitcode_from_buffer(&buf, ctx)
        .map_err(|e| ModuleLinkError::Parse(e.to_string()))?;
    dest.link_in_module(extra)
        .map_err(|e| ModuleLinkError::Link(e.to_string()))
}

/// Parse a **textual** LLVM-IR blob and fold it into `dest` with every
/// definition re-tagged `linkonce_odr` (host-CPU tuning stripped), so it is
/// **emitted as its own real symbol** in `dest` yet still merges with any
/// duplicate and is discarded by `globaldce` when unreferenced.
///
/// Unlike [`import_ir_as_available_externally`], this suits a leaf that must
/// stay **out-of-line**: `available_externally` requires the call to inline
/// (or it falls back to an external symbol resolved from the staticlib),
/// whereas a `linkonce_odr` definition satisfies the reference in-module. The
/// caller pairs it with `#[inline(never)]` on the body when the whole point is
/// a single hoistable call (e.g. a loop-invariant magic-division prep LICM
/// lifts to the preheader), so the definition is never dragged inline.
///
/// `dest`'s triple / data layout are copied onto the parsed module before
/// linking, exactly as in [`import_ir_as_available_externally`].
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `ir_text` is not NUL-terminated or does
/// not parse; [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub fn import_ir_as_linkonce_odr<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    ir_text: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    require_nul_terminated(ir_text)?;
    let buf = MemoryBuffer::create_from_memory_range_copy(ir_text, name);
    let extra = ctx
        .create_module_from_ir(buf)
        .map_err(|e| ModuleLinkError::Parse(e.to_string()))?;
    extra.set_triple(&dest.get_triple());
    extra.set_data_layout(&dest.get_data_layout());
    relabel_defs_as_linkonce_odr(&extra);
    dest.link_in_module(extra)
        .map_err(|e| ModuleLinkError::Link(e.to_string()))
}

/// Re-tag every **defined** function in `module` as `available_externally`
/// and drop its `target-cpu` / `target-features` string attributes.
///
/// A declaration (zero basic blocks — e.g. an external allocator symbol)
/// is left untouched so the linker still resolves it; only a definition
/// can be `available_externally`. Emptying the callee's feature set makes
/// it a subset of every caller's, so the inliner never refuses on a
/// feature-subset check regardless of the caller's host-CPU tuning.
fn relabel_defs_as_available_externally(module: &Module<'_>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 {
            continue;
        }
        f.set_linkage(Linkage::AvailableExternally);
        f.remove_string_attribute(AttributeLoc::Function, LL_ATTR_TARGET_CPU);
        f.remove_string_attribute(AttributeLoc::Function, LL_ATTR_TARGET_FEATURES);
    }
}

/// Re-tag every **defined** function in `module` as `linkonce_odr`, stripping
/// host-CPU tuning (same subset reasoning as
/// [`relabel_defs_as_available_externally`]). The definition is emitted,
/// binds any external reference to it in the destination, merges with a
/// duplicate, and is dropped by `globaldce` when unused. Declarations
/// (zero blocks) are left alone.
fn relabel_defs_as_linkonce_odr(module: &Module<'_>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 {
            continue;
        }
        f.set_linkage(Linkage::LinkOnceODR);
        f.remove_string_attribute(AttributeLoc::Function, LL_ATTR_TARGET_CPU);
        f.remove_string_attribute(AttributeLoc::Function, LL_ATTR_TARGET_FEATURES);
    }
}
