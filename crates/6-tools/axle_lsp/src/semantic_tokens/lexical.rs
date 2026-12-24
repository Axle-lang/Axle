//! Lexical colouring — the tokens no HIR node stands for: keywords, primitive
//! types, annotations, and the type names written in annotations, `extends`
//! clauses, generic arguments and casts.
//!
//! Entry: the collector after its HIR walk. Exit: tokens pushed for the
//! current document only, spans carrying its `SourceId`, through the
//! collector's cross-source guard. The document is re-lexed with the compiler's
//! own lexer, so a keyword inside a string literal or a comment is never a
//! token, and a character the lexer rejects costs only that character.
//!
//! The HIR walk runs first and the encoder keeps the first token of a position,
//! so a lexical token never replaces what sema decided: a field named like a
//! class stays a property. A name written in a type position carries no HIR
//! node, so it is classified by equality with a registered type's bare name.
//! That rests on the surface convention (types PascalCase, bindings camelCase):
//! a binding no HIR token covers and spelled like a type would be painted as
//! the type, an edge the convention keeps unreachable in practice.

use std::collections::{HashMap, HashSet};

use axle_common::limits;
use axle_diagnostics::{SourceId, Span};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_lexer::token::primitive_ty;
use axle_lexer::{tokenize_recovering, Token};

use super::collector::TokenCollector;
use super::legend::{Mod, Tok};
use crate::navigation::type_refs;

/// Primitive spellings that name no vector lane.
const NON_LANE_PRIMITIVES: [&str; 3] = [
    primitive_ty::BOOLEAN,
    primitive_ty::CHAR,
    primitive_ty::STRING,
];

/// Push the lexical tokens of the collector's document.
pub(super) fn color(c: &mut TokenCollector) {
    let text = c.rope.to_string();
    let (tokens, _) = tokenize_recovering(&text, c.source);
    let names = TypeNames::of(c.hir, c.source);
    let mut cursor = tokens.iter().peekable();
    while let Some(t) = cursor.next() {
        match &t.token {
            Token::At => {
                let name = cursor.next_if(|next| {
                    next.span.start() == t.span.end() && matches!(next.token, Token::Identifier(_))
                });
                if let Some(name) = name {
                    let span = Span::with_source(c.source, t.span.start(), name.span.end());
                    c.push(span, Tok::Decorator);
                }
            }
            Token::Use => paint_use_path(c, &mut cursor),
            Token::Identifier(word) => {
                if let Some(ty) = names.classify(word) {
                    c.push(t.span, ty);
                }
            }
            // `!is` lexes as one token; only its `is` is a keyword.
            Token::NotIs => {
                let span = Span::with_source(c.source, t.span.start() + 1, t.span.end());
                c.push(span, Tok::Keyword);
            }
            other => {
                if let Some((ty, mods)) = keyword_kind(other) {
                    c.push_mod(t.span, ty, mods);
                }
            }
        }
    }
}

/// The legend kind and modifier bits of a reserved word, or `None` for every
/// other token. Spelling, punctuation and literals are not coloured here.
fn keyword_kind(token: &Token) -> Option<(Tok, u32)> {
    let kind = match token {
        Token::If
        | Token::Else
        | Token::Match
        | Token::For
        | Token::While
        | Token::Do
        | Token::Break
        | Token::Continue
        | Token::Return
        | Token::Try
        | Token::Catch
        | Token::Finally
        | Token::Throw
        | Token::Defer
        | Token::Await => (Tok::Keyword, Mod::ControlFlow.bit()),
        Token::Unsafe => (Tok::Keyword, Mod::Unsafe.bit()),
        Token::Own | Token::Mut | Token::Var | Token::Drop => (Tok::Keyword, Mod::Ownership.bit()),
        Token::SelfKw => (Tok::SelfKeyword, 0),
        Token::True | Token::False => (Tok::Boolean, 0),
        Token::Null => (Tok::NullLiteral, 0),
        Token::TypeI8
        | Token::TypeI16
        | Token::TypeI32
        | Token::TypeI64
        | Token::TypeU8
        | Token::TypeU16
        | Token::TypeU32
        | Token::TypeU64
        | Token::TypeF32
        | Token::TypeF64
        | Token::TypeBoolean
        | Token::TypeChar
        | Token::TypeString => (Tok::BuiltinType, 0),
        Token::Fn
        | Token::Const
        | Token::Let
        | Token::Class
        | Token::Struct
        | Token::Trait
        | Token::Enum
        | Token::TypeAlias
        | Token::Exception
        | Token::Void
        | Token::Static
        | Token::Extern
        | Token::Pub
        | Token::New
        | Token::Super
        | Token::Constructor
        | Token::SizeOf
        | Token::OffsetOf
        | Token::Ptr
        | Token::Spawn
        | Token::Readonly
        | Token::Synchronized
        | Token::Use
        | Token::As
        | Token::Is
        | Token::Of => (Tok::Keyword, 0),
        _ => return None,
    };
    Some(kind)
}

/// Colour one `use` statement, up to its `;`: every segment followed by `::`
/// names a module; the names it imports are read off the surface convention
/// (CONSTANT_CASE a constant, PascalCase a type, camelCase a function), since an
/// import carries no HIR node to ask.
fn paint_use_path<'t>(
    c: &mut TokenCollector,
    cursor: &mut std::iter::Peekable<impl Iterator<Item = &'t axle_lexer::SpannedToken>>,
) {
    while let Some(t) = cursor.next_if(|t| !matches!(t.token, Token::Semicolon)) {
        let Token::Identifier(word) = &t.token else {
            continue;
        };
        let before_separator = cursor
            .peek()
            .is_some_and(|next| matches!(next.token, Token::ColonColon));
        match (before_separator, ImportedName::of(word)) {
            (true, _) => c.push(t.span, Tok::Namespace),
            (false, ImportedName::Constant) => {
                c.push_mod(t.span, Tok::Variable, Mod::Readonly.bit())
            }
            (false, ImportedName::Type) => c.push(t.span, Tok::Class),
            (false, ImportedName::Function) => c.push(t.span, Tok::Function),
        }
    }
}

/// What the spelling of an imported name says it is.
enum ImportedName {
    Constant,
    Type,
    Function,
}

impl ImportedName {
    fn of(word: &str) -> Self {
        let has_lower = word.chars().any(|ch| ch.is_lowercase());
        match (word.starts_with(|ch: char| ch.is_uppercase()), has_lower) {
            (true, false) => ImportedName::Constant,
            (true, true) => ImportedName::Type,
            (false, _) => ImportedName::Function,
        }
    }
}

/// `true` for `<scalar>x<lanes>` spelling a SIMD vector type — the shape the
/// parser decodes in type position, with the lane counts it accepts
/// ([`limits::SIMD_SURFACE_LANE_COUNTS`]), so a typo like `i32x5` stays an
/// ordinary name.
fn is_simd_sugar(word: &str) -> bool {
    let Some((lane, lanes)) = word.split_once('x') else {
        return false;
    };
    let is_scalar = primitive_ty::ALL.contains(&lane) && !NON_LANE_PRIMITIVES.contains(&lane);
    let has_valid_width = lanes
        .parse::<u32>()
        .is_ok_and(|n| limits::SIMD_SURFACE_LANE_COUNTS.contains(&n));
    is_scalar && has_valid_width
}

/// The identifiers an identifier token may name: the program's registered
/// types by bare name, and the generic parameters this document declares.
struct TypeNames {
    kinds: HashMap<String, Tok>,
    parameters: HashSet<String>,
}

impl TypeNames {
    /// The names of `hir`, with the generic parameters declared in `source`.
    fn of(hir: &HirProgram, source: SourceId) -> Self {
        let mut names = Self {
            kinds: HashMap::new(),
            parameters: HashSet::new(),
        };
        for (id, def) in &hir.types {
            if let Some(name) = type_refs::type_short_name(hir, *id) {
                names
                    .kinds
                    .entry(name)
                    .or_insert_with(|| Tok::of_type_def(def));
            }
            let declared_here = hir
                .type_def_span(*id)
                .is_some_and(|span| span.is_written_in(source));
            if declared_here {
                names.add_type_parameters(def);
            }
        }
        for function in hir
            .functions
            .iter()
            .filter(|f| f.span.is_written_in(source))
        {
            names
                .parameters
                .extend(function.type_params.iter().cloned());
        }
        names
    }

    /// Record the generic parameter names a type declares.
    fn add_type_parameters(&mut self, def: &HirTypeDef) {
        let declared: &[String] = match def {
            HirTypeDef::Class { type_params, .. }
            | HirTypeDef::Struct { type_params, .. }
            | HirTypeDef::Trait { type_params, .. } => type_params,
            HirTypeDef::Exception { .. } | HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {
                &[]
            }
        };
        self.parameters.extend(declared.iter().cloned());
    }

    /// The kind an identifier spelled `word` is painted as: a registered type
    /// first, then a generic parameter, then a SIMD vector spelling.
    fn classify(&self, word: &str) -> Option<Tok> {
        match (self.kinds.get(word), self.parameters.contains(word)) {
            (Some(kind), _) => Some(*kind),
            (None, true) => Some(Tok::TypeParameter),
            (None, false) => is_simd_sugar(word).then_some(Tok::BuiltinType),
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_lexer::KEYWORDS;

    use super::*;

    const CONTROL_FLOW_WORDS: [&str; 15] = [
        "if", "else", "match", "for", "while", "do", "break", "continue", "return", "try", "catch",
        "finally", "throw", "defer", "await",
    ];

    fn first_token(word: &str) -> Token {
        tokenize_recovering(word, SourceId::ANONYMOUS)
            .0
            .into_iter()
            .next()
            .expect("a word lexes to a token")
            .token
    }

    /// Every reserved word the lexer lists is painted: a keyword added to the
    /// lexer and not here would stay uncoloured in silence.
    #[test]
    fn test_keyword_kind_covers_every_reserved_word() {
        for word in KEYWORDS {
            assert!(
                keyword_kind(&first_token(word)).is_some(),
                "reserved word `{word}` has no lexical colour"
            );
        }
    }

    #[test]
    fn test_keyword_kind_marks_exactly_the_control_flow_words() {
        let control_flow = Mod::ControlFlow.bit();
        for word in KEYWORDS {
            let (_, mods) = keyword_kind(&first_token(word)).expect("listed words are painted");
            let expected = CONTROL_FLOW_WORDS.contains(word);
            assert_eq!(
                mods & control_flow != 0,
                expected,
                "`{word}` control-flow modifier"
            );
        }
    }

    #[test]
    fn test_keyword_kind_gives_self_and_literals_their_own_types() {
        assert_eq!(keyword_kind(&Token::SelfKw), Some((Tok::SelfKeyword, 0)));
        assert_eq!(keyword_kind(&Token::True), Some((Tok::Boolean, 0)));
        assert_eq!(keyword_kind(&Token::False), Some((Tok::Boolean, 0)));
        assert_eq!(keyword_kind(&Token::Null), Some((Tok::NullLiteral, 0)));
        assert_eq!(keyword_kind(&Token::TypeI32), Some((Tok::BuiltinType, 0)));
        assert_eq!(
            keyword_kind(&Token::Unsafe),
            Some((Tok::Keyword, Mod::Unsafe.bit()))
        );
    }

    #[test]
    fn test_keyword_kind_ignores_punctuation_and_names() {
        assert_eq!(keyword_kind(&Token::Semicolon), None);
        assert_eq!(keyword_kind(&Token::Plus), None);
        assert_eq!(keyword_kind(&Token::Identifier("name".to_string())), None);
    }

    #[test]
    fn test_simd_sugar_accepts_the_parser_shapes() {
        assert!(is_simd_sugar("i32x4"));
        assert!(is_simd_sugar("f64x2"));
        assert!(is_simd_sugar("u8x64"));
    }

    #[test]
    fn test_simd_sugar_rejects_what_the_parser_refuses() {
        assert!(!is_simd_sugar("i32x5"), "5 lanes is a typo, not a vector");
        assert!(!is_simd_sugar("i32x"));
        assert!(!is_simd_sugar("boolx4"), "bool has no lane");
        assert!(!is_simd_sugar("stringx4"));
        assert!(!is_simd_sugar("Vecx4"));
        assert!(!is_simd_sugar("index"));
    }

    fn names() -> TypeNames {
        TypeNames {
            kinds: HashMap::from([("Foo".to_string(), Tok::Class)]),
            parameters: HashSet::from(["T".to_string()]),
        }
    }

    #[test]
    fn test_classify_paints_a_registered_type_and_a_generic_parameter() {
        assert_eq!(names().classify("Foo"), Some(Tok::Class));
        assert_eq!(names().classify("T"), Some(Tok::TypeParameter));
        assert_eq!(names().classify("i32x4"), Some(Tok::BuiltinType));
    }

    /// A PascalCase identifier that names no registered type is left alone.
    #[test]
    fn test_classify_leaves_an_unregistered_pascal_case_name_unpainted() {
        assert_eq!(names().classify("Thing"), None);
        assert_eq!(names().classify("foo"), None);
    }

    #[test]
    fn test_classify_prefers_a_registered_type_over_a_parameter() {
        let mut both = names();
        both.parameters.insert("Foo".to_string());
        assert_eq!(both.classify("Foo"), Some(Tok::Class));
    }
}
