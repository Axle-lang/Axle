//! The `extern "…"` marker — which foreign ABI a declaration belongs to.
//!
//! One word covers the whole C boundary, in every position it can be
//! written:
//!
//! - `extern "C" fn f(…) : T;` — no body, so the symbol is **imported**;
//! - `extern "C" fn f(…) : T { … }` — a body, so it is **exported**;
//! - `extern "C" struct S { … }` / `extern "C" class C { … }` — the
//!   layout is C's, and the compiler stops improving it;
//! - `extern "C" (A, B) => R` in type position — a thin C function
//!   pointer, one machine word.
//!
//! Whether a *function* declaration imports or exports is read off the
//! presence of a body, not off a second field: two fields for one fact
//! is a drift channel, and the body is already the thing that decides.
//!
//! The ABI string is parsed and validated rather than assumed, so an
//! unsupported ABI is a diagnostic at the declaration instead of a
//! silently mis-lowered call.

/// The foreign ABI a declaration is written in.
///
/// One variant today. It exists as an enum rather than a marker
/// `bool` because the ABI is what decides a call's shape — a second
/// one (`"stdcall"`, needed by 32-bit Win32 callbacks) is a variant
/// here and an exhaustive match everywhere it is read, rather than a
/// second boolean beside the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternAbi {
    /// The platform C ABI — the target's default calling convention and
    /// the target's C record layout.
    C,
}

impl ExternAbi {
    /// The surface spelling of the ABI string, as written between the
    /// quotes. Single source for the parser that matches it and the
    /// diagnostic that echoes it back.
    pub const C_SPELLING: &'static str = "C";

    /// The ABI a string literal names, or `None` when no ABI answers to
    /// that spelling. The caller phrases the diagnostic — this only
    /// decides.
    pub fn from_spelling(s: &str) -> Option<Self> {
        match s {
            Self::C_SPELLING => Some(Self::C),
            _ => None,
        }
    }

    /// The spelling of this ABI, for a diagnostic or a re-render.
    pub fn spelling(self) -> &'static str {
        match self {
            Self::C => Self::C_SPELLING,
        }
    }
}

/// Which way a function crosses the boundary.
///
/// Read off the **presence of a body**, at the one place that can see it:
/// `extern "C" fn f(…) : T;` imports a symbol, `extern "C" fn f(…) : T { … }`
/// exports one. Carrying the direction and the ABI in a single field is
/// what keeps them from disagreeing — a declaration cannot be an import
/// under one and an export under the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternLink {
    /// No body: the symbol is defined elsewhere and resolved at link time.
    Import(ExternAbi),
    /// A body: this program defines the symbol, and something outside it
    /// may call it.
    Export(ExternAbi),
}

impl ExternLink {
    /// The ABI either direction is written in.
    pub fn abi(self) -> ExternAbi {
        match self {
            Self::Import(a) | Self::Export(a) => a,
        }
    }

    /// `true` when the symbol is defined elsewhere and only declared here: the
    /// body-less binding to a native.
    pub fn is_import(self) -> bool {
        matches!(self, Self::Import(_))
    }

    /// `true` when this program defines the symbol. The question codegen
    /// asks — an export keeps external linkage and survives the
    /// internalisation an ordinary function does not.
    pub fn is_export(self) -> bool {
        matches!(self, Self::Export(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_from_spelling_c_is_recognised() {
        assert_eq!(ExternAbi::from_spelling("C"), Some(ExternAbi::C));
    }

    #[test]
    fn test_from_spelling_unknown_abi_is_none() {
        assert_eq!(ExternAbi::from_spelling("stdcall"), None);
        assert_eq!(ExternAbi::from_spelling("c"), None);
        assert_eq!(ExternAbi::from_spelling(""), None);
    }

    #[test]
    fn test_spelling_round_trips() {
        assert_eq!(
            ExternAbi::from_spelling(ExternAbi::C.spelling()),
            Some(ExternAbi::C)
        );
    }
}
