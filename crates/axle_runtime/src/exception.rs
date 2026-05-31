//! Exception runtime — thread-local exception slot + propagation primitives.
//!
//! `setjmp`/`longjmp`-based `try_enter`/`try_leave` were tried
//! previously but are incompatible with LLVM-generated code on
//! Windows MSVC (setjmp needs SEH unwind metadata LLVM doesn't
//! emit automatically) and with Rust stack frames on any platform
//! (setjmp must be in the caller's frame — wrapping it is UB once
//! the wrapper returns). LLVM's native invoke/landingpad/resume is
//! also blocked: inkwell 0.9 (and every subsequent release) does
//! not expose the MSVC SEH funclet primitives that LLVM IR needs
//! to emit `catchpad`/`catchswitch`/`cleanuppad`, and Itanium-style
//! EH on a MSVC linker has no personality-function support.
//!
//! The current model is **post-call polling**:
//!
//! - `__axle_throw(ptr, class_id)` stashes both into thread-local
//!   slots and **returns normally**. No `process::exit`, no
//!   eprintln.
//! - `axle_has_exception()` is a cheap "is there a pending throw?"
//!   read, called by codegen after every function call inside a
//!   function that may need to propagate.
//! - `axle_take_exception()` / `axle_take_exception_class_id()`
//!   return the current values and clear the slots — used by catch
//!   dispatchers when they decide to handle the exception.
//! - `axle_unhandled_exception()` is the terminal abort path,
//!   called by the codegen epilogue of `main` (or any other
//!   top-level function) when the slot is still set. This replaces
//!   the old `eprintln!` + `process::exit(1)` that lived inside
//!   `__axle_throw`.

use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::ptr;
use std::ptr::null_mut;
use std::sync::OnceLock;

use parking_lot::RwLock;

thread_local! {
    /// The exception object most recently passed to `__axle_throw`.
    /// Cleared by `axle_take_exception` once a handler binds it,
    /// or by `axle_clear_exception` from user code.
    static CURRENT_EXCEPTION: Cell<*mut u8> = const { Cell::new(null_mut()) };

    /// The compile-time class id of the value most recently passed
    /// to `__axle_throw`. Mirrors `static_class_id` in the codegen
    /// throw lowering. `u32::MAX` means "no class id" (for non-class
    /// throws — today only used as a sentinel).
    static CURRENT_EXCEPTION_CLASS_ID: Cell<u32> = const { Cell::new(u32::MAX) };
}

/// Retrieve the exception currently being propagated.
///
/// # Safety
/// Pointer validity is the thrower's responsibility. Returns
/// `null` when no exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_current_exception() -> *mut u8 {
    CURRENT_EXCEPTION.with(|c| c.get())
}

/// Reset the current-exception slot.
///
/// # Safety
/// No-op on the slot — always safe to call.
#[no_mangle]
pub unsafe extern "C" fn axle_clear_exception() {
    CURRENT_EXCEPTION.with(|c| c.set(null_mut()));
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.set(u32::MAX));
}

/// Cheap "is there a pending throw?" check. Called by codegen
/// after every function call inside a function that may need to
/// propagate. Returning `false` is the fast path (no exception);
/// `true` triggers either a try-scope dispatch or a propagation
/// epilogue depending on the caller's context.
///
/// # Safety
/// Reads a thread-local — always safe.
#[no_mangle]
pub unsafe extern "C" fn axle_has_exception() -> bool {
    CURRENT_EXCEPTION.with(|c| !c.get().is_null())
}

/// Retrieve the current exception pointer **and clear the slot**.
/// Used by catch dispatchers when they bind the exception variable
/// and commit to handling it. After this call,
/// `axle_has_exception()` returns false until the next throw.
///
/// # Safety
/// Caller takes ownership of the pointer; the runtime no longer
/// keeps it alive. `null` is returned when no exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_take_exception() -> *mut u8 {
    let ptr = CURRENT_EXCEPTION.with(|c| {
        let v = c.get();
        c.set(null_mut());
        v
    });
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.set(u32::MAX));
    ptr
}

/// Retrieve the current exception's class id **without clearing**.
/// Catch dispatchers read this before deciding whether to handle:
/// the dispatch chain compares it against each catch's static
/// class id, then calls `axle_take_exception` on a match.
///
/// # Safety
/// Reads a thread-local — always safe. Returns `u32::MAX` when no
/// exception is active.
#[no_mangle]
pub unsafe extern "C" fn axle_current_exception_class_id() -> u32 {
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.get())
}

/// Propagate `exception`. Stashes the pointer + its compile-time
/// class id into the thread-local slots and **returns normally**.
/// The codegen-emitted post-call check (`axle_has_exception`) is
/// what surfaces the throw to a catch handler; this function never
/// terminates the program on its own.
///
/// # Safety
/// `exception` becomes the current exception pointer. Callers must
/// keep the target object live for as long as a handler can reach
/// it (in practice, until the first `axle_take_exception` after
/// the throw).
#[no_mangle]
pub unsafe extern "C" fn __axle_throw(exception: *mut u8, class_id: u32) {
    CURRENT_EXCEPTION.with(|c| c.set(exception));
    CURRENT_EXCEPTION_CLASS_ID.with(|c| c.set(class_id));
}

/// Terminal abort path. Called by the codegen epilogue when an
/// exception reaches a function with no enclosing try-scope and no
/// outer caller (i.e. `main` returns with the slot still set).
/// This replaces the old `eprintln!` + `process::exit(1)` that
/// `__axle_throw` used to do unconditionally.
///
/// # Safety
/// Reads the current exception pointer for the diagnostic. The
/// pointer is not dereferenced.
#[no_mangle]
pub unsafe extern "C" fn axle_unhandled_exception() -> ! {
    let ptr = CURRENT_EXCEPTION.with(|c| c.get());
    let class_id = CURRENT_EXCEPTION_CLASS_ID.with(|c| c.get());
    // Reverse-lookup the registered class name from the id so the user
    // sees `class=IOException` instead of a bare `class_id=42`. Single
    // scan over the existing HashMap; happens at most once per process
    // (we're about to exit), so the cost is negligible. Falls back to
    // id-only when the registry has no match — that path triggers when
    // `axle_register_exception_class` was never called for this id
    // (early-startup unhandled, or a sema/codegen drift).
    let class_name: Option<String> = EXCEPTION_REGISTRY.get().and_then(|m| {
        m.read()
            .iter()
            .find(|(_, &id)| id == class_id)
            .map(|(n, _)| n.clone())
    });
    match class_name {
        Some(name) => eprintln!(
            "Axle runtime: unhandled exception at {:p} (class={}, id={})",
            ptr, name, class_id
        ),
        None => eprintln!(
            "Axle runtime: unhandled exception at {:p} (class_id={})",
            ptr, class_id
        ),
    }
    // Release the thread-local arena before exiting so leak detectors
    // (valgrind, ASAN, heap-track) don't flag the freelist chunks as
    // still-reachable. The kernel reclaims on exit anyway, but staying
    // quiet under the leak-check tools is worth the one extra call.
    crate::arena::axle_arena_free_all();
    std::process::exit(1)
}

// ─── Exception class registry ───────────────────────────────
//
// Codegen assigns each user-program class a `TypeId`; that integer
// drives every `catch` dispatcher's `class_id` comparison. Native
// FFI code in `axle_stdlib` doesn't know those ids — they vary per
// user compilation. To bridge the gap, codegen emits a prologue in
// `main` that registers `(class_name, class_id)` pairs with the
// runtime; native callers then look the id up by name when they
// need to throw.
//
// The registry is process-wide and write-once for the lifetime of
// a binary (re-registration just overwrites, which is harmless —
// the same name always maps to the same id within one binary).

/// Global registry. Lazily initialised on first registration call.
///
/// `RwLock` rather than `Mutex` because the access pattern is
/// strongly read-heavy: writes happen once per user-visible class
/// at `main` prologue, reads happen on **every** native throw and
/// every unhandled-exception diagnostic. Parallel throws from
/// multiple threads now don't serialise on the registry.
static EXCEPTION_REGISTRY: OnceLock<RwLock<HashMap<String, u32>>> = OnceLock::new();

fn registry() -> &'static RwLock<HashMap<String, u32>> {
    EXCEPTION_REGISTRY.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Bind `class_name` (a NUL-terminated string in `.rodata`) to
/// `class_id` (the compile-time `TypeId.0` for that class).
///
/// Codegen emits one call per user-visible class as the first thing
/// `main` does. Native FFI code in `axle_stdlib` looks the binding up
/// through [`axle_native_throw`] when it needs to throw a class the
/// user might `catch`.
///
/// # Safety
/// `name_ptr` must be NUL-terminated UTF-8 (the codegen-emitted
/// string globals satisfy that contract). `null` is treated as a
/// no-op so accidental zero-init globals don't panic.
#[no_mangle]
pub unsafe extern "C" fn axle_register_exception_class(name_ptr: *const c_char, class_id: u32) {
    if name_ptr.is_null() {
        return;
    }
    let name = match CStr::from_ptr(name_ptr).to_str() {
        Ok(s) => s.to_string(),
        Err(_) => return,
    };
    registry().write().insert(name, class_id);
}

/// Throw an exception of class `class_name` from native FFI code.
///
/// Looks the class's `TypeId.0` up in the registry (populated at
/// `main` startup via [`axle_register_exception_class`]), allocates a
/// minimal placeholder object so the `catch (X e)` binding lands on
/// a non-null pointer, and stashes the pair via `__axle_throw`.
/// Codegen's post-call exception poll then dispatches normally.
///
/// `message` is currently surfaced to stderr only — every
/// `Throwable` subclass in the stdlib has an empty field layout
/// (see `crates/axle_stdlib/axle/lang/lang.axle`), so there is no
/// `message` slot to write back into the placeholder. Once field
/// inheritance lands, the placeholder layout will need to mirror
/// the catchee's so `e.message` reads back the string.
///
/// When the class is unknown to the registry the throw uses
/// `u32::MAX` as the class id — the dispatch chain skips every
/// user `catch` and the program terminates via
/// [`axle_unhandled_exception`], surfacing the stderr message.
///
/// # Safety
/// Both pointers must be NUL-terminated UTF-8 or `null`.
#[no_mangle]
pub unsafe extern "C" fn axle_native_throw(
    class_name_ptr: *const c_char,
    message_ptr: *const c_char,
    code: i32,
) {
    // The stdlib uses fully-qualified class names like
    // `"std/lang::IOException"` (see `exception_class_name`) but codegen
    // registers each class under its short name (`"IOException"` —
    // what `HirTypeDef::Class.name` carries). Strip everything up to
    // and including the last `::` before the lookup so both spellings
    // resolve to the same id.
    let class_id = if class_name_ptr.is_null() {
        u32::MAX
    } else {
        match CStr::from_ptr(class_name_ptr).to_str() {
            Ok(name) => {
                let short = name.rsplit_once("::").map_or(name, |(_, s)| s);
                match registry().read().get(short).copied() {
                    Some(id) => id,
                    None => {
                        // Registry miss: dispatch will skip every user `catch`
                        // and unwind into `axle_unhandled_exception`. Print a
                        // dedicated line so the developer sees the
                        // registration mismatch instead of only the generic
                        // trace below.
                        eprintln!(
                            "axle: native throw of unregistered exception class `{}` — \
                             ensure axle_register_exception_class was called for it",
                            short
                        );
                        u32::MAX
                    }
                }
            }
            Err(_) => u32::MAX,
        }
    };
    // Mirror the diagnostic on stderr only when AXLE_VERBOSE is set.
    // A caught throw stays silent (Java/Python shape); the unhandled
    // path still prints unconditionally, so a genuinely-uncaught
    // exception always surfaces to the user.
    if std::env::var_os("AXLE_VERBOSE").is_some() {
        let class = if class_name_ptr.is_null() {
            "<unknown>"
        } else {
            CStr::from_ptr(class_name_ptr).to_str().unwrap_or("<utf8?>")
        };
        let msg = if message_ptr.is_null() {
            ""
        } else {
            CStr::from_ptr(message_ptr).to_str().unwrap_or("")
        };
        eprintln!("axle: [{}] {}", class, msg);
    }
    // Thread-local Exception placeholder.
    //
    // Layout matches `lang.axle:26-38`'s `Exception` class:
    //   { i32 code, ptr message, i32 __type_id, … }
    // exactly as codegen lays it out (see `decl_types.rs:48-66`).
    // Field reads from `e.code` / `e.message` / `e.__type_id` GEP
    // into the same offsets they'd use on a heap-allocated
    // instance, so user `catch (X e)` blocks see real data instead
    // of a zeroed sentinel.
    //
    // *Per-thread static* rather than `libc::malloc` per throw: the
    // polling model keeps at most one exception in flight per
    // thread between throw and catch, so one cell suffices — and
    // unlike the malloc path it can never leak nor produce a null
    // `e` on OOM. The `message` pointer lives in a parallel
    // thread-local `CString` that gets replaced (and dropped) on
    // the next throw, so its bytes stay valid for the whole
    // throw→catch window in well-formed code.
    //
    // `code` is written from the third parameter. Callers going
    // through `marshal::raise(class, message)` default it to 0;
    // `marshal::raise_with_code(class, code, message)` lets the
    // few stdlib sites that have a meaningful error code pass it
    // through.
    //
    // TRIPWIRE: any future Exception subclass that carries an
    // `ArenaRef<T>` field will dangle past this point. The arena
    // reset of the throwing function fires before any catch block
    // reads the exception, so an arena pointer in the payload would
    // point at freed bump space by the time the user touches it.
    // Either heap-promote arena fields at throw time, or reject the
    // layout in sema before this placeholder ever has to carry one.
    let msg_cstring = if message_ptr.is_null() {
        CString::default()
    } else {
        CStr::from_ptr(message_ptr).to_owned()
    };
    // SAFETY: `msg_ptr` is valid as long as MESSAGE_BUF holds this
    // CString. MESSAGE_BUF is thread-local and only mutated here at
    // the top of __axle_throw; the placeholder write and the
    // __axle_throw call below run before any other code can replace
    // MESSAGE_BUF (no reentrant native throw on the same thread).
    let msg_ptr = MESSAGE_BUF.with(|b| {
        *b.borrow_mut() = msg_cstring;
        b.borrow().as_ptr()
    });
    let placeholder = PLACEHOLDER.with(|cell| {
        // SAFETY: thread-local, single-threaded mutation; no
        // outstanding `&` reference because the only readers are
        // the LLVM-emitted field GEPs after the throw returns.
        let p = &mut *cell.get();
        p.code = code;
        p.message = msg_ptr;
        p.type_id = class_id as i32;
        cell.get() as *mut u8
    });
    __axle_throw(placeholder, class_id);
}

/// LLVM-compatible layout of the runtime's `Exception` class
/// (`runtime/lang.axle:26-38`). Codegen's `decl_types.rs:48-66`
/// builds the user struct as `{ i32 code, ptr message, i32 __type_id }`
/// under standard C alignment; matching field order + `#[repr(C)]`
/// makes the placeholder bytes interchangeable with a heap-allocated
/// instance from the perspective of field-read GEPs.
#[repr(C)]
struct ExceptionPayload {
    code: i32,
    message: *const c_char,
    type_id: i32,
}

// Build-time tripwires for the Rust side of the layout. Catches a
// future reorder/repack of `ExceptionPayload` instantly (fails to
// compile rather than corrupting `e.message` reads at runtime). The
// matching cross-crate tripwire — drift in `runtime/lang.axle`'s
// `Exception` declaration vs codegen's struct layout — lives as a
// comment above that source class because Rust can't see Axle source
// at const-eval time.
//
// Asserts are LP64-only — Axle's LLVM codegen lays out `Exception`
// as `{ i32, ptr, i32 }` under standard C alignment, which gives
// offsets {0, 8, 16} on 64-bit and {0, 4, 8} on 32-bit. The
// compiler hard-requires a 64-bit host today (LLVM 18 + lld + LP64
// runtime); rather than silently letting a 32-bit cross-compile
// emit a struct that doesn't match this Rust layout, surface a
// compile error pointing at the unsupported target.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("axle_runtime requires a 64-bit (LP64) target");

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, code) == 0);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, message) == 8);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::offset_of!(ExceptionPayload, type_id) == 16);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ExceptionPayload>() == 24);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::align_of::<ExceptionPayload>() == 8);

thread_local! {
    /// Per-thread placeholder for native-thrown exceptions. See the
    /// long comment in `axle_native_throw` for the layout rationale.
    static PLACEHOLDER: UnsafeCell<ExceptionPayload> = const {
        UnsafeCell::new(ExceptionPayload {
            code: 0,
            message: ptr::null(),
            type_id: -1, // u32::MAX as i32
        })
    };

    /// Owned message buffer paired with the placeholder. Replaced on
    /// each native throw — the previous `CString` drops, so we hold
    /// at most one heap-allocated message per thread. Lazy-init (not
    /// `const`) because `CString::default()` isn't const-eval.
    static MESSAGE_BUF: RefCell<CString> = RefCell::new(CString::default());
}

/// Codegen-side panic path: print a NUL-terminated message to
/// stderr and abort with exit 1. Used by guards that can't
/// possibly arise from user-throwable code (array-size <= 0,
/// `INT_MIN / -1`, division by zero on a runtime divisor, …) so
/// the user sees the actual reason instead of the generic
/// "unhandled exception at 0x0" the throw runtime would print.
///
/// # Safety
/// `msg` must point to a NUL-terminated UTF-8 byte sequence
/// living long enough for the print to read it. Codegen passes
/// pointers into module-global string constants, so the lifetime
/// is the program's. The 4096-byte cap matches `strlen`-class
/// behaviour: a missing NUL terminator inside a mapped page is
/// truncated rather than walked unbounded, and a NUL-free buffer
/// that runs into an unmapped page faults exactly like a libc
/// `strlen` on the same input would.
#[no_mangle]
pub unsafe extern "C" fn axle_panic_msg(msg: *const u8) -> ! {
    const MAX_LEN: usize = 4096;
    let text = if msg.is_null() {
        "axle: panic".to_string()
    } else {
        let mut len = 0usize;
        while len < MAX_LEN && *msg.add(len) != 0 {
            len += 1;
        }
        let bytes = std::slice::from_raw_parts(msg, len);
        let mut s = std::str::from_utf8(bytes)
            .unwrap_or("axle: panic (non-utf8 message)")
            .to_string();
        if len == MAX_LEN {
            s.push_str("\u{2026}(truncated)");
        }
        s
    };
    eprintln!("axle: {}", text);
    std::process::exit(1)
}

/// `axle_panic_oob(index, len) -> !` — the trap codegen emits when an
/// `arr[i]` bounds guard fails on a statically-sized array. Naming the
/// offending index and length is why this is distinct from
/// `axle_panic_msg` (whose argument is a static string). Diverges by
/// `std::process::exit(1)`, matching `axle_panic_msg`.
///
/// # Safety
/// Pure value arguments; no pointer dereference. `unsafe extern "C"`
/// only to match the codegen-declared FFI signature.
#[no_mangle]
pub unsafe extern "C" fn axle_panic_oob(index: i64, len: i64) -> ! {
    eprintln!("axle: index {} out of bounds for length {}", index, len);
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_exception_starts_null() {
        unsafe {
            axle_clear_exception();
            assert!(axle_current_exception().is_null());
            assert!(!axle_has_exception());
        }
    }

    #[test]
    fn clear_after_set_is_null() {
        unsafe {
            CURRENT_EXCEPTION.with(|c| c.set(0x1234 as *mut u8));
            assert!(!axle_current_exception().is_null());
            assert!(axle_has_exception());
            axle_clear_exception();
            assert!(axle_current_exception().is_null());
            assert!(!axle_has_exception());
        }
    }

    /// `__axle_throw` is now non-terminal: it stashes the pointer
    /// and class id, and returns normally so the caller can do its
    /// own propagation via `axle_has_exception` polling.
    #[test]
    fn throw_stashes_pointer_and_class_id() {
        unsafe {
            axle_clear_exception();
            __axle_throw(0xdead_beef as *mut u8, 42);
            assert_eq!(axle_current_exception() as usize, 0xdead_beef);
            assert_eq!(axle_current_exception_class_id(), 42);
            assert!(axle_has_exception());
        }
    }

    /// `axle_native_throw` writes the message into the placeholder
    /// at the same offsets codegen's field-read GEPs use, so
    /// `e.message` / `e.code` / `e.__type_id` from a catch block
    /// see the populated values. Mirrors the LLVM layout that
    /// `decl_types.rs:48-66` builds for `Exception`.
    #[test]
    fn native_throw_populates_message_and_type_id() {
        unsafe {
            axle_clear_exception();
            axle_register_exception_class(c"NativeThrowProbe".as_ptr(), 314);
            axle_native_throw(c"NativeThrowProbe".as_ptr(), c"the message".as_ptr(), 0);
            let p = axle_current_exception() as *const ExceptionPayload;
            assert!(!p.is_null());
            assert_eq!((*p).code, 0);
            assert_eq!((*p).type_id, 314);
            let msg = CStr::from_ptr((*p).message).to_str().unwrap();
            assert_eq!(msg, "the message");
            axle_take_exception();
        }
    }

    /// A second native throw must replace the first message in the
    /// thread-local buffer (and drop the first `CString` — no
    /// per-throw leak). Reading the placeholder after the second
    /// throw yields the second message.
    #[test]
    fn native_throw_second_time_overwrites_message() {
        unsafe {
            axle_clear_exception();
            axle_register_exception_class(c"NativeThrowProbe2".as_ptr(), 271);
            axle_native_throw(c"NativeThrowProbe2".as_ptr(), c"first".as_ptr(), 0);
            axle_take_exception();
            axle_native_throw(c"NativeThrowProbe2".as_ptr(), c"second".as_ptr(), 0);
            let p = axle_current_exception() as *const ExceptionPayload;
            let msg = CStr::from_ptr((*p).message).to_str().unwrap();
            assert_eq!(msg, "second");
            axle_take_exception();
        }
    }

    /// The `code` parameter reaches `ExceptionPayload.code` at the
    /// same offset codegen's `e.code` GEP reads. Without this, the
    /// stdlib code-bearing errors (errno mappings, parse positions)
    /// would lose the integer the user code wants in catch.
    #[test]
    fn native_throw_populates_code() {
        unsafe {
            axle_clear_exception();
            axle_register_exception_class(c"NativeThrowProbeCode".as_ptr(), 7);
            axle_native_throw(c"NativeThrowProbeCode".as_ptr(), c"with code".as_ptr(), 42);
            let p = axle_current_exception() as *const ExceptionPayload;
            assert_eq!((*p).code, 42);
            axle_take_exception();
        }
    }

    /// `axle_take_exception` returns the value AND clears both
    /// slots — that's the contract for catch dispatchers binding
    /// the exception variable.
    #[test]
    fn take_exception_returns_and_clears() {
        unsafe {
            axle_clear_exception();
            __axle_throw(0xcafe as *mut u8, 7);
            let taken = axle_take_exception();
            assert_eq!(taken as usize, 0xcafe);
            assert!(!axle_has_exception());
            assert_eq!(axle_current_exception_class_id(), u32::MAX);
        }
    }
}
