//! Naming conventions for synthetic HIR functions and qualified names.
//!
//! These are HIR-internal identifiers — distinct from FFI mangling
//! (which lives in `axle_common::abi::stdlib_symbol`). They are used as
//! keys of sema's `hir_builder::tables::IdTable` and resolved
//! identically by the HIR codegen.
//!
//! Keeping all format strings in one place means changing the convention
//! (e.g. renaming `__ctor` to `__init`) is a one-line edit rather than
//! a cross-crate grep.

use axle_common::abi::fn_name;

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

/// The global key a `static` class field is registered under: `Class::FIELD`.
///
/// `::` rather than the method separator, because that is the spelling the
/// surface uses to read one (`Config::MAX`), and it is what `ctor_of` /
/// `dtor_of` already use for a member addressed through the class rather than
/// through an instance. It cannot collide with a user global either: `::` is
/// not a character an identifier may contain, so no top-level declaration can
/// claim this key.
pub fn static_field_of(class: &str, field: &str) -> String {
    format!("{class}::{field}")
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

/// The single field name of a primitive→trait coercion box. The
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

/// Prefix marking a name the standard library keeps to itself. Re-exported
/// from [`axle_common::abi::stdlib_naming`], which owns it: the symbol
/// tables that enforce the prefix sit a layer below this one.
pub use axle_common::abi::stdlib_naming::INTERNAL_PREFIX;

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
pub const SELF_PARAM_NAME: &str = fn_name::SELF_RECEIVER;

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

/// The function a heavy branch of `parent` is moved into so `parent` folds
/// small (`axle_sema::hir_passes::branch_outline`). The `$` cannot appear in a
/// source identifier, so the name never collides with user code.
pub fn outlined_tail(parent: &str) -> String {
    format!("{parent}$tail")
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

/// Entry binding minted by drop-insertion for an `own` parameter this scope is
/// the sole owner of (`let __owned_xs = xs;`).
///
/// `own` transfers the storage, and a scope releases what it holds through a
/// *declaration* — the release ledger is filed at one and the emission order is
/// keyed by one. The binding is what an author writes to obtain the release;
/// the pass writes the same thing, under a name minted here so the convention
/// has one home rather than a `format!` in the pass.
pub fn owned_param_binding_name(param: &str) -> String {
    format!("__owned_{}", param)
}

/// Temporary minted by drop-insertion to hold a return value across the
/// scope-exit releases (`let __retN = <value>; …frees…; return __retN;`).
pub fn return_temp_name(id: u32) -> String {
    format!("__ret{}", id)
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

/// Fallback display label for a class field whose declaring type
/// declares no field at that index — the identity the HIR carries
/// when the type table cannot name it. Format: `field#{index}`.
pub fn fallback_field_label(index: u32) -> String {
    format!("field#{}", index)
}

/// Synthetic name for the `i`-th positional parameter when the
/// frontend has no source name to attach (stdlib native bindings,
/// generated thunks, etc.). Format: `arg{i}`.
pub fn synthetic_arg_name(i: usize) -> String {
    format!("arg{}", i)
}

/// The trait name the language reserves for a releasable resource, and the
/// method name its contract reserves for the release.
///
/// **Reserved, the way `AutoCloseable` is in Java.** A class that implements
/// `Closeable` owns something the compiler will insist is released before the
/// binding holding it goes out of scope (E0511), and a stdlib handle class gets
/// its scope-exit teardown from the same pair. Both names are therefore part of
/// the language, not of the library that happens to declare them — which is why
/// they live here rather than being discovered from the declaration.
///
/// The declaration and these constants must not drift:
/// `the_reserved_closeable_contract_is_declared_as_written` in
/// `axle_stdlib/tests/ffi_symbols.rs` fails if the runtime source renames
/// either. Nothing else would: both consumers go quiet on a rename — the leak
/// check stops reporting and every handle stops registering a teardown.
pub const CLOSEABLE_TRAIT_NAME: &str = "Closeable";

/// The method name [`CLOSEABLE_TRAIT_NAME`]'s contract reserves for the
/// release. See that constant for why the pair is reserved and what pins it.
pub const CLOSEABLE_RELEASE_METHOD: &str = "close";

/// The method name a stdlib **handle class** reserves for handing its
/// registry slot back — the `Box` address the instance *is*.
///
/// Distinct from [`CLOSEABLE_RELEASE_METHOD`] because the two release
/// different things and are owned by different parties. `close()` releases
/// the *resource* (the fd, the socket, the child process); the contract
/// promises it is idempotent, and source calls it. This one releases the
/// *registration*, is not idempotent — `handles::release` reconstructs a
/// `Box`, so a second call is a double-free — and is stamped exactly once,
/// on the sole owner, by `hir_passes::drop_insertion`. The `__` prefix
/// keeps it off the surface a program can name.
///
/// Collapsing the two is what made a double `close()` heap corruption: the
/// call the contract promised was safe was the call that freed the `Box`.
pub const HANDLE_RELEASE_METHOD: &str = "__release";

/// The method a stdlib handle class declares to hand its registry index out as
/// a bare `i64` (`SocketInputStream.rawHandle()`).
///
/// Named here for the same reason [`HANDLE_RELEASE_METHOD`] is: the compiler
/// has to recognise the operation, and the operation is defined by what it
/// does to ownership rather than by any signature. Past this call the index is
/// a number, and nothing in the HIR follows a number — a `Wire` built from one
/// outlives the binding it came from. `drop_insertion` therefore withholds the
/// scope-exit release of a handle whose index is read out here: releasing it
/// would hand the registry slot back while a reader still names it by number,
/// and a second `handles::release` on the recycled index reconstructs a `Box`.
pub const HANDLE_RAW_INDEX_METHOD: &str = "rawHandle";

/// Names of the types declared by `runtime/lang` and `std::lang::lang`
/// whose declaration may not be visible while a *stdlib* module lowers,
/// because it lives across the stdlib / runtime crate boundary.
///
/// **This list decides nothing about throwability.** Which circuit a type
/// belongs to travels as
/// [`HirClassExport::is_exception`](crate::stdlib_metadata::HirClassExport::is_exception),
/// written from the `exception` keyword and read back by synthesis; the
/// authoritative test everywhere is the variant itself
/// ([`HirProgram::class_is_throwable`](crate::HirProgram::class_is_throwable)).
/// The single consumer here is
/// `axle_sema::hir_builder::types::resolve_ctx::resolve_unknown_named`, a
/// *resolution* fallback: under `is_stdlib_module` an unresolved name from
/// this list degrades to `Unit` instead of E0014, so the bitcode-producing
/// `axle_stdlib` build completes. The list is closed precisely so that
/// fallback cannot absorb a typo.
pub const STDLIB_EXCEPTION_NAMES: &[&str] = &[
    "Object",
    "Exception",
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
        assert_eq!(fallback_field_label(2), "field#2");
    }

    #[test]
    fn owned_param_binding_name_prefixes_the_parameter() {
        assert_eq!(owned_param_binding_name("xs"), "__owned_xs");
    }

    #[test]
    fn return_temp_name_formats_id() {
        assert_eq!(return_temp_name(3), "__ret3");
    }

    #[test]
    fn synthetic_arg_name_formats_index() {
        assert_eq!(synthetic_arg_name(0), "arg0");
        assert_eq!(synthetic_arg_name(5), "arg5");
    }
}
