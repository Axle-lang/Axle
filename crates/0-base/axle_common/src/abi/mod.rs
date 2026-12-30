//! Axle Runtime ABI — Centralized function symbols and names.
//!
//! Defines all function names and LLVM symbols used in the Axle runtime,
//! ensuring consistency between:
//! - Axle-visible names (map keys in codegen)
//! - LLVM symbol names (what the linker resolves)
//! - C runtime implementations (in axle_runtime and standard C library)
//!
//! ## `fn_name::*` vs `symbol::*` asymmetry
//!
//! The two modules deliberately don't have identical entries:
//!
//! - `fn_name::*` covers names sema reasons about (HashMap keys,
//!   builtin dispatch, `throws`-clause matching). Includes
//!   builtins (`PRINT`, `PRINTLN`) and the program entry-point
//!   (`MAIN`) that have no extern decl.
//! - `symbol::*` covers names codegen emits as LLVM externs. The
//!   stdlib-mangled set lives in `stdlib_symbol::*` instead so
//!   the mod-path → symbol rule has exactly one definition.
//!
//! Entries unique to `symbol::*` (CALLOC, THREAD_SPAWN, THREAD_CREATE,
//! SPAWN_ARGS_ALLOC, SPAWN_ARGS_FREE, SPAWN_THUNK_PREFIX) are codegen-only
//! lowering details with no sema-side reference. Entries unique
//! to `fn_name::*` (`PRINT`, `PRINTLN`, `MAIN`, internal-mangled
//! `*_INTERNAL`, `ARRAY_INDEX_GET/SET`, `RANGE_EXCLUSIVE/INCLUSIVE`)
//! are dispatched in-line by codegen or routed through
//! `stdlib_symbol::mangle`.
//!
//! Same-name entries in both modules with **different values**
//! (e.g. `fn_name::EXIT = "exit"` vs `symbol::EXIT = "__axle_exit"`)
//! capture the user-facing → mangled mapping the codegen extern
//! emission applies.

use crate::IntKind;

/// The `--alloc-stats` report's line prefix and keys, shared by the runtime
/// that prints it and the readers that parse it.
pub mod alloc_report;
/// The stdlib atomic-class methods that lower to one hardware atomic.
pub mod atomic_symbol;
pub mod crate_symbol;
pub mod fn_name;
pub mod host_symbol;
/// The runtime's IO entries the stdlib socket seam reaches by C symbol.
pub mod io_symbol;
pub mod libm_symbol;
pub mod libraries;
pub mod llvm_md;
pub mod loop_hints;
pub mod mod_path;
pub mod narrow_trap;
pub mod printf_spec;
/// The profile dump's header line, shared by the runtime that writes it and
/// the driver that reads it.
pub mod profile_format;
/// Program-emitted FFI symbols — the operations a **program** defines for the
/// runtime to call back into, reached by registered address, never by name.
pub mod program_symbol;
/// The reactor archive's `axle_reactor_*` entries and verdict codes.
pub mod reactor_symbol;
pub mod rtti;
pub mod runtime_env;
pub mod runtime_ffi_symbol;
pub mod runtime_fn;
pub mod runtime_symbol;
pub mod stdlib_math;
pub mod stdlib_naming;
pub mod stdlib_symbol;
pub mod stdlib_text;
pub mod suspend_form;
pub mod symbol;
pub mod symbol_dispatch;

// Preserve the pre-split flat path:
//   axle_common::abi::ParamTy / ReturnTy / RuntimeFnDef
//   axle_common::abi::RUNTIME_FUNCTIONS
//   axle_common::abi::resolve_symbol
pub use runtime_fn::*;

/// Field index of `message` within an exception's layout. Both the
/// runtime `ExceptionPayload { message, type_id }` and codegen's
/// native-throw message load assume `message` is field 0 (offset 0);
/// this is the single source so a future reorder breaks at compile time
/// (via the static asserts on both sides) rather than corrupting
/// `e.message` reads at runtime.
pub const EXCEPTION_MESSAGE_FIELD_INDEX: u32 = 0;

/// The width an exception class id crosses the FFI boundary at.
///
/// A contract, not a codegen choice: `axle_register_exception_class` takes one,
/// `axle_current_exception_class_id` answers one, and `axle_throw` carries one
/// beside the payload. Named here, beside the sentinel that has to fit in it,
/// so the slot codegen allocates, the constants it mints and the argument it
/// passes all read the same number instead of each spelling `i32`.
pub const EXCEPTION_CLASS_ID_KIND: crate::IntKind = IntKind::U32;

/// Sentinel class id meaning "no class" — a non-class throw, or a
/// native throw of a class absent from the runtime registry. Shared by
/// codegen's throw lowering (`__axle_throw`'s `class_id` operand) and the
/// runtime exception slot's empty state.
pub const NO_CLASS_ID: u32 = u32::MAX;

// The sentinel is the widest id there is, so it must be one the declared width
// holds — otherwise it is truncated at the call and collides with a real class.
const _: () = assert!(NO_CLASS_ID as i128 == EXCEPTION_CLASS_ID_KIND.max());

/// LLVM `fastcc` calling-convention id (`llvm::CallingConv::Fast`). The
/// single source for the numeric convention codegen stamps — via
/// `FunctionValue::set_call_conventions` on an eligible definition and
/// `CallSiteValue::set_call_convention` on its direct call sites — so the
/// decl↔call convention stays symmetric from one constant (a mismatch is
/// UB). Applied only to `Internal`, non-address-taken free functions
/// (see `HirProgram::address_taken`).
pub const LLVM_CALLCONV_FAST: u32 = 8;

/// ABI alignment, in bytes, of every Axle pointer kind on the
/// supported 64-bit targets. All heap / shared / arena / borrow /
/// nullable / string values lower to LLVM `ptr`, which is 8-byte
/// aligned on every 64-bit triple Axle targets. This is the alignment of the
/// *slot* holding a pointer, never of the address it holds: no `!align` claim
/// about a loaded pointer's value derives from it.
pub const PTR_ALIGN_BYTES: u32 = 8;

/// Runtime-abort message baked into the produced binary when a
/// `new T[count]` array allocation would overflow the
/// `count * sizeof(T) (+ header)` byte computation. Single source for the
/// string the codegen size-overflow guard emits, so the wording lives once
/// rather than as an inline literal at the emission site.
pub const ARRAY_ALLOC_SIZE_OVERFLOW_MSG: &str = "array allocation: size overflow";

/// Runtime-abort message baked into the produced binary when the allocator
/// refuses a `new T[count]` array allocation — it answered null because
/// the request, though well-formed, is larger than the machine can serve.
///
/// Distinct from the size-overflow and negative-count strings on purpose:
/// those two name a request the program should never have made, while this
/// one names a request the machine could not honour. Reading "out of memory"
/// instead of "size overflow" is what tells the two apart at an abort site.
pub const ARRAY_ALLOC_OUT_OF_MEMORY_MSG: &str = "array allocation: out of memory";

/// Runtime-abort message baked into the produced binary when a
/// `new T[count]` array allocation is requested with a **negative**
/// `count` (a zero count is a valid empty allocation). Single source for
/// the codegen `count >= 0` guard's abort string.
pub const ARRAY_ALLOC_COUNT_NEGATIVE_MSG: &str = "array allocation: count must not be negative";

/// Runtime-abort message baked into the produced binary when the arena's slow
/// path could not serve an object — `axle_arena_alloc_slow` answered null
/// because a fresh chunk or a standalone block was refused. Its own string
/// rather than the array one's, because the arena tier is what an abort site
/// has to name for the reader to know which allocator ran dry.
pub const ARENA_ALLOC_OUT_OF_MEMORY_MSG: &str = "arena allocation: out of memory";

/// Runtime-abort message baked into the produced binary when `sortKey` runs on
/// an operand type with no radix order. The call is emitted for every element
/// type a list is instantiated at and reached for none of them, because
/// `ArrayList<T>.sort()` sends a non-radix `T` to the comparison sort; the
/// message names that routing, since it is what failed if the abort ever runs.
pub const SORT_KEY_NON_RADIX_MSG: &str =
    "sortKey: the element type has no radix key (ArrayList.sort routed it to the radix path)";

/// Runtime-abort message for the inlined `shared<T>` strong-count
/// increment when the count is already at `u32::MAX` (the next bump would
/// wrap it to zero and free still-live data). Mirrors the runtime
/// `axle_refcount_increment` overflow-abort (and `Arc::clone`'s policy);
/// reaching `u32::MAX` live strong references is unreachable in practice
/// (the handles alone would exhaust memory first), so the guard is a
/// cold defence never taken in a correct program.
pub const REFCOUNT_INC_OVERFLOW_MSG: &str = "shared refcount: strong count overflow";

/// Runtime-abort message for the inlined `shared<T>` strong-count
/// decrement when the pre-decrement count is already zero (a
/// double-decrement — a compiler-side balance bug). Mirrors the runtime
/// `axle_refcount_decrement` underflow-abort: aborting deterministically
/// beats wrapping the count to `u32::MAX`, reviving freed data and arming
/// a later genuine double-free.
pub const REFCOUNT_DEC_UNDERFLOW_MSG: &str = "shared refcount: strong count underflow";

/// Coroutine frame word-0 protocol: a fresh frame starts in state
/// `MACHINE_STATE_START`; the resume function stores
/// `MACHINE_STATE_DONE` before its final return. Suspension states are
/// `1..=N` (one per await site). The runtime pump reads ONLY word 0,
/// so the rest of the frame layout stays private to codegen.
pub const MACHINE_STATE_START: i64 = 0;
/// See [`MACHINE_STATE_START`].
pub const MACHINE_STATE_DONE: i64 = -1;

// How a coroutine payload is released when nothing else will release it: the
// `SLOT_DROP_*` discriminants below.
//
// The payloads `drop_insertion` never reaches: a resolved result
// `axle_coro_cancel` discards unawaited, an owned frame field still live at a
// mid-suspend teardown, a join's collected element results, and a join
// frame's collector when a `.timeout` cancels the join while it is parked.
//
// Who decides a kind:
// - sema, for the shapes a body releases: `STRING`, `SHARED`, `OWNED`
//   (`axle_hir_core::verdict::SlotDropKind`) and `ARRAY`
//   (`FrameArrayDrop` for a frame slot, `ValueRelease` for a value);
// - codegen, for `JOIN_STATE`, the collector slot of the join frame it lays out;
// - the runtime only reads the discriminant.
//
// Every kind but `NONE` pairs with one null-safe release, and a slot the body
// released is nulled there, so a completed coroutine's teardown frees nothing
// twice.

/// No release: every unclassified shape. A payload of such a shape leaks on
/// cancel and is never double-freed.
pub const SLOT_DROP_NONE: i64 = 0;
/// See [`SLOT_DROP_NONE`] — an owned `AxleString` pointer, released via
/// `axle_string_free`.
pub const SLOT_DROP_STRING: i64 = 1;
/// See [`SLOT_DROP_NONE`] — a `Shared<T>` strong pointer, released via
/// `axle_refcount_decrement` and, on the last strong drop, the class
/// destructor (if any) then `axle_shared_free`.
pub const SLOT_DROP_SHARED: i64 = 2;
/// See [`SLOT_DROP_NONE`] — a single owned heap object pointer, released via
/// the class destructor (if any) then `libc::free`.
pub const SLOT_DROP_OWNED: i64 = 3;
/// See [`SLOT_DROP_NONE`] — a join frame's `Future::all` collector box,
/// reclaimed with `Box::from_raw` and dropped, never handed to `libc::free`:
/// the collector releases the children buffer, the children it has not
/// collected, the values it has and the exception it stashed.
pub const SLOT_DROP_JOIN_STATE: i64 = 4;
/// See [`SLOT_DROP_NONE`] — an owned dynamic `T[]`, in a frame slot or as a
/// result. Its release is
/// not one primitive: it walks the elements the array owns and frees a buffer
/// whose header and allocator tier depend on the element type, so codegen emits
/// a function per array shape (`symbol::array_drop_thunk_name`) and names it in
/// the destructor word. The runtime calls it on a non-null pointer and does
/// nothing else with it; a word that names none leaks.
pub const SLOT_DROP_ARRAY: i64 = 5;
/// Every kind, in the order of its number: what a test on either side of the ABI walks,
/// so a kind one side adds is asked of the other.
pub const SLOT_DROP_KINDS: [i64; 6] = [
    SLOT_DROP_NONE,
    SLOT_DROP_STRING,
    SLOT_DROP_SHARED,
    SLOT_DROP_OWNED,
    SLOT_DROP_JOIN_STATE,
    SLOT_DROP_ARRAY,
];

/// The frame-teardown descriptor: one entry per owned frame field, as
/// `{ i64 byte_offset; i64 kind; ptr dtor; }`.
///
/// Written by codegen as a module-level constant array per frame type and
/// walked by the runtime's `teardown_coro_frame`. The layout lives here
/// because it is the one thing both sides must spell identically and neither
/// can check: a stride the two disagree on reads every entry but the first at
/// the wrong address, which is a free of an arbitrary pointer rather than a
/// link error.
pub const FRAME_DROP_STRIDE: u64 = 24;
/// Byte offset of the field's own offset within an [`FRAME_DROP_STRIDE`]
/// entry.
pub const FRAME_DROP_OFFSET: u64 = 0;
/// Byte offset of the [`SLOT_DROP_NONE`] discriminant within an entry.
pub const FRAME_DROP_KIND: u64 = 8;
/// Byte offset of the class-destructor pointer within an entry.
pub const FRAME_DROP_DTOR: u64 = 16;

/// Return protocol of `axle_join_step` (see [`symbol::JOIN_STEP`]), shared
/// between the runtime collector and the codegen-synthesised join-resume
/// function that switches on it. `PENDING` means the join parked on a child
/// and must suspend (frame state left at [`MACHINE_STATE_START`], so the next
/// resume steps again from the collector's cursor); `DONE`/`THREW` are the two
/// terminal outcomes.
pub const JOIN_STEP_PENDING: i64 = 0;
/// See [`JOIN_STEP_PENDING`] — every child settled with a value.
pub const JOIN_STEP_DONE: i64 = 1;
/// See [`JOIN_STEP_PENDING`] — every child settled, at least one exceptionally.
pub const JOIN_STEP_THREW: i64 = 2;

/// The task-handle value that names no task: a failed launch yields it, and a
/// cancel of it finds no row. The runtime never mints it — its sequence starts
/// above it — which is what lets sema clear a handle it gave to another owner
/// by storing it.
pub const NO_TASK_HANDLE: i64 = 0;

/// Declare a table of stdlib FFI symbols, and the `ALL` slice over them.
///
/// The slice is built by the same expansion that declares the constants, so a
/// symbol cannot be added without appearing in it. That is the whole point:
/// the invariant these tables carry — every name is `__`-prefixed, and so is
/// unreachable from user code — is only worth stating if the check cannot fall
/// behind the list it checks. A hand-written array is a list of the symbols
/// somebody remembered, which is indistinguishable from all of them right up
/// until it is not.
#[macro_export]
macro_rules! declare_stdlib_symbols {
    ($($(#[$meta:meta])* $name:ident = $symbol:literal),* $(,)?) => {
        $($(#[$meta])* pub const $name: &str = $symbol;)*

        /// Every symbol this module declares, in declaration order.
        pub const ALL: &[&str] = &[$($name),*];

        #[cfg(test)]
        mod generated_symbol_tests {
    use std::collections::HashSet;

            /// Every constant carries the `__` internal prefix the stdlib
            /// reserves for names user code cannot reach, so a program
            /// spelling one directly surfaces as `E0002 Undefined function`
            /// rather than binding a symbol nobody meant to publish.
            #[test]
            fn test_declared_symbols_all_carry_the_internal_prefix() {
                for s in super::ALL {
                    assert!(
                        s.starts_with($crate::abi::stdlib_naming::INTERNAL_PREFIX),
                        "symbol must use the internal prefix: {s}"
                    );
                }
            }

            /// Two names for one symbol would make the table's key ambiguous
            /// and hide a copy-paste at the moment it is introduced.
            #[test]
            fn test_declared_symbols_are_distinct() {
                let mut seen = HashSet::new();
                for s in super::ALL {
                    assert!(seen.insert(*s), "duplicate symbol: {s}");
                }
            }
        }
    };
}
