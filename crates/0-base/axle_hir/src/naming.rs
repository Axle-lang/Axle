//! Naming conventions for synthetic HIR functions and qualified names.
//!
//! These are HIR-internal identifiers — distinct from FFI mangling
//! (which lives in `axle_common::abi::stdlib_symbol`). They are used as
//! `HashMap` keys in `hir_builder::functions_by_name` and resolved
//! identically by the HIR codegen.
//!
//! Keeping all format strings in one place means changing the convention
//! (e.g. renaming `__ctor` to `__init`) is a one-line edit rather than
//! a cross-crate grep.

/// Separator between a class name and a member name in a qualified key.
pub const QUALIFIED_SEP: &str = "::";

/// Return the crate-qualified HIR resolution key for a top-level item.
///
/// This is a HIR-internal *resolution key* (note the `::` separator),
/// distinct from the FFI symbol mangling in
/// `axle_common::abi::crate_symbol`. Used so two crates can each register
/// a bare `add` without overwriting one another.
///
/// Example: `crate_qualify("mathx", "dot")` → `"mathx::dot"`.
pub fn crate_qualify(krate: &str, item: &str) -> String {
    format!("{}{}{}", krate, QUALIFIED_SEP, item)
}

/// Suffix appended to the class name to form the constructor's HIR key.
pub const CTOR_SUFFIX: &str = "::__ctor";
/// Bare constructor name used as method-table key (without class qualifier).
pub const CTOR_NAME: &str = "__ctor";

/// Suffix appended to the class name to form the destructor's HIR key.
pub const DTOR_SUFFIX: &str = "::__dtor";
/// Bare destructor name used as method-table key (without class qualifier).
pub const DTOR_NAME: &str = "__dtor";

/// Return the HIR function key for the constructor of `class`.
///
/// Example: `ctor_of("Box")` → `"Box::__ctor"`.
pub fn ctor_of(class: &str) -> String {
    format!("{}{}", class, CTOR_SUFFIX)
}

/// Strip the class qualifier from a method's HIR name, yielding the bare
/// member name. Handles both conventions: `"HashMap.put"` → `"put"`
/// (instance/static method, `.` separator) and `"HashMap::__ctor"` →
/// `"__ctor"` (ctor / dtor, `::` separator). A bare name is returned
/// unchanged. The SSOT both the stdlib build (slot-name table) and
/// user-side synthesis (method-slot remap) key on, so a generic class's
/// internal `self.method(…)` calls resolve to the same slot on both sides.
pub fn short_method_name(full: &str) -> &str {
    if let Some((_, m)) = full.rsplit_once('.') {
        m
    } else if let Some((_, m)) = full.rsplit_once("::") {
        m
    } else {
        full
    }
}

/// Return the HIR function key for the destructor of `class`.
///
/// Example: `dtor_of("Box")` → `"Box::__dtor"`.
pub fn dtor_of(class: &str) -> String {
    format!("{}{}", class, DTOR_SUFFIX)
}

/// Return the qualified key for a class member (method or field).
///
/// Example: `qualify("Counter", "inc")` → `"Counter::inc"`.
pub fn qualify(class: &str, member: &str) -> String {
    format!("{}{}{}", class, QUALIFIED_SEP, member)
}

/// Return the HIR function key for the `idx`-th `impl Self` branch of a
/// trait. The branch index (not the receiver type) keys the slot so pass 1
/// reservation and pass 3 lowering stay aligned by position. The `$` cannot
/// appear in a user identifier, so the key never collides with a real
/// function.
///
/// Example: `impl_self_fn("Hashable", 0)` → `"Hashable$impl$0"`.
pub fn impl_self_fn(trait_name: &str, idx: usize) -> String {
    format!("{}$impl${}", trait_name, idx)
}

/// The single field name of a primitive→trait coercion box (§5.11.5). The
/// box wraps one primitive value behind the class `__type_id` header.
pub const TRAIT_BOX_FIELD: &str = "value";

/// Name of the synthesised box class wrapping `prim` so it satisfies
/// `trait_name`'s trait-typed slots. The `$` cannot appear in a user
/// identifier, so the name never collides with a real type.
///
/// Example: `trait_box_class("Doubler", "i32")` → `"__box$Doubler$i32"`.
pub fn trait_box_class(trait_name: &str, prim: &str) -> String {
    format!("{}box${}${}", INTERNAL_PREFIX, trait_name, prim)
}

/// Name of the unbox shim that dispatches `method` for a coercion box: it
/// loads the boxed primitive and tail-calls the trait's `impl Self` body.
///
/// Example: `trait_box_shim("__box$Doubler$i32", "double")`
/// → `"__box$Doubler$i32$unbox$double"`.
pub fn trait_box_shim(box_name: &str, method: &str) -> String {
    format!("{}$unbox${}", box_name, method)
}

/// Separator used in LLVM symbol names for class methods (`"Class.method"`).
pub const LLVM_SEP: &str = ".";

/// Prefix shared by all synthetic/internal Axle names (`__ctor`, `__dtor`, …).
pub const INTERNAL_PREFIX: &str = "__";

/// Canonical parameter name for the implicit receiver of a class method.
///
/// Used on both sides of the sema/codegen boundary so the two always
/// agree on the same spelling — the param is named `self` when
/// constructed in `hir_builder::function` and matched verbatim in
/// `hir_codegen::functions` to locate `current_self`.
///
/// Re-exports [`axle_common::abi::fn_name::SELF_RECEIVER`], the single
/// anchor for the receiver spelling shared by the parser, the HIR and
/// codegen — the HIR side names the string rather than repeating the
/// literal.
pub const SELF_PARAM_NAME: &str = axle_common::abi::fn_name::SELF_RECEIVER;

/// Built-in single-arg generic wrapper: `Task<T>` — thread-based
/// spawn/await return type resolved by the sema type checker and
/// lowered by the codegen concurrency module.
pub const TASK_TYPE_NAME: &str = "Task";

/// Built-in single-arg generic wrapper: `Future<T>` — state-machine
/// form of `Task` (spawn handle for an `async` lambda body).
pub const FUTURE_TYPE_NAME: &str = "Future";

/// Built-in single-arg generic wrapper: `Shared<T>` — refcounted
/// heap pointer. Sema lowers `Shared<T>` to `HirType::HeapShared(T)`.
pub const SHARED_TYPE_NAME: &str = "Shared";
/// Surface spelling of the weak-reference wrapper `Weak<T>`
/// (`HirType::HeapWeak`). Created by `Shared.downgrade()`.
pub const WEAK_TYPE_NAME: &str = "Weak";

/// Surface spelling of the `Async` static receiver — the namespace carrying
/// the join mint `Async::all(futures)`. A receiver, not a type wrapper: a
/// program never writes `Async<T>`, so this stands apart from the four
/// generic-wrapper names above.
pub const ASYNC_RECEIVER_NAME: &str = "Async";

/// Return the LLVM symbol name for a class method.
///
/// Uses `.` as separator (distinct from the HIR key which uses `::`).
///
/// Example: `llvm_name("Counter", "inc")` → `"Counter.inc"`.
pub fn llvm_name(class: &str, member: &str) -> String {
    format!("{}{}{}", class, LLVM_SEP, member)
}

/// Return the qualified-method export key for a stdlib class member.
///
/// Stdlib functions export their class methods as `"Class.method"`
/// (the `.` [`LLVM_SEP`] separator) — the key `axle_stdlib/build.rs`
/// emits and `stdlib_class` synthesis looks up in `StdlibMetadata`.
/// The SSOT for that convention, distinct from the HIR resolution key
/// (`Class::method`, `::` separator via [`qualify`]).
///
/// Example: `qualified_method_key("HashMap", "put")` → `"HashMap.put"`.
pub fn qualified_method_key(class: &str, method: &str) -> String {
    format!("{}{}{}", class, LLVM_SEP, method)
}

/// Return `true` if `name` is a qualified-method export key
/// (`"Class.method"`) rather than a bare free-function name. The
/// class-synthesis path owns these; free-function synthesis skips them.
pub fn is_qualified_method_key(name: &str) -> bool {
    name.contains(LLVM_SEP)
}

/// Return `true` if `name` is an internal/synthetic name (starts with `__`).
pub fn is_internal(name: &str) -> bool {
    name.starts_with(INTERNAL_PREFIX)
}

/// Return `true` if `name` is a compiler-synthesised ctor or dtor
/// (e.g. `"Box::__ctor"`, `"MyClass::__dtor"`). The LSP uses this to
/// hide them from completion / outline / rename lists.
///
/// The synthetic keys are always *suffixed* with `::__ctor` / `::__dtor`
/// (the only producer is `ctor_of` / `dtor_of`), so this tests a
/// terminal suffix rather than a substring — a name where `::__ctor`
/// appears mid-string is not synthetic.
pub fn is_synthetic_function(name: &str) -> bool {
    name.ends_with(CTOR_SUFFIX) || name.ends_with(DTOR_SUFFIX)
}

/// Synthetic class name for the coroutine frame of an `async fn` —
/// the heap struct holding `__state` (word 0), the moved-in params,
/// the frame-resident locals and the pending-handle slots. The `$`
/// can't appear in a source identifier, so frame classes can never
/// collide with (or be named by) user code.
pub fn async_frame_name(fn_name: &str) -> String {
    format!("__AsyncFrame${}", fn_name)
}

/// Field 0 of every coroutine frame — the state word the runtime
/// pump reads. The name is shared by the frame synthesiser and any
/// diagnostic that renders the frame layout.
pub const ASYNC_STATE_FIELD: &str = "__state";

/// Frame-field index of [`ASYNC_STATE_FIELD`]. The state word is always
/// the first field, so the synthesiser (which pushes it first), the
/// state-store rewrite, and the dispatch's `__state == k` read all key
/// off this one constant — if the layout ever prefixes another word,
/// the three sites move together.
pub const ASYNC_STATE_FIELD_INDEX: u32 = 0;

/// The rewritten resume function's sole parameter (the frame
/// pointer).
pub const ASYNC_FRAME_PARAM_NAME: &str = "__frame";

/// Pending-handle slot appended to a frame per await site.
pub fn async_pend_field_name(index: u32) -> String {
    format!("__pend_{}", index)
}

/// Temporary minted by await normalisation
/// (`let __awN = await fut;`).
pub fn async_await_temp_name(id: u32) -> String {
    format!("__aw_{}", id)
}

/// Temporary minted by the materialize-temps pass to hoist an owned
/// string subexpression into its own local (`let __strtmpN = …;`).
pub fn string_temp_name(id: u32) -> String {
    format!("__strtmp{}", id)
}

/// Fallback display label for a local whose source name was never
/// recorded — e.g. compiler-synthesised temporaries surfacing in a
/// diagnostic. Format: `local#{id}`.
pub fn fallback_local_label(id: u32) -> String {
    format!("local#{}", id)
}

/// Fallback display label for a parameter whose source name was
/// never recorded. Format: `param#{id}`.
pub fn fallback_param_label(id: u32) -> String {
    format!("param#{}", id)
}

/// Synthetic name for the `i`-th positional parameter when the
/// frontend has no source name to attach (stdlib native bindings,
/// generated thunks, etc.). Format: `arg{i}`.
pub fn synthetic_arg_name(i: usize) -> String {
    format!("arg{}", i)
}

/// Root class names of the Throwable / Exception hierarchy. A
/// synthesised stdlib class is heap-lowered (rather than treated as
/// an `i64` handle) iff its name is in this list or any of its
/// `extends` ancestors is.
///
/// Lives in `axle_hir::naming` so the sema and codegen sides can
/// agree on the same canonical list rather than duplicating the
/// literal at each call site.
pub const EXCEPTION_CLASS_ROOTS: &[&str] = &["Object", "Throwable", "Exception", "Error"];

/// Name of the runtime-declared trait whose `close()` method
/// marks a class as a managed resource. Used by sema's
/// `checks::closeable_check` (E0511) to identify locals that own a
/// releasable handle.
pub const CLOSEABLE_TRAIT_NAME: &str = "Closeable";

/// Subset of [`STDLIB_EXCEPTION_NAMES`] that follow the
/// "checked-exception" rule: every function that may throw one of
/// these (directly or by extending one) must list it in its
/// `throws` clause — sema's `exception_check::is_checked` keys on
/// this list. Mirrors a conventional `IOException` hierarchy plus the
/// async/networking additions. Unchecked exceptions
/// (`NullPointerException`, `IllegalArgumentException`, …) stay
/// outside the contract and can propagate unannotated.
pub const CHECKED_EXCEPTION_NAMES: &[&str] = &[
    "IOException",
    "FileNotFoundException",
    "EOFException",
    "SocketException",
    "ConnectException",
    "HttpException",
    "ParseException",
    "InterruptedException",
    "TimeoutException",
];

/// Canonical names of the throwable stdlib types — the
/// [`EXCEPTION_CLASS_ROOTS`] roots plus every concrete subclass
/// declared under `std::lang::lang`. Used only by
/// `axle_sema::stdlib_class::synthesize` to stamp a synthesised type as
/// the [`HirTypeDef::Exception`] variant when its `extends` chain can't
/// be resolved across the stdlib / runtime crate boundary (the runtime
/// hosts the roots). Throwability everywhere else is the variant itself
/// ([`HirProgram::class_is_throwable`]), never a name match.
///
/// [`HirTypeDef::Exception`]: crate::HirTypeDef
pub const STDLIB_EXCEPTION_NAMES: &[&str] = &[
    "Object",
    "Throwable",
    "Exception",
    "Error",
    "RuntimeException",
    "NullPointerException",
    "IllegalArgumentException",
    "IllegalStateException",
    "IndexOutOfBoundsException",
    "ArithmeticException",
    "ClassCastException",
    "UnsupportedOperationException",
    "NoSuchElementException",
    "ConcurrentModificationException",
    "IOException",
    "FileNotFoundException",
    "EOFException",
    "SocketException",
    "ConnectException",
    "HttpException",
    "InterruptedException",
    "TimeoutException",
    "ParseException",
    "OutOfMemoryError",
    "StackOverflowError",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctor_of_appends_suffix() {
        assert_eq!(ctor_of("Box"), "Box::__ctor");
        assert_eq!(ctor_of("MyClass"), "MyClass::__ctor");
    }

    #[test]
    fn dtor_of_appends_suffix() {
        assert_eq!(dtor_of("Box"), "Box::__dtor");
    }

    #[test]
    fn qualify_joins_with_sep() {
        assert_eq!(qualify("Counter", "inc"), "Counter::inc");
    }

    #[test]
    fn crate_qualify_prefixes_with_crate() {
        assert_eq!(crate_qualify("mathx", "dot"), "mathx::dot");
        assert_eq!(crate_qualify("a", "Point"), "a::Point");
    }

    #[test]
    fn llvm_name_uses_dot_separator() {
        assert_eq!(llvm_name("Counter", "inc"), "Counter.inc");
        assert_eq!(llvm_name("Box", "__ctor"), "Box.__ctor");
    }

    #[test]
    fn is_internal_detects_double_underscore_prefix() {
        assert!(is_internal("__ctor"));
        assert!(is_internal("__axle_throw"));
        assert!(!is_internal("inc"));
        assert!(!is_internal("_single"));
    }

    #[test]
    fn is_synthetic_function_matches_terminal_ctor_dtor_suffix() {
        assert!(is_synthetic_function("Box::__ctor"));
        assert!(is_synthetic_function("mathx::Box::__dtor"));
        assert!(
            !is_synthetic_function("A::__ctor::helper"),
            "a mid-string occurrence is not a synthetic ctor key"
        );
        assert!(!is_synthetic_function("Counter::inc"));
        assert!(!is_synthetic_function("main"));
    }

    #[test]
    fn async_frame_name_brackets_with_dollar_marker() {
        assert_eq!(async_frame_name("fetch"), "__AsyncFrame$fetch");
    }

    #[test]
    fn async_pend_field_name_formats_index() {
        assert_eq!(async_pend_field_name(0), "__pend_0");
        assert_eq!(async_pend_field_name(2), "__pend_2");
    }

    #[test]
    fn async_await_temp_name_formats_id() {
        assert_eq!(async_await_temp_name(7), "__aw_7");
    }

    #[test]
    fn string_temp_name_formats_id() {
        assert_eq!(string_temp_name(3), "__strtmp3");
    }

    #[test]
    fn fallback_labels_format_id() {
        assert_eq!(fallback_local_label(4), "local#4");
        assert_eq!(fallback_param_label(9), "param#9");
    }

    #[test]
    fn synthetic_arg_name_formats_index() {
        assert_eq!(synthetic_arg_name(0), "arg0");
        assert_eq!(synthetic_arg_name(5), "arg5");
    }

    /// `CHECKED_EXCEPTION_NAMES` documents itself as a subset of
    /// `STDLIB_EXCEPTION_NAMES`, but the two lists are hand-maintained.
    /// Lock the inclusion so adding a checked exception without also
    /// registering it as a stdlib exception fails here rather than
    /// drifting silently.
    #[test]
    fn checked_exceptions_are_a_subset_of_stdlib_exceptions() {
        for name in CHECKED_EXCEPTION_NAMES {
            assert!(
                STDLIB_EXCEPTION_NAMES.contains(name),
                "checked exception `{name}` is missing from STDLIB_EXCEPTION_NAMES",
            );
        }
    }
}
