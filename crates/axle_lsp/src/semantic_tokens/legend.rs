//! Semantic-token legend — the single source of truth for what Axle
//! colours and how.
//!
//! [`Tok`] (token *type*) and [`Mod`] (token *modifier*) are `#[repr(u32)]`
//! enums whose discriminants ARE the wire indices a client looks up: a
//! `Tok` discriminant is the index into the advertised `token_types`
//! legend, and a `Mod` discriminant is the *bit position* a token sets in
//! its modifier bitset. The advertised legend and every emitted token both
//! derive from these enums, so the two can never drift — adding a kind is
//! one variant + one `lsp_*` arm + one `ALL` entry, and the tests pin the
//! discriminant order the whole scheme rests on.

use tower_lsp::lsp_types::{SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend};

/// The semantic-token *types* Axle emits. Each variant's discriminant is
/// its index in the advertised [`token_types`] legend.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(super) enum Tok {
    Variable,
    Parameter,
    Function,
    Method,
    Property,
    Type,
    String,
    Number,
    Keyword,
    Class,
    Interface,
    Enum,
    EnumMember,
    Namespace,
    /// A generic type-parameter name (`T` in `fn id<T>` or `class Box<T>`).
    TypeParameter,
}

impl Tok {
    /// Every kind in legend (= discriminant) order. The
    /// `tok_all_in_discriminant_order` test enforces `ALL[i] as u32 == i`.
    const ALL: [Tok; 15] = [
        Tok::Variable,
        Tok::Parameter,
        Tok::Function,
        Tok::Method,
        Tok::Property,
        Tok::Type,
        Tok::String,
        Tok::Number,
        Tok::Keyword,
        Tok::Class,
        Tok::Interface,
        Tok::Enum,
        Tok::EnumMember,
        Tok::Namespace,
        Tok::TypeParameter,
    ];

    /// The LSP protocol token type this kind advertises in the legend.
    fn lsp_type(self) -> SemanticTokenType {
        match self {
            Tok::Variable => SemanticTokenType::VARIABLE,
            Tok::Parameter => SemanticTokenType::PARAMETER,
            Tok::Function => SemanticTokenType::FUNCTION,
            Tok::Method => SemanticTokenType::METHOD,
            Tok::Property => SemanticTokenType::PROPERTY,
            Tok::Type => SemanticTokenType::TYPE,
            Tok::String => SemanticTokenType::STRING,
            Tok::Number => SemanticTokenType::NUMBER,
            Tok::Keyword => SemanticTokenType::KEYWORD,
            Tok::Class => SemanticTokenType::CLASS,
            Tok::Interface => SemanticTokenType::INTERFACE,
            Tok::Enum => SemanticTokenType::ENUM,
            Tok::EnumMember => SemanticTokenType::ENUM_MEMBER,
            Tok::Namespace => SemanticTokenType::NAMESPACE,
            Tok::TypeParameter => SemanticTokenType::TYPE_PARAMETER,
        }
    }
}

/// The semantic-token *modifiers* Axle emits. Each variant's discriminant
/// is its **bit position**: [`Mod::bit`] is `1 << position`, and a token's
/// modifier bitset is the OR of its modifiers. The legend lists them in
/// this order so a client maps bit `i` back to `ALL[i]`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(super) enum Mod {
    /// The name introduces a binding / type (a definition site, not a use).
    Declaration,
    /// The declaration also carries a body (a function with statements,
    /// versus an `abstract` / `native` signature).
    Definition,
    /// The binding cannot be reassigned (a top-level `const` global).
    Readonly,
    /// A `static fn` class method — no implicit `self`.
    Static,
    /// An `async fn` and its `await` sites.
    Async,
    /// An `abstract fn` / `abstract class` — declared, body supplied by a
    /// subclass / implementor.
    Abstract,
    /// A symbol the stdlib metadata marks deprecated.
    Deprecated,
    /// A documentation token.
    Documentation,
}

impl Mod {
    /// Every modifier in legend (= bit) order. The
    /// `mod_all_in_discriminant_order` test enforces `ALL[i] as u32 == i`.
    const ALL: [Mod; 8] = [
        Mod::Declaration,
        Mod::Definition,
        Mod::Readonly,
        Mod::Static,
        Mod::Async,
        Mod::Abstract,
        Mod::Deprecated,
        Mod::Documentation,
    ];

    /// The bit this modifier sets in a token's `token_modifiers_bitset`.
    pub(super) fn bit(self) -> u32 {
        1 << (self as u32)
    }

    /// The LSP protocol modifier this kind advertises in the legend.
    fn lsp_modifier(self) -> SemanticTokenModifier {
        match self {
            Mod::Declaration => SemanticTokenModifier::DECLARATION,
            Mod::Definition => SemanticTokenModifier::DEFINITION,
            Mod::Readonly => SemanticTokenModifier::READONLY,
            Mod::Static => SemanticTokenModifier::STATIC,
            Mod::Async => SemanticTokenModifier::ASYNC,
            Mod::Abstract => SemanticTokenModifier::ABSTRACT,
            Mod::Deprecated => SemanticTokenModifier::DEPRECATED,
            Mod::Documentation => SemanticTokenModifier::DOCUMENTATION,
        }
    }
}

/// Legend advertised in `initialize`'s capabilities — derived from [`Tok`]
/// and [`Mod`], so the advertised order matches the indices every token
/// carries.
pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: token_types(),
        token_modifiers: token_modifiers(),
    }
}

/// The advertised token-type legend, in [`Tok`] discriminant order.
pub fn token_types() -> Vec<SemanticTokenType> {
    Tok::ALL.iter().map(|t| t.lsp_type()).collect()
}

/// The advertised token-modifier legend, in [`Mod`] bit order.
pub fn token_modifiers() -> Vec<SemanticTokenModifier> {
    Mod::ALL.iter().map(|m| m.lsp_modifier()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Tok::ALL` must list every kind in discriminant order so that
    /// `token_types()[i]` (the legend) is the type a token carrying index
    /// `i` resolves to. This is the invariant the whole SSOT rests on.
    #[test]
    fn tok_all_in_discriminant_order() {
        for (i, k) in Tok::ALL.iter().enumerate() {
            assert_eq!(
                *k as u32, i as u32,
                "Tok::ALL[{i}] out of discriminant order"
            );
        }
        assert_eq!(Tok::ALL.len(), token_types().len());
    }

    /// `Mod::ALL` must list every modifier in bit order so that a token's
    /// `bit()` masks line up with the advertised `token_modifiers` legend.
    #[test]
    fn mod_all_in_discriminant_order() {
        for (i, m) in Mod::ALL.iter().enumerate() {
            assert_eq!(
                *m as u32, i as u32,
                "Mod::ALL[{i}] out of discriminant order"
            );
            assert_eq!(m.bit(), 1 << i, "Mod::ALL[{i}] bit mismatch");
        }
        assert_eq!(Mod::ALL.len(), token_modifiers().len());
    }
}
