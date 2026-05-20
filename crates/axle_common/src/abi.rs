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
//! Entries unique to `symbol::*` (CALLOC, SPAWN_I64, AWAIT_I64,
//! RAW_ALLOC, RAW_FREE, SPAWN_THUNK_PREFIX) are codegen-only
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

/// Stdlib FFI symbol mangling — single source of truth for the
/// `__axle_stdlib_*` names produced by
/// `crates/axle_stdlib/native/*.rs` and consumed by
/// `axle_codegen::hir_codegen`.
///
/// Mangling rule: `__axle_stdlib_{module_flat}_{symbol_flat}` where
/// `module_flat` is the `"std/…"` path with `/` → `_` and lowercased,
/// and `symbol_flat` is the Axle symbol path with `.` → `_` and the
/// original casing preserved.
///
/// Only the prefix is exposed as a constant — every other name is
/// built at the call site via [`mangle`] / [`mangle_method`] so the
/// rule has exactly one definition in the codebase.
pub mod stdlib_symbol {
    /// Shared prefix for every stdlib FFI export.
    pub const PREFIX: &str = "__axle_stdlib_";

    /// Last segment of a module path — the stem under which the
    /// FFI symbols are namespaced. `std/text/regex` → `regex`.
    /// Stems are globally unique across the stdlib tree, so the
    /// stem alone keeps the FFI namespace flat (and stable across
    /// the group-dir reorganisation that introduced hierarchical
    /// user-facing paths).
    fn module_stem(module_path: &str) -> String {
        module_path
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    }

    /// Build a stdlib FFI name from a module path and a symbol
    /// name (free fn or `Class.method` form). The FFI namespace
    /// keys on the module **stem** (last segment) — group dirs
    /// in the user-facing path don't bleed into the symbol.
    ///
    /// Examples:
    /// - `mangle("std/io/io", "println")` → `"__axle_stdlib_io_println"`
    /// - `mangle("std/io/io", "File.readAll")` → `"__axle_stdlib_io_File_readAll"`
    /// - `mangle("std/text/text", "__string_concat")` → `"__axle_stdlib_text___string_concat"`
    pub fn mangle(module_path: &str, symbol_path: &str) -> String {
        let stem = module_stem(module_path);
        let symbol_flat = symbol_path.replace('.', "_");
        format!("{}{}_{}", PREFIX, stem, symbol_flat)
    }

    /// Same as [`mangle`] but for a class method — the class name
    /// is inserted between the module stem and the method name.
    ///
    /// `mangle_method("std/io/io", "File", "readAll")`
    ///   → `"__axle_stdlib_io_File_readAll"`
    pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
        let stem = module_stem(module_path);
        let method_flat = method.replace('.', "_");
        format!("{}{}_{}_{}", PREFIX, stem, class, method_flat)
    }

    /// The four ABI mono dimensions every generic stdlib class
    /// instantiation collapses to. Order matters: it is the
    /// canonical order used in symbol mangling.
    ///
    /// - `i32` absorbs `i8` / `i16` / `i32` / `boolean` / `char` and
    ///   every Axle class type (instances are i32 handles at the
    ///   runtime ABI, so a single `Vec<i32>` backs `Vec<MyClass>`).
    /// - `i64` is its own slot.
    /// - `f64` absorbs `f32` and `f64`.
    /// - `string` flows through the `AxleString` marshalling type.
    pub const MONO_DIMS: &[&str] = &["i32", "i64", "f64", "string"];

    /// Validate that `dim` is one of the four supported mono
    /// dimensions. Used by build.rs / codegen to refuse a malformed
    /// mangling rather than emitting a symbol that nothing provides.
    pub fn is_mono_dim(dim: &str) -> bool {
        MONO_DIMS.contains(&dim)
    }

    /// Generic-method form. Mangles to
    /// `__axle_stdlib_{stem}_{Class}_{T1}_{T2}…_{method}` where each
    /// `Ti` is one of [`MONO_DIMS`]. Caller is responsible for having
    /// already collapsed the user-visible type to its mono dimension
    /// (see `axle_hir::mono_dimension`).
    ///
    /// Example:
    ///   `mangle_generic_method("std/collections", "ArrayList",
    ///                          &["i32"], "add")`
    ///     → `"__axle_stdlib_collections_ArrayList_i32_add"`
    ///
    ///   `mangle_generic_method("std/collections", "HashMap",
    ///                          &["string", "i64"], "put")`
    ///     → `"__axle_stdlib_collections_HashMap_string_i64_put"`
    ///
    /// Returns `Err` if any dim is not in [`MONO_DIMS`] — the caller
    /// is expected to validate upstream, but a malformed dim is
    /// surfaced as a typed error rather than a process abort (a
    /// `panic!` here would crash the whole compile pipeline; a
    /// malformed mangling would otherwise silently produce a symbol
    /// nobody defines).
    pub fn mangle_generic_method(
        module_path: &str,
        class: &str,
        type_args: &[&str],
        method: &str,
    ) -> Result<String, String> {
        for dim in type_args {
            if !is_mono_dim(dim) {
                return Err(format!(
                    "mangle_generic_method: `{}` is not a valid mono dimension \
                     (expected one of {:?})",
                    dim, MONO_DIMS,
                ));
            }
        }
        let stem = module_stem(module_path);
        let method_flat = method.replace('.', "_");
        let dims = type_args.join("_");
        Ok(format!(
            "{}{}_{}_{}_{}",
            PREFIX, stem, class, dims, method_flat
        ))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn mangles_free_function() {
            // Umbrella module (stem == group) keys on the
            // collapsed `std/<group>` form.
            assert_eq!(mangle("std/io", "println"), "__axle_stdlib_io_println");
            assert_eq!(mangle("std/system", "exit"), "__axle_stdlib_system_exit");
        }

        #[test]
        fn mangles_method_form() {
            assert_eq!(
                mangle_method("std/io", "File", "readAll"),
                "__axle_stdlib_io_File_readAll"
            );
        }

        #[test]
        fn mangles_internal_prefix() {
            assert_eq!(
                mangle("std/text", "__string_concat"),
                "__axle_stdlib_text___string_concat"
            );
        }

        #[test]
        fn nested_module_path_keys_on_stem() {
            // Sub-module within a group keeps the full
            // `std/<group>/<stem>` path; the FFI mangling drops
            // the group and keys on the stem alone.
            assert_eq!(
                mangle("std/text/regex", "Pattern.matches"),
                "__axle_stdlib_regex_Pattern_matches"
            );
        }

        #[test]
        fn mangles_generic_method_single_type_arg() {
            assert_eq!(
                mangle_generic_method("std/collections", "ArrayList", &["i32"], "add").unwrap(),
                "__axle_stdlib_collections_ArrayList_i32_add"
            );
            assert_eq!(
                mangle_generic_method("std/collections", "ArrayList", &["string"], "get").unwrap(),
                "__axle_stdlib_collections_ArrayList_string_get"
            );
        }

        #[test]
        fn mangles_generic_method_two_type_args() {
            assert_eq!(
                mangle_generic_method("std/collections", "HashMap", &["string", "i64"], "put")
                    .unwrap(),
                "__axle_stdlib_collections_HashMap_string_i64_put"
            );
        }

        #[test]
        fn generic_mangling_rejects_unknown_dim() {
            let err = mangle_generic_method("std/collections", "ArrayList", &["bogus"], "add");
            assert!(err.is_err());
            assert!(err.unwrap_err().contains("is not a valid mono dimension"));
        }

        #[test]
        fn mono_dims_are_validated() {
            for d in MONO_DIMS {
                assert!(is_mono_dim(d));
            }
            assert!(!is_mono_dim("u32"));
            assert!(!is_mono_dim("f32"));
            assert!(!is_mono_dim("MyClass"));
        }

        #[test]
        fn every_mangled_name_starts_with_the_prefix() {
            for (module, sym) in [
                ("std/io", "print"),
                ("std/system", "now"),
                ("std/concurrent", "__spawn_task"),
            ] {
                assert!(mangle(module, sym).starts_with(PREFIX));
            }
        }
    }
}

/// FFI name mangling for the `axle_runtime` crate's user-callable
/// classes (Phase 1 of the stdlib refonte). Parallel to
/// `stdlib_symbol::*` — the only difference is the prefix
/// (`__axle_runtime_` instead of `__axle_stdlib_`). Module paths
/// are conventionally `runtime/<module>` (e.g., `runtime/lang`).
pub mod runtime_symbol {
    /// Shared prefix for every runtime FFI export.
    pub const PREFIX: &str = "__axle_runtime_";

    /// Build a runtime FFI name from a module path and a symbol
    /// name. See [`super::stdlib_symbol::mangle`] for the full
    /// description — same rules, different prefix.
    pub fn mangle(module_path: &str, symbol_path: &str) -> String {
        let module_flat = module_path
            .trim_start_matches("runtime/")
            .replace('/', "_")
            .to_ascii_lowercase();
        let symbol_flat = symbol_path.replace('.', "_");
        format!("{}{}_{}", PREFIX, module_flat, symbol_flat)
    }

    /// Class-method form. See [`super::stdlib_symbol::mangle_method`].
    pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
        let module_flat = module_path
            .trim_start_matches("runtime/")
            .replace('/', "_")
            .to_ascii_lowercase();
        let method_flat = method.replace('.', "_");
        format!("{}{}_{}_{}", PREFIX, module_flat, class, method_flat)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn mangles_runtime_method() {
            assert_eq!(
                mangle_method("runtime/lang", "Object", "equals"),
                "__axle_runtime_lang_Object_equals"
            );
        }

        #[test]
        fn mangles_runtime_free_fn() {
            assert_eq!(
                mangle("runtime/lang", "captureStackTrace"),
                "__axle_runtime_lang_captureStackTrace"
            );
        }

        #[test]
        fn prefix_distinct_from_stdlib() {
            assert!(mangle("runtime/lang", "x").starts_with(PREFIX));
            assert!(!mangle("runtime/lang", "x").starts_with(super::super::stdlib_symbol::PREFIX));
        }
    }
}

/// Unified dispatch for stdlib + runtime FFI mangling. The module
/// path's prefix picks the right namespace:
/// - `"runtime/..."` → [`runtime_symbol`]
/// - anything else (`"std/..."`, bare module name) → [`stdlib_symbol`]
///
/// Use this when the call site can see either kind of module — the
/// stdlib_class synthesizer in sema does, since runtime/lang and
/// runtime/console live in the same metadata namespace as the
/// std/... entries.
pub mod symbol_dispatch {
    pub fn mangle(module_path: &str, symbol_path: &str) -> String {
        if module_path.starts_with("runtime/") {
            super::runtime_symbol::mangle(module_path, symbol_path)
        } else {
            super::stdlib_symbol::mangle(module_path, symbol_path)
        }
    }

    pub fn mangle_method(module_path: &str, class: &str, method: &str) -> String {
        if module_path.starts_with("runtime/") {
            super::runtime_symbol::mangle_method(module_path, class, method)
        } else {
            super::stdlib_symbol::mangle_method(module_path, class, method)
        }
    }
}

/// LLVM `!llvm.loop` metadata property names + the kind id used to
/// attach the metadata node to a loop's latch branch.
///
/// Kept here next to the rest of the ABI surface so the strings the
/// codegen emits match the ones LLVM's loop transformation passes
/// look for — a typo on either side would silently disable the
/// hint. The `VectorizeHint` data type lives in
/// [`crate::vectorize`] (the strings stay ABI-only).
pub mod loop_hints {
    /// LLVM kind id for loop metadata. Passed to
    /// `Context::get_kind_id` so the resulting integer can be used
    /// with `InstructionValue::set_metadata`.
    pub const KIND_LLVM_LOOP: &str = "llvm.loop";

    /// Loop vectorization toggle — paired with an `i1` operand:
    /// `true` for `@vectorize`, `false` for `@vectorize(disable)`.
    /// LLVM's `LoopVectorizePass` reads the same property name and
    /// honours whichever boolean comes second.
    pub const VECTORIZE_ENABLE: &str = "llvm.loop.vectorize.enable";

    /// `@vectorize(width: N)` — paired with an `i32` operand giving
    /// the desired SIMD width. LLVM ignores `vectorize.width`
    /// entirely if `vectorize.enable` is false, so the codegen
    /// emits both properties together.
    pub const VECTORIZE_WIDTH: &str = "llvm.loop.vectorize.width";

    /// `@unroll(N)` — paired with an `i32` operand giving the unroll
    /// factor. LLVM's loop-unroll pass picks this up directly; no
    /// implicit toggling property is needed.
    pub const UNROLL_COUNT: &str = "llvm.loop.unroll.count";

    /// Tag-only property emitted as a single-operand MDNode
    /// `!{ !"llvm.loop.unroll.disable" }` (no value). Tells the
    /// loop-unroll pass to leave the loop alone regardless of cost
    /// model. Used by codegen's auto-hint to cap outer-loop bloat
    /// when the body is large and the trip count is small.
    pub const UNROLL_DISABLE: &str = "llvm.loop.unroll.disable";
}

/// Standard stdlib module path strings — single source of truth for
/// every `stdlib_symbol::mangle(module, ...)` call site.
pub mod mod_path {
    // User-facing module paths mirror the on-disk group/stem layout
    // under `axle_stdlib/axle/`. When the stem matches the group
    // name (e.g. `axle/io/io.axle`), the path collapses to the
    // group alone (`std/io`) — the file acts as the group's
    // umbrella module. The FFI mangling keys on the stem alone
    // (last segment), so changing these does not move any native
    // symbol.
    pub const IO: &str = "std/io";
    pub const TEXT: &str = "std/text";
    pub const SYSTEM: &str = "std/system";
    pub const COLLECTIONS: &str = "std/collections";
    pub const CONCURRENT: &str = "std/concurrent";
}

/// Stdlib handle-class naming conventions — the ABI contract
/// between the `axle_stdlib` build script (which emits factory
/// functions) and the sema synthesiser (`stdlib_class::synthesize`)
/// + the codegen allocator (`allocation::stdlib_handle_new`).
pub mod stdlib_naming {
    /// Suffix appended to the camelCase class name to form the
    /// factory function name exposed by the compiled stdlib.
    /// Example: `AtomicInteger` → `atomicIntegerNew`.
    pub const FACTORY_SUFFIX: &str = "New";

    /// Key used to index the ctor entry inside
    /// `ctx.naming.method_tables[class_id]`. Stays distinct from
    /// `axle_hir::naming::CTOR_NAME` (`"__ctor"`) because stdlib
    /// handle classes have no mangled `__ctor` — only a native
    /// `_new` symbol on the FFI side.
    pub const CTOR_METHOD_KEY: &str = "new";

    /// Suffix appended to the class name to build the mangled FFI
    /// ctor symbol. Example: `__axle_stdlib_io_File_new`.
    pub const CTOR_METHOD_SUFFIX: &str = "_new";

    /// Build the factory function name for a stdlib handle class.
    ///
    /// Lowercases the first character, preserves the rest, then
    /// appends [`FACTORY_SUFFIX`].
    ///
    /// ```
    /// use axle_common::abi::stdlib_naming::factory_name_for;
    /// assert_eq!(factory_name_for("AtomicInteger"), "atomicIntegerNew");
    /// assert_eq!(factory_name_for("File"), "fileNew");
    /// ```
    pub fn factory_name_for(class_name: &str) -> String {
        let mut chars = class_name.chars();
        let first = match chars.next() {
            Some(c) => c,
            None => return FACTORY_SUFFIX.to_string(),
        };
        let first_lower: String = first.to_lowercase().collect();
        let rest: String = chars.collect();
        format!("{}{}{}", first_lower, rest, FACTORY_SUFFIX)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn factory_lowercases_first_char() {
            assert_eq!(factory_name_for("AtomicInteger"), "atomicIntegerNew");
            assert_eq!(factory_name_for("File"), "fileNew");
            assert_eq!(factory_name_for("UnboundedChannel"), "unboundedChannelNew");
        }

        #[test]
        fn factory_handles_already_lowercase() {
            assert_eq!(factory_name_for("file"), "fileNew");
        }

        #[test]
        fn factory_handles_single_char() {
            assert_eq!(factory_name_for("A"), "aNew");
        }

        #[test]
        fn factory_handles_empty() {
            assert_eq!(factory_name_for(""), FACTORY_SUFFIX);
        }
    }
}

/// Printf format-string and runtime symbol pairs.
///
/// Each variant of the Axle printf family
/// (`axle_printf_d`, `axle_printf_ld`, …) expects a specific
/// format specifier. Pairing the format strings with their
/// symbols here keeps the two halves from drifting under a
/// unilateral rename.
pub mod printf_spec {
    use super::fn_name;

    /// Format-string + runtime symbol pair for one printf variant.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct PrintfSpec {
        /// C-style format string understood by the runtime.
        pub fmt: &'static str,
        /// Axle-visible symbol name (maps 1:1 to `symbol::PRINTF_*`).
        pub symbol: &'static str,
    }

    /// `%d` — printed by `axle_printf_d(fmt, i32)`.
    pub const PRINTF_D_SPEC: PrintfSpec = PrintfSpec {
        fmt: "%d",
        symbol: fn_name::PRINTF_D,
    };

    /// `%ld` — printed by `axle_printf_ld(fmt, i64)`.
    pub const PRINTF_LD_SPEC: PrintfSpec = PrintfSpec {
        fmt: "%ld",
        symbol: fn_name::PRINTF_LD,
    };

    /// `%f` — printed by `axle_printf_f(fmt, f64)`.
    pub const PRINTF_F_SPEC: PrintfSpec = PrintfSpec {
        fmt: "%f",
        symbol: fn_name::PRINTF_F,
    };

    /// `%s` — printed by `axle_printf_s(fmt, *const i8)`.
    pub const PRINTF_S_SPEC: PrintfSpec = PrintfSpec {
        fmt: "%s",
        symbol: fn_name::PRINTF_S,
    };

    /// `%c` — reuses `axle_printf_d` (char is a 32-bit code point
    /// widened to i32 by the caller).
    pub const PRINTF_CHAR_SPEC: PrintfSpec = PrintfSpec {
        fmt: "%c",
        symbol: fn_name::PRINTF_D,
    };
}

/// Axle-visible function names (used as HashMap keys in code generation).
pub mod fn_name {
    // Standard C library functions
    pub const MALLOC: &str = "malloc";
    pub const FREE: &str = "free";
    pub const MEMCPY: &str = "memcpy";
    pub const MEMSET: &str = "memset";

    // Axle printf variants (format string + typed arguments)
    pub const PRINTF_0: &str = "axle_printf_0"; // format only
    pub const PRINTF_S: &str = "axle_printf_s"; // format + string
    pub const PRINTF_D: &str = "axle_printf_d"; // format + i32
    pub const PRINTF_LD: &str = "axle_printf_ld"; // format + i64
    pub const PRINTF_F: &str = "axle_printf_f"; // format + float

    // `__`-prefixed so `id_for("println")` returns `None` — user code
    // reaches the dispatch only via `Console.{print,println}(...)`.
    pub const PRINT: &str = "__print";
    pub const PRINTLN: &str = "__println";

    /// `abs(x)` — integer absolute value, lowered to `@llvm.abs.iN`.
    /// Synthesised by sema's `transforms::peephole::run` when it
    /// matches the `let v = e % c; if v < 0 { v = -v; }` pair on a
    /// signed integer with a positive literal divisor.
    pub const ABS: &str = "__axle_abs";

    /// Program entry-point name. Emitted as-is by codegen (never mangled);
    /// treated specially in `effective_return_type` (`i32` even if
    /// the user declared `void`).
    pub const MAIN: &str = "main";

    // Axle runtime functions (may have different LLVM symbols for namespace)
    pub const EXIT: &str = "exit";
    pub const SLEEP: &str = "sleep";
    pub const NOW: &str = "now";

    // Concurrency functions
    pub const SPAWN: &str = "spawn";
    pub const FUTURE_GET: &str = "future_get";
    /// Internal stdlib symbol for spawning a task (mangled via mod_path::CONCURRENT).
    pub const SPAWN_TASK_INTERNAL: &str = "__spawn_task";
    /// Internal stdlib symbol for awaiting a future (mangled via mod_path::CONCURRENT).
    pub const FUTURE_GET_INTERNAL: &str = "__future_get";

    // Exception functions
    pub const THROW: &str = "throw";
    /// C-level FFI symbol emitted by throw lowering in codegen.
    /// Distinct from the user-level `THROW = "throw"` and from
    /// the Rust internal `__axle_throw` in axle_runtime.
    pub const AXLE_THROW: &str = "axle_throw";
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

    // String functions
    pub const STRING_CONCAT: &str = "axle_string_concat";
    /// Internal stdlib name passed to `stdlib_symbol::mangle(mod_path::IO, …)`.
    pub const STRING_CONCAT_INTERNAL: &str = "__string_concat";
    pub const I64_TO_STRING: &str = "axle_i64_to_string";
    pub const F64_TO_STRING: &str = "axle_f64_to_string";
    pub const BOOL_TO_STRING: &str = "axle_bool_to_string";
    pub const CHAR_TO_STRING: &str = "axle_char_to_string";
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
    pub const REFCOUNT_INCREMENT: &str = "refcount_increment";
    pub const REFCOUNT_DECREMENT: &str = "refcount_decrement";
    pub const SHARED_ALLOC: &str = "shared_alloc";
    pub const SHARED_FREE: &str = "shared_free";

    // Synchronization. Mutex lock/unlock bracket the body of a
    // `synchronized (lock) { … }` statement; the runtime impl is
    // in axle_runtime::mutex.
    pub const MUTEX_LOCK: &str = "mutex_lock";
    pub const MUTEX_UNLOCK: &str = "mutex_unlock";

    // Exception runtime. Only the current-exception slot accessors
    // are live — real propagation needs LLVM invoke/landingpad
    // wiring in a follow-up.
    pub const CURRENT_EXCEPTION: &str = "current_exception";
    pub const CLEAR_EXCEPTION: &str = "clear_exception";

    // Native-FFI throw bridge. Codegen emits one
    // `axle_register_exception_class(class_name_ptr, class_id)`
    // call in `main`'s prologue for every user-visible class so
    // the runtime can resolve `(class_name → class_id)` when
    // native FFI code in `axle_stdlib` throws via
    // `axle_native_throw(class_name, message)`.
    pub const REGISTER_EXCEPTION_CLASS: &str = "register_exception_class";
    pub const NATIVE_THROW: &str = "native_throw";
}

/// LLVM symbol names (what the linker resolves to C implementations).
///
/// Standard C functions use their standard names (malloc, free, etc.).
/// Axle-specific functions are prefixed with `__axle_` to avoid collisions.
pub mod symbol {
    // Standard C library symbols (use standard names)
    pub const MALLOC: &str = "malloc";
    pub const CALLOC: &str = "calloc";
    pub const FREE: &str = "free";
    pub const MEMCPY: &str = "memcpy";
    pub const MEMSET: &str = "memset";

    // Axle printf variants (also standard names, just typed versions)
    pub const PRINTF_0: &str = "axle_printf_0";
    pub const PRINTF_S: &str = "axle_printf_s";
    pub const PRINTF_D: &str = "axle_printf_d";
    pub const PRINTF_LD: &str = "axle_printf_ld";
    pub const PRINTF_F: &str = "axle_printf_f";

    // Axle runtime functions (prefixed with __axle_ to avoid collisions)
    pub const EXIT: &str = "__axle_exit";
    pub const SLEEP: &str = "__axle_sleep";
    pub const NOW: &str = "__axle_now";

    // Concurrency functions
    pub const SPAWN: &str = "__axle_spawn";
    pub const FUTURE_GET: &str = "__axle_future_get";

    // Exception functions
    pub const THROW: &str = "__axle_throw";

    // String functions
    pub const STRING_CONCAT: &str = "axle_string_concat";
    pub const I64_TO_STRING: &str = "axle_i64_to_string";
    pub const F64_TO_STRING: &str = "axle_f64_to_string";
    pub const BOOL_TO_STRING: &str = "axle_bool_to_string";
    pub const CHAR_TO_STRING: &str = "axle_char_to_string";

    // Aligned heap allocator for arrays whose statically-known size
    // is at least `HUGE_PAGE_MIN_BYTES`. Codegen emits a call to
    // these instead of plain `malloc` / `calloc` so the runtime can
    // route through `mmap(MAP_ANONYMOUS)` with `MADV_HUGEPAGE` on
    // Linux, getting page-aligned regions the kernel will actually
    // promote to 2 MiB huge pages on first touch. Drops the
    // page-fault count on a 40 Mo allocation from ~10000 4 KiB
    // faults to ~20 huge-page faults — the dominant wall-clock
    // delta on the `intensive.axle` bench under Linux i9. On
    // Windows / macOS the runtime falls through to libc.
    pub const HUGE_ALLOC: &str = "__axle_runtime_huge_alloc";
    pub const HUGE_CALLOC: &str = "__axle_runtime_huge_calloc";
    /// Threshold below which `__axle_runtime_huge_alloc` /
    /// `__axle_runtime_huge_calloc` aren't worth using — mmap
    /// rounds up to 2 MiB, which would inflate small allocations.
    pub const HUGE_PAGE_MIN_BYTES: u64 = 2 * 1024 * 1024;

    // Memory/ownership functions
    pub const ARENA_ALLOCATE: &str = "axle_arena_allocate";
    pub const ARENA_RESET: &str = "axle_arena_reset";
    /// Slow-path entry point — called by the inlined IR fast path
    /// when the active chunk doesn't have room (or hasn't been
    /// initialised yet). Signature:
    ///   `ptr axle_arena_alloc_slow(i64 size, ptr cursor, ptr base, ptr end)`
    /// Writes back the new cursor / base / end through the three
    /// output pointers (addresses of the codegen-emitted
    /// `@axle_arena_cursor` / `@axle_arena_chunk_base` /
    /// `@axle_arena_chunk_end` thread-local globals).
    pub const ARENA_ALLOC_SLOW: &str = "axle_arena_alloc_slow";
    /// Tear down every thread-local arena chunk (in-use + freelist +
    /// big_allocs). Intended for end-of-program / thread-shutdown
    /// teardown — unlike `ARENA_RESET` which just recycles chunks
    /// for reuse, this releases the underlying allocations.
    pub const ARENA_FREE_ALL: &str = "axle_arena_free_all";

    // ── Inlined arena fast-path globals ──
    //
    // These three LLVM thread-local globals are emitted by codegen
    // (not by Rust) on first arena use within a module. They mirror
    // the per-thread bump-pointer state that the slow path updates
    // via output pointers. See `axle_runtime::arena` doc comment
    // for the full state-machine.
    //
    /// `@axle_arena_cursor : i64` — bytes used in the active chunk.
    pub const ARENA_CURSOR: &str = "axle_arena_cursor";
    /// `@axle_arena_chunk_base : ptr` — start of the active chunk.
    pub const ARENA_CHUNK_BASE: &str = "axle_arena_chunk_base";
    /// `@axle_arena_chunk_end : i64` — `chunk_base + CHUNK_SIZE`,
    /// cached so the fast-path bounds check is one load instead of
    /// one load + one add.
    pub const ARENA_CHUNK_END: &str = "axle_arena_chunk_end";
    /// Arena allocation alignment (in bytes). Matches the runtime's
    /// internal `ALIGN`. Inlined into the fast-path mask.
    pub const ARENA_ALIGN: u64 = 16;
    pub const REFCOUNT_INCREMENT: &str = "axle_refcount_increment";
    pub const REFCOUNT_DECREMENT: &str = "axle_refcount_decrement";
    pub const SHARED_ALLOC: &str = "axle_shared_alloc";
    pub const SHARED_FREE: &str = "axle_shared_free";

    /// Free the libc-allocated buffer behind an owned `AxleString`
    /// (the `from_rust`-shaped return of a `#[axle_native]` shim).
    /// Codegen emits a call to this symbol at the scope-exit of
    /// every binding that received such an owned string.
    pub const STRING_FREE: &str = "axle_string_free";

    // Synchronization.
    pub const MUTEX_LOCK: &str = "axle_mutex_lock";
    pub const MUTEX_UNLOCK: &str = "axle_mutex_unlock";
    /// `axle_mutex_destroy(lock_ptr) -> void` — remove a lock's
    /// runtime registry entry so the per-key `HashMap` doesn't grow
    /// unbounded over the program's lifetime. Idempotent: a destroy
    /// on an unknown key is a silent no-op.
    pub const MUTEX_DESTROY: &str = "axle_mutex_destroy";

    // Exception runtime. Post-call polling model — `__axle_throw`
    // stashes (ptr, class_id) into thread-locals and returns
    // normally; codegen emits a `axle_has_exception` check after
    // every call inside a may-throw function. `axle_take_exception`
    // /`axle_current_exception_class_id` feed the dispatch chain;
    // `axle_unhandled_exception` is the terminal abort path called
    // by the codegen epilogue when an exception escapes `main`.
    pub const CURRENT_EXCEPTION: &str = "axle_current_exception";
    pub const CLEAR_EXCEPTION: &str = "axle_clear_exception";
    pub const HAS_EXCEPTION: &str = "axle_has_exception";
    pub const TAKE_EXCEPTION: &str = "axle_take_exception";
    pub const CURRENT_EXCEPTION_CLASS_ID: &str = "axle_current_exception_class_id";
    pub const UNHANDLED_EXCEPTION: &str = "axle_unhandled_exception";
    /// `axle_panic_msg(*const u8) -> !` — print + abort. Pairs
    /// with `fn_name::PANIC_MSG`.
    pub const PANIC_MSG: &str = "axle_panic_msg";

    /// `axle_register_exception_class(name_ptr, class_id) -> void` —
    /// codegen emits one call per user-visible class in `main`'s
    /// prologue so native FFI throws can resolve `(name → id)`.
    pub const REGISTER_EXCEPTION_CLASS: &str = "axle_register_exception_class";
    /// `axle_native_throw(class_name_ptr, message_ptr) -> void` —
    /// catchable throw entry point for native FFI code. Looks up
    /// the class id from the registry, allocates a placeholder,
    /// and hands off to `__axle_throw`.
    pub const NATIVE_THROW: &str = "axle_native_throw";

    // Thread-based spawn/await ABI. Uniform `i64` handle +
    // `i64`-widened return so every target fits the same
    // `i64 (*mut u8) -> i64` thunk signature.
    /// `axle_spawn_i64(thunk_ptr, args_ptr) -> i64` — register a thread.
    pub const SPAWN_I64: &str = "axle_spawn_i64";
    /// `axle_await_i64(handle) -> i64` — block until the handle resolves.
    pub const AWAIT_I64: &str = "axle_await_i64";
    /// `axle_raw_alloc(size) -> ptr` — untyped heap alloc for the
    /// spawn args struct. Pairs with [`RAW_FREE`].
    pub const RAW_ALLOC: &str = "axle_raw_alloc";
    /// `axle_raw_free(ptr, size) -> void` — release the args struct
    /// emitted by [`RAW_ALLOC`].
    pub const RAW_FREE: &str = "axle_raw_free";

    /// Prefix used for the internal-linkage thunks generated by
    /// `spawn fn(args...)`. Each spawn site emits a unique thunk
    /// named `{SPAWN_THUNK_PREFIX}{idx}` that unpacks the heap
    /// args struct and calls the real target.
    pub const SPAWN_THUNK_PREFIX: &str = "__axle_spawn_thunk_";

    /// Build the spawn thunk symbol for a given spawn-site index.
    pub fn spawn_thunk_name(idx: u32) -> String {
        format!("{}{}", SPAWN_THUNK_PREFIX, idx)
    }
}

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
    Bool,         // i1 — used by polling primitives like axle_has_exception
    StringStruct, // { ptr<i8>, i64 } — used by string conversion functions
}

/// Static descriptor of one runtime function.
///
/// This is the source of truth for all 23 runtime function signatures.
/// Adding or modifying a runtime function requires only updating this table.
#[derive(Debug)]
pub struct RuntimeFnDef {
    /// Axle-visible name (used as HashMap key in codegen).
    pub axle_name: &'static str,
    /// LLVM symbol name (what the linker resolves).
    pub llvm_symbol: &'static str,
    /// Parameter types in order.
    pub params: &'static [ParamTy],
    /// Return type.
    pub ret: ReturnTy,
}

/// Catalog of every runtime function exposed to codegen.
///
/// Single source of truth for runtime function declarations. The codegen
/// path declares each extern lazily via
/// `ProgramCodegen::declare_runtime_fn(symbol, fn_ty)` at the first call
/// site; this table is the authoritative reference for the signatures
/// those sites must agree on.
pub static RUNTIME_FUNCTIONS: &[RuntimeFnDef] = &[
    // --- Memory Management (4) ---
    RuntimeFnDef {
        axle_name: fn_name::MALLOC,
        llvm_symbol: symbol::MALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: fn_name::FREE,
        llvm_symbol: symbol::FREE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::MEMCPY,
        llvm_symbol: symbol::MEMCPY,
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: fn_name::MEMSET,
        llvm_symbol: symbol::MEMSET,
        params: &[ParamTy::Ptr, ParamTy::I32, ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    // --- I/O / Printf (4) ---
    RuntimeFnDef {
        axle_name: fn_name::PRINTF_0,
        llvm_symbol: symbol::PRINTF_0,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: fn_name::PRINTF_S,
        llvm_symbol: symbol::PRINTF_S,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: fn_name::PRINTF_D,
        llvm_symbol: symbol::PRINTF_D,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: fn_name::PRINTF_LD,
        llvm_symbol: symbol::PRINTF_LD,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::I32,
    },
    RuntimeFnDef {
        axle_name: fn_name::PRINTF_F,
        llvm_symbol: symbol::PRINTF_F,
        params: &[ParamTy::Ptr, ParamTy::F64],
        ret: ReturnTy::I32,
    },
    // --- System Functions (3) ---
    RuntimeFnDef {
        axle_name: fn_name::EXIT,
        llvm_symbol: symbol::EXIT,
        params: &[ParamTy::I32],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::SLEEP,
        llvm_symbol: symbol::SLEEP,
        params: &[ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::NOW,
        llvm_symbol: symbol::NOW,
        params: &[],
        ret: ReturnTy::I64,
    },
    // --- Concurrency (2) ---
    RuntimeFnDef {
        axle_name: fn_name::SPAWN,
        llvm_symbol: symbol::SPAWN,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: fn_name::FUTURE_GET,
        llvm_symbol: symbol::FUTURE_GET,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Ptr,
    },
    // --- Exception Handling (5) ---
    // `__axle_throw(ptr, class_id) -> void` — non-terminal: stashes
    // (ptr, class_id) into thread-locals; the codegen epilogue
    // routes propagation via the polling primitives below.
    RuntimeFnDef {
        axle_name: fn_name::THROW,
        llvm_symbol: symbol::THROW,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::Void,
    },
    // `axle_has_exception() -> bool` — fast post-call check.
    RuntimeFnDef {
        axle_name: fn_name::HAS_EXCEPTION,
        llvm_symbol: symbol::HAS_EXCEPTION,
        params: &[],
        ret: ReturnTy::Bool,
    },
    // `axle_take_exception() -> ptr` — load + clear. Used by catch
    // dispatchers committing to handle the exception.
    RuntimeFnDef {
        axle_name: fn_name::TAKE_EXCEPTION,
        llvm_symbol: symbol::TAKE_EXCEPTION,
        params: &[],
        ret: ReturnTy::Ptr,
    },
    // `axle_current_exception_class_id() -> i32` — non-clearing
    // read used by the dispatch chain before binding.
    RuntimeFnDef {
        axle_name: fn_name::CURRENT_EXCEPTION_CLASS_ID,
        llvm_symbol: symbol::CURRENT_EXCEPTION_CLASS_ID,
        params: &[],
        ret: ReturnTy::I32,
    },
    // `axle_unhandled_exception() -> !` — terminal abort emitted
    // by the codegen epilogue of `main` when the slot is set on
    // exit. Replaces the old `process::exit` that lived inside
    // `__axle_throw`.
    RuntimeFnDef {
        axle_name: fn_name::UNHANDLED_EXCEPTION,
        llvm_symbol: symbol::UNHANDLED_EXCEPTION,
        params: &[],
        ret: ReturnTy::Void,
    },
    // `axle_panic_msg(*const u8) -> !` — codegen-side panic for
    // synthetic guards (array-size <= 0, signed-div overflow, …)
    // that aren't user-throwable. Prints the static message and
    // aborts so the diagnostic names the actual cause.
    RuntimeFnDef {
        axle_name: fn_name::PANIC_MSG,
        llvm_symbol: symbol::PANIC_MSG,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // `axle_register_exception_class(name_ptr, class_id) -> void` —
    // populates the runtime registry the native-FFI throw bridge
    // consults. Codegen emits one call per user-visible class in
    // `main`'s prologue.
    RuntimeFnDef {
        axle_name: fn_name::REGISTER_EXCEPTION_CLASS,
        llvm_symbol: symbol::REGISTER_EXCEPTION_CLASS,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::Void,
    },
    // `axle_native_throw(class_name_ptr, message_ptr) -> void` —
    // catchable throw entry point invoked by `axle_stdlib`'s
    // `marshal::raise`. Resolves the class id via the registry
    // and hands off to `__axle_throw`.
    RuntimeFnDef {
        axle_name: fn_name::NATIVE_THROW,
        llvm_symbol: symbol::NATIVE_THROW,
        params: &[ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- String Conversions (5) ---
    // These all take an out-pointer to a `StringStruct` (16 bytes) as
    // their first argument rather than returning the struct by value.
    // Rust's `extern "C"` on Windows x64 uses a hidden `sret` pointer
    // for returns that don't fit in two registers, whereas LLVM's
    // direct struct-return emits a register pair — the two ABIs
    // disagree and the call segfaults. Passing the output location
    // explicitly sidesteps the mismatch on every platform.
    RuntimeFnDef {
        axle_name: fn_name::STRING_CONCAT,
        llvm_symbol: symbol::STRING_CONCAT,
        params: &[
            ParamTy::Ptr,
            ParamTy::Ptr,
            ParamTy::I64,
            ParamTy::Ptr,
            ParamTy::I64,
        ],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::I64_TO_STRING,
        llvm_symbol: symbol::I64_TO_STRING,
        params: &[ParamTy::Ptr, ParamTy::I64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::F64_TO_STRING,
        llvm_symbol: symbol::F64_TO_STRING,
        params: &[ParamTy::Ptr, ParamTy::F64],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::BOOL_TO_STRING,
        llvm_symbol: symbol::BOOL_TO_STRING,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::CHAR_TO_STRING,
        llvm_symbol: symbol::CHAR_TO_STRING,
        params: &[ParamTy::Ptr, ParamTy::I32],
        ret: ReturnTy::Void,
    },
    // --- Memory/Ownership (4) ---
    RuntimeFnDef {
        axle_name: fn_name::ARENA_ALLOCATE,
        llvm_symbol: symbol::ARENA_ALLOCATE,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: fn_name::ARENA_RESET,
        llvm_symbol: symbol::ARENA_RESET,
        // (out_cursor, out_base, out_end) — pointers to the
        // codegen-emitted thread-local globals. Pass null from
        // callers that don't participate in the inlined fast path.
        params: &[ParamTy::Ptr, ParamTy::Ptr, ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::REFCOUNT_INCREMENT,
        llvm_symbol: symbol::REFCOUNT_INCREMENT,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    RuntimeFnDef {
        axle_name: fn_name::REFCOUNT_DECREMENT,
        llvm_symbol: symbol::REFCOUNT_DECREMENT,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::I32,
    },
    // --- Shared (refcounted) allocation (2) ---
    RuntimeFnDef {
        axle_name: fn_name::SHARED_ALLOC,
        llvm_symbol: symbol::SHARED_ALLOC,
        params: &[ParamTy::I64],
        ret: ReturnTy::Ptr,
    },
    RuntimeFnDef {
        axle_name: fn_name::SHARED_FREE,
        llvm_symbol: symbol::SHARED_FREE,
        // size lives in the per-object header — the runtime recovers
        // it instead of trusting a call-site argument.
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
    },
    // --- FFI string ownership (1) ---
    RuntimeFnDef {
        axle_name: fn_name::STRING_FREE,
        llvm_symbol: symbol::STRING_FREE,
        params: &[ParamTy::Ptr],
        ret: ReturnTy::Void,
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
        .find(|def| def.axle_name == axle_name)
        .map(|def| def.llvm_symbol)
}

/// Library naming — stem names + env-var overrides for the
/// precompiled Axle staticlibs (`libaxle_stdlib.a` /
/// `libaxle_runtime.a` on Unix, `axle_stdlib.lib` /
/// `axle_runtime.lib` on Windows). Centralised here so codegen,
/// build scripts, and tests share one source of truth instead of
/// each carrying their own `"axle_stdlib"` literal.
pub mod libraries {
    /// Stem name (no `lib` prefix, no extension) for the Axle
    /// stdlib staticlib. Combined with target-specific suffixes
    /// (`libaxle_stdlib.a` on Unix, `axle_stdlib.lib` on Windows)
    /// at link time.
    pub const STDLIB_STEM: &str = "axle_stdlib";

    /// Stem name for the Axle runtime staticlib (arena, refcount,
    /// mutex, exception, FFI surface — see `crates/axle_runtime`).
    pub const RUNTIME_STEM: &str = "axle_runtime";

    /// Env-var override pointing at a full path to a custom
    /// `libaxle_stdlib.a` / `axle_stdlib.lib`. Read by
    /// `axle_codegen::binary::lib_lookup` ahead of the relocatable
    /// search so a developer can swap in a locally-built copy.
    pub const STDLIB_PATH_ENV: &str = "AXLE_STDLIB";

    /// Env-var override for the runtime staticlib. Same role as
    /// [`STDLIB_PATH_ENV`].
    pub const RUNTIME_PATH_ENV: &str = "AXLE_RUNTIME";

    /// Env-var override for the directory holding both staticlibs.
    /// Used as a fallback when [`STDLIB_PATH_ENV`] /
    /// [`RUNTIME_PATH_ENV`] aren't set; the resolver appends the
    /// platform-specific filename.
    pub const LIB_DIR_ENV: &str = "AXLE_LIB_DIR";

    /// Sub-directory under `<temp_dir>` for scratch object files
    /// and linker-stage helpers. PID-suffixed by the caller so
    /// concurrent `axle` invocations don't fight.
    pub const BUILD_SCRATCH_BASE: &str = "axle_build";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_runtime_functions_count() {
        // 24 original + 2 shared alloc/free + 4 polling-model
        // exception primitives (axle_has_exception, _take_exception,
        // _current_exception_class_id, _unhandled_exception)
        // + 1 codegen panic (axle_panic_msg)
        // + 2 native-FFI throw bridge (axle_register_exception_class,
        //   axle_native_throw)
        // + 1 FFI string free (axle_string_free) = 34.
        assert_eq!(RUNTIME_FUNCTIONS.len(), 34);
    }

    #[test]
    fn test_all_runtime_functions_resolvable() {
        // Every function in the catalog must be resolvable via resolve_symbol().
        for def in RUNTIME_FUNCTIONS {
            let resolved = resolve_symbol(def.axle_name);
            assert_eq!(
                resolved,
                Some(def.llvm_symbol),
                "resolve_symbol failed for '{}'",
                def.axle_name
            );
        }
    }

    #[test]
    fn test_axle_runtime_functions_prefixed() {
        // Verify that Axle-specific functions have proper namespacing prefixes.
        let prefixed = [
            fn_name::EXIT,
            fn_name::SLEEP,
            fn_name::NOW,
            fn_name::SPAWN,
            fn_name::FUTURE_GET,
            fn_name::THROW,
        ];
        for name in &prefixed {
            let sym = resolve_symbol(name).expect("function not found");
            assert!(
                sym.starts_with("__axle_") || sym.starts_with("axle_"),
                "Expected axle prefix for '{}', got '{}'",
                name,
                sym
            );
        }
    }
}
