//! Axle-visible function names (used as HashMap keys in code generation).

// Standard C library functions
pub const MALLOC: &str = "malloc";
pub const FREE: &str = "free";
pub const MEMCPY: &str = "memcpy";
pub const MEMSET: &str = "memset";

// Axle printf variants (format string + typed arguments), stdout-bound.
pub const PRINTF_0: &str = "axle_printf_0"; // format only
pub const PRINTF_S: &str = "axle_printf_s"; // format + string
pub const PRINTF_D: &str = "axle_printf_d"; // format + i32
pub const PRINTF_LD: &str = "axle_printf_ld"; // format + i64
pub const PRINTF_LU: &str = "axle_printf_lu"; // format + u64
pub const PRINTF_F: &str = "axle_printf_f"; // format + float

// The stderr twins of the family above — same fmt/arg shapes, a distinct
// runtime entry point writing to stderr instead of stdout. Backs `eprint(...)`
// / `eprintln(...)`.
pub const EPRINTF_0: &str = "axle_eprintf_0";
pub const EPRINTF_S: &str = "axle_eprintf_s";
pub const EPRINTF_D: &str = "axle_eprintf_d";
pub const EPRINTF_LD: &str = "axle_eprintf_ld";
pub const EPRINTF_LU: &str = "axle_eprintf_lu";
pub const EPRINTF_F: &str = "axle_eprintf_f";

// `__`-prefixed dispatch ids for the `BuiltinId` table
// (`axle_hir_core::tables::builtins::BUILTINS`). A bare-prelude entry reaches its
// dispatch directly by its stripped name (`println`, `eprintln`, …) — the
// `__` prefix only keeps the *raw* spelling reserved to internal callers
// (`id_for("__println")`), never a spelling a user program can type.
pub const PRINT: &str = "__print";
pub const PRINTLN: &str = "__println";
pub const EPRINT: &str = "__eprint";
pub const EPRINTLN: &str = "__eprintln";

/// `abs(x)` — integer absolute value, lowered to `@llvm.abs.iN`.
/// Synthesised by sema's `transforms::peephole::run` when it
/// matches the `let v = e % c; if v < 0 { v = -v; }` pair on a
/// signed integer with a positive literal divisor.
pub const ABS: &str = "__axle_abs";

/// Generic-key hash builtin — dispatches at codegen time based on
/// the argument type (i32 / i64 / string) to the right stdlib
/// native (`hashI64` or `hashString`). Enables a pure-Axle generic
/// `HashMap<K, V>` to write `hash_key(k)` with zero runtime
/// type test : the monomorphisation produces one specialised body
/// per K, and codegen picks the backend at lowering. Bare name (no
/// `__` prefix) so user code in the stdlib can call it through the
/// normal builtin-id resolver.
pub const HASH_KEY: &str = "hash_key";

/// Generic three-way comparison builtin — dispatches at codegen time
/// based on the argument type to the right ordering backend
/// (inline signed/unsigned `icmp` for integers, NaN-last total-order
/// `fcmp` for floats, `__stringCompare` for strings). Returns `i32`
/// in `{-1, 0, +1}`. The enabler for a pure-Axle generic `sort()`:
/// a generic body is type-checked once with `T = TypeParam` then
/// substituted, so a `.compareTo()` method never resolves on a
/// `TypeParam` — a name-resolved builtin is the only clean path.
/// Bare name (no `__` prefix) so stdlib code reaches it through the
/// normal builtin-id resolver, exactly like `hash_key`.
pub const COMPARE: &str = "compare";

/// Order-preserving radix-key builtin — dispatches at codegen time on
/// the argument type to an unsigned `i64` key whose plain unsigned byte
/// order reproduces the type's total order (`compare`'s order): signed
/// integers flip bit 63, unsigned / `bool` / `char` zero-extend, floats
/// take the NaN-last order-preserving bit transform. The enabler for the
/// pure-Axle LSD radix `sort()` fast path: a single generic radix body
/// keys every radix-eligible `T` through this one builtin, exactly like
/// `compare` keys the comparison sort. Bare name (no `__` prefix) so
/// stdlib code reaches it through the normal builtin-id resolver.
pub const SORT_KEY: &str = "sortKey";

/// Bit-counting intrinsics — single-instruction LLVM lowerings
/// (`@llvm.cttz`, `@llvm.ctlz`, `@llvm.ctpop`) that the stdlib's
/// `trailingZeros*` / `leadingZeros*` / `popCount*` wrappers call
/// through. A pure-Axle loop body for those wrappers compiles to a
/// 50-line `testb`-chain switch rather than a single `tzcnt` /
/// `lzcnt` / `popcnt`; routing through the builtin recovers the
/// intended one-instruction
/// lowering across every call site in the stdlib (HashMap probe,
/// bit-set iteration, …).
pub const CTTZ_I32: &str = "cttz_i32";
pub const CTTZ_I64: &str = "cttz_i64";
pub const CTLZ_I32: &str = "ctlz_i32";
pub const CTLZ_I64: &str = "ctlz_i64";
pub const POPCNT_I32: &str = "popcnt_i32";
pub const POPCNT_I64: &str = "popcnt_i64";

/// Bit-permutation intrinsics — single-instruction LLVM lowerings the
/// stdlib's `bitReverse64` / `byteSwap64` / `rotateLeft64` /
/// `rotateRight64` wrappers call through. The pure-Axle bodies are a
/// 64-trip bit-by-bit loop (`bitReverse64`) and a chain of shift /
/// mask / or (`byteSwap64`, the rotates); at `-O3` LLVM either fails
/// to recover the idiom (the bit-reverse loop auto-vectorises into an
/// AVX-512 reduction tree) or recovers it only fragilely, and at
/// `-O0` / `-O1` — the corpus opt level — it is paid in full. Routing
/// through the builtin lowers each to one native instruction
/// (`rbit` / `bswap` / `rol` / `ror`).
///
/// `bitreverse_i64` → `@llvm.bitreverse.i64`,
/// `bswap_i64` → `@llvm.bswap.i64`, and the rotates → the funnel-shift
/// intrinsics `@llvm.fshl.i64` / `@llvm.fshr.i64` with the value
/// repeated on both operands (`rotl(x,n) = fshl(x, x, n)`).
pub const BITREVERSE_I64: &str = "bitreverse_i64";
pub const BSWAP_I64: &str = "bswap_i64";
/// `bswap_i32` → `@llvm.bswap.i32`, the builtin the stdlib's `byteSwap32`
/// calls through.
pub const BSWAP_I32: &str = "bswap_i32";
/// `simd_host_runs_v3()` → `true` when the host the program runs on is at
/// least `x86-64-v3`: one load of the CPU-level byte `__axle_simd_init`
/// wrote, compared with the v3 value. Synthesised by sema's
/// `simd_multiversion` at the head of a function that carries a v3 copy; no
/// source spells it.
pub const SIMD_HOST_RUNS_V3: &str = "simd_host_runs_v3";
/// `simd_host_runs_v4()` → `true` when the host is at least `x86-64-v4`
/// (AVX-512): the same load as [`SIMD_HOST_RUNS_V3`], compared with the v4
/// value. Synthesised by sema's `simd_multiversion` ahead of the v3 test of a
/// function that carries a v4 copy; no source spells it.
pub const SIMD_HOST_RUNS_V4: &str = "simd_host_runs_v4";
pub const ROTL_I64: &str = "rotl_i64";
pub const ROTR_I64: &str = "rotr_i64";

/// Keyed string-hash backend (mangled via `mod_path::HASHING`). Takes
/// the 128-bit hash key as two trailing `i64` args; the `hash_key`
/// lowering calls it for `string` keys.
pub const HASH_STRING_SEEDED: &str = "hashStringSeeded";
/// xoshiro256** next-`i64` draw (mangled via `mod_path::RANDOM`).
/// `emit_hash_seed_init` calls it twice to fill the process-random
/// hash-seed globals from `main`'s prologue.
pub const NEXT_I64: &str = "nextI64";

/// Inline byte-level primitives over an `AxleString`'s null-
/// terminated buffer. Both lower to direct LLVM memory ops (one
/// `gep i8 + load i8` / open-coded `strlen` scan), no Rust-side
/// boundary. Reserved-prefix `__` so they are only reachable from
/// stdlib sources (user code calling them lands on E0002) — the
/// pure-Axle FNV-1a in `text/hashing.axle` is the sole caller.
///
/// `__string_byte_len` returns the BYTE count (raw strlen) and is
/// distinct from the `String.length` property's UTF-8 char count. `__string
/// _byte_at` is unchecked (no `-1` on OOB — that's `.byteAt(i)`'s
/// FFI variant, kept for the public method). Both are byte-level
/// because hashing operates on bytes regardless of UTF-8 boundary.
pub const STRING_BYTE_AT: &str = "__string_byte_at";
pub const STRING_BYTE_LEN: &str = "__string_byte_len";

/// `__string_word_at(s, off) : i64` — the eight bytes at `s + off` as one
/// little-endian word, read with byte alignment.
///
/// Unchecked like [`STRING_BYTE_AT`], and with a wider obligation: the caller
/// guarantees `off + 8 <= __string_byte_len(s)`. It exists because assembling a
/// word from eight `__string_byte_at` calls is eight loads, seven shifts and
/// seven ors of a word the buffer already holds contiguously, and no LLVM pass
/// puts it back together — `AggressiveInstCombine`'s `foldConsecutiveLoads`
/// runs before the loop unroller that would expose the eight loads to it.
pub const STRING_WORD_AT: &str = "__string_word_at";

/// `__string_word32_at(s, off) : i64` — the four bytes at `s + off` as one
/// little-endian, zero-extended word, read with byte alignment.
///
/// [`STRING_WORD_AT`]'s narrow sibling: the caller guarantees
/// `off + 4 <= __string_byte_len(s)`. Zero-extended so a logical shift drops
/// whole bytes.
pub const STRING_WORD32_AT: &str = "__string_word32_at";

/// Spelling of a method's implicit receiver parameter. `self` is a
/// reserved keyword, so it can never be an ordinary parameter name.
/// The single anchor for that string across the pipeline: the parser
/// emits it for a `self` / `mut self` / `own self` receiver
/// (`axle_ast::declaration::SELF_RECEIVER_NAME`), sema names the synthesised HIR
/// param with it, and codegen matches it verbatim to locate the
/// receiver slot (`axle_hir_core::naming::SELF_PARAM_NAME`).
pub const SELF_RECEIVER: &str = "self";

/// Spelling of a parameter the body does not read. It keeps its slot but
/// binds no name, so it may repeat in one signature: sema never declares it
/// (`hir_builder::function::lower_param`), and a C prototype leaves it unnamed
/// rather than naming two parameters alike.
pub const DISCARD_PARAM: &str = "_";

/// Duplicate a `string` into a fresh heap buffer the caller owns —
/// the acquisition operation a container performs on a `string`
/// element it stores.
///
/// A container acquires its own reference to every element it keeps
/// and never takes the caller's: a `Shared<U>` element is acquired
/// with a `RefcountInc`, and a `string` — which has no refcount — is
/// acquired by copying its bytes. `hir_passes::string_acquire` emits
/// this call **at the call site**, wrapping the argument whenever its
/// source survives the call, so `m.put(k, v); k.length` is correct while
/// a dying producer's buffer is handed over untouched.
///
/// Reserved-prefix `__`, so user code naming it lands on E0002: it is
/// an acquisition primitive, not a user-facing copy. Cloning a literal
/// yields a heap buffer with a real length header (no
/// `STRING_STATIC_LEN_TAG`), so the clone is releasable like any other
/// owned string and the container's teardown needs no special case.
pub const STRING_CLONE: &str = "__string_clone";

/// Program entry-point name. Emitted as-is by codegen (never mangled);
/// treated specially in `effective_return_type` (`i32` even if
/// the user declared `void`).
pub const MAIN: &str = "main";

// Axle runtime functions (may have different LLVM symbols for namespace)
pub const EXIT: &str = "exit";
pub const SLEEP: &str = "sleep";
pub const NOW: &str = "now";

// Exception functions
pub const THROW: &str = "throw";
/// Polling-model exception runtime — fast `has` check + `take`
/// + non-clearing class id read + terminal unhandled abort.
pub const HAS_EXCEPTION: &str = "has_exception";
pub const TAKE_EXCEPTION: &str = "take_exception";
pub const CURRENT_EXCEPTION_CLASS_ID: &str = "current_exception_class_id";
pub const UNHANDLED_EXCEPTION: &str = "unhandled_exception";
/// Codegen-emitted runtime panic with a static message —
/// used by guards that can't arise from user-throwable code
/// (array-size, signed-div overflow, …) so the diagnostic
/// is more specific than `unhandled_exception`'s generic
/// "exception at 0x0" output.
pub const PANIC_MSG: &str = "panic_msg";
/// `panic_oob(i64 index, i64 len)` — array out-of-bounds trap.
pub const PANIC_OOB: &str = "panic_oob";
/// `panic_narrow(i64 value, i64 lo, i64 hi, i64 unsigned)` — checked-narrowing trap.
pub const PANIC_NARROW: &str = "panic_narrow";

// String functions
/// Internal stdlib name passed to `stdlib_symbol::mangle(mod_path::IO, …)`.
pub const STRING_CONCAT_INTERNAL: &str = "__string_concat";
/// Free the libc-allocated buffer behind an owned `AxleString`
/// returned by a `#[axle_native]` shim. Codegen emits the call
/// at function-exit of every binding sema flagged
/// `owns_ffi_string`.
pub const STRING_FREE: &str = "axle_string_free";

// Collection / range internal symbols (mangled via mod_path::COLLECTIONS).
pub const ARRAY_INDEX_GET: &str = "__array_index_get";
pub const ARRAY_INDEX_SET: &str = "__array_index_set";
pub const RANGE_EXCLUSIVE: &str = "__range_exclusive";
pub const RANGE_INCLUSIVE: &str = "__range_inclusive";

// Memory/ownership functions
pub const ARENA_ALLOCATE: &str = "arena_allocate";
pub const ARENA_RESET: &str = "arena_reset";
pub const ARENA_MARK: &str = "arena_mark";
pub const ARENA_RESET_TO_MARK: &str = "arena_reset_to_mark";
pub const REFCOUNT_INCREMENT: &str = "refcount_increment";
pub const REFCOUNT_DECREMENT: &str = "refcount_decrement";
pub const SHARED_ALLOC: &str = "shared_alloc";
/// Loop-invariant signed-division magic-multiply prep.
pub const SDIV_MAGIC: &str = "sdiv_magic";
pub const SHARED_FREE: &str = "shared_free";
/// Direct last-strong-drop free that skips the weak count — selected over
/// [`SHARED_FREE`] when the program is provably `Weak`-free.
pub const SHARED_DEALLOC: &str = "shared_dealloc";
pub const SHARED_DOWNGRADE: &str = "shared_downgrade";
pub const WEAK_DECREMENT: &str = "weak_decrement";
pub const WEAK_UPGRADE: &str = "weak_upgrade";

/// Tier-aware array deallocator — pairs `HUGE_ALLOC`/`HUGE_CALLOC`,
/// self-routes munmap vs libc free on the passed size. Resolved to
/// `symbol::HUGE_FREE`.
pub const HUGE_FREE: &str = "huge_free";

// Synchronization. Mutex lock/unlock bracket the body of a
// `synchronized (lock) { … }` statement; the runtime impl is
// in axle_runtime::mutex.
pub const MUTEX_LOCK: &str = "mutex_lock";
pub const MUTEX_UNLOCK: &str = "mutex_unlock";

// Native-FFI throw bridge. Codegen emits one
// `axle_register_exception_class(class_name_ptr, class_id)`
// call in `main`'s prologue for every user-visible class so
// the runtime can resolve `(class_name → class_id)` when
// native FFI code in `axle_stdlib` throws via
// `axle_native_throw(class_name, message)`.
pub const REGISTER_EXCEPTION_CLASS: &str = "register_exception_class";
pub const REGISTER_EXCEPTION_CLASSES: &str = "register_exception_classes";
pub const NATIVE_THROW: &str = "native_throw";
