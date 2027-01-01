//! The role of a name from the place it stands in.
//!
//! The questions go from the most certain to the least: the word right before it,
//! the region it is in, the path it belongs to, the bindings in sight, the names the
//! program declares, and last its spelling.

use axle_lexer::Token;

use super::legend::{Mod, Tok};
use super::names::Spelling;
use super::painter::Painter;
use super::role::Role;
use super::scopes::Region;

/// The words that open a declaration without being reserved.
const IMPL: &str = "impl";
const EXTENDS: &str = "extends";
const WHEN: &str = "when";
const WHERE: &str = "where";
const FROM: &str = "from";
const UNSUPPORTED: &str = "unsupported";
const NOT: &str = "not";

/// The words that change who owns the value written after them.
const OWNERSHIP_VERBS: [&str; 5] = ["share", "unshare", "downgrade", "upgrade", "copy"];

impl<'t> Painter<'t> {
    /// The role of the name `word` at `at`; `None` when nothing tells.
    pub(super) fn name_role(&mut self, at: usize, word: &'t str) -> Option<Role> {
        let member = self.member(at);
        member
            .or_else(|| self.introduced(at, word))
            .or_else(|| self.in_region(at, word))
            .or_else(|| self.match_arm(at, word))
            .or_else(|| self.in_path(at, word))
            .or_else(|| self.contextual_word(at, word))
            .or_else(|| self.scopes.lookup(word))
            .or_else(|| self.by_name(at, word))
    }

    /// A name after a dot.
    fn member(&self, at: usize) -> Option<Role> {
        match self.code.before(at, 1) {
            Some(Token::Dot | Token::SafeNav) if self.code.is_called(at) => {
                Some(Role::of(Tok::Method))
            }
            Some(Token::Dot | Token::SafeNav) => Some(Role::of(Tok::Property)),
            Some(_) | None => None,
        }
    }

    /// A name right after the word that introduces it.
    fn introduced(&mut self, at: usize, word: &'t str) -> Option<Role> {
        if self.generics.is_declared_at(at) {
            return Some(Role::of(Tok::TypeParameter).declared());
        }
        let introducer = self.code.before(at, 1)?;
        let role = match introducer {
            Token::Fn => return Some(self.function(at)),
            Token::Class | Token::Exception => Role::of(Tok::Class),
            Token::Struct => Role::of(Tok::Struct),
            Token::Trait => Role::of(Tok::Interface),
            Token::Enum => Role::of(Tok::Enum),
            // `match type T` asks about a type and introduces none.
            Token::TypeAlias if !matches!(self.code.before(at, 2), Some(Token::Match)) => {
                Role::of(Tok::Type)
            }
            Token::Let => return Some(self.local(word, Role::of(Tok::Variable))),
            Token::Var => {
                let role = Role::of(Tok::Variable).with(Mod::Mutable);
                return Some(self.local(word, role));
            }
            Token::Const => return Some(self.local(word, Role::CONSTANT)),
            Token::Catch => return Some(self.caught(word)),
            // The reach of a `pub(file)`.
            Token::LParen if matches!(self.code.before(at, 2), Some(Token::Pub)) => {
                return Some(Role::of(Tok::Keyword));
            }
            _ => return None,
        };
        Some(role.declared())
    }

    /// Bind `word` from here on, and give the role of its declaration.
    fn local(&mut self, word: &'t str, role: Role) -> Role {
        // What a file or a type declares at its top level does not change.
        let role = match self.scopes.region() {
            Region::File => Role::CONSTANT,
            _ => role,
        };
        self.scopes.bind(word, role);
        role.declared()
    }

    fn caught(&mut self, word: &'t str) -> Role {
        let role = Role::of(Tok::Variable);
        self.scopes.bind_in_next_block(word, role);
        role.declared()
    }

    /// The name after `fn`.
    fn function(&self, at: usize) -> Role {
        let region = self.scopes.region();
        let has_body = self.code.has_body(at);
        let role = match region {
            Region::TypeBody | Region::TraitBody | Region::EnumBody => Role::of(Tok::Method),
            _ => Role::of(Tok::Function),
        };
        let role = match self.code.before(at, 2) {
            Some(Token::Static) => role.with(Mod::Static),
            Some(_) | None => role,
        };
        match (has_body, region) {
            (true, _) => role.declared().with(Mod::Definition),
            (false, Region::TraitBody) => role.declared().with(Mod::Abstract),
            (false, _) => role.declared(),
        }
    }

    /// A name whose region gives its role: a field, a parameter, a variant.
    fn in_region(&mut self, at: usize, word: &'t str) -> Option<Role> {
        let (before, after) = (self.code.before(at, 1), self.code.after(at));
        let is_typed = matches!(after, Some(Token::Colon));
        let opens_an_entry = matches!(
            before,
            Some(
                Token::LParen
                    | Token::LBrace
                    | Token::LBracket
                    | Token::Comma
                    | Token::Mut
                    | Token::Own
                    | Token::Readonly
            )
        );
        let ends_an_entry = matches!(
            after,
            Some(
                Token::Comma
                    | Token::RParen
                    | Token::RBrace
                    | Token::RBracket
                    | Token::Assign
                    | Token::Of
            )
        );
        let is_value = Spelling::of(word) == Spelling::Value;
        let is_binder = is_value && opens_an_entry && (is_typed || ends_an_entry);
        match self.scopes.region() {
            Region::TypeBody | Region::TraitBody => self.type_member(at, word, is_typed),
            Region::EnumBody => {
                let starts = matches!(
                    before,
                    Some(Token::LBrace | Token::RBrace | Token::Comma | Token::Semicolon)
                );
                starts.then(|| self.variant(at))
            }
            Region::Payload if is_typed => Some(Role::of(Tok::Property).declared()),
            Region::Fields if opens_an_entry && is_typed => Some(Role::of(Tok::Property)),
            Region::Fields if opens_an_entry && ends_an_entry && is_value => {
                let bound = self.scopes.lookup(word);
                Some(bound.unwrap_or(Role::of(Tok::Property)))
            }
            Region::Parameters if is_typed || is_binder => {
                let role = self.parameter(at);
                self.scopes.bind_in_next_block(word, role);
                Some(role.declared())
            }
            Region::LambdaParameters if is_binder => {
                let role = self.parameter(at);
                self.scopes.bind(word, role);
                Some(role.declared())
            }
            Region::Binders | Region::LoopHead if is_binder => {
                let role = Role::of(Tok::Variable);
                self.scopes.bind(word, role);
                Some(role.declared())
            }
            Region::CatchHead if is_typed => Some(self.caught(word)),
            // The arguments of an annotation are words of their own.
            Region::Annotation if is_value => Some(Role::of(Tok::Decorator)),
            _ => None,
        }
    }

    fn parameter(&self, at: usize) -> Role {
        let role = Role::of(Tok::Parameter);
        match self.code.before(at, 1) {
            Some(Token::Mut) => role.with(Mod::Mutable),
            Some(_) | None => role,
        }
    }

    /// A field, or a constructor, which is written as the name of its class.
    fn type_member(&mut self, at: usize, word: &'t str, is_typed: bool) -> Option<Role> {
        if is_typed {
            return Some(Role::of(Tok::Property).declared());
        }
        let is_constructor = matches!(self.code.after(at), Some(Token::LParen));
        if !is_constructor {
            return None;
        }
        self.scopes.expect_group(Region::Parameters);
        self.scopes.expect_brace(Region::Block);
        let kind = self.names.type_kind(word).unwrap_or(Tok::Class);
        Some(Role::of(kind).declared())
    }

    fn variant(&mut self, at: usize) -> Role {
        if matches!(self.code.after(at), Some(Token::LParen)) {
            self.scopes.expect_group(Region::Payload);
        }
        Role::of(Tok::EnumMember).declared()
    }

    /// The start of an arm, a name that binds the value or a bare variant, and the
    /// one parameter of `x => …`.
    fn match_arm(&mut self, at: usize, word: &'t str) -> Option<Role> {
        let opens_an_entry = matches!(
            self.code.before(at, 1),
            Some(Token::LBrace | Token::RBrace | Token::Comma | Token::Pipe)
        );
        let is_arm = opens_an_entry && self.scopes.region() == Region::Block;
        let after = self.code.after(at);
        let is_arrow = matches!(after, Some(Token::FatArrow));
        match Spelling::of(word) {
            Spelling::Value if is_arrow || (is_arm && matches!(after, Some(Token::If))) => {
                let role = match is_arm {
                    true => Role::of(Tok::Variable),
                    false => Role::of(Tok::Parameter),
                };
                self.scopes.bind(word, role);
                Some(role.declared())
            }
            Spelling::Type if is_arm && self.ends_a_pattern(at) => {
                let known = self.names.type_kind(word);
                Some(Role::of(known.unwrap_or(Tok::EnumMember)))
            }
            Spelling::Type | Spelling::Constant | Spelling::Letter | Spelling::Value => None,
        }
    }

    /// Whether the variant at `at`, with what it carries, is a whole pattern.
    fn ends_a_pattern(&self, at: usize) -> bool {
        let after = match self.code.after(at) {
            Some(Token::LParen) => self.code.after_group(at + 1),
            other => other,
        };
        matches!(after, Some(Token::FatArrow | Token::Pipe | Token::If))
    }

    /// A word of `a::b::c`.
    fn in_path(&self, at: usize, word: &str) -> Option<Role> {
        if matches!(self.code.after(at), Some(Token::ColonColon)) {
            return Some(self.path_head(word));
        }
        if !matches!(self.code.before(at, 1), Some(Token::ColonColon)) {
            return None;
        }
        let head = match self.code.before(at, 2) {
            Some(Token::Identifier(head)) => head.as_str(),
            // `Box<i32>::of`, `i32::MAX`.
            Some(_) | None => return Some(self.path_leaf(at, word, Some(Tok::Class))),
        };
        let head = self.path_head(head).kind;
        Some(self.path_leaf(at, word, (head != Tok::Namespace).then_some(head)))
    }

    fn path_head(&self, word: &str) -> Role {
        let known = self.names.type_kind(word);
        let kind = match (known, Spelling::of(word)) {
            (Some(kind), _) => kind,
            (None, _) if self.generics.contains(word) => Tok::TypeParameter,
            (None, Spelling::Value) => Tok::Namespace,
            (None, Spelling::Letter) => Tok::TypeParameter,
            (None, Spelling::Type | Spelling::Constant) => Tok::Class,
        };
        Role::of(kind)
    }

    /// The last word of a path: a member of `owner`, or of a module without one.
    fn path_leaf(&self, at: usize, word: &str, owner: Option<Tok>) -> Role {
        let callable = match owner {
            Some(_) => Tok::Method,
            None => Tok::Function,
        };
        match (owner, Spelling::of(word)) {
            (Some(Tok::Enum), Spelling::Type | Spelling::Constant | Spelling::Letter) => {
                Role::of(Tok::EnumMember)
            }
            (_, Spelling::Value) if owner.is_none() && !self.code.is_called(at) => {
                self.names.role(word).unwrap_or(Role::of(callable))
            }
            (_, Spelling::Value) => Role::of(callable),
            (_, Spelling::Constant) => Role::CONSTANT,
            (Some(_), Spelling::Type | Spelling::Letter) => Role::of(Tok::EnumMember),
            (None, Spelling::Type | Spelling::Letter) => {
                Role::of(self.names.type_kind(word).unwrap_or(Tok::Class))
            }
        }
    }

    /// A word the grammar reads as a keyword in one place and as a name elsewhere.
    fn contextual_word(&mut self, at: usize, word: &str) -> Option<Role> {
        let (before, after) = (self.code.before(at, 1), self.code.after(at));
        let keyword = Role::of(Tok::Keyword);
        let is_followed_by_a_value = matches!(
            after,
            Some(Token::Identifier(_) | Token::New | Token::SelfKw | Token::Ptr)
        );
        match word {
            IMPL if self.scopes.region() == Region::File
                && !matches!(after, Some(Token::LParen | Token::Dot | Token::Assign)) =>
            {
                self.scopes.expect_brace(Region::TypeBody);
                Some(keyword)
            }
            WHEN if self.scopes.region() == Region::TypeBody && is_followed_by_a_value => {
                self.scopes.expect_brace(Region::TypeBody);
                Some(keyword)
            }
            EXTENDS if self.scopes.expected_brace() == Some(Region::TypeBody) => Some(keyword),
            WHERE if self.scopes.expected_brace() == Some(Region::Block) => Some(keyword),
            FROM if matches!(before, Some(Token::StringLiteral(_))) => Some(keyword),
            UNSUPPORTED if matches!(before, Some(Token::FatArrow)) => Some(keyword),
            NOT if is_followed_by_a_value => Some(keyword),
            verb if OWNERSHIP_VERBS.contains(&verb) && is_followed_by_a_value => {
                Some(keyword.with(Mod::Ownership))
            }
            _ => None,
        }
    }

    /// What is left: a name declared elsewhere.
    fn by_name(&self, at: usize, word: &str) -> Option<Role> {
        if let Some(kind) = self.names.type_kind(word) {
            return Some(Role::of(kind));
        }
        if self.generics.contains(word) {
            return Some(Role::of(Tok::TypeParameter));
        }
        let is_called = self.code.is_called(at);
        let role = match Spelling::of(word) {
            Spelling::Value if is_called => Role::of(Tok::Function),
            Spelling::Value => {
                let known = self.names.role(word);
                known.unwrap_or(Role::of(Tok::Variable))
            }
            Spelling::Constant => Role::CONSTANT,
            Spelling::Type => Role::of(Tok::Class),
            Spelling::Letter => Role::of(Tok::TypeParameter),
        };
        Some(role)
    }
}
