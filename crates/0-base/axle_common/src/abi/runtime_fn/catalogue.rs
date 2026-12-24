//! The rows themselves — one per runtime symbol codegen declares.
//!
//! Split from the descriptors and the queries because it is a flat data
//! table: it has no cohesion seam of its own, it grows one line at a time,
//! and every question asked of it lives next door in
//! [`super`](super). What a row means is documented there, on
//! [`RuntimeFnDef`](super::RuntimeFnDef).

use super::{ParamTy, ReturnTy, RuntimeFnDef};
use crate::abi::{fn_name, symbol};

/// Catalog of every runtime function exposed to codegen.
///
/// Single source of truth for the signatures it declares, and read as one:
/// `declare_runtime` and `RuntimeCall` build the `FunctionType` from the row
/// rather than from the call site, so a site cannot state a shape the callee
/// does not have. Before that they assembled it themselves, and the only
/// agreement enforced was between call sites — which can all match each other
/// and all differ from the runtime.
///
/// Partial on purpose: an LLVM intrinsic and a per-shape SIMD symbol want no
/// row, and a symbol with no row declares freely.
pub static RUNTIME_FUNCTIONS: &[RuntimeFnDef] = &[
    // --- Memory Management ---
    RuntimeFnDef {
        axle_name: Some(fn_name::MALLOC),
        llvm_symbol: symbol::MALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CALLOC,
        params: &[ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::FREE),
        llvm_symbol: symbol::FREE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // The huge tier: `mmap` / `VirtualAlloc` behind the runtime. What decides
    // `munmap` against `free` is the runtime's record of what it mapped; the
    // size the free takes back is what the `--alloc-stats` shim counts as
    // bytes released.
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::HUGE_ALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    // The buffer grow that may face a mapping: `realloc` for a libc block,
    // allocate-copy-release for one of the huge tier's. A bare `realloc` here
    // would abort or corrupt the allocator on a mapping's base.
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::BUFFER_REALLOC,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::HUGE_CALLOC,
        params: &[ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::HUGE_FREE),
        llvm_symbol: symbol::HUGE_FREE,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::MEMCPY),
        llvm_symbol: symbol::MEMCPY,
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::MEMSET),
        llvm_symbol: symbol::MEMSET,
        params: &[ParamTy::Ptr, ParamTy::I32, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    // --- I/O / Printf ---
    RuntimeFnDef {
        axle_name: Some(fn_name::PRINTF_0),
        llvm_symbol: symbol::PRINTF_0,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::PRINTF_S),
        llvm_symbol: symbol::PRINTF_S,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::PRINTF_D),
        llvm_symbol: symbol::PRINTF_D,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::PRINTF_LD),
        llvm_symbol: symbol::PRINTF_LD,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::I32,
    },
    // The same 64 bits as `PRINTF_LD` — LLVM has one `i64` — and a separate
    // entry point because the *rendering* differs: the runtime reads the
    // argument as `u64`, so a value above `i64::MAX` prints as itself instead
    // of as a negative number.
    RuntimeFnDef {
        axle_name: Some(fn_name::PRINTF_LU),
        llvm_symbol: symbol::PRINTF_LU,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::PRINTF_F),
        llvm_symbol: symbol::PRINTF_F,
        params: &[ParamTy::Ptr, ParamTy::F64],
        ret: ReturnTy::I32,
    },
    // stderr twins — back `eprint(...)` / `eprintln(...)`.
    RuntimeFnDef {
        axle_name: Some(fn_name::EPRINTF_0),
        llvm_symbol: symbol::EPRINTF_0,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::EPRINTF_S),
        llvm_symbol: symbol::EPRINTF_S,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::EPRINTF_D),
        llvm_symbol: symbol::EPRINTF_D,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::EPRINTF_LD),
        llvm_symbol: symbol::EPRINTF_LD,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::EPRINTF_LU),
        llvm_symbol: symbol::EPRINTF_LU,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::EPRINTF_F),
        llvm_symbol: symbol::EPRINTF_F,
        params: &[ParamTy::Ptr, ParamTy::F64],
        ret: ReturnTy::I32,
    },
    // --- System Functions ---
    RuntimeFnDef {
        axle_name: Some(fn_name::EXIT),
        llvm_symbol: symbol::EXIT,
        params: &[ParamTy::I32],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::SLEEP),
        llvm_symbol: symbol::SLEEP,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::NOW),
        llvm_symbol: symbol::NOW,
        params: &[],
        ret: ReturnTy::I64,
    },
    // --- Exception Handling ---
    // `__axle_throw(ptr, class_id) -> void` — non-terminal: stashes
    // (ptr, class_id) into thread-locals; the codegen epilogue
    // routes propagation via the polling primitives below.
    RuntimeFnDef {
        axle_name: Some(fn_name::THROW),
        llvm_symbol: symbol::THROW,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::Void,
    },
    // `axle_has_exception() -> bool` — fast post-call check.
    RuntimeFnDef {
        axle_name: Some(fn_name::HAS_EXCEPTION),
        llvm_symbol: symbol::HAS_EXCEPTION,
        params: &[],
        ret: ReturnTy::Bool,
    },
    // `axle_take_exception() -> ptr` — load + clear. Used by catch
    // dispatchers committing to handle the exception.
    RuntimeFnDef {
        axle_name: Some(fn_name::TAKE_EXCEPTION),
        llvm_symbol: symbol::TAKE_EXCEPTION,
        params: &[],
        ret: ReturnTy::Ptr,
    },
    // `axle_current_exception_class_id() -> i32` — non-clearing
    // read used by the dispatch chain before binding.
    RuntimeFnDef {
        axle_name: Some(fn_name::CURRENT_EXCEPTION_CLASS_ID),
        llvm_symbol: symbol::CURRENT_EXCEPTION_CLASS_ID,
        params: &[],
        ret: ReturnTy::I32,
    },
    // `axle_unhandled_exception() -> !` — terminal abort emitted
    // by the codegen epilogue of `main` when the slot is set on
    // exit.
    RuntimeFnDef {
        axle_name: Some(fn_name::UNHANDLED_EXCEPTION),
        llvm_symbol: symbol::UNHANDLED_EXCEPTION,
        params: &[],
        ret: ReturnTy::Void,
    },
    // `axle_panic_msg(*const u8) -> !` — codegen-side panic for
    // synthetic guards (array-size <= 0, signed-div overflow, …)
    // that aren't user-throwable. Prints the static message and
    // aborts so the diagnostic names the actual cause.
    RuntimeFnDef {
        axle_name: Some(fn_name::PANIC_MSG),
        llvm_symbol: symbol::PANIC_MSG,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // `axle_panic_oob(i64 index, i64 len) -> !` — codegen-side trap
    // for the `arr[i]` bounds guard on a statically-sized array.
    // Names the offending index + length, then aborts.
    RuntimeFnDef {
        axle_name: Some(fn_name::PANIC_OOB),
        llvm_symbol: symbol::PANIC_OOB,
        params: &[ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    // `axle_panic_narrow(i64 value, i64 lo, i64 hi, i64 unsigned) -> !` — the
    // trap a checked narrowing emits when the value is not one the target
    // holds. Names the value and the window, which is what makes it distinct
    // from `axle_panic_msg`'s static string; the fourth word says which of
    // the three to read unsigned, because a `u64` bound is not an `i64`.
    RuntimeFnDef {
        axle_name: Some(fn_name::PANIC_NARROW),
        llvm_symbol: symbol::PANIC_NARROW,
        params: &[ParamTy::I64, ParamTy::I64, ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    // `axle_register_exception_class(name_ptr, class_id) -> void` —
    // populates the runtime registry the native-FFI throw bridge
    // consults, one class at a time. `main`'s prologue uses the bulk
    // form below; this one is the runtime's own entry, and the door a
    // test fills the registry through.
    RuntimeFnDef {
        axle_name: Some(fn_name::REGISTER_EXCEPTION_CLASS),
        llvm_symbol: symbol::REGISTER_EXCEPTION_CLASS,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::Void,
    },
    // `axle_register_exception_classes(table_ptr, count) -> void` — the same
    // registry filled from one array of `(name_ptr, class_id)` rows, which is
    // how `main`'s prologue fills it: one call for the whole set.
    RuntimeFnDef {
        axle_name: Some(fn_name::REGISTER_EXCEPTION_CLASSES),
        llvm_symbol: symbol::REGISTER_EXCEPTION_CLASSES,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    // `axle_native_throw(class_name_ptr, message_ptr) -> void` —
    // catchable throw entry point invoked by `axle_stdlib`'s
    // `marshal::raise`. Resolves the class id via the registry
    // and hands off to `__axle_throw`.
    RuntimeFnDef {
        axle_name: Some(fn_name::NATIVE_THROW),
        llvm_symbol: symbol::NATIVE_THROW,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- Memory/Ownership ---
    RuntimeFnDef {
        axle_name: Some(fn_name::ARENA_ALLOCATE),
        llvm_symbol: symbol::ARENA_ALLOCATE,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::ARENA_RESET),
        llvm_symbol: symbol::ARENA_RESET,
        // (out_cursor, out_base, out_end) — pointers to the
        // codegen-emitted thread-local globals. Pass null from
        // callers that don't participate in the inlined fast path.
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::REFCOUNT_INCREMENT),
        llvm_symbol: symbol::REFCOUNT_INCREMENT,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::REFCOUNT_DECREMENT),
        llvm_symbol: symbol::REFCOUNT_DECREMENT,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    // --- Shared (refcounted) allocation ---
    RuntimeFnDef {
        axle_name: Some(fn_name::SHARED_ALLOC),
        llvm_symbol: symbol::SHARED_ALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: Some(fn_name::SHARED_FREE),
        llvm_symbol: symbol::SHARED_FREE,
        // size lives in the per-object header — the runtime recovers
        // it instead of trusting a call-site argument.
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        // Weak-free direct dealloc: same `void(ptr)` ABI as SHARED_FREE
        // (size recovered from the header), minus the weak decrement.
        axle_name: Some(fn_name::SHARED_DEALLOC),
        llvm_symbol: symbol::SHARED_DEALLOC,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- FFI string ownership ---
    RuntimeFnDef {
        axle_name: Some(fn_name::STRING_FREE),
        llvm_symbol: symbol::STRING_FREE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- Arena: the slow path and the finalizer stack ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_ALLOC_SLOW,
        params: &[
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
        ],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_PUSH_FINALIZER,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_FINALIZERS_LEN,
        params: &[],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_RUN_FINALIZERS_TO,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    // --- Coroutines, futures and the join protocol ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_CREATE,
        params: &[
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::I64,
            ParamTy::I64,
            ParamTy::Ptr,
        ],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_START,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_LAUNCH,
        params: &[
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::I64,
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
        ],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_AWAIT,
        params: &[ParamTy::I64],
        ret: ReturnTy::I64,
    },
    // --- The stackful task: a spawn and the single verb that waits on it ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::TASK_SPAWN,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::TASK_SPAWN_RELEASING,
        params: &[
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::Ptr,
        ],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::AWAIT,
        params: &[ParamTy::I64],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_IS_DONE,
        params: &[ParamTy::I64],
        ret: ReturnTy::Bool,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_IS_DONE_BY,
        params: &[ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Bool,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_WAIT_UNTIL,
        params: &[ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Bool,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::CORO_CANCEL,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::TASK_IS_ALIVE,
        params: &[ParamTy::I64],
        ret: ReturnTy::Bool,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::RAISE_TIMEOUT,
        params: &[],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::JOIN_BEGIN,
        params: &[ParamTy::Ptr, ParamTy::I64, ParamTy::I64, ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::JOIN_STEP,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::JOIN_FINISH,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::JOIN_COUNT,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::JOIN_RESULTS,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    // --- Thread spawn and its argument block ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::THREAD_SPAWN,
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::THREAD_CREATE,
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::SPAWN_ARGS_ALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::SPAWN_ARGS_FREE,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    // `axle_arena_ops_register(blob_new, save, load, release) -> void` — four
    // function pointers, so four `Ptr`.
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_OPS_REGISTER,
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_BLOB_ALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_BLOB_FREE,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    // --- Strings and the reallocating allocator ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::STRING_CLONE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::STRING_POOL_ALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::REALLOC,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    // --- Arena reset, and the exception block's own free ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::ARENA_RESET_TO_MARK,
        params: &[
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::Ptr,
        ],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::EXCEPTION_FREE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- Mutex ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::MUTEX_LOCK,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::MUTEX_UNLOCK,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::MUTEX_DESTROY,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- Profiling hooks and the SIMD dispatch table ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::PROF_ENTER,
        params: &[ParamTy::I64],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::PROF_EXIT,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::PROF_CATCH,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::SIMD_INIT,
        params: &[],
        ret: ReturnTy::Void,
    },
    // --- Weak references and the string concat ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::WEAK_UPGRADE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::WEAK_DECREMENT,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::SHARED_DOWNGRADE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::STRING_CONCAT_N,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
];
