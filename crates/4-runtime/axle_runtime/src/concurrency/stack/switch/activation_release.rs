//! The loader's own deallocation of the frames an activation pushed on a task's
//! activation-context stack, resolved from `ntdll` at run time.
//!
//! An activation pushes an `ACTIVATION_CONTEXT_STACK_FRAME` the loader
//! allocated, and a deactivation only caches it on the stack again (see
//! [`crate::stack::switch::activation_stack`]). The frames, the reference each
//! active one holds to its `ACTIVATION_CONTEXT`, and the blocks cached between
//! two activations are all the loader's, so only its own routine can release
//! them: a task cancelled between an activation and its deactivation reaches no
//! `DeactivateActCtx`, and nothing below this module knows how a frame is laid
//! out well enough to free one.
//!
//! **Looked up, not imported.** `RtlFreeActivationContextStack` is exported by
//! `ntdll` alone, and a program that activates nothing must not carry an import
//! for it, so the routine is resolved on the first stack that actually holds
//! frames. A host whose `ntdll` does not export it keeps its frames where they
//! are rather than freeing them on a guess. The precedent is the OS-thread
//! seam's own `SetThreadDescription` lookup, resolved the same way.
//!
//! **The structure handed over is a copy, and a process-heap block.** The
//! routine frees the blocks it walks, and whether it also frees the structure it
//! is given is not stated anywhere this crate can read. It is therefore never
//! handed the block a task owns: [`handover_memory`] takes a block from the
//! process heap — the heap the loader's frames come from — and the caller lays
//! the copy in it. A wrong ownership rule costs that block and nothing else.
//!
//! Exit: the frames described by the structure handed over are released; when
//! the routine cannot be reached, none is touched and the caller keeps them.

use core::ffi::{c_void, CStr};

/// The module the loader exports its activation-context routines from; mapped
/// into every process, so no reference is taken on it.
const NTDLL_DLL: &CStr = c"ntdll.dll";

/// The loader's deallocation routine, by its export name.
const FREE_ACTIVATION_CONTEXT_STACK: &CStr = c"RtlFreeActivationContextStack";

/// `ntdll!RtlFreeActivationContextStack`: the loader's deallocation of an
/// activation-context stack's frames, one structure pointer and no return.
type LoaderDeallocation = unsafe extern "system" fn(stack: *mut c_void);

// kernel32, already on every Axle program's link line. Declared here rather than
// taken from a crate, so the seam has no dependency of its own to keep in step.
extern "system" {
    fn GetModuleHandleA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetProcessHeap() -> *mut c_void;
    fn HeapAlloc(heap: *mut c_void, flags: u32, bytes: usize) -> *mut u8;
}

/// The routine that releases an activation-context stack's frames, or `None`
/// when this host's `ntdll` does not export it.
pub(crate) fn loader_deallocation() -> Option<LoaderDeallocation> {
    // SAFETY: both names are NUL-terminated literals this module owns, and
    // `ntdll` is mapped into every process. The address that comes back for
    // `RtlFreeActivationContextStack` is the routine whose signature is
    // transcribed above — the loader's own, one structure pointer and no
    // return value.
    unsafe {
        let module = GetModuleHandleA(NTDLL_DLL.as_ptr().cast());
        if module.is_null() {
            return None;
        }
        let entry = GetProcAddress(module, FREE_ACTIVATION_CONTEXT_STACK.as_ptr().cast());
        (!entry.is_null()).then(|| core::mem::transmute::<*mut c_void, LoaderDeallocation>(entry))
    }
}

/// A block of `bytes` from the process heap — the heap the loader allocates its
/// frames from — or null when the heap refuses one.
///
/// The block belongs to the caller until it is handed on; the loader's routine
/// is handed a block only of this shape, so a routine that frees it frees a
/// block it could have allocated itself.
pub(crate) fn handover_memory(bytes: usize) -> *mut u8 {
    // SAFETY: `GetProcessHeap` takes nothing and answers the process's default
    // heap; `HeapAlloc` answers null rather than raising when it cannot serve
    // the request, and the block it answers is `bytes` long and suitably
    // aligned. The flags word is zero on purpose: the caller writes every byte
    // it asks for, so nothing needs zeroing.
    unsafe { HeapAlloc(GetProcessHeap(), 0, bytes) }
}
