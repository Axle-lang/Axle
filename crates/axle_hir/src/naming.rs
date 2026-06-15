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

/// Separator used in LLVM symbol names for class methods (`"Class.method"`).
pub const LLVM_SEP: &str = ".";

/// Prefix shared by all synthetic/internal Axle names (`__ctor`, `__dtor`, …).
pub const INTERNAL_PREFIX: &str = "__";

/// Canonical parameter name for the implicit receiver of a class method.
///
/// Used on both sides of the sema/codegen boundary so the two always
/// agree on the same spelling — the param is named `self` when
/// constructed in `hir_builder::function` and matched verbatim in
/// `hir_codegen::functions` to locate `current_this`.
pub const SELF_PARAM_NAME: &str = "self";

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

/// Return the LLVM symbol name for a class method.
///
/// Uses `.` as separator (distinct from the HIR key which uses `::`).
///
/// Example: `llvm_name("Counter", "inc")` → `"Counter.inc"`.
pub fn llvm_name(class: &str, member: &str) -> String {
    format!("{}{}{}", class, LLVM_SEP, member)
}

/// Return `true` if `name` is an internal/synthetic name (starts with `__`).
pub fn is_internal(name: &str) -> bool {
    name.starts_with(INTERNAL_PREFIX)
}

/// Return `true` if `name` is a compiler-synthesised ctor or dtor
/// (e.g. `"Box::__ctor"`, `"MyClass::__dtor"`). The LSP uses this to
/// hide them from completion / outline / rename lists.
pub fn is_synthetic_function(name: &str) -> bool {
    name.contains(CTOR_SUFFIX) || name.contains(DTOR_SUFFIX)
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

/// Name of the runtime-declared interface whose `close()` method
/// marks a class as a managed resource. Used by sema's
/// `checks::closeable_check` (E0511) to identify locals that own a
/// releasable handle.
pub const CLOSEABLE_INTERFACE_NAME: &str = "Closeable";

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

/// Canonical names of the throwable stdlib classes — the
/// [`EXCEPTION_CLASS_ROOTS`] roots plus every concrete subclass
/// declared under `std::lang::lang`. Used only by
/// `axle_sema::stdlib_class::synthesize` to mark a synthesised class
/// as throwable when its `extends` chain can't be resolved across
/// the stdlib / runtime crate boundary (the runtime hosts the roots).
/// User code is checked id-based via
/// `HirProgram::stdlib_exception_classes`, not by name.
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
