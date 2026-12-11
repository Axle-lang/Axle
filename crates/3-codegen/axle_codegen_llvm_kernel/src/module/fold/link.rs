//! Module linking — the raw inkwell plumbing for folding one module's
//! bodies into another, kept out of the back-end's pipeline.
//!
//! A back-end merges auxiliary modules into the module it is building in
//! two shapes. A **verbatim** merge folds pre-compiled bitcode in with its
//! linkage untouched, so the bodies are the module's own and the linker
//! finds every symbol they define (the Axle-defined stdlib / runtime). An
//! **import** folds bodies in only for the optimiser to inline, re-tagged
//! `available_externally` so no competing symbol is emitted and a
//! non-inlined call still resolves to the static library's single copy —
//! that shape takes textual IR for a single-file leaf.
//!
//! The entry points share the same "parse a buffer into a fresh module →
//! `link_in_module`" dance; the import paths additionally strip host-CPU tuning
//! attributes so the inliner never blocks on a feature-subset check.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09). The
//! *decision* to import a given blob, and how its failure is phrased for
//! the user, stays in `axle_codegen`; this module only assembles the IR
//! it is told to and reports which step failed as a [`ModuleLinkError`].

use inkwell::attributes::AttributeLoc;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module as LlvmModule};

use crate::ir::context::Context;
use crate::module::ir_module::Module;

/// LLVM's fixed IR string-attribute key naming the CPU a function was
/// tuned for (e.g. `"target-cpu"="skylake"`). Fixed LLVM IR vocabulary,
/// not an Axle concept — a back-end both *stamps* it on the definitions it
/// tuned and *strips* it when importing a leaf for inlining, so it lives
/// here in one place for both.
pub const LL_ATTR_TARGET_CPU: &str = "target-cpu";

/// LLVM's fixed IR string-attribute key naming the enabled feature set
/// (e.g. `"target-features"="+avx2,+fma"`). Paired with
/// [`LL_ATTR_TARGET_CPU`]; see its note.
pub const LL_ATTR_TARGET_FEATURES: &str = "target-features";

/// LLVM's fixed IR string-attribute key selecting how a function touches the
/// stack it is about to allocate, when its frame may outrun a guard page.
pub const LL_ATTR_PROBE_STACK: &str = "probe-stack";

/// The [`LL_ATTR_PROBE_STACK`] value that makes the prologue walk a large frame
/// down one page at a time, inline, instead of moving the stack pointer past
/// the guard in one step.
pub const LL_PROBE_STACK_INLINE_ASM: &str = "inline-asm";

/// The refusal a non-NUL-terminated (or empty) buffer earns, worded once for
/// the entry points that share the guard. LLVM's IR lexer reads one byte past
/// the length it is handed, and the producers of these blobs terminate them, so
/// a missing NUL means a producer half-ran.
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

/// Refuse a buffer that does not end with a NUL byte (and is therefore also
/// non-empty).
///
/// **This is the textual/compiled-in entry points' own precondition,
/// not LLVM's.** `create_from_memory_range` passes `input.len()` and
/// `RequiresNullTerminator = false`, and asserts nothing — so an
/// unterminated blob does not abort, it simply parses whatever is there.
/// The guard exists because those entry points are handed blobs `build.rs`
/// compiled in, where the terminator is the producer's own invariant: a blob
/// missing it is a build step that half-ran, and saying so as a typed
/// [`ModuleLinkError::Parse`] beats a parse failure further down that names
/// LLVM rather than the build.
///
/// What it does **not** catch is truncation: bitcode is padded to four bytes
/// with zeros, so a blob cut short almost always still ends in one.
fn require_nul_terminated(bytes: &[u8]) -> Result<(), ModuleLinkError> {
    match bytes.last() {
        Some(0) => Ok(()),
        _ => Err(ModuleLinkError::Parse(ERR_NOT_NUL_TERMINATED.to_string())),
    }
}

/// Parse a **textual** LLVM-IR blob and fold it into `dest` with every
/// definition re-tagged `available_externally` and its host-CPU tuning
/// attributes stripped, so the optimiser inlines the leaves instead of calling
/// across an opaque static-library boundary. The real definitions live in the
/// linked staticlib, so no competing symbol is emitted and a non-inlined call
/// still resolves.
///
/// `name` labels the memory buffer in LLVM's diagnostics. The blob **must** be
/// NUL-terminated, which is checked here and returned as a
/// [`ModuleLinkError::Parse`].
///
/// `dest`'s triple and data layout are copied onto the parsed module, ruling
/// out a spurious `link_in_module` mismatch between two spellings of one target.
///
/// Crate-private, with [`NativeIrRegistry`](crate::module::NativeIrRegistry) as
/// the door: it folds leaves in registration order and names the failing one,
/// which a direct call would not.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `ir_text` is not NUL-terminated or does
/// not parse; [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub(crate) fn import_ir_as_available_externally<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    ir_text: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    let (dest, ctx) = (dest.llvm(), ctx.llvm());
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
    let (dest, ctx) = (dest.llvm(), ctx.llvm());
    // `bitcode` is inkwell's own `write_bitcode_to_memory` output, whose
    // buffer ends in the padding zero the guard reads. See
    // `require_nul_terminated`: the check is this entry point's precondition
    // on what `build.rs` produced, not something LLVM asks for.
    require_nul_terminated(bitcode)?;
    let buf = MemoryBuffer::create_from_memory_range(bitcode, name);
    let extra = LlvmModule::parse_bitcode_from_buffer(&buf, ctx)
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
/// stay **out-of-line**: `available_externally` needs the call to inline (or
/// falls back to the staticlib's symbol), whereas a `linkonce_odr` definition
/// satisfies the reference in-module. The caller pairs it with
/// `#[inline(never)]` when the point is a single hoistable call, such as the
/// loop-invariant magic-division prep LICM lifts to the preheader.
///
/// Triple and data layout are copied as in
/// [`import_ir_as_available_externally`], and it is crate-private for the same
/// reason: [`NativeIrRegistry::fold_into_linkonce`](crate::module::NativeIrRegistry)
/// is the door.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `ir_text` is not NUL-terminated or does
/// not parse; [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub(crate) fn import_ir_as_linkonce_odr<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    ir_text: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    let (dest, ctx) = (dest.llvm(), ctx.llvm());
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

/// Parse a **textual** LLVM-IR blob and fold into `dest` the definitions it
/// references, each ending `internal` (host-CPU tuning stripped): a private
/// copy this module owns, which the linker never sees and `globaldce` drops
/// once nothing calls it.
///
/// For a body meant to be inlined into the module's own code rather than
/// called: unlike [`import_ir_as_available_externally`] it is not discarded
/// part-way through the optimiser, and unlike [`import_ir_as_linkonce_odr`] a
/// copy left over is no symbol two units could both define.
///
/// A definition `dest` does not reference is not folded. The definitions cross
/// the link as `linkonce_odr`, which is what binds one to `dest`'s declaration
/// of the same name, and are narrowed once in.
///
/// Crate-private:
/// [`NativeIrRegistry::fold_into_internal`](crate::module::NativeIrRegistry)
/// is the door.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `ir_text` is not NUL-terminated or does
/// not parse; [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub(crate) fn import_ir_as_internal<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    ir_text: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    let (dest, ctx) = (dest.llvm(), ctx.llvm());
    require_nul_terminated(ir_text)?;
    let buf = MemoryBuffer::create_from_memory_range_copy(ir_text, name);
    let extra = ctx
        .create_module_from_ir(buf)
        .map_err(|e| ModuleLinkError::Parse(e.to_string()))?;
    extra.set_triple(&dest.get_triple());
    extra.set_data_layout(&dest.get_data_layout());
    relabel_defs_as_linkonce_odr(&extra);
    let defined: Vec<String> = extra
        .get_functions()
        .filter(|f| f.count_basic_blocks() > 0)
        .map(|f| f.get_name().to_string_lossy().into_owned())
        .collect();
    dest.link_in_module(extra)
        .map_err(|e| ModuleLinkError::Link(e.to_string()))?;
    for folded in defined.iter().filter_map(|name| dest.get_function(name)) {
        // A name `dest` already defined keeps the linkage it chose.
        if folded.get_linkage() == Linkage::LinkOnceODR {
            folded.set_linkage(Linkage::Internal);
        }
    }
    Ok(())
}

/// Re-tag every **defined** function in `module` as `available_externally`
/// and drop its `target-cpu` / `target-features` string attributes.
///
/// A declaration (zero basic blocks — e.g. an external allocator symbol)
/// is left untouched so the linker still resolves it; only a definition
/// can be `available_externally`. Emptying the callee's feature set makes
/// it a subset of every caller's, so the inliner never refuses on a
/// feature-subset check regardless of the caller's host-CPU tuning.
fn relabel_defs_as_available_externally(module: &LlvmModule<'_>) {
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
fn relabel_defs_as_linkonce_odr(module: &LlvmModule<'_>) {
    for f in module.get_functions() {
        if f.count_basic_blocks() == 0 {
            continue;
        }
        f.set_linkage(Linkage::LinkOnceODR);
        f.remove_string_attribute(AttributeLoc::Function, LL_ATTR_TARGET_CPU);
        f.remove_string_attribute(AttributeLoc::Function, LL_ATTR_TARGET_FEATURES);
    }
}
