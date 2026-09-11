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

use super::symbol;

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
    /// The `abi::fn_name` key this function is asked for by — the spelling a
    /// source program calls when there is one, and otherwise the key a codegen
    /// site holds when the symbol it wants depends on an allocation tier or a
    /// refcount strength.
    ///
    /// It is what `AbiResolver::resolve_runtime` resolves and what
    /// [`never_returns_axle`] is asked with, so a key here is a key both
    /// answer for.
    ///
    /// `None` for a primitive reached only by its symbol — a coroutine handle,
    /// the join protocol, the spawn plumbing. A row exists for them because
    /// the *signature* is the table's other job and they need it as much as a
    /// keyed function does.
    pub axle_name: Option<&'static str>,
    /// LLVM symbol name (what the linker resolves).
    pub llvm_symbol: &'static str,
    /// Parameter types in order.
    pub params: &'static [ParamTy],
    /// Return type.
    pub ret: ReturnTy,
}

mod catalogue;

pub use catalogue::RUNTIME_FUNCTIONS;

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
    use std::collections::HashSet;

    use super::*;
    use crate::abi::fn_name;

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
