//! Surface spellings the HIR must say without a token: the concurrency and
//! sharing type names, the `spawn` / `await` keywords, the receiver parameter
//! and the stdlib exception names a stdlib build may not see.

use axle_common::abi::{fn_name, EXCEPTION_MESSAGE_FIELD_INDEX};

use crate::positions::FieldIndex;

/// Canonical parameter name for the implicit receiver of a class method.
///
/// Used on both sides of the sema/codegen boundary so the two always
/// agree on the same spelling — the param is named `self` when
/// constructed in `hir_builder::function` and matched verbatim in
/// `axle_codegen_lowering::functions` to locate `current_self`.
///
/// Re-exports [`axle_common::abi::fn_name::SELF_RECEIVER`], the single
/// anchor for the receiver spelling shared by the parser, the HIR and
/// codegen — the HIR side names the string rather than repeating the
/// literal.
pub const SELF_PARAM_NAME: &str = fn_name::SELF_RECEIVER;

/// Built-in single-arg generic wrapper: `Future<T>` — the one concurrency
/// handle type, resolved by the sema type checker and lowered by the codegen
/// concurrency module. `spawn f(args)` and calling a machine both yield
/// it; the runtime door dispatches on the backing, not on the type.
pub const FUTURE_TYPE_NAME: &str = "Future";

/// Built-in single-arg generic type `Range<T>` — the value `a..b` / `a..=b`
/// materialises, writable as a parameter, field, local or return type. A user
/// type of the same name shadows it.
pub const RANGE_TYPE_NAME: &str = "Range";

/// The three fields of a `Range<T>` value, in layout order: where it starts,
/// where it stops, and whether the stop belongs to it. The position of a name
/// here is the index of the field in the materialised
/// `{ T start, T end, i1 inclusive }`.
pub const RANGE_FIELD_NAMES: [&str; 3] = ["start", "end", "inclusive"];

/// The index of the `inclusive` flag among [`RANGE_FIELD_NAMES`]: the one field
/// that is a `bool` where the others hold the element. It is the last name, so
/// the position follows the table rather than restating it.
pub const RANGE_INCLUSIVE_FIELD: FieldIndex = FieldIndex::at(RANGE_FIELD_NAMES.len() - 1);

/// The field of an exception that holds its message, which the runtime reads by position.
pub const EXCEPTION_MESSAGE_FIELD: FieldIndex = FieldIndex::new(EXCEPTION_MESSAGE_FIELD_INDEX);

/// The keyword launching a task (`spawn f(args)`), for the
/// diagnostics and dumps that name the door a program went through. The lexer
/// owns the token; this is its spelling where the HIR, which has no token,
/// must say it.
pub const SPAWN_KEYWORD: &str = "spawn";

/// The keyword consuming a `Future<T>` (`await fut`), spelled for the same
/// readers as [`SPAWN_KEYWORD`].
pub const AWAIT_KEYWORD: &str = "await";

/// Surface spelling of the `Thread` static receiver and its handle class —
/// the namespace carrying the OS-thread launch `Thread::run(f, args…)`.
pub const THREAD_TYPE_NAME: &str = "Thread";

/// Built-in single-arg generic wrapper: `Shared<T>` — refcounted
/// heap pointer. Sema lowers `Shared<T>` to `HirType::HeapShared(T)`.
pub const SHARED_TYPE_NAME: &str = "Shared";
/// The stdlib collections that hash their first type argument (`HashMap<K, V>`,
/// `HashSet<T>`): the key is hashed by `hash_key` and matched with `==`.
pub const HASHING_COLLECTION_NAMES: [&str; 2] = ["HashMap", "HashSet"];

/// Surface spelling of the weak-reference wrapper `Weak<T>`
/// (`HirType::HeapWeak`). Created by `Shared.downgrade()`.
pub const WEAK_TYPE_NAME: &str = "Weak";

/// The types a program names without declaring or importing them, as a refusal
/// offers them for a misspelt one.
pub const BUILTIN_TYPE_NAMES: [&str; 18] = [
    "i8",
    "i16",
    "i32",
    "i64",
    "u8",
    "u16",
    "u32",
    "u64",
    "f32",
    "f64",
    "bool",
    "char",
    "string",
    "void",
    SHARED_TYPE_NAME,
    WEAK_TYPE_NAME,
    FUTURE_TYPE_NAME,
    RANGE_TYPE_NAME,
];

/// Names of the types declared by `runtime/lang` and `std::lang::lang`
/// whose declaration may not be visible while a *stdlib* module lowers,
/// because it lives across the stdlib / runtime crate boundary.
///
/// **This list decides nothing about throwability.** Which circuit a type
/// belongs to travels as
/// `HirClassExport::is_exception`,
/// written from the `exception` keyword and read back by synthesis; the
/// authoritative test everywhere is the variant itself
/// (`HirProgram::class_is_throwable`).
/// The single consumer here is
/// `axle_sema_lowering::hir_builder::types::resolve_ctx::resolve_unknown_named`, a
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
    fn test_range_inclusive_field_indexes_the_inclusive_name() {
        assert_eq!(
            RANGE_FIELD_NAMES.get(RANGE_INCLUSIVE_FIELD.index()),
            Some(&"inclusive")
        );
    }
}
