//! The one pass that colours a file.
//!
//! Every token is read once, and the role of a name follows from where it stands:
//! after `fn`, before `::`, in the parameters of a function, under a binding in
//! sight. Nothing is looked up by byte offset in the program, so a token always
//! covers exactly one word of the text, two never overlap, and a name keeps its
//! colour while an analysis runs. What the text cannot say is asked of
//! [`KnownNames`].
//!
//! Entry: the tokens of a file and the names known. Exit: the painted pieces in the
//! order they start. A symbol and a comment get none.

use std::collections::HashMap;

use axle_lexer::{SpannedToken, Token};

use super::code::{Code, GenericParameters};
use super::imports::import_roles;
use super::keywords::keyword_role;
use super::legend::Tok;
use super::names::{KnownNames, Spelling};
use super::role::{Painted, Role};
use super::scopes::{Region, Scopes};
use crate::session::code_tokens::holes_of;

/// What opens a hole in a string, left to the colour of punctuation.
const HOLE_OPENING: &str = "${";
/// What closes it.
const HOLE_CLOSING: &str = "}";

/// The painted pieces of a file.
pub(super) fn paint(tokens: &[SpannedToken], names: &KnownNames) -> Vec<Painted> {
    let code = Code::of(tokens);
    let painter = Painter {
        generics: GenericParameters::of(&code),
        imports: import_roles(tokens, names),
        names,
        scopes: Scopes::new(),
        painted: Vec::with_capacity(code.len()),
        code,
    };
    painter.run()
}

pub(super) struct Painter<'t> {
    pub(super) code: Code<'t>,
    pub(super) names: &'t KnownNames,
    pub(super) generics: GenericParameters<'t>,
    /// The role of each word of the `use` statements, by where it starts.
    imports: HashMap<u32, Role>,
    pub(super) scopes: Scopes<'t>,
    painted: Vec<Painted>,
}

impl<'t> Painter<'t> {
    fn run(mut self) -> Vec<Painted> {
        for at in 0..self.code.len() {
            self.step(at);
        }
        // The pieces of a string after a hole are found before the code in it.
        self.painted.sort_by_key(|piece| piece.start);
        self.painted
    }

    fn step(&mut self, at: usize) {
        let Some(token) = self.code.at(at) else {
            return;
        };
        let (start, end) = (token.span.start(), token.span.end());
        match &token.token {
            Token::Identifier(word) => self.word(at, word, start, end),
            Token::StringLiteral(_) => self.string(token),
            Token::CharLiteral(_) => self.push(start, end, Role::of(Tok::String)),
            Token::IntLiteral(_) | Token::FloatLiteral(_) => {
                self.push(start, end, Role::of(Tok::Number));
            }
            // `!is` is one token, and only its `is` is a word.
            Token::NotIs => self.push(start + 1, end, Role::of(Tok::Keyword)),
            other => {
                self.structure(at, other);
                if let Some(role) = keyword_role(other) {
                    self.push(start, end, role);
                }
            }
        }
    }

    fn push(&mut self, start: u32, end: u32, role: Role) {
        if start < end {
            self.painted.push(Painted { start, end, role });
        }
    }

    fn word(&mut self, at: usize, word: &'t str, start: u32, end: u32) {
        let at_sign = at.checked_sub(1).and_then(|before| self.code.at(before));
        let at_sign = at_sign.filter(|t| t.token == Token::At && t.span.end() == start);
        if let Some(sign) = at_sign {
            if matches!(self.code.after(at), Some(Token::LParen)) {
                self.scopes.expect_group(Region::Annotation);
            }
            return self.push(sign.span.start(), end, Role::of(Tok::Decorator));
        }
        let role = match self.imports.get(&start) {
            Some(role) => Some(*role),
            None => self.name_role(at, word),
        };
        if let Some(role) = role {
            self.push(start, end, role);
        }
    }

    /// The text of a string, piece by piece around its holes; the code of a hole is
    /// painted as code.
    fn string(&mut self, token: &SpannedToken) {
        let role = Role::of(Tok::String);
        let mut from = token.span.start();
        for hole in holes_of(&token.token) {
            let code = token.span.start() + hole.start;
            self.push(from, code.saturating_sub(HOLE_OPENING.len() as u32), role);
            from = token.span.start() + hole.end + HOLE_CLOSING.len() as u32;
        }
        self.push(from, token.span.end(), role);
    }

    /// Follow the brackets, and the words that say what the next one holds.
    fn structure(&mut self, at: usize, token: &Token) {
        match token {
            Token::Fn => {
                self.scopes.expect_group(Region::Parameters);
                self.scopes.expect_brace(Region::Block);
            }
            Token::Class | Token::Struct | Token::Exception => {
                self.scopes.expect_brace(Region::TypeBody);
            }
            Token::Trait => self.scopes.expect_brace(Region::TraitBody),
            Token::Enum => self.scopes.expect_brace(Region::EnumBody),
            Token::For => self.scopes.expect_group(Region::LoopHead),
            Token::Catch => {
                self.scopes.expect_group(Region::CatchHead);
                self.scopes.expect_brace(Region::Block);
            }
            Token::LBrace => self.scopes.open_brace(self.brace_region(at)),
            Token::RBrace => self.scopes.close_brace(),
            Token::LParen => self.scopes.open_group(self.group_region(at)),
            Token::LBracket => self.scopes.open_index(),
            Token::RParen | Token::RBracket => self.scopes.close_group(),
            Token::Semicolon => self.scopes.end_statement(),
            _ => {}
        }
    }

    /// What a `{` that no word announced opens: the fields of a value right after
    /// the name of its type, statements anywhere else.
    fn brace_region(&self, at: usize) -> Region {
        match self.code.before(at, 1) {
            Some(Token::Identifier(word)) if Spelling::of(word) == Spelling::Type => Region::Fields,
            Some(Token::Greater) if self.opens_a_field_list(at) => Region::Fields,
            Some(_) | None => Region::Block,
        }
    }

    /// Whether the `{` at `at` is followed by `name:`, as after `Pair<i32>`.
    fn opens_a_field_list(&self, at: usize) -> bool {
        let named = matches!(self.code.after(at), Some(Token::Identifier(_)));
        named && matches!(self.code.after(at + 1), Some(Token::Colon))
    }

    /// What a `(` that no word announced opens.
    fn group_region(&self, at: usize) -> Region {
        let after_a_type = match self.code.before(at, 1) {
            Some(Token::Identifier(word)) => Spelling::of(word) == Spelling::Type,
            Some(_) | None => false,
        };
        match (self.code.before(at, 1), self.code.after_group(at)) {
            (Some(Token::Let | Token::Var | Token::Const), _) => Region::Binders,
            (_, Some(Token::Of)) => Region::Binders,
            (_, Some(Token::FatArrow | Token::If)) if after_a_type => Region::Binders,
            (_, Some(Token::FatArrow)) => Region::LambdaParameters,
            (_, _) => Region::Group,
        }
    }
}
