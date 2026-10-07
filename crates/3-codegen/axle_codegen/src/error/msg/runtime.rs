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

/// `declare_shaped_fn` found `symbol` already bound on the module
/// with a function type that differs from the one the current site
/// requests. The same runtime symbol is being declared with two
/// incompatible C-ABI signatures (arg count / arg types / return
/// type) — a codegen↔runtime drift that would otherwise build a
/// call against the wrong signature and silently corrupt the IR.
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

/// The per-function cleanup stack lost the frame a lowering had just
/// pushed — a structural invariant breach (the body emission popped a
/// frame it does not own). `context` names the lowering whose frame
/// went missing (`"synchronized"`, …). Surfaced as a typed
/// `internal_err` instead of being silently absorbed, which would
/// leave the resource (e.g. a held mutex) released by nobody — a
/// latent deadlock with no diagnostic.
pub fn cleanup_stack_unbalanced(context: &str) -> String {
    format!(
        "cleanup stack unbalanced in `{}` lowering: the pushed cleanup \
         frame was popped by the body emission — internal codegen invariant breach",
        context
    )
}
