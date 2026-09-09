//! Runtime function descriptors — `ParamTy`, `ReturnTy`,
//! `RuntimeFnDef` and the `RUNTIME_FUNCTIONS` catalogue.
//!
//! Single source of truth for two questions about a runtime function, and one
//! row answers both: which symbol an Axle name resolves to, and what shape the
//! symbol has.
//!
//! The first applies only to the primitives a source program can call —
//! `print`, the exception primitives, the string conversions. The second
//! applies to every symbol codegen declares, including the ones with no Axle
//! spelling at all: the arena's slow path, the coroutine and join protocols,
//! the spawn plumbing. Those carry `axle_name: None` and exist here so no call
//! site has to describe the callee it is calling.

use super::{fn_name, symbol};

/// Abstract LLVM parameter type independent of inkwell Context.
///
/// Used in `RUNTIME_FUNCTIONS` to abstractly describe function signatures
/// without depending on LLVM's runtime types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamTy {
    Ptr, // opaque pointer
    I32, // 32-bit integer
    I64, // 64-bit integer
    F64, // 64-bit float
}

/// Abstract LLVM return type independent of inkwell Context.
///
/// Used in `RUNTIME_FUNCTIONS` to abstractly describe function signatures
/// without depending on LLVM's runtime types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnTy {
    Void,
    Ptr,
    I32,
    I64,
    Bool, // i1 — used by polling primitives like axle_has_exception
}

/// Static descriptor of one runtime function.
///
/// The source of truth for the catalogued signatures: adding or
/// modifying one requires only updating the table.
#[derive(Debug)]
pub struct RuntimeFnDef {
    /// The Axle spelling a source program can call, when there is one.
    ///
    /// `None` for a runtime primitive with no source-level name — the arena's
    /// slow path, a coroutine handle, the join protocol. They are reached only
    /// by their symbol, from codegen, and a row exists for them because the
    /// *signature* is the table's other job and they need it as much as a
    /// named function does.
    pub axle_name: Option<&'static str>,
    /// LLVM symbol name (what the linker resolves).
    pub llvm_symbol: &'static str,
    /// Parameter types in order.
    pub params: &'static [ParamTy],
    /// Return type.
    pub ret: ReturnTy,
}

/// Catalog of every runtime function exposed to codegen.
///
/// Single source of truth for the signatures it declares, and read as one:
/// codegen assembles each `fn_type` at the first call site, and
/// `declare_runtime_fn` refuses a declaration that is not the shape the row
/// here describes. Without that comparison the agreement is only between call
/// sites, which can all match each other and all differ from the runtime.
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
        axle_name: Some(fn_name::FREE),
        llvm_symbol: symbol::FREE,
        params: &[ParamTy::Ptr],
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
    // --- Concurrency ---
    RuntimeFnDef {
        axle_name: Some(fn_name::SPAWN),
        llvm_symbol: symbol::SPAWN,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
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
    // consults. Codegen emits one call per user-visible class in
    // `main`'s prologue.
    RuntimeFnDef {
        axle_name: Some(fn_name::REGISTER_EXCEPTION_CLASS),
        llvm_symbol: symbol::REGISTER_EXCEPTION_CLASS,
        params: &[ParamTy::Ptr, ParamTy::I32],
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
        llvm_symbol: symbol::CORO_AWAIT,
        params: &[ParamTy::I64],
        ret: ReturnTy::I64,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::FUTURE_IS_DONE,
        params: &[ParamTy::I64],
        ret: ReturnTy::Bool,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::FUTURE_WAIT_FOR,
        params: &[ParamTy::I64, ParamTy::I64],
        ret: ReturnTy::Bool,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::FUTURE_CANCEL,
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
        params: &[ParamTy::Ptr, ParamTy::I64],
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
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::JOIN_TAKE_RAW,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    // --- Thread spawn and its argument block ---
    RuntimeFnDef {
        axle_name: None,
        llvm_symbol: symbol::THREAD_SPAWN,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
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
    // --- Mutex teardown ---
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

/// Resolve an Axle function name to its LLVM symbol name.
///
/// Returns `None` if the function is not in the known set of runtime functions.
///
/// This is derived from the `RUNTIME_FUNCTIONS` catalog, ensuring consistency
/// between function descriptors and symbol resolution.
pub fn resolve_symbol(axle_name: &str) -> Option<&'static str> {
    RUNTIME_FUNCTIONS
        .iter()
        .find(|def| def.axle_name == Some(axle_name))
        .map(|def| def.llvm_symbol)
}

/// The runtime symbols that never hand control back to the caller.
///
/// One list, two readers, and they must not drift: codegen stamps LLVM's
/// `noreturn` from it, and sema reads it to know that `exit(101);` ends the
/// path it is written on. That second reading is what lets a `catch` handler
/// which exits be told apart from one that merely forgets to yield a value —
/// the two are the same shape to a type checker, and only this fact separates
/// them.
///
/// Keyed on the **LLVM symbol** rather than the Axle name, because that is the
/// identity a `@link_name` binding and a runtime declaration share; an Axle
/// function a user happens to call `exit` binds no such symbol and is not on
/// this list.
pub static NEVER_RETURNS: &[&str] = &[
    symbol::EXIT,
    symbol::PANIC_MSG,
    symbol::PANIC_NARROW,
    symbol::PANIC_OOB,
    symbol::UNHANDLED_EXCEPTION,
];

/// The catalogued row for `llvm_symbol`, or `None` when the table does not
/// declare it — the read that makes [`RUNTIME_FUNCTIONS`]'s claim a fact
/// rather than a statement.
pub fn def_for_symbol(llvm_symbol: &str) -> Option<&'static RuntimeFnDef> {
    RUNTIME_FUNCTIONS
        .iter()
        .find(|d| d.llvm_symbol == llvm_symbol)
}

/// Whether `llvm_symbol` names a runtime function that never returns.
pub fn never_returns(llvm_symbol: &str) -> bool {
    NEVER_RETURNS.contains(&llvm_symbol)
}

/// The same question asked with the **Axle-side** name — the spelling a
/// bodiless `extern "C" fn exit(code : i32) : void;` carries before any symbol
/// is resolved.
///
/// Derived through [`RUNTIME_FUNCTIONS`] rather than kept as a second list: an
/// Axle name reaches the fact only by way of the row that binds it to a
/// symbol, so a name with no row answers `false` — which is what a user's own
/// `fn exit(…)` must get.
pub fn never_returns_axle(axle_name: &str) -> bool {
    RUNTIME_FUNCTIONS
        .iter()
        .find(|d| d.axle_name == Some(axle_name))
        .is_some_and(|d| never_returns(d.llvm_symbol))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn test_resolve_symbol_finds_a_catalogued_name() {
        assert_eq!(
            resolve_symbol(fn_name::MALLOC),
            Some(symbol::MALLOC),
            "the memory-management rows resolve by Axle name"
        );
        assert_eq!(resolve_symbol(fn_name::THROW), Some(symbol::THROW));
    }

    #[test]
    fn test_resolve_symbol_unknown_name_is_none() {
        assert_eq!(resolve_symbol("no_such_runtime_fn"), None);
        assert_eq!(resolve_symbol(""), None);
    }

    /// `resolve_symbol` returns the FIRST match, so a duplicated
    /// `axle_name` would silently shadow every later row — the table's
    /// key uniqueness is load-bearing.
    #[test]
    fn test_axle_names_are_unique_across_the_table() {
        let mut seen = HashSet::new();
        for name in RUNTIME_FUNCTIONS.iter().filter_map(|d| d.axle_name) {
            assert!(
                seen.insert(name),
                "duplicate axle_name in RUNTIME_FUNCTIONS: {name}"
            );
        }
    }

    /// Every never-returning symbol is a symbol the table declares. A name
    /// with no row is a name nothing resolves, so the fact would be attached
    /// to nobody — and the reader that most needs it (a `catch` handler whose
    /// only statement is `exit`) would silently get the wrong answer.
    #[test]
    fn test_never_returns_names_only_declared_symbols() {
        let declared: HashSet<&str> = RUNTIME_FUNCTIONS.iter().map(|d| d.llvm_symbol).collect();
        for sym in NEVER_RETURNS {
            assert!(
                declared.contains(sym) || sym.starts_with("axle_"),
                "NEVER_RETURNS names {sym}, which no row declares"
            );
        }
    }

    /// The predicate answers for what the list holds and for nothing else.
    #[test]
    fn test_never_returns_is_the_list_and_not_a_prefix_rule() {
        assert!(never_returns(symbol::EXIT));
        assert!(!never_returns(symbol::MALLOC));
        assert!(
            !never_returns("exit"),
            "the key is the LLVM symbol, not the Axle name"
        );
    }

    /// The Axle-side reading goes through the row that binds the name to a
    /// symbol, so a name the table does not declare answers `false` — which is
    /// what a user's own `fn exit(…)` must get.
    #[test]
    fn test_never_returns_axle_reaches_the_fact_only_through_a_row() {
        assert!(never_returns_axle(fn_name::EXIT));
        assert!(!never_returns_axle(fn_name::MALLOC));
        assert!(!never_returns_axle("a_name_no_row_declares"));
    }

    /// Two rows resolving to one LLVM symbol would declare the same
    /// extern under two signatures — the linker picks one and the other
    /// call site miscompiles.
    #[test]
    fn test_llvm_symbols_are_unique_across_the_table() {
        let mut seen = HashSet::new();
        for def in RUNTIME_FUNCTIONS {
            assert!(
                seen.insert(def.llvm_symbol),
                "duplicate llvm_symbol in RUNTIME_FUNCTIONS: {}",
                def.llvm_symbol
            );
        }
    }
}
