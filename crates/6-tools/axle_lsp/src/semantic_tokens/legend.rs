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

use axle_hir::program::HirTypeDef;

/// Legend name of [`Tok::BuiltinType`], a type id no standard list carries.
const BUILTIN_TYPE_ID: &str = "builtinType";
/// Legend name of [`Tok::SelfKeyword`].
const SELF_KEYWORD_ID: &str = "selfKeyword";
/// Legend name of [`Tok::Boolean`].
const BOOLEAN_ID: &str = "boolean";
/// Legend name of [`Tok::NullLiteral`].
const NULL_LITERAL_ID: &str = "nullLiteral";
/// Legend name of [`Mod::Mutable`].
const MUTABLE_ID: &str = "mutable";
/// Legend name of [`Mod::ControlFlow`].
const CONTROL_FLOW_ID: &str = "controlFlow";
/// Legend name of [`Mod::Unsafe`].
const UNSAFE_ID: &str = "unsafe";
/// Legend name of [`Mod::Ownership`].
const OWNERSHIP_ID: &str = "ownership";

/// The semantic-token *types* Axle emits. Each variant's discriminant is
/// its index in the advertised [`token_types`] legend. The legend is a
/// public contract: a new kind is appended, never inserted.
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
    /// A `struct` type name — a value type, told apart from a heap `class`.
    Struct,
    /// An annotation, `@` included (`@float(fast)` paints `@float`).
    Decorator,
    /// A primitive scalar or SIMD vector type spelling (`i32`, `string`,
    /// `f32x4`).
    BuiltinType,
    /// The `self` receiver.
    SelfKeyword,
    /// `true` / `false`.
    Boolean,
    /// `null`.
    NullLiteral,
}

impl Tok {
    /// Every kind in legend (= discriminant) order. The
    /// `tok_all_in_discriminant_order` test enforces `ALL[i] as u32 == i`.
    const ALL: [Tok; 21] = [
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
        Tok::Struct,
        Tok::Decorator,
        Tok::BuiltinType,
        Tok::SelfKeyword,
        Tok::Boolean,
        Tok::NullLiteral,
    ];

    /// The most specific kind the legend offers for a registered type: the
    /// one place a type's nature becomes a colour, so a use site, a path
    /// head and a name written in an annotation never disagree.
    pub(super) fn of_type_def(def: &HirTypeDef) -> Tok {
        match def {
            HirTypeDef::Class { .. } | HirTypeDef::Exception { .. } => Tok::Class,
            HirTypeDef::Struct { .. } => Tok::Struct,
            HirTypeDef::Trait { .. } => Tok::Interface,
            HirTypeDef::Enum { .. } => Tok::Enum,
            HirTypeDef::Alias { .. } => Tok::Type,
        }
    }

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
            Tok::Struct => SemanticTokenType::STRUCT,
            Tok::Decorator => SemanticTokenType::DECORATOR,
            Tok::BuiltinType => SemanticTokenType::new(BUILTIN_TYPE_ID),
            Tok::SelfKeyword => SemanticTokenType::new(SELF_KEYWORD_ID),
            Tok::Boolean => SemanticTokenType::new(BOOLEAN_ID),
            Tok::NullLiteral => SemanticTokenType::new(NULL_LITERAL_ID),
        }
    }
}

/// The semantic-token *modifiers* Axle emits. Each variant's discriminant
/// is its **bit position**: [`Mod::bit`] is `1 << position`, and a token's
/// modifier bitset is the OR of its modifiers. The legend lists them in
/// this order so a client maps bit `i` back to `ALL[i]`.
///
/// The legend advertises every slot, in append-only order. One slot,
/// [`Mod::DefaultLibrary`], is reserved: sema stamps no origin fact for a
/// trait, an enum, a struct or a function, so nothing emits it yet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(super) enum Mod {
    /// The name introduces a binding / type (a definition site, not a use).
    Declaration,
    /// The declaration also carries a body (a function with statements,
    /// versus an `abstract` / `extern "C"` signature).
    Definition,
    /// The binding cannot be reassigned (a top-level `const` global).
    Readonly,
    /// A `static fn` class method — no implicit `self`.
    Static,
    /// Advertised but not emitted: a released bit keeps its position.
    Async,
    /// An abstract trait-method contract — declared, body supplied by an
    /// declarer.
    Abstract,
    /// A `var` local or a `mut` parameter, at its declaration and at every
    /// use — the binding the body may write.
    Mutable,
    /// Comes from the standard library. Advertised but not emitted.
    DefaultLibrary,
    /// A keyword that moves control: `if`, `for`, `return`, `throw`, …
    ControlFlow,
    /// The `unsafe` keyword.
    Unsafe,
    /// A keyword that says who owns a value or who may write it: `own`,
    /// `mut`, `var`, `drop`.
    Ownership,
}

impl Mod {
    /// Every modifier in legend (= bit) order. The
    /// `mod_all_in_discriminant_order` test enforces `ALL[i] as u32 == i`.
    const ALL: [Mod; 11] = [
        Mod::Declaration,
        Mod::Definition,
        Mod::Readonly,
        Mod::Static,
        Mod::Async,
        Mod::Abstract,
        Mod::Mutable,
        Mod::DefaultLibrary,
        Mod::ControlFlow,
        Mod::Unsafe,
        Mod::Ownership,
    ];

    /// The bit this modifier sets in a token's `token_modifiers_bitset`.
    pub(super) const fn bit(self) -> u32 {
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
            Mod::Mutable => SemanticTokenModifier::new(MUTABLE_ID),
            Mod::DefaultLibrary => SemanticTokenModifier::DEFAULT_LIBRARY,
            Mod::ControlFlow => SemanticTokenModifier::new(CONTROL_FLOW_ID),
            Mod::Unsafe => SemanticTokenModifier::new(UNSAFE_ID),
            Mod::Ownership => SemanticTokenModifier::new(OWNERSHIP_ID),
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

    /// The first fifteen types are what every released client already maps;
    /// the new kinds only ever follow them, in this order.
    #[test]
    fn legend_keeps_the_original_types_and_appends_the_new_ones() {
        let expected: Vec<SemanticTokenType> = vec![
            SemanticTokenType::VARIABLE,
            SemanticTokenType::PARAMETER,
            SemanticTokenType::FUNCTION,
            SemanticTokenType::METHOD,
            SemanticTokenType::PROPERTY,
            SemanticTokenType::TYPE,
            SemanticTokenType::STRING,
            SemanticTokenType::NUMBER,
            SemanticTokenType::KEYWORD,
            SemanticTokenType::CLASS,
            SemanticTokenType::INTERFACE,
            SemanticTokenType::ENUM,
            SemanticTokenType::ENUM_MEMBER,
            SemanticTokenType::NAMESPACE,
            SemanticTokenType::TYPE_PARAMETER,
            SemanticTokenType::STRUCT,
            SemanticTokenType::DECORATOR,
            SemanticTokenType::new("builtinType"),
            SemanticTokenType::new("selfKeyword"),
            SemanticTokenType::new("boolean"),
            SemanticTokenType::new("nullLiteral"),
        ];
        assert_eq!(token_types(), expected);
    }

    /// Same contract for the modifier bits: the six released bits keep their
    /// positions and the new ones take bits 6 to 10.
    #[test]
    fn legend_keeps_the_original_modifiers_and_appends_the_new_ones() {
        let expected: Vec<SemanticTokenModifier> = vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::DEFINITION,
            SemanticTokenModifier::READONLY,
            SemanticTokenModifier::STATIC,
            SemanticTokenModifier::ASYNC,
            SemanticTokenModifier::ABSTRACT,
            SemanticTokenModifier::new("mutable"),
            SemanticTokenModifier::DEFAULT_LIBRARY,
            SemanticTokenModifier::new("controlFlow"),
            SemanticTokenModifier::new("unsafe"),
            SemanticTokenModifier::new("ownership"),
        ];
        assert_eq!(token_modifiers(), expected);
    }
}
