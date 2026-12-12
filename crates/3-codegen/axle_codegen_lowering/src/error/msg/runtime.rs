//! Runtime / ABI resolver / `super` / `self` diagnostics — codegen
//! invariants that involve the runtime or the implicit-receiver
//! plumbing.

use std::fmt::{self, Debug, Display};

/// `no binding for {role} …` — `AbiResolver::resolve_internal`
/// asked for a role the stdlib metadata doesn't carry.
pub fn no_abi_binding(role: impl Debug) -> String {
    format!(
        "no binding for {:?} in StdlibMetadata::internal_functions \
         — initialise ProgramCodegen with StdlibMetadata::with_defaults()",
        role
    )
}

/// `runtime_symbol` was handed a key no `abi::runtime_fn` row declares —
/// typically a typo in `axle_common::abi::fn_name::*`. Without the refusal a
/// passthrough would produce an unresolved LLVM symbol at link time instead of
/// a clean compile error.
pub fn unknown_runtime_key(key: &str) -> String {
    format!(
        "unknown runtime key `{}` — every key needs a row in \
         axle_common::abi::runtime_fn; check axle_common::abi::fn_name",
        key
    )
}

/// `spawn` argument's runtime size couldn't be statically
/// determined for the heap-alloc thunk path.
pub fn runtime_alloc_size_unknown(ty: impl Debug) -> String {
    format!("cannot compute sizeof({:?}) for runtime alloc", ty)
}

/// Runtime allocator (`__axle_alloc`, `__axle_arena_alloc`, …)
/// returned `void` instead of a pointer.
pub fn runtime_alloc_void(symbol: impl Display) -> String {
    format!("runtime allocator `{}` returned void", symbol)
}

/// `RuntimeCall::build_basic` was invoked on a runtime call whose LLVM site
/// produced no basic value — a caller expecting a value from a symbol whose
/// row, or whose stated return, says `void`.
pub fn runtime_basic_call_returned_void(symbol: impl Display) -> String {
    format!(
        "runtime call `{}` returned no value where a basic value was expected",
        symbol
    )
}

/// The kind a site reads a runtime call's value at, as a refusal words it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReturnKind {
    /// A machine integer — a handle, a count, a status, a flag.
    Integer,
    /// An address.
    Pointer,
}

impl Display for ReturnKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Integer => f.write_str("an integer"),
            Self::Pointer => f.write_str("a pointer"),
        }
    }
}

/// A runtime call returned a value of another kind than the one its site reads
/// it at: the symbol's row in `abi::runtime_fn` and the reading site disagree
/// about what comes back. `got` is the representation as the IR spells it.
pub fn runtime_return_wrong_kind(
    symbol: impl Display,
    expected: ReturnKind,
    got: impl Display,
) -> String {
    format!("runtime call `{symbol}` returned {got} where {expected} was expected")
}

/// `declare_shaped_fn` found `symbol` already bound on the module with a
/// function type that differs from the one the current site requests.
///
/// The same runtime symbol is being declared with two incompatible C-ABI
/// signatures (arg count / arg types / return type) — a codegen↔runtime drift
/// that would otherwise build a call against the wrong signature and silently
/// corrupt the IR.
pub fn runtime_signature_conflict(
    symbol: impl Display,
    existing: impl Display,
    requested: impl Display,
) -> String {
    format!(
        "runtime symbol `{}` already declared as `{}` but re-declared as `{}` \
         — a single runtime symbol must keep one C-ABI signature across all codegen sites",
        symbol, existing, requested
    )
}

/// A catalogued runtime call was handed the wrong number of values.
///
/// The check the builder could not make while it assembled the signature from
/// the arguments: any set of them agreed with itself.
pub fn runtime_arg_count_off_catalogue(
    symbol: impl Display,
    declared: usize,
    passed: usize,
) -> String {
    format!("runtime call to `{symbol}` takes {declared} argument(s), but {passed} were passed")
}

/// A catalogued runtime call was handed a value of the wrong type. See
/// [`runtime_arg_count_off_catalogue`].
pub fn runtime_arg_type_off_catalogue(
    symbol: impl Display,
    index: usize,
    declared: impl Display,
    passed: impl Display,
) -> String {
    format!("runtime call to `{symbol}` takes {declared} at argument {index}, but got {passed}")
}

/// `declare_shaped_fn` was handed a symbol `abi::runtime_fn` declares.
///
/// The two doors would then disagree about who owns the signature, and the one
/// that loses is the table — a site stating a shape by hand is exactly what
/// the row exists to stop.
pub fn runtime_symbol_is_catalogued(symbol: impl Display) -> String {
    format!(
        "runtime symbol `{}` has a row in `abi::runtime_fn`, so its \
         signature comes from there — declare it with `declare_runtime`",
        symbol
    )
}

/// `declare_runtime` was asked for a symbol `abi::runtime_fn` does not declare.
///
/// That door exists to take the signature out of the caller's hands, so it has
/// nowhere to read one from. Either the symbol wants a row, or it is one of the
/// shapes no table can hold and belongs at `declare_shaped_fn`.
pub fn runtime_symbol_uncatalogued(symbol: impl Display) -> String {
    format!(
        "runtime symbol `{}` has no row in `abi::runtime_fn`, so its \
         signature has nowhere to come from",
        symbol
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The count refusal names the declared arity before the passed one: the
    /// reader compares the catalogue row against the call, in that order.
    #[test]
    fn test_arg_count_off_catalogue_orders_declared_then_passed() {
        assert_eq!(
            runtime_arg_count_off_catalogue("sym", 2, 3),
            "runtime call to `sym` takes 2 argument(s), but 3 were passed"
        );
    }

    /// The type refusal names the position and the declared type before what
    /// was actually passed; a swap reads as a call that takes the wrong value.
    #[test]
    fn test_arg_type_off_catalogue_names_index_declared_then_passed() {
        assert_eq!(
            runtime_arg_type_off_catalogue("sym", 1, "i64", "ptr"),
            "runtime call to `sym` takes i64 at argument 1, but got ptr"
        );
    }

    /// A return of the wrong kind names what came back before what the site
    /// read it as, so the mismatch is stated in the order it happened.
    #[test]
    fn test_return_wrong_kind_names_got_then_expected() {
        assert_eq!(
            runtime_return_wrong_kind("sym", ReturnKind::Pointer, "i64"),
            "runtime call `sym` returned i64 where a pointer was expected"
        );
    }

    /// The article phrases are what the sentence above reads, so each kind must
    /// keep its own phrase: `an integer` for a handle, `a pointer` for an
    /// address.
    #[test]
    fn test_return_kind_renders_its_article_phrase() {
        assert_eq!(ReturnKind::Integer.to_string(), "an integer");
        assert_eq!(ReturnKind::Pointer.to_string(), "a pointer");
    }

    /// Two signatures for one symbol name the existing one before the requested
    /// one: the first is what the module already holds, the second is the drift.
    #[test]
    fn test_signature_conflict_names_existing_before_requested() {
        let text = runtime_signature_conflict("sym", "fn(i64)", "fn(ptr)");
        assert!(
            text.contains("already declared as `fn(i64)` but re-declared as `fn(ptr)`"),
            "got: {text}"
        );
    }

    /// An unknown key is quoted in the message, so a typo is visible as a typo
    /// rather than blending into the surrounding sentence.
    #[test]
    fn test_unknown_runtime_key_quotes_the_key() {
        let text = unknown_runtime_key("nope");
        assert!(text.contains("`nope`"), "got: {text}");
        assert!(text.contains("abi::runtime_fn"), "got: {text}");
    }

    /// The allocator-void refusal names the symbol that returned nothing, since
    /// the symbol is the only lead to the row that declares it.
    #[test]
    fn test_runtime_alloc_void_names_the_allocator_symbol() {
        assert_eq!(
            runtime_alloc_void("__axle_alloc"),
            "runtime allocator `__axle_alloc` returned void"
        );
    }
}
