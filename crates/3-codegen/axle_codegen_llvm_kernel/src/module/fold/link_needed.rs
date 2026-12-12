//! Folding bitcode blobs by need — the Rust face of `link_shim.cpp`, and the
//! blob order that lets a fold by need come out as a whole fold does.
//!
//! A whole fold ([`link_bitcode_module`](super::link::link_bitcode_module))
//! parses every body of a blob and copies every definition; the back end then
//! internalizes and runs `globaldce`, which deletes what the program never
//! reaches. [`link_bitcodes_by_need`] reads the blobs lazily and copies only
//! what the module names, so the bodies it never reaches are never parsed. The
//! module it leaves is the one the whole fold leaves once `globaldce` has run —
//! the same symbols, in the same order — provided the blob was written by
//! [`bitcode_in_creation_order`]; `link_shim.cpp`'s header states why.
//!
//! Entry: a module whose own bodies are built. Exit, after
//! [`NeededFold::finish`]: the module holding the blob symbols it reaches, laid
//! out as a whole fold lays them out. Between the two, other folds (the native
//! leaves) may run; their symbols are laid out after the blobs', as a whole
//! fold leaves them.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr::NonNull;

use super::link::{link_bitcode_module, ModuleLinkError};
use crate::ir::context::Context;
use crate::module::ir_module::Module;

/// The C surface of `link_shim.cpp`.
///
/// `deny(unsafe_code)` is lifted for this module alone, and only for what
/// reaches that shim: lazy bitcode loading and `Linker::LinkOnlyNeeded` have no
/// C API.
#[allow(unsafe_code)]
mod ffi {
    use std::ffi::{c_char, c_int, c_void};

    /// `LinkStatus` in `link_shim.cpp`: the order handle is set.
    pub(super) const FOLDED: c_int = 0;
    /// The blobs hold a shape a fold by need could keep differently; `dest` is
    /// untouched.
    pub(super) const DECLINED: c_int = 1;
    /// A blob does not read as bitcode.
    pub(super) const PARSE_FAILED: c_int = 2;

    unsafe extern "C" {
        /// Fold `count` blobs into `dest` by need, answering one of the
        /// statuses above (or the linker's refusal); `*order` is set on
        /// [`FOLDED`], `*message` may be set on a failure.
        pub(super) fn axle_link_needed(
            dest: *mut c_void,
            blobs: *const *const c_char,
            lens: *const usize,
            count: usize,
            keep: *const *const c_char,
            keep_count: usize,
            order: *mut *mut c_void,
            message: *mut *mut c_char,
        ) -> c_int;
        /// Restore the whole fold's order and free `order`; null on success,
        /// else a message to release with `axle_link_free_message`.
        pub(super) fn axle_link_needed_finish(dest: *mut c_void, order: *mut c_void)
            -> *mut c_char;
        /// Release a message `axle_link_needed` handed back.
        pub(super) fn axle_link_free_message(message: *mut c_char);
        /// Free an order handle without laying anything out.
        pub(super) fn axle_link_needed_discard(order: *mut c_void);
    }
}

/// A fold by need whose symbols are linked and whose order is not yet restored.
///
/// Held while later folds run into the same module, then consumed by
/// [`NeededFold::finish`]. Dropped unfinished — the error path, whose module is
/// abandoned — it frees the order and lays nothing out.
#[must_use = "a fold by need lays its symbols out only when finished"]
pub struct NeededFold<'m, 'ctx> {
    dest: &'m Module<'ctx>,
    order: Option<NonNull<c_void>>,
}

impl NeededFold<'_, '_> {
    /// Lay the folded symbols out as a whole fold would have, after whatever
    /// else was folded since.
    ///
    /// # Errors
    /// [`ModuleLinkError::Link`] when the shim could not reorder the module.
    pub fn finish(mut self) -> Result<(), ModuleLinkError> {
        let Some(order) = self.order.take() else {
            return Ok(());
        };
        #[allow(unsafe_code)]
        // SAFETY: `order` came from `axle_link_needed` on this same module and
        // is consumed exactly once (`take` above leaves `Drop` nothing to free);
        // the module outlives `self`.
        let message = unsafe {
            ffi::axle_link_needed_finish(self.dest.llvm().as_mut_ptr().cast(), order.as_ptr())
        };
        match take_message(message) {
            Some(why) => Err(ModuleLinkError::Link(why)),
            None => Ok(()),
        }
    }
}

/// The text of a message the shim handed back, released through the shim's
/// own allocator; `None` for a null pointer.
fn take_message(message: *mut c_char) -> Option<String> {
    if message.is_null() {
        return None;
    }
    #[allow(unsafe_code)]
    // SAFETY: a non-null `message` is the NUL-terminated `malloc`'d string the
    // shim returned; it is read once, then released through the shim's own
    // allocator.
    let text = unsafe {
        let text = CStr::from_ptr(message).to_string_lossy().into_owned();
        ffi::axle_link_free_message(message);
        text
    };
    Some(text)
}

impl Drop for NeededFold<'_, '_> {
    fn drop(&mut self) {
        if let Some(order) = self.order.take() {
            #[allow(unsafe_code)]
            // SAFETY: `order` came from `axle_link_needed` and was not handed to
            // `axle_link_needed_finish` (`take` above empties the slot either
            // way), so it is freed exactly once.
            unsafe {
                ffi::axle_link_needed_discard(order.as_ptr())
            };
        }
    }
}

/// Fold `blobs` into `dest`, in order, copying only what `dest` reaches — plus
/// every symbol named in `keep` that a blob defines, whether reached or not.
///
/// `Ok(None)` means the blobs hold a symbol shape a fold by need could keep
/// differently from a whole fold (an alias, a comdat, a weak or `linkonce`
/// linkage), and `dest` is untouched: fold them whole instead.
///
/// Each blob is read as a bitcode stream: a trailing NUL past the last word, as
/// [`Module::bitcode`] leaves one, is not part of it.
///
/// # Errors
/// [`ModuleLinkError::Parse`] when a blob does not read as bitcode,
/// [`ModuleLinkError::Link`] when the linker rejects one; `dest` is then partly
/// folded and must be abandoned. [`ModuleLinkError::Link`] too when a name in
/// `keep` holds a NUL byte, before anything is folded.
pub fn link_bitcodes_by_need<'m, 'ctx>(
    dest: &'m Module<'ctx>,
    blobs: &[&[u8]],
    keep: &[&str],
) -> Result<Option<NeededFold<'m, 'ctx>>, ModuleLinkError> {
    let streams: Vec<&[u8]> = blobs.iter().map(|b| bitcode_stream(b)).collect();
    let starts: Vec<*const c_char> = streams.iter().map(|s| s.as_ptr().cast()).collect();
    let lens: Vec<usize> = streams.iter().map(|s| s.len()).collect();
    // A symbol name holding a NUL names nothing the linker could keep: refused
    // rather than dropped, since a kept symbol silently missing is a symbol
    // the destination expected to find.
    let kept: Vec<CString> = keep
        .iter()
        .map(|name| {
            CString::new(*name).map_err(|_| ModuleLinkError::Link(msg_kept_name_has_nul(name)))
        })
        .collect::<Result<_, _>>()?;
    let kept_ptrs: Vec<*const c_char> = kept.iter().map(|c| c.as_ptr()).collect();
    let mut order: *mut c_void = std::ptr::null_mut();
    let mut message: *mut c_char = std::ptr::null_mut();
    #[allow(unsafe_code)]
    // SAFETY: every pointer/length pair describes a live slice for the whole
    // call; `kept` owns the NUL-terminated names `kept_ptrs` points into; the
    // module pointer is the live module `dest` wraps; `order` and `message` are
    // valid out slots the shim writes null, a handle or a `malloc`'d string into.
    let status = unsafe {
        ffi::axle_link_needed(
            dest.llvm().as_mut_ptr().cast(),
            starts.as_ptr(),
            lens.as_ptr(),
            starts.len(),
            kept_ptrs.as_ptr(),
            kept_ptrs.len(),
            &mut order,
            &mut message,
        )
    };
    let fold = NeededFold {
        dest,
        order: NonNull::new(order),
    };
    let why = || take_message(message).unwrap_or_else(|| msg_fold_failed(status));
    match status {
        ffi::FOLDED if fold.order.is_some() => Ok(Some(fold)),
        ffi::DECLINED => Ok(None),
        ffi::PARSE_FAILED => Err(ModuleLinkError::Parse(why())),
        _ => Err(ModuleLinkError::Link(why())),
    }
}

/// A blob as the bitcode stream it carries. A stream is whole 32-bit words; a
/// producer's trailing NUL past the last one is not part of it.
fn bitcode_stream(blob: &[u8]) -> &[u8] {
    &blob[..blob.len() & !3]
}

/// The text of a failed fold whose own message could not be allocated.
fn msg_fold_failed(status: c_int) -> String {
    format!("the bitcode fold by need failed (status {status}) with no message")
}

/// The refusal of a kept name that no C symbol can spell.
fn msg_kept_name_has_nul(name: &str) -> String {
    format!("a symbol to keep holds a NUL byte: {name:?}")
}

/// `bitcode` rewritten with its symbols in the order a whole fold creates them.
///
/// A whole fold does not copy a blob in list order: it creates each symbol when
/// the depth-first chase of references first reaches it. Folding the blob into
/// an empty module and writing that back out gives a blob whose list order
/// *is* that creation order, so folding it again changes nothing — and a fold
/// by need can restore the whole fold's layout from list positions alone.
///
/// # Errors
/// What [`link_bitcode_module`] reports for `bitcode`.
pub fn bitcode_in_creation_order(
    ctx: &Context,
    name: &str,
    bitcode: &[u8],
) -> Result<Vec<u8>, ModuleLinkError> {
    let ordered = ctx.open_module(name);
    link_bitcode_module(&ordered, ctx, bitcode, name)?;
    Ok(ordered.bitcode())
}
