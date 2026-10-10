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
//! that shape takes textual IR for a single-file leaf, and bitcode for a
//! whole crate. All three share the same "parse a buffer into a fresh
//! module → `link_in_module`" dance; the import paths additionally strip
//! host-CPU tuning attributes so the inliner never blocks on a
//! feature-subset check, and the whole-crate one re-tags globals as well
//! as functions, because only a crate carries globals to collide on.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09). The
//! *decision* to import a given blob, and how its failure is phrased for
//! the user, stays in `axle_codegen`; this module only assembles the IR
//! it is told to and reports which step failed as a [`ModuleLinkError`].

use inkwell::attributes::AttributeLoc;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module as LlvmModule};

use crate::context::Context;
use crate::ir_module::Module;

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

/// An empty blob is a missing file read as a present one — the shape a
/// truncated copy or an interrupted download takes.
const ERR_EMPTY_BITCODE: &str = "bitcode blob is empty";

/// Refuse a buffer that does not end with a NUL byte (and is therefore also
/// non-empty).
///
/// **This is the three textual/compiled-in entry points' own precondition,
/// not LLVM's.** `create_from_memory_range` passes `input.len()` and
/// `RequiresNullTerminator = false`, and asserts nothing — so an
/// unterminated blob does not abort, it simply parses whatever is there.
/// The guard is kept because those three are handed blobs `build.rs`
/// compiled in, where the terminator is the producer's own invariant: a blob
/// missing it is a build step that half-ran, and saying so as a typed
/// [`ModuleLinkError::Parse`] beats a parse failure further down that names
/// LLVM rather than the build.
///
/// What it does **not** catch is truncation: bitcode is padded to four bytes
/// with zeros, so a blob cut short almost always still ends in one.
/// [`import_bitcode_as_available_externally`] therefore does not use this —
/// it is fed a file, which has no terminator to check.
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
/// Crate-private, with [`NativeIrRegistry`](crate::module::NativeIrRegistry) as the
/// door: the registry folds a set of leaves in registration order and names
/// the failing one, and a back end holding both would have a second way to
/// fold one leaf that carries neither.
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
/// Crate-private for the same reason as its `available_externally` sibling:
/// [`NativeIrRegistry::fold_into_linkonce`](crate::module::NativeIrRegistry) is
/// the door.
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

/// Parse a **bitcode** blob and fold it into `dest` with every definition
/// re-tagged `available_externally`, so the optimiser may inline its bodies
/// while the linker still resolves each symbol to the single copy in the
/// static library.
///
/// This is [`import_ir_as_available_externally`]'s whole-crate sibling, and
/// the difference is [`relabel_globals_as_available_externally`]: a
/// single-file leaf carries no global with an initialiser, a whole crate
/// carries many, and a merged *definition* of one collides at the link
/// (`duplicate symbol`) with the copy the archive already defines.
///
/// **Why `available_externally` and not a verbatim merge plus
/// `internalize`.** Both leave the linker happy, and only this one is
/// correct. Internalising gives the user module its own private copy of the
/// runtime's mutable state — the `Shared<T>` block cache's thread-local
/// among it — beside the archive's. Two caches on one thread is not a link
/// error and not a crash: blocks allocated through one and freed through
/// the other migrate silently, and the thread teardown drains only one of
/// them. `available_externally` emits no competing definition, so a
/// non-inlined call and every reference to that thread-local resolve to the
/// archive's single copy.
///
/// **This one takes the blob exactly as it was read**, and that is the one
/// contract it does not share with its textual neighbours. They must be
/// NUL-terminated because LLVM's *IR* parser reads its buffer as a C string;
/// bitcode is length-delimited and carries no terminator, and the blob here
/// is a file's contents shipped beside the static library. Appending a NUL
/// to make it look like the others is what breaks it: bitcode is padded to a
/// four-byte boundary, so the extra byte shifts the length off the boundary
/// and the parse fails as `Invalid bitcode signature` — a message that reads
/// exactly like a version mismatch and is not one.
///
/// `name` labels the memory buffer for LLVM's diagnostics.
///
/// **Which blob this is for.** The argument above is about a *whole-crate*
/// blob: one defining globals with initialisers, mutable runtime state among
/// them. Neither blob `axle_codegen` merges is that — the stdlib's, whose body
/// is merged verbatim so the linker finds every Axle-defined non-extern fn, and
/// the runtime's, a handful of hand-written forwarders defining no global. A
/// whole-crate blob is the shape this exists for, and the door it goes through
/// rather than `link_bitcode_module` plus `internalize`.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when `bitcode` is empty or does not parse;
/// [`ModuleLinkError::Link`] when `link_in_module` rejects it.
pub fn import_bitcode_as_available_externally<'ctx>(
    dest: &Module<'ctx>,
    ctx: &'ctx Context,
    bitcode: &[u8],
    name: &str,
) -> Result<(), ModuleLinkError> {
    let (dest, ctx) = (dest.llvm(), ctx.llvm());
    if bitcode.is_empty() {
        return Err(ModuleLinkError::Parse(ERR_EMPTY_BITCODE.to_string()));
    }
    let buf = MemoryBuffer::create_from_memory_range_copy(bitcode, name);
    let extra = LlvmModule::parse_bitcode_from_buffer(&buf, ctx)
        .map_err(|e| ModuleLinkError::Parse(e.to_string()))?;
    extra.set_triple(&dest.get_triple());
    extra.set_data_layout(&dest.get_data_layout());
    relabel_defs_as_available_externally(&extra);
    relabel_globals_as_available_externally(&extra);
    dest.link_in_module(extra)
        .map_err(|e| ModuleLinkError::Link(e.to_string()))
}

/// Re-tag every **defined** global in `module` as `available_externally`.
///
/// The function-side companion of [`relabel_defs_as_available_externally`],
/// and the half a single-file leaf never needed: a whole-crate blob defines
/// globals the linked archive defines too, and merging a second definition
/// is a `duplicate symbol` at the link.
///
/// A declaration is left alone — only a definition can be
/// `available_externally`, and inkwell reports the distinction as
/// [`GlobalValue::is_declaration`].
fn relabel_globals_as_available_externally(module: &LlvmModule<'_>) {
    for g in module.get_globals() {
        if g.is_declaration() {
            continue;
        }
        g.set_linkage(Linkage::AvailableExternally);
    }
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
